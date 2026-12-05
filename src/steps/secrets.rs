//! 020: prepare the Scalr token, the Nix cache signing key and the GitHub
//! token (formerly `scripts/steps/020-prepare-terraform-auth.sh`).
//!
//! In CI the Scalr token must come from the environment. Locally, missing
//! values are decrypted with `rage` and the YubiKey plugin from the tracked
//! `secrets/*.age` files. Decrypted values only ever live in [`Secret`]s;
//! `rage` writes them to a captured pipe.

use std::path::{Path, PathBuf};

use crate::context::{Context, Secret};

const SCALR_TOKEN_SECRET: &str = "auth/scalr-token";
const NIX_CACHE_KEY_SECRET: &str = "auth/nix-cache-local-private-key";
const GITHUB_TOKEN_SECRET: &str = "env/gh-token";

pub fn run(ctx: &mut Context) -> Result<(), String> {
    if ctx.ci {
        if ctx.secrets.scalr_token.is_none() {
            return Err("TF_TOKEN_k0ch4nx_scalr_io is required in CI.".into());
        }
        return Ok(());
    }

    let secrets = &ctx.secrets;
    if secrets.scalr_token.is_some()
        && secrets.nix_cache_private_key.is_some()
        && secrets.github_token.is_some()
    {
        return Ok(());
    }

    // Locate every input before asking the YubiKey for anything.
    let locate = |present: bool, name: &str| -> Result<Option<PathBuf>, String> {
        if present {
            Ok(None)
        } else {
            find_secret(&ctx.dotfiles_dir, name).map(Some)
        }
    };
    let token_file = locate(secrets.scalr_token.is_some(), SCALR_TOKEN_SECRET)?;
    let key_file = locate(
        secrets.nix_cache_private_key.is_some(),
        NIX_CACHE_KEY_SECRET,
    )?;
    let gh_file = locate(secrets.github_token.is_some(), GITHUB_TOKEN_SECRET)?;
    let decryptor = Decryptor::new(ctx)?;

    let resolve = |existing: &Option<Secret>, file: Option<PathBuf>| -> Result<Secret, String> {
        match (existing, file) {
            (Some(value), _) => Ok(value.clone()),
            (None, Some(file)) => decryptor.decrypt(ctx, &file),
            (None, None) => unreachable!("a missing value always has a file"),
        }
    };
    let token = resolve(&secrets.scalr_token, token_file)?;
    let private_key = resolve(&secrets.nix_cache_private_key, key_file)?;
    let github_token = resolve(&secrets.github_token, gh_file)?;

    check_single_line(&token, "The Scalr token")?;
    check_single_line(&private_key, "The Nix cache private key")?;
    check_single_line(&github_token, "The GitHub token")?;

    ctx.secrets.scalr_token = Some(token);
    ctx.secrets.nix_cache_private_key = Some(private_key);
    ctx.secrets.github_token = Some(github_token);
    Ok(())
}

/// The Scalr token from the context, or decrypted like `read_scalr_token`.
pub fn scalr_token(ctx: &Context) -> Result<Secret, String> {
    if let Some(token) = &ctx.secrets.scalr_token {
        return Ok(token.clone());
    }
    let file = find_secret(&ctx.dotfiles_dir, SCALR_TOKEN_SECRET)?;
    Decryptor::new(ctx)?.decrypt(ctx, &file)
}

fn check_single_line(value: &Secret, what: &str) -> Result<(), String> {
    let value = value.expose();
    if value.is_empty() || value.contains(['\n', '\r']) {
        Err(format!("{what} has an invalid value."))
    } else {
        Ok(())
    }
}

fn find_secret(dotfiles_dir: &Path, name: &str) -> Result<PathBuf, String> {
    let file = dotfiles_dir.join("secrets").join(format!("{name}.age"));
    readable(&file, "the canonical secret")
}

