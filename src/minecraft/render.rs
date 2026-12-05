//! `loaders.nix` and `installers.nix`, generated like `write_loaders` and
//! `write_installers` of the shell step.

use std::path::Path;

use super::pack::{cut, loader_pairs, read_fields, sync_pack_versions};
use super::remote::Remote;

/// The latest loader version per loader and Minecraft version. Packs are
/// moved to the versions written.
pub fn loaders(minecraft: &Path, remote: &dyn Remote) -> Result<String, String> {
    let mut pairs: Vec<String> = loader_pairs(minecraft)
        .iter()
        .map(|line| cut(line, 2))
        .collect();
    pairs.dedup();

    if pairs.is_empty() {
        return Ok("{ }\n".to_owned());
    }

    let mut out = String::from("{\n");
    let mut previous_loader = String::new();
    for line in &pairs {
        let fields = read_fields(line, 2);
        let (loader, minecraft_version) = (&fields[0], &fields[1]);
        if *loader != previous_loader {
            if !previous_loader.is_empty() {
                out.push_str("  };\n");
            }
            out.push_str(&format!("  {loader} = {{\n"));
            previous_loader = loader.clone();
        }

        let version = remote.latest_loader_version(loader, minecraft_version)?;
        sync_pack_versions(minecraft, loader, minecraft_version, &version)?;

        out.push_str(&format!("    \"{minecraft_version}\" = \"{version}\";\n"));
    }
    out.push_str("  };\n}\n");
    Ok(out)
}

pub fn installer_name(
    loader: &str,
    minecraft_version: &str,
    version: &str,
) -> Result<String, String> {
    Ok(match loader {
        "fabric" => format!("fabric-installer-{version}.jar"),
        "quilt" => format!("quilt-installer-{version}.jar"),
        "neoforge" => format!("neoforge-{version}-installer.jar"),
        "forge" => format!("forge-{minecraft_version}-{version}-installer.jar"),
        _ => return Err(format!("Unsupported loader: {loader}")),
    })
}

pub fn installer_url(
    loader: &str,
    minecraft_version: &str,
    version: &str,
) -> Result<String, String> {
    Ok(match loader {
        "fabric" => format!(
            "https://maven.fabricmc.net/net/fabricmc/fabric-installer/{version}/fabric-installer-{version}.jar"
        ),
        "quilt" => format!(
            "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer/{version}/quilt-installer-{version}.jar"
        ),
        "neoforge" => format!(
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar"
        ),
        "forge" => format!(
            "https://maven.minecraftforge.net/net/minecraftforge/forge/{minecraft_version}-{version}/forge-{minecraft_version}-{version}-installer.jar"
        ),
        _ => return Err(format!("Unsupported loader: {loader}")),
    })
}

fn installer_entry(
    out: &mut String,
    remote: &dyn Remote,
    indent: &str,
    loader: &str,
    minecraft_version: &str,
    version: &str,
) -> Result<(), String> {
    let name = installer_name(loader, minecraft_version, version)?;
    let url = installer_url(loader, minecraft_version, version)?;
    let hash = remote.installer_hash(&url)?;
    out.push_str(&format!("{indent}name = \"{name}\";\n"));
    out.push_str(&format!("{indent}url = \"{url}\";\n"));
    out.push_str(&format!("{indent}hash = \"{hash}\";\n"));
    Ok(())
}

fn loader_installers(
    out: &mut String,
    remote: &dyn Remote,
    loader: &str,
    lines: &[&String],
) -> Result<(), String> {
    out.push_str(&format!("  {loader} = {{\n"));
    match loader {
        "fabric" | "quilt" => {
            let line = lines
                .first()
                .ok_or_else(|| format!("no {loader} versions were found"))?;
            let fields = read_fields(line, 3);
            let version = remote.installer_version(loader, &fields[2])?;
            installer_entry(out, remote, "    ", loader, &fields[1], &version)?;
        }
        "neoforge" | "forge" => {
            let mut previous = String::new();
            for line in lines {
                let fields = read_fields(line, 3);
                let (minecraft_version, loader_version) = (&fields[1], &fields[2]);
                if *minecraft_version != previous {
                    if !previous.is_empty() {
                        out.push_str("    };\n");
                    }
                    out.push_str(&format!("    \"{minecraft_version}\" = {{\n"));
                    previous = minecraft_version.clone();
                }
                out.push_str(&format!("      \"{loader_version}\" = {{\n"));
                installer_entry(
                    out,
                    remote,
                    "        ",
                    loader,
                    minecraft_version,
                    loader_version,
                )?;
                out.push_str("      };\n");
            }
            out.push_str("    };\n");
        }
        _ => {}
    }
    out.push_str("  };\n");
    Ok(())
}

