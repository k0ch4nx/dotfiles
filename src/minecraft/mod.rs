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

fn update_packs(minecraft: &Path, tools: &remote::Tools) -> Result<(), String> {
    for pack in pack::pack_directories(minecraft) {
        for name in pack::pack_files(&pack)? {
            tools.packwiz(&pack, &["update".as_ref(), "-y".as_ref(), name.as_os_str()])?;
        }
        tools.packwiz(&pack, &["refresh".as_ref()])?;
    }
    Ok(())
}
