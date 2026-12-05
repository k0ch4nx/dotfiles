use std::path::{Path, PathBuf};

use super::tree::{self, Snapshot};

pub struct Paths<'a> {
    pub minecraft: &'a Path,
    pub staging: &'a Path,
    pub backup_root: &'a Path,
    pub backup: &'a Path,
    pub loaders: &'a Path,
    pub installers: &'a Path,
    pub temp: &'a Path,
}

#[derive(Default)]
struct State {
    backup_ready: bool,
    original: Option<Snapshot>,
}

pub fn publish(paths: &Paths<'_>, baseline: &Snapshot) -> Result<(), String> {
    let mut state = State::default();
    match publish_steps(paths, baseline, &mut state) {
        Ok(()) => Ok(()),
        Err(message) => {
            eprintln!("{message}");
            Err(failed(paths, &state))
        }
    }
}

fn publish_steps(paths: &Paths<'_>, baseline: &Snapshot, state: &mut State) -> Result<(), String> {
    let staged = paths.staging.join("minecraft");
    for (source, name) in [
        (paths.loaders, "loaders.nix"),
        (paths.installers, "installers.nix"),
    ] {
        let content = std::fs::read(source)
            .map_err(|error| format!("cannot read {}: {error}", source.display()))?;
        let destination = staged.join(name);
        std::fs::write(&destination, content)
            .map_err(|error| format!("cannot write {}: {error}", destination.display()))?;
    }

    let current = tree::snapshot(paths.minecraft)?;
    if &current != baseline {
        return Err(
            "error: the committed minecraft data changed while the update was staged".to_owned(),
        );
    }
    state.original = Some(current);

    tree::copy_tree(paths.minecraft, paths.backup)?;
    state.backup_ready = true;

    tree::sync_directory(&staged, paths.minecraft)?;
    tree::replace_if_changed(paths.loaders, &paths.minecraft.join("loaders.nix"))?;
    tree::replace_if_changed(paths.installers, &paths.minecraft.join("installers.nix"))?;

    if tree::snapshot(paths.minecraft)? != tree::snapshot(&staged)? {
        return Err(
            "error: the published minecraft data does not match the staged data".to_owned(),
        );
    }
    Ok(())
}

fn matches(directory: &Path, original: &Snapshot) -> bool {
    directory.is_dir() && tree::snapshot(directory).is_ok_and(|current| &current == original)
}

fn preserve_backup(paths: &Paths<'_>) -> Option<PathBuf> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let target = paths.temp.join(format!(
        "minecraft-restore-backup.{}.{seconds}",
        std::process::id()
    ));
    match tree::copy_tree(&paths.backup_root.join("minecraft"), &target) {
        Ok(()) => Some(target),
        Err(error) => {
            eprintln!("{error}");
            None
        }
    }
}

fn restore(paths: &Paths<'_>, original: &Snapshot, restored: &mut Option<PathBuf>) -> bool {
    let directory = match tree::make_temp_dir(paths.temp) {
        Ok(directory) => directory,
        Err(error) => {
            eprintln!("{error}");
            return false;
        }
    };
    *restored = Some(directory.clone());
    let fail = |error: String, message: &str| {
        eprintln!("{error}");
        eprintln!("error: {message}; keeping {}", directory.display());
        false
    };

    let committed = directory.join("minecraft");
    let retired = directory.join("retired");
    if let Err(error) = tree::copy_tree(paths.backup, &committed) {
        return fail(
            error,
            "the committed minecraft data could not be staged for the restore",
        );
    }
    if let Err(error) = tree::move_path(paths.minecraft, &retired) {
        return fail(
            error,
            "the published minecraft data could not be retired for the restore",
        );
    }
    if let Err(error) = tree::move_path(&committed, paths.minecraft) {
        if tree::move_path(&retired, paths.minecraft).is_err() {
            let _ = tree::copy_tree(&retired, paths.minecraft);
        }
        return fail(
            error,
            "the committed minecraft data could not be put back in place",
        );
    }
    if !matches(paths.minecraft, original) {
        eprintln!(
            "error: the restored minecraft data does not match the committed data; keeping {}",
            directory.display()
        );
        return false;
    }

    tree::remove_all(&directory);
    true
}

fn failed(paths: &Paths<'_>, state: &State) -> String {
    let kept = "error: the minecraft update failed; kept the committed minecraft data".to_owned();
    let (true, Some(original)) = (state.backup_ready, state.original.as_ref()) else {
        return kept;
    };

    let preserved = preserve_backup(paths);
    let mut restored = None;
    let restore_ok = restore(paths, original, &mut restored);

    if restore_ok && matches(paths.minecraft, original) {
        return match &preserved {
            Some(preserved) => {
                tree::remove_all(preserved);
                tree::remove_all(paths.backup_root);
                kept
            }
            None => format!(
                "error: the minecraft update failed; restored the committed minecraft data but the backup {} could not be kept",
                paths.backup.display()
            ),
        };
    }

    let first = match &preserved {
        Some(preserved) => format!(
            "error: the committed minecraft data could not be restored; kept the backup at {}",
            preserved.display()
        ),
        None => format!(
            "error: the committed minecraft data could not be restored and the backup {} could not be kept",
            paths.backup.display()
        ),
    };
    match restored {
        Some(restored) => {
            eprintln!("{first}");
            format!(
                "error: the partial restore state is kept at {}",
                restored.display()
            )
        }
        None => first,
    }
}
