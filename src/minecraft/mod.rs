//! Step 040: updates the Minecraft modpacks under `minecraft/`.
//!
//! Port of `scripts/steps/040-update-minecraft.sh`. Under a `mkdir` lock the
//! tree is copied to a staging directory, loader versions are refreshed,
//! `packwiz` updates the packs and `loaders.nix`/`installers.nix` are
//! regenerated; the result is published into the checkout only if the
//! committed data did not change meanwhile, and restored from a backup when
//! publishing fails.

mod lock;
mod pack;
mod publish;
mod remote;
mod render;
mod tree;

use std::path::{Path, PathBuf};

use crate::context::Context;

pub fn run(ctx: &mut Context) -> Result<(), String> {
    run_with(ctx, &|name| std::env::var(name).ok())
}

/// `var` supplies `MINECRAFT_UPDATE_LOCK`, `RUNNER_TEMP`, `XDG_STATE_HOME`,
/// `TMPDIR` and `NIX_CONFIG`.
fn run_with(ctx: &Context, var: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    if ctx.skip_updates {
        return Ok(());
    }

    if !ctx.ci && !ctx.is_darwin() {
        eprintln!(
            "warning: minecraft provisioning is not enabled on this host; skipping the minecraft update"
        );
        return Ok(());
    }

    if update(ctx, var) {
        return Ok(());
    }
    if !ctx.ci {
        eprintln!("warning: the minecraft update failed; keeping the committed minecraft data");
    }
    Err("the minecraft update failed".to_owned())
}

/// Temporary paths removed when the update ends.
#[derive(Default)]
struct Workspace {
    staging: Option<PathBuf>,
    loaders: Option<PathBuf>,
    installers: Option<PathBuf>,
    backup_root: Option<PathBuf>,
}

impl Workspace {
    fn cleanup(&self, failed: bool) {
        if let Some(staging) = &self.staging {
            tree::remove_all(staging);
        }
        for file in [&self.loaders, &self.installers].into_iter().flatten() {
            tree::remove_all(file);
        }
        if let Some(backup_root) = &self.backup_root {
            let backup = backup_root.join("minecraft");
            if failed && backup.is_dir() {
                eprintln!(
                    "warning: keeping the minecraft backup at {}",
                    backup.display()
                );
            } else {
                tree::remove_all(backup_root);
            }
        }
    }
}

