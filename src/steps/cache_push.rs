use std::path::PathBuf;
use std::time::Duration;

use crate::context::{Context, StorePath};
use crate::scalr::{self, Mode};

struct Options {
    pub target: Option<String>,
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

const SIGN_CHUNK: usize = 500;

pub fn run(ctx: &mut Context) -> Result<(), String> {
    let result = run_with(ctx, &Options::from_env());
    ctx.secrets.nix_cache_private_key = None;
    result
}

fn run_with(ctx: &Context, options: &Options) -> Result<(), String> {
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

const TARGET_ERROR: &str = "NIX_CACHE_TARGET must be git+file:///<absolute path>[#<attribute>] or github:<owner>/<repo>[/<ref>][#<attribute>] without credentials, queries or percent-encoding.";

fn check_flake_target(target: &str) -> Result<(), String> {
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
