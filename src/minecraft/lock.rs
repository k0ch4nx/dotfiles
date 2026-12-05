//! The `mkdir` lock that keeps two Minecraft updates from overlapping.

use std::path::{Path, PathBuf};

/// `MINECRAFT_UPDATE_LOCK`, else `RUNNER_TEMP` (CI) or the XDG state
/// directory (elsewhere).
pub fn lock_path(ci: bool, home: &Path, var: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let non_empty = |name: &str| var(name).filter(|value| !value.is_empty());
    if let Some(path) = non_empty("MINECRAFT_UPDATE_LOCK") {
        return PathBuf::from(path);
    }
    let directory = if ci {
        non_empty("RUNNER_TEMP")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
    } else {
        non_empty("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"))
    };
    directory.join("minecraft-update.lock")
}

#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    owner: String,
}

/// In CI a busy lock is an error; elsewhere the update is skipped (`None`).
fn unavailable(path: &Path, reason: &str, ci: bool) -> Result<Option<Lock>, String> {
    if ci {
        return Err(format!(
            "error: could not acquire the minecraft update lock {}: {reason}",
            path.display()
        ));
    }
    eprintln!(
        "warning: could not acquire the minecraft update lock {}: {reason}; skipping the minecraft update",
        path.display()
    );
    Ok(None)
}

fn first_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| content.split('\n').next().map(str::to_owned))
        .unwrap_or_default()
}

pub fn acquire(path: &Path, ci: bool) -> Result<Option<Lock>, String> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    if std::fs::create_dir_all(parent).is_err() {
        return unavailable(path, "the lock directory could not be created", ci);
    }

    if std::fs::create_dir(path).is_err() {
        return unavailable(
            path,
            "another update is running; remove the lock directory by hand if it is stale",
            ci,
        );
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let owner = format!(
        "{}-{}-{}",
        std::process::id(),
        now.subsec_nanos() % 32768,
        now.as_secs()
    );

    let owner_file = path.join("owner");
    if std::fs::write(&owner_file, format!("{owner}\n")).is_err() {
        let _ = std::fs::remove_dir_all(path);
        return unavailable(path, "the lock could not be claimed", ci);
    }

    if !owner_file.is_file() || first_line(&owner_file) != owner {
        return unavailable(path, "the lock was acquired twice", ci);
    }

    Ok(Some(Lock {
        path: path.to_owned(),
        owner,
    }))
}

impl Lock {
    /// Removes the lock only while it still names this run as its owner.
    pub fn release(self) {
        let owner_file = self.path.join("owner");
        if owner_file.is_file() && first_line(&owner_file) == self.owner {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn lock_locations() {
        let home = Path::new("/h");
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            lock_path(false, home, &vars(&[])),
            Path::new("/h/.local/state/minecraft-update.lock")
        );
        assert_eq!(
            lock_path(
                false,
                home,
                &vars(&[("XDG_STATE_HOME", "/s"), ("RUNNER_TEMP", "/r")])
            ),
            Path::new("/s/minecraft-update.lock")
        );
        assert_eq!(
            lock_path(
                true,
                home,
                &vars(&[("XDG_STATE_HOME", "/s"), ("RUNNER_TEMP", "/r")])
            ),
            Path::new("/r/minecraft-update.lock")
        );
        assert_eq!(
            lock_path(true, home, &vars(&[("RUNNER_TEMP", "")])),
            Path::new("/tmp/minecraft-update.lock")
        );
        assert_eq!(
            lock_path(true, home, &vars(&[("MINECRAFT_UPDATE_LOCK", "/l")])),
            Path::new("/l")
        );
    }

    #[test]
    fn a_held_lock_skips_locally_and_fails_in_ci() {
        let temp = TempDir::new();
        let path = temp.path().join("state/minecraft-update.lock");
        let lock = acquire(&path, false).unwrap().unwrap();
        assert!(path.join("owner").is_file());

        assert!(acquire(&path, false).unwrap().is_none());
        assert!(
            acquire(&path, true)
                .unwrap_err()
                .contains("another update is running")
        );

        lock.release();
        assert!(!path.exists());
    }

    #[test]
    fn release_keeps_a_lock_taken_over_by_someone_else() {
        let temp = TempDir::new();
        let path = temp.path().join("lock");
        let lock = acquire(&path, true).unwrap().unwrap();
        std::fs::write(path.join("owner"), "other\n").unwrap();
        lock.release();
        assert!(path.exists());
    }
}
