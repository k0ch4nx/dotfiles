//! 080: sign the configuration closure and copy it to the R2 cache
//! (formerly `scripts/steps/080-push-nix-cache.sh`).
//!
//! The signing key reaches `nix store sign` only on stdin (`/dev/stdin`) and
//! the R2 keys only through the environment. The key is dropped from the
//! context afterwards, like the trailing `unset NIX_CACHE_PRIVATE_KEY`.

use std::path::PathBuf;
use std::time::Duration;

use crate::context::{Context, StorePath};
use crate::scalr::{self, Mode};

/// Inputs that live outside [`Context`], plus the clock for tests.
pub(crate) struct Options {
    /// `NIX_CACHE_TARGET`, checked by [`check_flake_target`]
    pub target: Option<String>,
    /// `NIX_CACHE_PRIVATE_KEY_FILE`
    pub key_file: Option<PathBuf>,
    pub sleep: fn(Duration),
}

impl Options {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            target: var("NIX_CACHE_TARGET"),
            key_file: var("NIX_CACHE_PRIVATE_KEY_FILE").map(PathBuf::from),
            sleep: std::thread::sleep,
        }
    }
}

/// Store paths per `nix store sign` call when the key comes on stdin.
const SIGN_CHUNK: usize = 500;

pub fn run(ctx: &mut Context) -> Result<(), String> {
    let result = run_with(ctx, &Options::from_env());
    ctx.secrets.nix_cache_private_key = None;
    result
}

pub(crate) fn run_with(ctx: &Context, options: &Options) -> Result<(), String> {
    let r2 = scalr::read_r2_outputs(ctx, Mode::ReadWrite)?;
    let cache = r2.cache_url("");

    let attempts = if ctx.ci { 20 } else { 1 };
    let mut available = false;
    for attempt in 1..=attempts {
        if ctx
            .command("nix")
            .args(["store", "info", "--store", &cache])
            .secret_env("AWS_ACCESS_KEY_ID", &r2.access_key_id)
            .secret_env("AWS_SECRET_ACCESS_KEY", &r2.secret_access_key)
            .stdout_null()
            .stderr_null()
            .succeeds()?
        {
            available = true;
            break;
        }
        if attempt < attempts {
            eprintln!(
                "R2 write credentials are not active yet; waiting for Terraform apply ({attempt}/{attempts})."
            );
            (options.sleep)(Duration::from_secs(15));
        }
    }
    if !available {
        return Err("Terraform outputs did not provide usable R2 write credentials.".into());
    }

    let closure = closure(ctx, options.target.as_deref(), "cache-push")?;
    let manifest = manifest(&closure);

    sign(ctx, options, &closure, &manifest)?;

    let copy = if ctx.is_darwin() {
        let root_nix = ctx.nix_profile_bin("nix");
        if !is_executable(&root_nix) {
            return Err(format!("{} is not executable", root_nix.display()));
        }
        // Only Nix store access requires root; sudo drops NIX_CONFIG, so
        // nix-command is enabled explicitly.
        ctx.command("sudo")
            .args([
                "-H",
                "--preserve-env=AWS_ACCESS_KEY_ID,AWS_SECRET_ACCESS_KEY",
            ])
            .arg(root_nix)
            .args(["--extra-experimental-features", "nix-command"])
    } else {
        ctx.command("nix")
    };
    copy.args([
        "copy",
        "--option",
        "narinfo-cache-positive-ttl",
        "0",
        "--to",
        &cache,
        "--stdin",
    ])
    .secret_env("AWS_ACCESS_KEY_ID", &r2.access_key_id)
    .secret_env("AWS_SECRET_ACCESS_KEY", &r2.secret_access_key)
    .stdin_bytes(manifest)
    .status()
}

fn sign(
    ctx: &Context,
    options: &Options,
    closure: &[StorePath],
    manifest: &str,
) -> Result<(), String> {
    if let Some(key) = &ctx.secrets.nix_cache_private_key {
        for chunk in closure.chunks(SIGN_CHUNK) {
            ctx.command("nix")
                .args(["store", "sign", "--key-file", "/dev/stdin"])
                .args(chunk.iter().map(StorePath::path))
                .stdin_secret(key)
                .status()?;
        }
        return Ok(());
    }

    let readable = options
        .key_file
        .as_ref()
        .filter(|file| std::fs::File::open(file).is_ok());
    let Some(key_file) = readable else {
        return Err("Nix cache private key is not available.".into());
    };
    ctx.command("nix")
        .args(["store", "sign", "--key-file"])
        .arg(key_file)
        .arg("--stdin")
        .stdin_bytes(manifest.to_owned())
        .status()
}

pub(crate) fn manifest(closure: &[StorePath]) -> String {
    closure
        .iter()
        .map(|path| format!("{}\n", path.path().display()))
        .collect()
}

