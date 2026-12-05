use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::context::Context;
use crate::scalr::{self, Mode, R2Credentials};

pub fn run(ctx: &mut Context) -> Result<(), String> {
    let system = ctx
        .command("nix")
        .args([
            "eval",
            "--impure",
            "--raw",
            "--expr",
            "builtins.currentSystem",
        ])
        .current_dir(&ctx.dotfiles_dir)
        .output()?;
    if system.is_empty()
        || !system
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!("Unexpected Nix system: {system:?}"));
    }

    let credentials = ctx
        .command("nix")
        .args(["eval", "--impure", "--raw", "--expr"])
        .arg(format!(
            "(import ./nix/r2-cache.nix).systems.\"{system}\".credentialsFile"
        ))
        .current_dir(&ctx.dotfiles_dir)
        .output()?;
    let credentials = PathBuf::from(credentials);
    let credentials_dir = match credentials.parent() {
        Some(parent) if credentials.is_absolute() && credentials.file_name().is_some() => {
            parent.to_owned()
        }
        _ => {
            return Err(format!(
                "The R2 credentials file must be an absolute path: {}",
                credentials.display()
            ));
        }
    };

    match std::fs::remove_file(&ctx.cache_disable_file) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "cannot remove {}: {error}",
                ctx.cache_disable_file.display()
            ));
        }
    }

    let ro = scalr::read_r2_outputs(ctx, Mode::ReadOnly)?;
    let rw = scalr::read_r2_outputs(ctx, Mode::ReadWrite)?;
    if ro.bucket != rw.bucket || ro.endpoint != rw.endpoint {
        return Err("The read-only and read-write R2 outputs disagree.".into());
    }
    let cache_url = ro.cache_url("&priority=30");

    let directory = PrivateDir::new()?;
    let ro_file = directory.write("ro-credentials", &shared_credentials(&ro))?;
    let rw_file = directory.write("rw-credentials", &shared_credentials(&rw))?;
    drop((ro, rw));

    let root_nix = ctx.nix_profile_bin("nix");
    if !is_executable(&root_nix) {
        return Err(format!("{} is not executable", root_nix.display()));
    }

    if !store_info(ctx, &root_nix, &rw_file, &cache_url)? {
        return unavailable(ctx);
    }

    ctx.command("sudo")
        .args(["install", "-d", "-m", "700"])
        .arg(&credentials_dir)
        .status()?;
    ctx.command("sudo")
        .args(["install", "-m", "600"])
        .arg(&ro_file)
        .arg(&credentials)
        .status()?;

    match system.as_str() {
        "aarch64-darwin" => ctx
            .command("sudo")
            .args([
                "launchctl",
                "kickstart",
                "-k",
                "system/org.nixos.nix-daemon",
            ])
            .status()?,
        "x86_64-linux" => ctx
            .command("sudo")
            .args(["systemctl", "restart", "nix-daemon.service"])
            .status()?,
        other => return Err(format!("Unsupported Nix system: {other}")),
    }

    if !store_info(ctx, &root_nix, &credentials, &cache_url)? {
        return unavailable(ctx);
    }
    Ok(())
}

fn store_info(
    ctx: &Context,
    root_nix: &Path,
    credentials: &Path,
    url: &str,
) -> Result<bool, String> {
    let mut assignment = std::ffi::OsString::from("AWS_SHARED_CREDENTIALS_FILE=");
    assignment.push(credentials);
    ctx.command("sudo")
        .args(["-H", "env"])
        .arg(assignment)
        .arg(root_nix)
        .args([
            "--extra-experimental-features",
            "nix-command",
            "store",
            "info",
            "--store",
            url,
        ])
        .succeeds()
}

fn unavailable(ctx: &Context) -> Result<(), String> {
    if !ctx.ci {
        return Err("The R2 Nix cache is unavailable.".into());
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&ctx.cache_disable_file)
        .map_err(|error| {
            format!(
                "cannot create {}: {error}",
                ctx.cache_disable_file.display()
            )
        })?;
    eprintln!("R2 Nix cache is unavailable; continuing the CI build without it.");
    Ok(())
}

fn shared_credentials(credentials: &R2Credentials) -> String {
    format!(
        "[default]\naws_access_key_id = {}\naws_secret_access_key = {}\n",
        credentials.access_key_id.expose(),
        credentials.secret_access_key.expose()
    )
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

struct PrivateDir(PathBuf);

impl PrivateDir {
    fn new() -> Result<Self, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir();
        for _ in 0..16 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.subsec_nanos())
                .unwrap_or_default();
            let path = base.join(format!(
                "dotfiles-r2-{}-{}-{nanos}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "cannot create a private temporary directory: {error}"
                    ));
                }
            }
        }
        Err("cannot create a private temporary directory".into())
    }

    fn write(&self, name: &str, contents: &str) -> Result<PathBuf, String> {
        let path = self.0.join(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        Ok(path)
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
