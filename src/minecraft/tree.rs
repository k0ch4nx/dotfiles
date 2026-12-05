//! File-tree helpers standing in for `cp -R`, `mv`, `mktemp`, `cmp`/`cat`
//! and the `tree_hash`/`sync_directory` functions of the shell step.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The regular files under a directory (symlinks excluded, like
/// `find -type f`) with their contents. Two snapshots are equal exactly when
/// the `tree_hash` outputs of the shell step would be.
pub type Snapshot = BTreeMap<PathBuf, Vec<u8>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File,
    Other,
}

/// Entries below `root` in pre-order, relative to `root`, without following
/// symlinks (like `find root -mindepth 1`).
pub fn walk(root: &Path) -> Result<Vec<(PathBuf, Kind)>, String> {
    let mut entries = Vec::new();
    walk_into(root, Path::new(""), &mut entries)?;
    Ok(entries)
}

fn walk_into(
    root: &Path,
    relative: &Path,
    entries: &mut Vec<(PathBuf, Kind)>,
) -> Result<(), String> {
    let directory = root.join(relative);
    let mut children: Vec<_> = fs::read_dir(&directory)
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()
        .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
    children.sort();
    for name in children {
        let child = relative.join(&name);
        let path = root.join(&child);
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        let kind = if metadata.is_dir() {
            Kind::Directory
        } else if metadata.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        entries.push((child.clone(), kind));
        if kind == Kind::Directory {
            walk_into(root, &child, entries)?;
        }
    }
    Ok(())
}

pub fn snapshot(directory: &Path) -> Result<Snapshot, String> {
    let mut snapshot = Snapshot::new();
    for (relative, kind) in walk(directory)? {
        if kind == Kind::File {
            let path = directory.join(&relative);
            let content = fs::read(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            snapshot.insert(relative, content);
        }
    }
    Ok(snapshot)
}

/// `cp -R source destination`: symlinks are copied as symlinks, and an
/// existing destination directory receives `source` under its own name.
pub fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    let destination = if destination.is_dir() {
        match source.file_name() {
            Some(name) => destination.join(name),
            None => return Err(format!("cannot copy {}", source.display())),
        }
    } else {
        destination.to_owned()
    };
    copy_entry(source, &destination)
}

fn copy_entry(source: &Path, destination: &Path) -> Result<(), String> {
    let error = |action: &str, path: &Path, error: std::io::Error| {
        format!("cannot {action} {}: {error}", path.display())
    };
    let metadata = fs::symlink_metadata(source).map_err(|e| error("inspect", source, e))?;
    if metadata.is_dir() {
        match fs::create_dir(destination) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists && destination.is_dir() => {}
            Err(e) => return Err(error("create", destination, e)),
        }
        let mut children: Vec<_> = fs::read_dir(source)
            .map_err(|e| error("read", source, e))?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()
            .map_err(|e| error("read", source, e))?;
        children.sort();
        for name in children {
            copy_entry(&source.join(&name), &destination.join(&name))?;
        }
        let mode = metadata.permissions().mode() & 0o7777;
        fs::set_permissions(destination, fs::Permissions::from_mode(mode))
            .map_err(|e| error("set the mode of", destination, e))
    } else if metadata.is_file() {
        fs::copy(source, destination)
            .map(|_| ())
            .map_err(|e| error("copy", source, e))
    } else if metadata.file_type().is_symlink() {
        let target = fs::read_link(source).map_err(|e| error("read", source, e))?;
        std::os::unix::fs::symlink(target, destination).map_err(|e| error("create", destination, e))
    } else {
        Err(format!("cannot copy special file {}", source.display()))
    }
}

/// `mv source destination` for a destination that does not exist, copying
/// and deleting when they are on different file systems.
pub fn move_path(source: &Path, destination: &Path) -> Result<(), String> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {
            copy_entry(source, destination)?;
            let removed = if fs::symlink_metadata(source).is_ok_and(|m| m.is_dir()) {
                fs::remove_dir_all(source)
            } else {
                fs::remove_file(source)
            };
            removed.map_err(|error| format!("cannot remove {}: {error}", source.display()))
        }
        Err(error) => Err(format!(
            "cannot move {} to {}: {error}",
            source.display(),
            destination.display()
        )),
    }
}

/// `rm -rf -- path || true`
pub fn remove_all(path: &Path) {
    let _ = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    };
}

/// `cmp --silent source destination || cat source >destination`
pub fn replace_if_changed(source: &Path, destination: &Path) -> Result<(), String> {
    let content =
        fs::read(source).map_err(|error| format!("cannot read {}: {error}", source.display()))?;
    if fs::read(destination).is_ok_and(|current| current == content) {
        return Ok(());
    }
    fs::write(destination, content)
        .map_err(|error| format!("cannot write {}: {error}", destination.display()))
}

