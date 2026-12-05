//! 060: build the host configuration and record the results for 070, and
//! the closure manifest for 080/081 when `NIX_CACHE_CLOSURE_FILE` is set.

use std::io::Write;
use std::path::Path;

use crate::context::{Context, StorePath};
use crate::flake;

/// Substituters of `nix/r2-cache.nix` without the `s3://` (R2) ones, used
/// when 030 disabled the R2 cache.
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

/// `nix path-info --recursive | LC_ALL=C sort -u`, written atomically next to
/// the destination.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support;
    use crate::exec::fake;
    use crate::testing::TempDir;

    const SYSTEM: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-system";
    const HOME: &str = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-home";

    /// A fake nix: `build` prints a result per output, `eval` prints
    /// substituters, `path-info` prints an unsorted closure with duplicates.
    fn setup(os: &str, build_output: Option<&str>) -> (TempDir, Context) {
        let temp = TempDir::new();
        let log = temp.path().join("log");
        let build = build_output.map_or_else(
            || format!("case \"$*\" in *.home) echo {HOME} ;; *) echo {SYSTEM} ;; esac"),
            |output| format!("printf '%s\\n' '{output}'"),
        );
        fake::program(
            &temp.path().join("bin"),
            "nix",
            &format!(
                r#"printf '%s|' "$@" >>'{log}'; printf '%s\n' "${{DOTFILES_R2_CACHE_FILE-}}" >>'{log}'
case "$1" in
build) {build} ;;
eval) echo 'https://cache.nixos.org/?priority=10 https://example' ;;
path-info) printf '%s\n' /nix/store/b /nix/store/a /nix/store/b ;;
esac"#,
                log = log.display()
            ),
        );
        let mut context = test_support::context(&temp, os);
        std::fs::create_dir_all(&context.dotfiles_dir).unwrap();
        context.host = Some("macbook-pro".into());
        (temp, context)
    }

    fn log(temp: &TempDir) -> String {
        std::fs::read_to_string(temp.path().join("log")).unwrap()
    }

    #[test]
    fn darwin_builds_the_system_only() {
        let (temp, mut context) = setup("macos", None);
        run(&mut context).unwrap();
        assert_eq!(
            context.results.system.as_ref().unwrap().path(),
            Path::new(SYSTEM)
        );
        assert!(context.results.home.is_none());
        let flake = flake::reference(&context.dotfiles_dir).unwrap();
        assert_eq!(
            log(&temp),
            format!(
                "build|--accept-flake-config|--impure|--no-link|--no-update-lock-file|--print-out-paths|{flake}#configurationBuilds.macbook-pro.system|\n"
            )
        );
    }

    #[test]
    fn linux_builds_system_and_home() {
        let (_temp, mut context) = setup("linux", None);
        context.host = Some("ubuntu-wsl".into());
        run(&mut context).unwrap();
        assert_eq!(
            context.results.system.as_ref().unwrap().path(),
            Path::new(SYSTEM)
        );
        assert_eq!(
            context.results.home.as_ref().unwrap().path(),
            Path::new(HOME)
        );
    }

    #[test]
    fn disabled_r2_cache_uses_fallback_substituters() {
        let (temp, mut context) = setup("macos", None);
        std::fs::write(&context.cache_disable_file, "").unwrap();
        run(&mut context).unwrap();
        let log = log(&temp);
        assert!(log.starts_with("eval|--impure|--raw|--expr|"));
        assert!(log.contains(&format!(
            "|{}\nbuild|--option|substituters|https://cache.nixos.org/?priority=10 https://example|--accept-flake-config|",
            context.dotfiles_dir.join("nix/r2-cache.nix").display()
        )));
    }

    #[test]
    fn writes_a_sorted_unique_closure() {
        let (temp, mut context) = setup("macos", None);
        let closure = temp.path().join("closure");
        std::fs::write(&closure, "old\n").unwrap();
        context.closure_file = Some(closure.clone());
        run(&mut context).unwrap();
        assert_eq!(
            std::fs::read_to_string(&closure).unwrap(),
            "/nix/store/a\n/nix/store/b\n"
        );
        assert!(log(&temp).contains(&format!("path-info|--recursive|{SYSTEM}|")));
        let leftovers = std::fs::read_dir(temp.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".closure")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn fails_closed() {
        for output in ["/tmp/not-a-store-path", &format!("{SYSTEM}\n{HOME}"), ""] {
            let (_temp, mut context) = setup("macos", Some(output));
            assert!(run(&mut context).is_err(), "{output:?}");
            assert!(context.results.system.is_none());
        }

        let (temp, mut context) = setup("macos", None);
        context.closure_file = Some(temp.path().join("missing/closure"));
        assert!(run(&mut context).is_err());

        let (_temp, mut context) = setup("macos", None);
        context.host = None;
        assert!(run(&mut context).is_err());

        let (_temp, mut context) = setup("macos", None);
        context.dotfiles_dir = "/a b".into();
        assert!(run(&mut context).is_err());
    }
}