fn readable(file: &Path, what: &str) -> Result<PathBuf, String> {
    if std::fs::File::open(file).is_ok() && file.is_file() {
        Ok(file.to_owned())
    } else {
        Err(format!("Expected {what} at {}.", file.display()))
    }
}

struct Decryptor {
    identity: PathBuf,
    rage: PathBuf,
    plugin_dir: PathBuf,
}

impl Decryptor {
    fn new(ctx: &Context) -> Result<Self, String> {
        let identity = readable(
            &ctx.dotfiles_dir.join("secrets/yubikey-identity.txt"),
            "the tracked YubiKey age identity",
        )?;
        let rage = find_tool(ctx, &["rage"], "nixpkgs#rage^out", "rage")?;
        let plugin = find_tool(
            ctx,
            &["age-plugin-yubikey", "age-plugin-yubikey.exe"],
            "nixpkgs#age-plugin-yubikey^out",
            "age-plugin-yubikey",
        )?;
        let plugin_dir = plugin
            .parent()
            .ok_or("age-plugin-yubikey has no parent directory")?
            .to_owned();
        Ok(Self {
            identity,
            rage,
            plugin_dir,
        })
    }

    fn decrypt(&self, ctx: &Context, file: &Path) -> Result<Secret, String> {
        let mut runner = ctx.runner.clone();
        runner.prepend_path(std::slice::from_ref(&self.plugin_dir))?;
        let mut value = runner
            .command(&self.rage)
            .arg("--decrypt")
            .arg("--identity")
            .arg(&self.identity)
            .arg(file)
            .output()
            .map_err(|error| format!("Failed to decrypt {}: {error}", file.display()))?;
        // `$(...)` dropped trailing newlines.
        let trimmed = value.trim_end_matches('\n').len();
        value.truncate(trimmed);
        Ok(Secret::new(value))
    }
}