/// Makes `destination` hold the same regular files and directories as
/// `source`, rewriting only changed files and deleting what `source` lacks.
pub fn sync_directory(source: &Path, destination: &Path) -> Result<(), String> {
    let entries = walk(source)?;
    for (relative, kind) in &entries {
        if *kind == Kind::Directory {
            let path = destination.join(relative);
            fs::create_dir_all(&path)
                .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        }
    }
    for (relative, kind) in &entries {
        if *kind == Kind::File {
            replace_if_changed(&source.join(relative), &destination.join(relative))?;
        }
    }
    // Reversed pre-order visits children before their directory, like
    // `find -depth`.
    for (relative, _) in walk(destination)?.iter().rev() {
        if source.join(relative).exists() {
            continue;
        }
        let path = destination.join(relative);
        if path.is_dir() {
            let _ = fs::remove_dir(&path);
        } else {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(format!("cannot remove {}: {error}", path.display())),
            }
        }
    }
    Ok(())
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn unique_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!(
        "tmp.{}.{}.{nanos}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// `mktemp -d` under `base` (mode 0700).
pub fn make_temp_dir(base: &Path) -> Result<PathBuf, String> {
    loop {
        let path = base.join(unique_name());
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "cannot create a temporary directory in {}: {error}",
                    base.display()
                ));
            }
        }
    }
}

/// `mktemp` under `base` (mode 0600).
pub fn make_temp_file(base: &Path) -> Result<PathBuf, String> {
    loop {
        let path = base.join(unique_name());
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "cannot create a temporary file in {}: {error}",
                    base.display()
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn snapshots_compare_regular_files_only() {
        let temp = TempDir::new();
        let a = temp.path().join("a");
        write(&a.join("x/f"), "1");
        std::os::unix::fs::symlink("x/f", a.join("link")).unwrap();
        fs::create_dir_all(a.join("empty")).unwrap();
        let b = temp.path().join("b");
        write(&b.join("x/f"), "1");
        assert_eq!(snapshot(&a).unwrap(), snapshot(&b).unwrap());
        write(&b.join("x/f"), "2");
        assert_ne!(snapshot(&a).unwrap(), snapshot(&b).unwrap());
        assert!(snapshot(&temp.path().join("missing")).is_err());
    }

    #[test]
    fn copies_like_cp_r_and_moves() {
        let temp = TempDir::new();
        let source = temp.path().join("src");
        write(&source.join("d/f"), "1");
        std::os::unix::fs::symlink("d/f", source.join("link")).unwrap();
        copy_tree(&source, &temp.path().join("copy")).unwrap();
        assert_eq!(
            fs::read_link(temp.path().join("copy/link")).unwrap(),
            Path::new("d/f")
        );
        assert_eq!(
            snapshot(&source).unwrap(),
            snapshot(&temp.path().join("copy")).unwrap()
        );

        fs::create_dir(temp.path().join("into")).unwrap();
        copy_tree(&source, &temp.path().join("into")).unwrap();
        assert!(temp.path().join("into/src/d/f").is_file());

        move_path(&temp.path().join("copy"), &temp.path().join("moved")).unwrap();
        assert!(!temp.path().join("copy").exists());
        assert!(temp.path().join("moved/d/f").is_file());
    }

    #[test]
    fn sync_rewrites_changed_files_and_deletes_extras() {
        let temp = TempDir::new();
        let source = temp.path().join("src");
        let destination = temp.path().join("dst");
        write(&source.join("same"), "s");
        write(&source.join("changed"), "new");
        write(&source.join("new/dir/f"), "n");
        write(&destination.join("same"), "s");
        write(&destination.join("changed"), "old");
        write(&destination.join("gone/deep/f"), "g");
        write(&destination.join("extra"), "e");
        fs::set_permissions(
            destination.join("changed"),
            fs::Permissions::from_mode(0o640),
        )
        .unwrap();

        sync_directory(&source, &destination).unwrap();

        assert_eq!(snapshot(&source).unwrap(), snapshot(&destination).unwrap());
        assert!(!destination.join("gone").exists());
        // Rewritten in place: the mode of the destination file is kept.
        let mode = fs::metadata(destination.join("changed"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    #[test]
    fn temporary_paths_are_private_and_unique() {
        let temp = TempDir::new();
        let a = make_temp_dir(temp.path()).unwrap();
        let b = make_temp_dir(temp.path()).unwrap();
        assert_ne!(a, b);
        assert_eq!(
            fs::metadata(&a).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = make_temp_file(temp.path()).unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
