use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub const LOADERS: [&str; 4] = ["fabric", "quilt", "neoforge", "forge"];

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

pub fn cut(line: &str, fields: usize) -> String {
    if !line.contains(' ') {
        return line.to_owned();
    }
    line.split(' ').take(fields).collect::<Vec<_>>().join(" ")
}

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
