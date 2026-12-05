use std::io::Write;
use std::path::Path;

use crate::context::{Context, StorePath};
use crate::flake;

const FALLBACK_SUBSTITUTERS_EXPR: &str = r#"
                    let
                      cache = import (
                        builtins.toPath (builtins.getEnv "DOTFILES_R2_CACHE_FILE")
                      );
                    in
                    builtins.concatStringsSep " " (
                      builtins.filter (url: builtins.substring 0 5 url != "s3://") cache.substituters
                    )
                "#;

pub fn run(context: &mut Context) -> Result<(), String> {
    let host = context.require_host()?.to_owned();
    let flake = flake::reference(&context.dotfiles_dir)?;

    let fallback_substituters = if context.cache_disable_file.exists() {
        let substituters = context
            .command("nix")
            .args([
                "eval",
                "--impure",
                "--raw",
                "--expr",
                FALLBACK_SUBSTITUTERS_EXPR,
            ])
            .env(
                "DOTFILES_R2_CACHE_FILE",
                context.dotfiles_dir.join("nix/r2-cache.nix"),
            )
            .output()?;
        let substituters = substituters.trim_end_matches('\n').to_owned();
        if substituters.is_empty() {
            return Err("no fallback substituters are configured".to_owned());
        }
        Some(substituters)
    } else {
        None
    };

    let mut outputs = vec!["system"];
    if context.is_linux() {
        outputs.push("home");
    }

    let mut results = Vec::new();
    for output in outputs {
        let mut command = context.command("nix").arg("build");
        if let Some(substituters) = &fallback_substituters {
            command = command.args(["--option", "substituters", substituters]);
        }
        let printed = command
            .args([
                "--accept-flake-config",
                "--impure",
                "--no-link",
                "--no-update-lock-file",
                "--print-out-paths",
            ])
            .arg(format!("{flake}#configurationBuilds.{host}.{output}"))
            .output()?;

        let result = StorePath::parse(printed.trim_end_matches('\n'))?;
        match output {
            "system" => context.results.system = Some(result.clone()),
            _ => context.results.home = Some(result.clone()),
        }
        results.push(result);
    }

    if let Some(closure_file) = context.closure_file.clone() {
        write_closure(context, &closure_file, &results)?;
    }

    Ok(())
}

fn write_closure(
    context: &Context,
    closure_file: &Path,
    results: &[StorePath],
) -> Result<(), String> {
    let directory = closure_file
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !directory.is_dir() {
        return Err(format!(
            "the closure directory {} does not exist",
            directory.display()
        ));
    }
    let base = closure_file
        .file_name()
        .ok_or_else(|| format!("invalid closure file {}", closure_file.display()))?
        .to_string_lossy();

    let listed = context
        .command("nix")
        .args(["path-info", "--recursive"])
        .args(results.iter().map(StorePath::path))
        .output()?;

    let mut lines: Vec<&str> = listed.lines().collect();
    lines.sort_unstable();
    lines.dedup();
    if lines.iter().all(|line| line.is_empty()) {
        return Err("the configuration closure is empty".to_owned());
    }
    let mut content = lines.join("\n");
    content.push('\n');

    let (temporary, mut file) = create_unique(directory, &base)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, closure_file)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("cannot write {}: {error}", closure_file.display()));
    }
    Ok(())
}

fn create_unique(
    directory: &Path,
    base: &str,
) -> Result<(std::path::PathBuf, std::fs::File), String> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    for attempt in 0..100u32 {
        let path = directory.join(format!(".{base}.{}.{seed}.{attempt}", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "the closure directory {} is not writable: {error}",
                    directory.display()
                ));
            }
        }
    }
    Err(format!(
        "cannot create a temporary file in {}",
        directory.display()
    ))
}
