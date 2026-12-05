//! 030: install the read-only R2 credential for the Nix daemon (formerly
//! `scripts/steps/030-prepare-nix-cache.sh`).
//!
//! The cache is first opened with the write credential, so Nix can create
//! `nix-cache-info`; only the read-only credential is persisted. In CI an
//! unavailable cache creates `ctx.cache_disable_file` and the build
//! continues without it.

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
    // The value is interpolated into a Nix expression below.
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

    // sudo drops NIX_CONFIG, and a Nix installed without nix-command enabled
    // in /etc/nix/nix.conf would reject the root `nix store` calls below.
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

/// `sudo -H env AWS_SHARED_CREDENTIALS_FILE=… nix store info --store …`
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

/// A `0700` directory under the temporary directory, removed on drop.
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
            // `create` fails when the path exists, so nobody else owns it.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Secret, test_support::context};
    use crate::exec::fake;
    use crate::scalr::test_support as scalr_fixture;
    use crate::testing::TempDir;

    /// A fake nix (eval) and sudo; `sudo env …` copies the credentials file
    /// to `seen-credentials` and exits with the next status in
    /// `store-statuses` (default 0).
    fn setup(temp: &TempDir, system: &str) -> Context {
        let bin = temp.path().join("bin");
        let dir = temp.path().display().to_string();
        scalr_fixture::fake_curl(&bin, temp.path());
        fake::program(
            &bin,
            "nix",
            &format!(
                "case \"$*\" in\n  *currentSystem*) printf '{system}' ;;\n  *credentialsFile*) printf '/etc/nix/r2/credentials' ;;\n  *) exit 9 ;;\nesac"
            ),
        );
        fake::program(
            &bin,
            "sudo",
            &format!(
                r#"printf '%s\n' "$*" >>'{dir}/sudo.log'
if [ "$2" = env ]; then
  file="${{3#AWS_SHARED_CREDENTIALS_FILE=}}"
  [ -r "$file" ] && cat "$file" >>'{dir}/seen-credentials'
  ls -l "$file" >>'{dir}/modes' 2>/dev/null
  status=0
  if [ -s '{dir}/store-statuses' ]; then
    # Builtins only: the test PATH holds just the fakes and bash.
    {{ read -r status; rest=''; while read -r l; do rest="$rest $l"; done; }} <'{dir}/store-statuses'
    printf '%s\n' $rest >'{dir}/store-statuses'
    status="${{status:-0}}"
  fi
  exit "$status"
fi"#
            ),
        );
        let mut ctx = context(temp, "macos");
        std::fs::create_dir_all(&ctx.dotfiles_dir).unwrap();
        fake::program(&ctx.nix_profile.join("bin"), "nix", "exit 0");
        ctx.secrets.scalr_token = Some(Secret::new("token".into()));
        ctx
    }

    #[test]
    fn opens_with_write_credentials_and_persists_read_only() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "aarch64-darwin");
        std::fs::write(&ctx.cache_disable_file, "").unwrap();

        run(&mut ctx).unwrap();

        assert!(!ctx.cache_disable_file.exists());
        let log = std::fs::read_to_string(temp.path().join("sudo.log")).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 5, "{log}");
        assert!(lines[0].starts_with("-H env AWS_SHARED_CREDENTIALS_FILE="));
        assert!(lines[0].ends_with(
            "store info --store s3://fake-bucket?endpoint=6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com&scheme=https&region=auto&priority=30"
        ));
        assert_eq!(lines[1], "install -d -m 700 /etc/nix/r2");
        assert!(
            lines[2].starts_with("install -m 600 ")
                && lines[2].ends_with(" /etc/nix/r2/credentials")
        );
        assert_eq!(
            lines[3],
            "launchctl kickstart -k system/org.nixos.nix-daemon"
        );
        assert!(lines[4].contains("AWS_SHARED_CREDENTIALS_FILE=/etc/nix/r2/credentials"));

        let seen = std::fs::read_to_string(temp.path().join("seen-credentials")).unwrap();
        assert_eq!(
            seen,
            format!(
                "[default]\naws_access_key_id = {}\naws_secret_access_key = {}\n",
                scalr_fixture::key_id("rw"),
                scalr_fixture::secret_key("rw")
            )
        );
        assert!(
            std::fs::read_to_string(temp.path().join("modes"))
                .unwrap()
                .starts_with("-rw-------")
        );
        // The temporary credentials are gone, and no secret reached sudo's argv.
        let installed = lines[2].split(' ').nth(3).unwrap();
        assert!(!Path::new(installed).exists());
        assert!(!log.contains(&scalr_fixture::secret_key("ro")));
        assert!(!log.contains(&scalr_fixture::secret_key("rw")));
    }

    #[test]
    fn linux_restarts_the_systemd_daemon() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "x86_64-linux");
        run(&mut ctx).unwrap();
        let log = std::fs::read_to_string(temp.path().join("sudo.log")).unwrap();
        assert!(log.contains("\nsystemctl restart nix-daemon.service\n"));
    }

    #[test]
    fn unavailable_cache_fails_locally_and_is_disabled_in_ci() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "aarch64-darwin");
        std::fs::write(temp.path().join("store-statuses"), "1\n").unwrap();
        assert!(run(&mut ctx).is_err());
        assert!(!ctx.cache_disable_file.exists());

        ctx.ci = true;
        std::fs::write(temp.path().join("store-statuses"), "0\n1\n").unwrap();
        run(&mut ctx).unwrap();
        assert!(ctx.cache_disable_file.exists());
    }

    #[test]
    fn rejects_unexpected_systems_and_paths() {
        let temp = TempDir::new();
        let mut ctx = setup(&temp, "x\"; abort \"");
        assert!(
            run(&mut ctx)
                .unwrap_err()
                .starts_with("Unexpected Nix system")
        );

        let mut ctx = setup(&temp, "riscv64-linux");
        assert_eq!(
            run(&mut ctx).unwrap_err(),
            "Unsupported Nix system: riscv64-linux"
        );

        let mut ctx = setup(&temp, "x86_64-linux");
        std::fs::remove_file(ctx.nix_profile_bin("nix")).unwrap();
        assert!(run(&mut ctx).unwrap_err().ends_with("is not executable"));
    }
}