/// The closure to publish: `ctx.closure_file` (written by 060 in CI) or the
/// closure of the host configuration built now. Every line must be a store
/// path.
pub(crate) fn closure(
    ctx: &Context,
    target: Option<&str>,
    purpose: &str,
) -> Result<Vec<StorePath>, String> {
    let text = if let Some(file) = &ctx.closure_file {
        std::fs::read_to_string(file).map_err(|_| {
            format!(
                "Nix cache closure manifest is not readable: {}",
                file.display()
            )
        })?
    } else {
        let target = match target {
            Some(target) => {
                check_flake_target(target)?;
                target.to_owned()
            }
            None => {
                let flake = crate::flake::reference(&ctx.dotfiles_dir)?;
                if ctx.is_darwin() {
                    format!("{flake}#configurationBuilds.macbook-pro.system")
                } else if ctx.is_linux() && ctx.platform.wsl {
                    format!("{flake}#configurationBuilds.ubuntu-wsl.home")
                } else {
                    return Err(format!("Unsupported local platform for {purpose}."));
                }
            }
        };
        let toplevel = ctx
            .command("nix")
            .args([
                "build",
                "--accept-flake-config",
                "--impure",
                "--no-link",
                "--no-update-lock-file",
                "--print-out-paths",
            ])
            .arg(&target)
            .output()?;
        let toplevel = StorePath::parse(toplevel.trim_end_matches('\n'))?;
        ctx.command("nix")
            .args(["path-info", "--recursive"])
            .arg(toplevel.path())
            .output()?
    };
    text.lines()
        .filter(|line| !line.is_empty())
        .map(StorePath::parse)
        .collect()
}

/// The only `NIX_CACHE_TARGET` forms accepted; anything else fails before a
/// command is built or traced, so a credential cannot reach a log:
///
/// - `git+file:///<absolute path>[#<attribute>]`: a local checkout (Nix copies
///   only Git-tracked files, unlike `path:` or a bare path).
/// - `github:<owner>/<repo>[/<ref>][#<attribute>]`
///
/// `git+https://` and `git+ssh://` are refused because their userinfo or
/// query could carry a token. Queries (`?`), userinfo (`@`), percent-encoding
/// (`%`), whitespace and any character outside the sets below are refused in
/// every form. The value is never printed.
pub(crate) const TARGET_ERROR: &str = "NIX_CACHE_TARGET must be git+file:///<absolute path>[#<attribute>] or github:<owner>/<repo>[/<ref>][#<attribute>] without credentials, queries or percent-encoding.";

pub(crate) fn check_flake_target(target: &str) -> Result<(), String> {
    if is_safe_flake_target(target) {
        Ok(())
    } else {
        Err(TARGET_ERROR.into())
    }
}

fn is_safe_flake_target(target: &str) -> bool {
    let (flake, attribute) = match target.split_once('#') {
        Some((flake, attribute)) => (flake, Some(attribute)),
        None => (target, None),
    };
    let attribute_ok = attribute.is_none_or(|attribute| {
        !attribute.is_empty()
            && attribute
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && !attribute.split('.').any(str::is_empty)
    });
    let segment = |part: &str, extra: &[u8]| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b) || extra.contains(&b))
    };
    let flake_ok = if let Some(path) = flake.strip_prefix("git+file:///") {
        path.split('/').all(|part| segment(part, b"+~"))
    } else if let Some(rest) = flake.strip_prefix("github:") {
        let parts: Vec<&str> = rest.split('/').collect();
        parts.len() >= 2 && parts.iter().all(|part| segment(part, b""))
    } else {
        false
    };
    attribute_ok && flake_ok
}

fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::context::{Secret, test_support::context};
    use crate::exec::fake;
    use crate::scalr::test_support as scalr_fixture;
    use crate::testing::TempDir;
    use std::path::Path;

    pub const PATHS: [&str; 2] = [
        "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-a",
        "/nix/store/zyxwvsrqpnmlkjihgfdcba9876543210-b",
    ];

    fn no_sleep(_: Duration) {}

    fn options() -> Options {
        Options {
            target: None,
            key_file: None,
            sleep: no_sleep,
        }
    }

    /// A fake nix logging `args|AWS_SECRET_ACCESS_KEY|stdin`; `store info`
    /// exits with the next status of `info-statuses` (default 0).
    pub fn fake_nix(bin: &Path, dir: &Path) {
        fake::program(
            bin,
            "nix",
            &format!(
                r#"d='{dir}'
case "$1 $2" in
  'store info')
    status=0
    if [ -s "$d/info-statuses" ]; then
      # Builtins only: the test PATH holds just the fakes and bash.
      {{ read -r status; rest=''; while read -r l; do rest="$rest $l"; done; }} <"$d/info-statuses"
      printf '%s\n' $rest >"$d/info-statuses"
      status="${{status:-0}}"
    fi
    printf 'info|%s\n' "$AWS_SECRET_ACCESS_KEY" >>"$d/nix.log"
    exit "$status" ;;
  'build --accept-flake-config') printf '%s\n' "$*" >>"$d/nix.log"; echo {top} ;;
  'path-info --recursive') printf '%s\n' "$*" >>"$d/nix.log"; printf '%s\n' {paths} ;;
  *) printf '%s|%s|%s\n' "$*" "$AWS_SECRET_ACCESS_KEY" "$(cat)" >>"$d/nix.log" ;;
