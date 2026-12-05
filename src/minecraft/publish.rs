//! Moves the staged update into the checkout, restoring the committed data
//! when anything goes wrong (`publish_minecraft` of the shell step).

use std::path::{Path, PathBuf};

use super::tree::{self, Snapshot};

pub struct Paths<'a> {
    /// `<checkout>/minecraft`
    pub minecraft: &'a Path,
    /// The staging directory; the update is in `<staging>/minecraft`.
    pub staging: &'a Path,
    pub backup_root: &'a Path,
    /// `<backup_root>/minecraft`
    pub backup: &'a Path,
    pub loaders: &'a Path,
    pub installers: &'a Path,
    /// `TMPDIR` (or `/tmp`)
    pub temp: &'a Path,
}

#[derive(Default)]
struct State {
    backup_ready: bool,
    original: Option<Snapshot>,
}

/// Publishes the staged tree. On failure the diagnostics before the last one
/// are printed and the last one is returned.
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

/// Copies the backup under `TMPDIR` so it survives the cleanup.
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

/// Puts the backup back in place of the published tree. `restored` is the
/// work directory, kept on failure.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use std::fs;

    struct Fixture {
        temp: TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = TempDir::new();
            let root = temp.path();
            for (file, content) in [
                ("repo/minecraft/pack/pack.toml", "old"),
                ("repo/minecraft/pack/mods/gone.pw.toml", "gone"),
                ("repo/minecraft/loaders.nix", "old-loaders"),
                ("staging/minecraft/pack/pack.toml", "new"),
                ("staging/minecraft/pack/mods/added.pw.toml", "added"),
                ("staging/minecraft/loaders.nix", "old-loaders"),
                ("loaders", "new-loaders"),
                ("installers", "new-installers"),
            ] {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            for directory in ["backup", "tmp"] {
                fs::create_dir_all(root.join(directory)).unwrap();
            }
            Self { temp }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.temp.path().join(name)
        }

        fn publish(&self, baseline: &Snapshot) -> Result<(), String> {
            let (minecraft, staging, backup_root, backup) = (
                self.path("repo/minecraft"),
                self.path("staging"),
                self.path("backup"),
                self.path("backup/minecraft"),
            );
            let (loaders, installers, temp) = (
                self.path("loaders"),
                self.path("installers"),
                self.path("tmp"),
            );
            publish(
                &Paths {
                    minecraft: &minecraft,
                    staging: &staging,
                    backup_root: &backup_root,
                    backup: &backup,
                    loaders: &loaders,
                    installers: &installers,
                    temp: &temp,
                },
                baseline,
            )
        }
    }

    #[test]
    fn publishes_the_staged_tree() {
        let fixture = Fixture::new();
        let baseline = tree::snapshot(&fixture.path("repo/minecraft")).unwrap();
        fixture.publish(&baseline).unwrap();

        let published = tree::snapshot(&fixture.path("repo/minecraft")).unwrap();
        assert_eq!(
            published,
            tree::snapshot(&fixture.path("staging/minecraft")).unwrap()
        );
        assert_eq!(published[Path::new("loaders.nix")], b"new-loaders");
        assert_eq!(published[Path::new("installers.nix")], b"new-installers");
        assert!(!published.contains_key(Path::new("pack/mods/gone.pw.toml")));
        assert_eq!(
            tree::snapshot(&fixture.path("backup/minecraft")).unwrap(),
            baseline
        );
    }

    #[test]
    fn refuses_when_the_checkout_changed_while_staging() {
        let fixture = Fixture::new();
        let baseline = tree::snapshot(&fixture.path("repo/minecraft")).unwrap();
        fs::write(fixture.path("repo/minecraft/pack/pack.toml"), "edited").unwrap();

        assert_eq!(
            fixture.publish(&baseline).unwrap_err(),
            "error: the minecraft update failed; kept the committed minecraft data"
        );
        assert_eq!(
            fs::read(fixture.path("repo/minecraft/pack/pack.toml")).unwrap(),
            b"edited"
        );
        assert!(!fixture.path("backup/minecraft").exists());
    }

    #[test]
    fn restores_the_committed_tree_when_publishing_fails() {
        let fixture = Fixture::new();
        let baseline = tree::snapshot(&fixture.path("repo/minecraft")).unwrap();
        // A directory in the checkout where the staged tree has a file makes
        // the sync fail after the backup was taken.
        fs::remove_file(fixture.path("staging/minecraft/pack/mods/added.pw.toml")).unwrap();
        fs::create_dir_all(fixture.path("staging/minecraft/pack/mods/gone.pw.toml")).unwrap();
        fs::write(
            fixture.path("staging/minecraft/pack/mods/gone.pw.toml/x"),
            "x",
        )
        .unwrap();

        assert_eq!(
            fixture.publish(&baseline).unwrap_err(),
            "error: the minecraft update failed; kept the committed minecraft data"
        );
        assert_eq!(
            tree::snapshot(&fixture.path("repo/minecraft")).unwrap(),
            baseline
        );
        // The preserved copy and the backup root are removed after a clean restore.
        assert!(!fixture.path("backup").exists());
        assert_eq!(fs::read_dir(fixture.path("tmp")).unwrap().count(), 0);
    }
}
