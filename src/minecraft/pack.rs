use std::ffi::OsString;
use std::io::Write;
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

pub fn pack_version(pack: &Path, key: &str) -> Result<String, String> {
    let path = pack.join("pack.toml");
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let document = content
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    Ok(document
        .get("versions")
        .and_then(|versions| versions.get(key))
        .and_then(toml_edit::Item::as_str)
        .map(str::to_owned)
        .unwrap_or_default())
}

pub fn set_pack_version(pack: &Path, key: &str, version: &str) -> Result<(), String> {
    let path = pack.join("pack.toml");
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document = content
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    let Some(item) = document
        .get_mut("versions")
        .and_then(|versions| versions.get_mut(key))
    else {
        return Ok(());
    };
    let Some(current) = item.as_value() else {
        return Ok(());
    };
    if !current.is_str() {
        return Ok(());
    }
    let mut value = toml_edit::Value::from(version);
    *value.decor_mut() = current.decor().clone();
    *item = toml_edit::Item::Value(value);

    let write = || -> std::io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(pack)?;
        temporary.write_all(document.to_string().as_bytes())?;
        temporary
            .as_file()
            .set_permissions(std::fs::metadata(&path)?.permissions())?;
        temporary.as_file().sync_all()?;
        temporary.persist(&path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|error| format!("cannot write {}: {error}", path.display()))
}

pub fn loader_pairs(minecraft: &Path) -> Result<Vec<String>, String> {
    let mut text = String::new();
    for pack in pack_directories(minecraft) {
        for loader in LOADERS {
            let minecraft_version = pack_version(&pack, "minecraft")?;
            let loader_version = pack_version(&pack, loader)?;
            if !minecraft_version.is_empty() && !loader_version.is_empty() {
                text.push_str(&format!("{loader} {minecraft_version} {loader_version}\n"));
            }
        }
    }
    let mut lines: Vec<String> = text.split_terminator('\n').map(str::to_owned).collect();
    lines.sort();
    lines.dedup();
    Ok(lines)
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
        if pack_version(&pack, "minecraft")? != minecraft_version {
            continue;
        }
        let current = pack_version(&pack, loader)?;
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
