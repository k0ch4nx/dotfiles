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
        let trimmed = value.trim_end_matches('\n').len();
        value.truncate(trimmed);
        Ok(Secret::new(value))
    }
}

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