/// Returns whether the update succeeded (or was skipped because the lock is
/// held outside CI); failures are reported on stderr.
fn update(ctx: &Context, var: &dyn Fn(&str) -> Option<String>) -> bool {
    let lock_path = lock::lock_path(ctx.ci, &ctx.home, var);
    let lock = match lock::acquire(&lock_path, ctx.ci) {
        Ok(Some(lock)) => lock,
        Ok(None) => return true,
        Err(message) => {
            eprintln!("{message}");
            return false;
        }
    };

    let temp = var("TMPDIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let mut workspace = Workspace::default();
    let result = stage_and_publish(ctx, &temp, var("NIX_CONFIG"), &mut workspace);
    if let Err(message) = &result {
        eprintln!("{message}");
    }
    workspace.cleanup(result.is_err());
    lock.release();
    result.is_ok()
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// `caller_nix_config` is the bootstrap's own `NIX_CONFIG`, kept when the
/// `nix` commands get the GitHub access token.
fn stage_and_publish(
    ctx: &Context,
    temp: &Path,
    caller_nix_config: Option<String>,
    workspace: &mut Workspace,
) -> Result<(), String> {
    let repository = &ctx.dotfiles_dir;
    let minecraft = repository.join("minecraft");

    let baseline = tree::snapshot(&minecraft)?;

    let mut tools = remote::Tools::new(&ctx.runner, &ctx.secrets, caller_nix_config);
    tools.resolve_nixpkgs_rev(repository, ctx.ci)?;

    let staging = workspace.staging.insert(tree::make_temp_dir(temp)?).clone();
    let loaders = workspace
        .loaders
        .insert(tree::make_temp_file(temp)?)
        .clone();
    let installers = workspace
        .installers
        .insert(tree::make_temp_file(temp)?)
        .clone();
    let backup_root = workspace
        .backup_root
        .insert(tree::make_temp_dir(temp)?)
        .clone();
    let backup = backup_root.join("minecraft");

    let staged = staging.join("minecraft");
    tree::copy_tree(&minecraft, &staged)?;

    write_file(&loaders, &render::loaders(&staged, &tools)?)?;
    update_packs(&staged, &tools)?;
    write_file(&installers, &render::installers(&staged, &tools)?)?;

    publish::publish(
        &publish::Paths {
            minecraft: &minecraft,
            staging: &staging,
            backup_root: &backup_root,
            backup: &backup,
            loaders: &loaders,
            installers: &installers,
            temp,
        },
        &baseline,
    )
}

/// `packwiz update -y <name>` for every `*.pw.toml`, then `packwiz refresh`,
/// in each pack.
fn update_packs(minecraft: &Path, tools: &remote::Tools) -> Result<(), String> {
    for pack in pack::pack_directories(minecraft) {
        for name in pack::pack_files(&pack)? {
            tools.packwiz(&pack, &["update".as_ref(), "-y".as_ref(), name.as_os_str()])?;
        }
        tools.packwiz(&pack, &["refresh".as_ref()])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Secret;
    use crate::context::test_support::context;
    use crate::exec::NIX_FEATURES;
    use crate::exec::fake;
    use crate::testing::TempDir;
    use std::fs;

    const PACK: &str = "name = \"p\"\n[versions]\nminecraft = \"1.21.1\"\nneoforge = \"21.1.1\"\n";

    /// Defines `probes EXPECTED_NIX_CONFIG`, which prints, without the
    /// values, whether each variable is `unset`, equal to the expected value
    /// (`ok`) or something `other`.
    const ENV_PROBE: &str = r#"probe() { if [[ -z "${!1+x}" ]]; then printf unset; elif [[ "${!1}" == "$2" ]]; then printf ok; else printf other; fi; }
probes() { printf 'cfg=%s gh=%s tf=%s key=%s keyfile=%s' "$(probe NIX_CONFIG "$1")" "$(probe GH_TOKEN ghp_fake)" "$(probe TF_TOKEN_k0ch4nx_scalr_io tf_fake)" "$(probe NIX_CACHE_PRIVATE_KEY key_fake)" "$(probe NIX_CACHE_PRIVATE_KEY_FILE /fake/key)"; }"#;

    /// Fake `curl` and `nix`: `curl` answers for the NeoForge URL only,
    /// `nix run …#jq` passes its input through, `nix store prefetch-file`
    /// prints a fixed hash and `nix run …#packwiz` logs and rewrites a mod.
    /// `curl` expects the runner's default `NIX_CONFIG` (the features) and
    /// `nix` the value in `expected-config`. Like Nix, `nix run` applies
    /// `--unset-env-var` before starting the program and logs the program's
    /// view as an `app|probes` line.
    fn setup(temp: &TempDir, nix_eval_rev: &str, packwiz_status: i32) -> (Context, PathBuf) {
        let bin = temp.path().join("bin");
        let log = temp.path().join("log");
        let log_display = log.display();
        let features = temp.path().join("features");
        fs::write(&features, NIX_FEATURES).unwrap();
        let features = features.display();
        let expected = temp.path().join("expected-config");
        let expected = expected.display();
        fake::program(
            &bin,
            "curl",
            &format!(
                "{ENV_PROBE}\nprintf 'curl %s|%s\\n' \"$*\" \"$(probes \"$(cat '{features}')\")\" >>'{log_display}'\ncase \"$5\" in\n*neoforge) printf '21.1.9\\n' ;;\n*) exit 22 ;;\nesac"
            ),
        );
        fake::program(
            &bin,
            "nix",
            &format!(
                r#"{ENV_PROBE}
printf 'nix %s|%s|%s\n' "$*" "$(probes "$(cat '{expected}')")" "$PWD" >>'{log_display}'
case "$1" in
eval) [[ -n '{nix_eval_rev}' ]] || exit 1; printf '%s' '{nix_eval_rev}' ;;
store) printf 'sha256-fake' ;;
run)
    shift
    while [[ "$1" == --unset-env-var ]]; do unset "$2"; shift 2; done
    printf 'app|%s\n' "$(probes '')" >>'{log_display}'
    case "$1" in
    *#jq) cat ;;
    *#packwiz)
        shift 2
        printf 'packwiz says %s\n' "$*"
        if [[ "$1" == update ]]; then printf 'updated\n' >>"mods/$3.pw.toml"; fi
        exit {packwiz_status} ;;
    esac ;;
esac"#
            ),
        );

        let mut ctx = context(temp, "macos");
        ctx.secrets.github_token = Some(Secret::new("ghp_fake".into()));
        ctx.secrets.scalr_token = Some(Secret::new("tf_fake".into()));
        ctx.secrets.nix_cache_private_key = Some(Secret::new("key_fake".into()));
        let pack = ctx.dotfiles_dir.join("minecraft/p");
        fs::create_dir_all(pack.join("mods")).unwrap();
        fs::write(pack.join("pack.toml"), PACK).unwrap();
        fs::write(pack.join("mods/b.pw.toml"), "b\n").unwrap();
        fs::write(pack.join("mods/a.pw.toml"), "a\n").unwrap();
        fs::write(ctx.dotfiles_dir.join("minecraft/loaders.nix"), "{ }\n").unwrap();
        fs::create_dir_all(temp.path().join("tmp")).unwrap();
        expect_config(temp, &default_config());
        (ctx, log)
    }

    fn vars(temp: &TempDir) -> impl Fn(&str) -> Option<String> {
        let root = temp.path().to_owned();
        move |name| match name {
            "TMPDIR" => Some(root.join("tmp").display().to_string()),
            "XDG_STATE_HOME" => Some(root.join("state").display().to_string()),
            "RUNNER_TEMP" => Some(root.join("runner").display().to_string()),
            _ => None,
        }
    }

    fn expect_config(temp: &TempDir, config: &str) {
        fs::write(temp.path().join("expected-config"), config).unwrap();
    }

    /// What the runner gives Nix when the step sets no `NIX_CONFIG`: the
    /// caller's value (this test process's) and the features.
    fn default_config() -> String {
        match std::env::var("NIX_CONFIG") {
            Ok(caller) if !caller.is_empty() => format!("{caller}\n{NIX_FEATURES}"),
            _ => NIX_FEATURES.to_owned(),
        }
    }

    /// Every `nix` and `curl` command sees the `NIX_CONFIG` meant for it and
    /// no credential variable: not `GH_TOKEN` (even inherited) nor the
    /// withheld ones.
    const CHILD_ENV: &str = "|cfg=ok gh=unset tf=unset key=unset keyfile=unset";
    /// Programs started by `nix run` (jq, packwiz) see no `NIX_CONFIG` and no
    /// credential at all.
    const APP_ENV: &str = "app|cfg=unset gh=unset tf=unset key=unset keyfile=unset";

    #[test]
    fn updates_and_publishes_the_packs() {
        full_update(true);
    }

    /// Runs the update with or without `GH_TOKEN` in the context.
    fn full_update(context_token: bool) {
        let temp = TempDir::new();
        let rev = "0123456789abcdef0123456789abcdef01234567";
        let (mut ctx, log) = setup(&temp, rev, 0);
        if context_token {
            // The `vars` of the test have no caller `NIX_CONFIG`.
            expect_config(
                &temp,
                &format!("{NIX_FEATURES}\naccess-tokens = github.com=ghp_fake"),
            );
        } else {
            ctx.secrets.github_token = None;
        }
        run_with(&ctx, &vars(&temp)).unwrap();

        let minecraft = ctx.dotfiles_dir.join("minecraft");
        assert_eq!(
            fs::read_to_string(minecraft.join("p/pack.toml")).unwrap(),
            PACK.replace("21.1.1", "21.1.9")
        );
        assert_eq!(
            fs::read_to_string(minecraft.join("p/mods/a.pw.toml")).unwrap(),
            "a\nupdated\n"
        );
        assert_eq!(
            fs::read_to_string(minecraft.join("loaders.nix")).unwrap(),
            "{\n  neoforge = {\n    \"1.21.1\" = \"21.1.9\";\n  };\n}\n"
        );
        let installers = fs::read_to_string(minecraft.join("installers.nix")).unwrap();
        assert!(installers.contains(
            "        url = \"https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.9/neoforge-21.1.9-installer.jar\";\n        hash = \"sha256-fake\";\n"
        ));

        let log = fs::read_to_string(log).unwrap();
        let pack = minecraft.join("p");
        let lines: Vec<&str> = log.lines().collect();
        assert!(lines[0].starts_with("nix eval --impure --raw --expr "));
        assert!(log.contains(&format!(
            "nix run --unset-env-var NIX_CONFIG --unset-env-var GH_TOKEN github:NixOS/nixpkgs/{rev}#jq -- --arg prefix 21.1. --raw-output [.versions[] | select(startswith($prefix))] | last|"
        )));
        assert!(log.contains(
            "curl --fail --silent --show-error --location https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge|cfg="
        ));
        let expected = CHILD_ENV;
        let children: Vec<&str> = log
            .split('\n')
            .filter(|line| line.starts_with("curl ") || line.starts_with("nix "))
            .filter(|line| !line.starts_with("nix eval "))
            .collect();
        assert!(children.len() > 5);
        // The `nix eval` expression spans lines; its probe follows the last one.
        assert!(log.contains(&format!("locked.rev\n        {expected}|")));
        assert!(children.iter().all(|line| line.contains(expected)), "{log}");
        let runs = children
            .iter()
            .filter(|line| line.starts_with("nix run "))
            .count();
        let apps: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| line.starts_with("app|"))
            .collect();
        assert!(runs > 3 && apps.len() == runs, "{log}");
        assert!(apps.iter().all(|line| *line == APP_ENV), "{log}");
        // packwiz runs in the staging copy, never in the checkout.
        let packwiz: Vec<&str> = lines
            .iter()
            .copied()
            .filter(|line| line.contains("#packwiz"))
            .collect();
        assert_eq!(packwiz.len(), 3);
        assert!(packwiz[0].contains("-- update -y a|") && packwiz[1].contains("-- update -y b|"));
        assert!(packwiz[2].contains("-- refresh|"));
        assert!(
            packwiz
                .iter()
                .all(|line| !line.ends_with(&format!("|{}", pack.display())))
        );
        for secret in ["ghp_fake", "tf_fake", "key_fake", "/fake/key"] {
            assert!(!log.contains(secret));
        }

        // Temporary files, the backup and the lock are gone.
        assert_eq!(fs::read_dir(temp.path().join("tmp")).unwrap().count(), 0);
        assert!(!temp.path().join("state/minecraft-update.lock").exists());
    }

    const INHERITED_MARKER: &str = "BOOTSTRAP_TEST_MINECRAFT_INHERITED";

    /// The test binary re-runs [`inherited_environment_child`] with the
    /// credentials in its own environment, as if the bootstrap had been
    /// started with them; the process environment of this binary is never
    /// modified.
    #[test]
    fn inherited_credentials_are_withheld() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "minecraft::tests::inherited_environment_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(INHERITED_MARKER, "1")
            .env("GH_TOKEN", "ghp_fake")
            .env("TF_TOKEN_k0ch4nx_scalr_io", "tf_fake")
            .env("NIX_CACHE_PRIVATE_KEY", "key_fake")
            .env("NIX_CACHE_PRIVATE_KEY_FILE", "/fake/key")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        for secret in ["ghp_fake", "tf_fake", "key_fake", "/fake/key"] {
            assert!(!stdout.contains(secret) && !stderr.contains(secret));
        }
    }

    #[test]
    #[ignore = "run by inherited_credentials_are_withheld"]
    fn inherited_environment_child() {
        if std::env::var_os(INHERITED_MARKER).is_none() {
            return;
        }
        // GH_TOKEN from the context, then none: the inherited one is denied.
        full_update(true);
        full_update(false);
    }

    #[test]
    fn a_failed_update_keeps_the_committed_data() {
        let temp = TempDir::new();
        let (ctx, _log) = setup(&temp, "", 3);
        let minecraft = ctx.dotfiles_dir.join("minecraft");
        let before = tree::snapshot(&minecraft).unwrap();

        assert_eq!(
            run_with(&ctx, &vars(&temp)).unwrap_err(),
            "the minecraft update failed"
        );
        assert_eq!(tree::snapshot(&minecraft).unwrap(), before);
        assert_eq!(fs::read_dir(temp.path().join("tmp")).unwrap().count(), 0);
        assert!(!temp.path().join("state/minecraft-update.lock").exists());
    }

    #[test]
    fn ci_requires_the_nixpkgs_revision_and_the_lock() {
        let temp = TempDir::new();
        let (mut ctx, log) = setup(&temp, "", 0);
        ctx.ci = true;
        assert!(run_with(&ctx, &vars(&temp)).is_err());
        // Only `nix eval` ran (its multi-line expression spans several lines).
        let after_eval = fs::read_to_string(&log).unwrap();
        assert!(after_eval.starts_with("nix eval ") && after_eval.matches("nix ").count() == 1);
        assert!(!after_eval.contains("curl"));

        let lock = temp.path().join("held.lock");
        fs::create_dir_all(&lock).unwrap();
        let held =
            move |name: &str| (name == "MINECRAFT_UPDATE_LOCK").then(|| lock.display().to_string());
        assert!(run_with(&ctx, &held).is_err());
        ctx.ci = false;
        run_with(&ctx, &held).unwrap();
        assert_eq!(fs::read_to_string(&log).unwrap(), after_eval);
    }

    #[test]
    fn skipped_hosts_and_skip_updates_do_nothing() {
        let temp = TempDir::new();
        let (mut ctx, log) = setup(&temp, "", 0);
        ctx.skip_updates = true;
        run_with(&ctx, &vars(&temp)).unwrap();
        ctx.skip_updates = false;
        ctx.platform = crate::context::test_support::platform("linux");
        run_with(&ctx, &vars(&temp)).unwrap();
        assert!(!log.exists());
    }
}