/// The installer jar of every loader version the packs use.
pub fn installers(minecraft: &Path, remote: &dyn Remote) -> Result<String, String> {
    let pairs = loader_pairs(minecraft);

    if pairs.is_empty() {
        return Ok("{ }\n".to_owned());
    }

    let mut loaders: Vec<String> = pairs.iter().map(|line| cut(line, 1)).collect();
    loaders.dedup();

    let mut out = String::from("{\n");
    for loader in &loaders {
        let prefix = format!("{loader} ");
        let lines: Vec<&String> = pairs
            .iter()
            .filter(|line| line.starts_with(&prefix))
            .collect();
        loader_installers(&mut out, remote, loader, &lines)?;
    }
    out.push_str("}\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeRemote {
        calls: RefCell<Vec<String>>,
        fail: Option<&'static str>,
    }

    impl Remote for FakeRemote {
        fn latest_loader_version(&self, loader: &str, minecraft: &str) -> Result<String, String> {
            self.calls
                .borrow_mut()
                .push(format!("loader {loader} {minecraft}"));
            if self.fail == Some(loader) {
                return Err(format!(
                    "Could not determine the latest {loader} loader version for {minecraft}"
                ));
            }
            Ok(format!("{loader}-latest-{minecraft}"))
        }

        fn installer_version(&self, loader: &str, version: &str) -> Result<String, String> {
            self.calls
                .borrow_mut()
                .push(format!("installer {loader} {version}"));
            Ok(match loader {
                "fabric" | "quilt" => format!("{loader}-installer"),
                _ => version.to_owned(),
            })
        }

        fn installer_hash(&self, url: &str) -> Result<String, String> {
            self.calls.borrow_mut().push(format!("hash {url}"));
            Ok("sha256-fake".to_owned())
        }
    }

    fn pack(root: &Path, name: &str, content: &str) {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join("pack.toml"), content).unwrap();
    }

    #[test]
    fn empty_tree_renders_empty_sets() {
        let temp = TempDir::new();
        let remote = FakeRemote::default();
        assert_eq!(loaders(temp.path(), &remote).unwrap(), "{ }\n");
        assert_eq!(installers(temp.path(), &remote).unwrap(), "{ }\n");
        assert!(remote.calls.borrow().is_empty());
    }

    #[test]
    fn renders_loaders_and_updates_packs() {
        let temp = TempDir::new();
        pack(
            temp.path(),
            "a",
            "minecraft = \"1.21.1\"\nfabric = \"0.1\"\n",
        );
        pack(
            temp.path(),
            "b",
            "minecraft = \"1.21.1\"\nneoforge = \"21.1.1\"\n",
        );
        pack(
            temp.path(),
            "c",
            "minecraft = \"1.20.1\"\nneoforge = \"20.1.1\"\n",
        );
        let remote = FakeRemote::default();

        assert_eq!(
            loaders(temp.path(), &remote).unwrap(),
            "{\n  fabric = {\n    \"1.21.1\" = \"fabric-latest-1.21.1\";\n  };\n  neoforge = {\n    \"1.20.1\" = \"neoforge-latest-1.20.1\";\n    \"1.21.1\" = \"neoforge-latest-1.21.1\";\n  };\n}\n"
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("b/pack.toml")).unwrap(),
            "minecraft = \"1.21.1\"\nneoforge = \"neoforge-latest-1.21.1\"\n"
        );

        remote.calls.borrow_mut().clear();
        let rendered = installers(temp.path(), &remote).unwrap();
        assert_eq!(
            rendered,
            "{\n  fabric = {\n    name = \"fabric-installer-fabric-installer.jar\";\n    url = \"https://maven.fabricmc.net/net/fabricmc/fabric-installer/fabric-installer/fabric-installer-fabric-installer.jar\";\n    hash = \"sha256-fake\";\n  };\n  neoforge = {\n    \"1.20.1\" = {\n      \"neoforge-latest-1.20.1\" = {\n        name = \"neoforge-neoforge-latest-1.20.1-installer.jar\";\n        url = \"https://maven.neoforged.net/releases/net/neoforged/neoforge/neoforge-latest-1.20.1/neoforge-neoforge-latest-1.20.1-installer.jar\";\n        hash = \"sha256-fake\";\n      };\n    };\n    \"1.21.1\" = {\n      \"neoforge-latest-1.21.1\" = {\n        name = \"neoforge-neoforge-latest-1.21.1-installer.jar\";\n        url = \"https://maven.neoforged.net/releases/net/neoforged/neoforge/neoforge-latest-1.21.1/neoforge-neoforge-latest-1.21.1-installer.jar\";\n        hash = \"sha256-fake\";\n      };\n    };\n  };\n}\n"
        );
    }

    #[test]
    fn lookup_failures_stop_rendering() {
        let temp = TempDir::new();
        pack(
            temp.path(),
            "a",
            "minecraft = \"1.21.1\"\nquilt = \"0.1\"\n",
        );
        let remote = FakeRemote {
            fail: Some("quilt"),
            ..FakeRemote::default()
        };
        assert_eq!(
            loaders(temp.path(), &remote).unwrap_err(),
            "Could not determine the latest quilt loader version for 1.21.1"
        );
    }

    #[test]
    fn forge_names_include_the_minecraft_version() {
        assert_eq!(
            installer_name("forge", "1.20.1", "47.1.0").unwrap(),
            "forge-1.20.1-47.1.0-installer.jar"
        );
        assert_eq!(
            installer_url("forge", "1.20.1", "47.1.0").unwrap(),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.1.0/forge-1.20.1-47.1.0-installer.jar"
        );
        assert!(installer_url("rift", "1", "2").is_err());
    }
}
