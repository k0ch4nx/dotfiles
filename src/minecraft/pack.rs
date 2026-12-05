//! `pack.toml` handling and the text pipelines (`sort -u`, `cut`, `read`)
//! of the shell step.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub const LOADERS: [&str; 4] = ["fabric", "quilt", "neoforge", "forge"];

/// `minecraft/*/` entries that contain a `pack.toml`, in name order.
pub fn pack_directories(minecraft: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(minecraft) else {
        return Vec::new();
    };
    let mut names: Vec<OsString> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| !name.as_bytes().starts_with(b"."))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|name| minecraft.join(name))
        .filter(|path| path.is_dir() && path.join("pack.toml").is_file())
        .collect()
}

fn match_key<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)?
        .strip_prefix(" = \"")?
        .strip_suffix('"')
}

/// `sed -n "s/^key = \"\(.*\)\"$/\1/p" pack.toml` (every match, one per line).
pub fn pack_version(pack: &Path, key: &str) -> String {
    let Ok(content) = std::fs::read(pack.join("pack.toml")) else {
        return String::new();
    };
    let content = String::from_utf8_lossy(&content);
    content
        .split('\n')
        .filter_map(|line| match_key(line, key))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replaces the value of every `key = "…"` line, like the `sed`
/// substitution of the shell step (trailing blank lines are dropped).
pub fn set_pack_version(pack: &Path, key: &str, version: &str) -> Result<(), String> {
    let path = pack.join("pack.toml");
    let content =
        std::fs::read(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let content = String::from_utf8_lossy(&content);
    let mut lines: Vec<String> = content
        .split('\n')
        .map(|line| match match_key(line, key) {
            Some(_) => format!("{key} = \"{version}\""),
            None => line.to_owned(),
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut text = lines.join("\n");
    text.push('\n');
    std::fs::write(&path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// The `loader minecraft-version loader-version` lines of all packs, like
/// `loader_pairs | sort -u`.
pub fn loader_pairs(minecraft: &Path) -> Vec<String> {
    let mut text = String::new();
    for pack in pack_directories(minecraft) {
        for loader in LOADERS {
            let minecraft_version = pack_version(&pack, "minecraft");
            let loader_version = pack_version(&pack, loader);
            if !minecraft_version.is_empty() && !loader_version.is_empty() {
                text.push_str(&format!("{loader} {minecraft_version} {loader_version}\n"));
            }
        }
    }
    let mut lines: Vec<String> = text.split_terminator('\n').map(str::to_owned).collect();
    lines.sort();
    lines.dedup();
    lines
}

/// `cut -d ' ' -f <1 or 1,2>`
pub fn cut(line: &str, fields: usize) -> String {
    if !line.contains(' ') {
        return line.to_owned();
    }
    line.split(' ').take(fields).collect::<Vec<_>>().join(" ")
}

/// `read -r a b …` with the default `IFS`: `count` fields, the last one
/// taking the rest of the line.
pub fn read_fields(line: &str, count: usize) -> Vec<String> {
    let blank = [' ', '\t'];
    let mut rest = line.trim_matches(blank);
    let mut fields = Vec::with_capacity(count);
    while fields.len() + 1 < count {
        match rest.find(blank) {
            Some(index) => {
                fields.push(rest[..index].to_owned());
                rest = rest[index..].trim_start_matches(blank);
            }
            None => {
                fields.push(rest.to_owned());
                rest = "";
            }
        }
    }
    fields.push(rest.to_owned());
    fields
}

/// Keeps the packs that target `minecraft_version` and declare `loader` on
/// `version`.
pub fn sync_pack_versions(
    minecraft: &Path,
    loader: &str,
    minecraft_version: &str,
    version: &str,
) -> Result<(), String> {
    for pack in pack_directories(minecraft) {
        if pack_version(&pack, "minecraft") != minecraft_version {
            continue;
        }
        let current = pack_version(&pack, loader);
        if current.is_empty() || current == version {
            continue;
        }
        set_pack_version(&pack, loader, version)?;
    }
    Ok(())
}

/// The packwiz names (`*.pw.toml` minus the suffix) under `pack`, ordered by
/// path like `find . -type f -name '*.pw.toml' | LC_ALL=C sort`.
pub fn pack_files(pack: &Path) -> Result<Vec<OsString>, String> {
    let mut files: Vec<PathBuf> = super::tree::walk(pack)?
        .into_iter()
        .filter(|(path, kind)| {
            *kind == super::tree::Kind::File
                && path
                    .file_name()
                    .is_some_and(|name| name.as_bytes().ends_with(b".pw.toml"))
        })
        .map(|(path, _)| path)
        .collect();
    files.sort_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
    Ok(files
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap_or_default().as_bytes();
            let stem = if name == b".pw.toml" {
                name
            } else {
                &name[..name.len() - b".pw.toml".len()]
            };
            OsString::from(std::ffi::OsStr::from_bytes(stem))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn pack(root: &Path, name: &str, content: &str) -> PathBuf {
        let directory = root.join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("pack.toml"), content).unwrap();
        directory
    }

    #[test]
    fn reads_and_rewrites_versions() {
        let temp = TempDir::new();
        let a = pack(
            temp.path(),
            "a",
            "name = \"a\"\n[versions]\nminecraft = \"1.21.1\"\nfabric = \"0.1\"\nfabric = \"x\" # no\n\n\n",
        );
        assert_eq!(pack_version(&a, "minecraft"), "1.21.1");
        assert_eq!(pack_version(&a, "fabric"), "0.1");
        assert_eq!(pack_version(&a, "quilt"), "");

        set_pack_version(&a, "fabric", "0.2").unwrap();
        assert_eq!(
            std::fs::read_to_string(a.join("pack.toml")).unwrap(),
            "name = \"a\"\n[versions]\nminecraft = \"1.21.1\"\nfabric = \"0.2\"\nfabric = \"x\" # no\n"
        );
    }

    #[test]
    fn pairs_are_sorted_and_unique() {
        let temp = TempDir::new();
        pack(
            temp.path(),
            "b",
            "minecraft = \"1.21\"\nneoforge = \"21.0.1\"\n",
        );
        pack(
            temp.path(),
            "a",
            "minecraft = \"1.21\"\nneoforge = \"21.0.1\"\nfabric = \"0.1\"\n",
        );
        pack(
            temp.path(),
            ".hidden",
            "minecraft = \"1\"\nfabric = \"0\"\n",
        );
        std::fs::create_dir_all(temp.path().join("no-pack")).unwrap();
        assert_eq!(
            loader_pairs(temp.path()),
            ["fabric 1.21 0.1", "neoforge 1.21 21.0.1"]
        );

        sync_pack_versions(temp.path(), "neoforge", "1.21", "21.0.9").unwrap();
        assert_eq!(pack_version(&temp.path().join("a"), "neoforge"), "21.0.9");
        assert_eq!(pack_version(&temp.path().join("b"), "neoforge"), "21.0.9");
        assert_eq!(pack_version(&temp.path().join("a"), "fabric"), "0.1");
    }

    #[test]
    fn shell_text_helpers() {
        assert_eq!(cut("fabric 1.21 0.1", 2), "fabric 1.21");
        assert_eq!(cut("fabric 1.21 0.1", 1), "fabric");
        assert_eq!(cut("fabric", 2), "fabric");
        assert_eq!(read_fields("  a  b c d ", 3), ["a", "b", "c d"]);
        assert_eq!(read_fields("a", 3), ["a", "", ""]);
    }

    #[test]
    fn lists_packwiz_files_in_byte_order() {
        let temp = TempDir::new();
        let root = temp.path();
        for file in [
            "mods/b.pw.toml",
            "mods/a.pw.toml",
            "Z.pw.toml",
            "mods/x.toml",
            "index.toml",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        assert_eq!(pack_files(root).unwrap(), ["Z", "a", "b"]);
    }
}