/// The first of `names` on PATH, else `bin/<program>` of `installable`.
fn find_tool(
    ctx: &Context,
    names: &[&str],
    installable: &str,
    program: &str,
) -> Result<PathBuf, String> {
    if let Some(found) = names.iter().find_map(|name| ctx.runner.find(name)) {
        return Ok(found);
    }
    let out = ctx
        .command("nix")
        .args(["build", "--no-link", "--print-out-paths", installable])
        .output()?;
    let out = crate::context::StorePath::parse(out.trim_end_matches('\n'))?;
    let tool = out.path().join("bin").join(program);
    if !is_executable(&tool) {
        return Err(format!("{} is not executable", tool.display()));
    }
    Ok(tool)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support::context;
    use crate::exec::fake;
    use crate::testing::TempDir;

    /// Writes the tracked files and a fake rage that prints `value-of-<file>`
    /// and logs whether the plugin is on its PATH.
    fn setup(temp: &TempDir) -> PathBuf {
        let dotfiles = temp.path().join("dotfiles");
        for name in [
            SCALR_TOKEN_SECRET,
            NIX_CACHE_KEY_SECRET,
            GITHUB_TOKEN_SECRET,
        ] {
            let file = dotfiles.join("secrets").join(format!("{name}.age"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "encrypted").unwrap();
        }
        std::fs::write(dotfiles.join("secrets/yubikey-identity.txt"), "AGE-PLUGIN").unwrap();

        let bin = temp.path().join("bin");
        let log = temp.path().join("rage.log");
        fake::program(
            &bin,
            "rage",
            &format!(
                "command -v age-plugin-yubikey >/dev/null && echo plugin >>'{log}'\nprintf '%s\\n' \"$*\" >>'{log}'\nf=\"${{4##*/}}\"\nprintf 'value-of-%s\\n\\n' \"${{f%.age}}\"",
                log = log.display()
            ),
        );
        let plugins = temp.path().join("plugins");
        fake::program(&plugins, "age-plugin-yubikey", "exit 0");
        log
    }

    #[test]
    fn decrypts_only_missing_values() {
        let temp = TempDir::new();
        let log = setup(&temp);
        let mut ctx = context(&temp, "macos");
        // The plugin is found on PATH but lives outside rage's directory.
        ctx.runner
            .prepend_path(&[temp.path().join("plugins")])
            .unwrap();
        ctx.secrets.scalr_token = Some(Secret::new("given".into()));

        run(&mut ctx).unwrap();

        assert_eq!(ctx.secrets.scalr_token.unwrap().expose(), "given");
        assert_eq!(
            ctx.secrets.nix_cache_private_key.unwrap().expose(),
            "value-of-nix-cache-local-private-key"
        );
        assert_eq!(
            ctx.secrets.github_token.unwrap().expose(),
            "value-of-gh-token"
        );
        let log = std::fs::read_to_string(log).unwrap();
        assert_eq!(log.matches("--decrypt --identity").count(), 2);
        assert!(log.contains("yubikey-identity.txt"));
        assert!(!log.contains("scalr-token"));
    }

    #[test]
    fn nothing_to_do_when_all_values_are_given() {
        let temp = TempDir::new();
        let mut ctx = context(&temp, "linux");
        ctx.secrets.scalr_token = Some(Secret::new("a".into()));
        ctx.secrets.nix_cache_private_key = Some(Secret::new("b".into()));
        ctx.secrets.github_token = Some(Secret::new("c".into()));
        run(&mut ctx).unwrap();
    }

    #[test]
    fn ci_requires_only_the_scalr_token() {
        let temp = TempDir::new();
        let mut ctx = context(&temp, "linux");
        ctx.ci = true;
        assert_eq!(
            run(&mut ctx).unwrap_err(),
            "TF_TOKEN_k0ch4nx_scalr_io is required in CI."
        );
        ctx.secrets.scalr_token = Some(Secret::new("a".into()));
        run(&mut ctx).unwrap();
        assert!(ctx.secrets.github_token.is_none());
    }

    #[test]
    fn missing_files_fail_before_decrypting() {
        let temp = TempDir::new();
        let log = setup(&temp);
        let mut ctx = context(&temp, "linux");
        ctx.runner
            .prepend_path(&[temp.path().join("plugins")])
            .unwrap();
        std::fs::remove_file(temp.path().join("dotfiles/secrets/env/gh-token.age")).unwrap();
        let error = run(&mut ctx).unwrap_err();
        assert!(error.contains("env/gh-token.age"), "{error}");
        assert!(!log.exists());
    }

    #[test]
    fn multi_line_values_are_rejected() {
        let temp = TempDir::new();
        setup(&temp);
        let mut ctx = context(&temp, "linux");
        ctx.runner
            .prepend_path(&[temp.path().join("plugins")])
            .unwrap();
        ctx.secrets.scalr_token = Some(Secret::new("a\rb".into()));
        assert_eq!(
            run(&mut ctx).unwrap_err(),
            "The Scalr token has an invalid value."
        );
    }

    #[test]
    fn tools_fall_back_to_nixpkgs() {
        let temp = TempDir::new();
        let ctx = context(&temp, "linux");
        let out = temp.path().join("store-out");
        fake::program(&out.join("bin"), "rage", "exit 0");
        fake::program(
            &temp.path().join("bin"),
            "nix",
            "echo /nix/store/0123456789abcdfghijklmnpqrsvwxyz-rage",
        );
        // The fake store path does not exist, so the fallback fails closed.
        let error = find_tool(&ctx, &["rage"], "nixpkgs#rage^out", "rage").unwrap_err();
        assert!(error.contains("is not executable"), "{error}");

        fake::program(&temp.path().join("bin"), "nix", "echo not-a-store-path");
        assert!(find_tool(&ctx, &["rage"], "nixpkgs#rage^out", "rage").is_err());
    }

    #[test]
    fn scalr_token_prefers_the_context() {
        let temp = TempDir::new();
        let mut ctx = context(&temp, "linux");
        ctx.secrets.scalr_token = Some(Secret::new("t".into()));
        assert_eq!(scalr_token(&ctx).unwrap().expose(), "t");
    }
}
