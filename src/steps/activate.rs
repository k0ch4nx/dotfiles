use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};

use crate::context::{Context, StorePath};

const DARWIN_SYSTEM_PROFILE: &str = "/nix/var/nix/profiles/system";

pub fn run(context: &mut Context) -> Result<()> {
    let system = context
        .results
        .system
        .clone()
        .context("DOTFILES_SYSTEM_RESULT is not set; run 060 first")?;

    if context.is_darwin() {
        context
            .command("sudo")
            .arg("-H")
            .arg(context.nix_profile_bin("nix-env"))
            .args(["--profile", DARWIN_SYSTEM_PROFILE, "--set"])
            .arg(system.path())
            .status()?;
        context
            .command("sudo")
            .arg(system.path().join("sw/bin/darwin-rebuild"))
            .arg("activate")
            .status()?;
        assert_agenix_env_files_live(context)?;
    } else if context.is_linux() {
        let home = context
            .results
            .home
            .clone()
            .context("DOTFILES_HOME_RESULT is not set; run 060 first")?;
        context
            .command("sudo")
            .arg(system.path().join("bin/register-profile"))
            .status()?;
        context
            .command("sudo")
            .arg(system.path().join("bin/activate"))
            .status()?;
        context.command(home.path().join("activate")).status()?;
    } else {
        bail!("cannot activate on {}", context.platform);
    }

    use_activated_profiles(context, &system)
}

fn assert_agenix_env_files_live(context: &Context) -> Result<()> {
    let directory = context.dotfiles_dir.join("secrets/env");
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries {
            let entry = entry.with_context(|| format!("cannot read {}", directory.display()))?;
            if let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(".age"))
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();

    for name in names {
        let path = context.home.join(".config/zsh/env").join(&name);
        let is_link = path
            .symlink_metadata()
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false);
        let is_file = path
            .metadata()
            .map(|metadata| metadata.is_file())
            .unwrap_or(false);
        if !is_link || !is_file {
            bail!("agenix environment secret is unavailable: {name}");
        }
    }
    Ok(())
}

fn use_activated_profiles(context: &mut Context, system: &StorePath) -> Result<()> {
    let directories: Vec<PathBuf> = if context.is_darwin() {
        let user = context.require_user()?;
        vec![
            system
                .path()
                .join("etc/profiles/per-user")
                .join(user)
                .join("bin"),
            system.path().join("sw/bin"),
        ]
    } else {
        let home = context
            .results
            .home
            .as_ref()
            .context("DOTFILES_HOME_RESULT is not set")?;
        vec![home.path().join("home-path/bin")]
    };

    for directory in &directories {
        if !directory.is_dir() {
            bail!("the activated generation has no {}", directory.display());
        }
    }
    context.runner.prepend_path(&directories)
}
