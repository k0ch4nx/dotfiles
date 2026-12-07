use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};

pub type Snapshot = BTreeMap<PathBuf, Vec<u8>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File,
    Other,
}

pub fn walk(root: &Path) -> Result<Vec<(PathBuf, Kind)>> {
    let mut entries = Vec::new();
    walk_into(root, Path::new(""), &mut entries)?;
    Ok(entries)
}

fn walk_into(root: &Path, relative: &Path, entries: &mut Vec<(PathBuf, Kind)>) -> Result<()> {
    let directory = root.join(relative);
    let mut children: Vec<_> = fs::read_dir(&directory)
        .with_context(|| format!("cannot read {}", directory.display()))?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<_, _>>()
        .with_context(|| format!("cannot read {}", directory.display()))?;
    children.sort();
    for name in children {
        let child = relative.join(&name);
        let path = root.join(&child);
        let metadata = fs::symlink_metadata(&path)
            .with_context(|| format!("cannot inspect {}", path.display()))?;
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

pub fn snapshot(directory: &Path) -> Result<Snapshot> {
    let mut snapshot = Snapshot::new();
    for (relative, kind) in walk(directory)? {
        if kind == Kind::File {
            let path = directory.join(&relative);
            let content =
                fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
            snapshot.insert(relative, content);
        }
    }
    Ok(snapshot)
}

pub fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    let destination = if destination.is_dir() {
        match source.file_name() {
            Some(name) => destination.join(name),
            None => bail!("cannot copy {}", source.display()),
        }
    } else {
        destination.to_owned()
    };
    copy_entry(source, &destination)
}

fn copy_entry(source: &Path, destination: &Path) -> Result<()> {
    let error = |action: &str, path: &Path, error: std::io::Error| {
        anyhow::Error::new(error).context(format!("cannot {action} {}", path.display()))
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
        Err(anyhow!("cannot copy special file {}", source.display()))
    }
}

pub fn move_path(source: &Path, destination: &Path) -> Result<()> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {
            copy_entry(source, destination)?;
            let removed = if fs::symlink_metadata(source).is_ok_and(|m| m.is_dir()) {
                fs::remove_dir_all(source)
            } else {
                fs::remove_file(source)
            };
            removed.with_context(|| format!("cannot remove {}", source.display()))
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "cannot move {} to {}",
                source.display(),
                destination.display()
            )
        }),
    }
}

pub fn remove_all(path: &Path) {
    let _ = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    };
}

pub fn replace_if_changed(source: &Path, destination: &Path) -> Result<()> {
    let content = fs::read(source).with_context(|| format!("cannot read {}", source.display()))?;
    if fs::read(destination).is_ok_and(|current| current == content) {
        return Ok(());
    }
    fs::write(destination, content)
        .with_context(|| format!("cannot write {}", destination.display()))
}

pub fn sync_directory(source: &Path, destination: &Path) -> Result<()> {
    let entries = walk(source)?;
    for (relative, kind) in &entries {
        if *kind == Kind::Directory {
            let path = destination.join(relative);
            fs::create_dir_all(&path)
                .with_context(|| format!("cannot create {}", path.display()))?;
        }
    }
    for (relative, kind) in &entries {
        if *kind == Kind::File {
            replace_if_changed(&source.join(relative), &destination.join(relative))?;
        }
    }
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
                Err(error) => {
                    return Err(error).with_context(|| format!("cannot remove {}", path.display()));
                }
            }
        }
    }
    Ok(())
}

pub fn make_temp_dir(base: &Path) -> Result<PathBuf> {
    tempfile::Builder::new()
        .prefix("tmp.")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(base)
        .map(tempfile::TempDir::keep)
        .with_context(|| format!("cannot create a temporary directory in {}", base.display()))
}

pub fn make_temp_file(base: &Path) -> Result<PathBuf> {
    tempfile::Builder::new()
        .prefix("tmp.")
        .tempfile_in(base)
        .and_then(|file| file.keep().map_err(|error| error.error))
        .map(|(_, path)| path)
        .with_context(|| format!("cannot create a temporary file in {}", base.display()))
}