esac"#,
                dir = dir.display(),
                top = PATHS[0],
                paths = PATHS.join(" ")
            ),
        );
    }

    fn setup(temp: &TempDir, os: &str) -> Context {
        let bin = temp.path().join("bin");
        scalr_fixture::fake_curl(&bin, temp.path());
        fake_nix(&bin, temp.path());
        fake::program(
            &bin,
            "sudo",
            &format!(
                "printf 'sudo %s|%s|%s\\n' \"$*\" \"$AWS_SECRET_ACCESS_KEY\" \"$(cat)\" >>'{}/nix.log'",
                temp.path().display()
            ),
        );
        let mut ctx = context(temp, os);
        ctx.platform.wsl = os == "linux";
        fake::program(&ctx.nix_profile.join("bin"), "nix", "exit 0");
        ctx.dotfiles_dir = temp.path().join("dotfiles");
        ctx.secrets.scalr_token = Some(Secret::new("token".into()));
        ctx.secrets.nix_cache_private_key = Some(Secret::new("cache:KEY".into()));
        ctx
    }

    fn log(temp: &TempDir) -> String {
        std::fs::read_to_string(temp.path().join("nix.log")).unwrap()
    }

    #[test]
    fn builds_signs_and_copies_on_linux() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "linux");
        run(&mut ctx).unwrap();
        assert!(ctx.secrets.nix_cache_private_key.is_none());

        let log = log(&temp);
        let rw = scalr_fixture::secret_key("rw");
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines[0], format!("info|{rw}"));
        assert!(lines[1].contains(&format!(
            "--print-out-paths git+file://{}#configurationBuilds.ubuntu-wsl.home",
            temp.path().join("dotfiles").display()
        )));
        assert_eq!(lines[2], format!("path-info --recursive {}", PATHS[0]));
        assert_eq!(
            lines[3],
            format!(
                "store sign --key-file /dev/stdin {} {}||cache:KEY",
                PATHS[0], PATHS[1]
            )
        );
        assert_eq!(
            lines[4],
            format!(
                "copy --option narinfo-cache-positive-ttl 0 --to s3://fake-bucket?endpoint=6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com&scheme=https&region=auto --stdin|{rw}|{}",
                PATHS[0]
            )
        );
        assert_eq!(lines[5], PATHS[1]);
    }

    #[test]
    fn darwin_copies_as_root_with_preserved_credentials() {
        let temp = TempDir::new();
        let ctx = setup(&temp, "macos");
        let manifest_file = temp.path().join("closure");
        std::fs::write(&manifest_file, format!("{}\n", PATHS[1])).unwrap();
        let mut ctx = ctx;
        ctx.closure_file = Some(manifest_file);
        ctx.secrets.nix_cache_private_key = None;
        let key_file = temp.path().join("key");
        std::fs::write(&key_file, "cache:FILE\n").unwrap();

        run_with(
            &ctx,
            &Options {
                key_file: Some(key_file.clone()),
                ..options()
            },
        )
        .unwrap();

        let log = log(&temp);
        // The closure file is used as is: no `nix build` / `nix path-info`.
        // (Match whole commands; the temp path may contain "build".)
        assert!(
            !log.lines()
                .any(|line| line.starts_with("build ") || line.starts_with("path-info ")),
            "{log}"
        );
        assert!(log.contains(&format!(
            "store sign --key-file {} --stdin||{}",
            key_file.display(),
            PATHS[1]
        )));
        assert!(log.contains(&format!(
            "sudo -H --preserve-env=AWS_ACCESS_KEY_ID,AWS_SECRET_ACCESS_KEY {} --extra-experimental-features nix-command copy",
            ctx.nix_profile_bin("nix").display()
        )));
        assert!(log.contains(&format!(
            "|{}|{}",
            scalr_fixture::secret_key("rw"),
            PATHS[1]
        )));
    }

    #[test]
    fn ci_waits_for_credentials() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "linux");
        std::fs::write(temp.path().join("info-statuses"), "1\n1\n0\n").unwrap();
        assert!(run_with(&ctx, &options()).is_err());
        assert_eq!(log(&temp).lines().count(), 1);

        std::fs::remove_file(temp.path().join("nix.log")).unwrap();
        std::fs::write(temp.path().join("info-statuses"), "1\n1\n0\n").unwrap();
        ctx.ci = true;
        run_with(&ctx, &options()).unwrap();
        assert_eq!(log(&temp).matches("info|").count(), 3);
    }

    #[test]
    fn missing_key_and_bad_inputs_fail_closed() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "linux");
        ctx.secrets.nix_cache_private_key = None;
        let missing = Options {
            key_file: Some(temp.path().join("none")),
            ..options()
        };
        assert_eq!(
            run_with(&ctx, &missing).unwrap_err(),
            "Nix cache private key is not available."
        );

        ctx.closure_file = Some(temp.path().join("absent"));
        assert!(
            run_with(&ctx, &options())
                .unwrap_err()
                .contains("not readable")
        );
        std::fs::write(temp.path().join("bad"), "/tmp/not-a-store-path\n").unwrap();
        ctx.closure_file = Some(temp.path().join("bad"));
        assert!(
            run_with(&ctx, &options())
                .unwrap_err()
                .contains("not a Nix store path")
        );

        ctx.closure_file = None;
        let path_target = Options {
            target: Some("path:/x#y".into()),
            ..options()
        };
        assert!(
            run_with(&ctx, &path_target)
                .unwrap_err()
                .starts_with("NIX_CACHE_TARGET")
        );

        ctx.platform.wsl = false;
        assert_eq!(
            run_with(&ctx, &options()).unwrap_err(),
            "Unsupported local platform for cache-push."
        );
    }

    #[test]
    fn flake_targets() {
        for ok in [
            "git+file:///d#x",
            "git+file:///home/u/src/github.com/k0ch4nx/dotfiles#configurationBuilds.ubuntu-wsl.home",
            "git+file:///Users/u/c++/a~b",
            "github:a/b",
            "github:k0ch4nx/dotfiles#configurationBuilds.macbook-pro.system",
            "github:k0ch4nx/dotfiles/feature-branch#x",
        ] {
            assert!(check_flake_target(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            ".",
            "path:/x",
            "nixpkgs#hello",
            "github:a",
            "github:a/",
            "git+file://rel",
            "git+file:///",
            "git+file:///a//b",
            "git+file:///a/../b",
            "github:a/b #c",
            "github:a/b#",
            "github:a/b#x..y",
            "github:a/b#x\"y",
            "file:///x",
            "git+https://github.com/a/b#x",
            "git+ssh://git@github.com/a/b",
        ] {
            assert!(check_flake_target(bad).is_err(), "{bad}");
        }
    }

    pub const SENTINEL: &str = "SENTINEL-s3cr3t";

    /// Targets that carry the sentinel as a credential in userinfo, a query,
    /// a fragment or percent-encoded form.
    pub fn credential_targets() -> Vec<String> {
        [
            "git+https://user:{}@github.com/a/b#x",
            "git+https://{}@github.com/a/b",
            "git+ssh://git@github.com/a/b?token={}",
            "git+https://github.com/a/b?access_token={}#x",
            "git+file:///d?ref={}#x",
            "git+file:///d#x?{}",
            "git+file://user:{}@localhost/d#x",
            "git+file:///d%40{}#x",
            "git+file:///d/%3Ftoken%3D{}",
            "github:a/b?access_token={}",
            "github:a/b/main?rev={}#x",
            "github:{}@a/b#x",
            "github:a/b%3Ftoken%3D{}",
            "github:a/b#x%20{}",
            "git+file:///d#x {}",
        ]
        .iter()
        .map(|form| form.replace("{}", SENTINEL))
        .collect()
    }

    #[test]
    fn credential_bearing_targets_never_reach_a_command() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "linux");
        ctx.closure_file = None;
        for target in credential_targets() {
            let error = closure(&ctx, Some(&target), "cache-push").unwrap_err();
            assert_eq!(error, TARGET_ERROR, "{target}");
            assert!(!error.contains(SENTINEL));
            let options = Options {
                target: Some(target.clone()),
                ..options()
            };
            let error = run_with(&ctx, &options).unwrap_err();
            assert!(!error.contains(SENTINEL), "{target}: {error}");
        }
        // Only the credential checks ran; no `nix build` ever saw a target.
        let log = log(&temp);
        assert!(!log.contains(SENTINEL), "{log}");
        assert!(log.lines().all(|line| line.starts_with("info|")), "{log}");
    }

    #[test]
    fn accepted_targets_are_built_as_given() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "linux");
        ctx.closure_file = None;
        let target = "github:k0ch4nx/dotfiles/main#configurationBuilds.ubuntu-wsl.home";
        closure(&ctx, Some(target), "cache-push").unwrap();
        assert!(
            log(&temp)
                .lines()
                .next()
                .unwrap()
                .ends_with(&format!("--print-out-paths {target}"))
        );
    }
}
