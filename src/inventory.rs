//! Hosts and users discovered from `nix/hosts/<host>/users/<user>`.

use std::path::Path;

use crate::platform::Platform;

/// Platform requirements of the hosts that `configurationBuilds` can build.
/// Hosts without an entry are never selectable.
pub struct HostSpec {
    pub name: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub wsl: bool,
    /// Required `/etc/os-release` `ID`, if any.
    pub distro: Option<&'static str>,
    /// Whether systemd must be running (the Nix daemon is managed by it).
    pub systemd: bool,
}

pub const HOST_SPECS: &[HostSpec] = &[
    HostSpec {
        name: "macbook-pro",
        os: "macos",
        arch: "aarch64",
        wsl: false,
        distro: None,
        systemd: false,
    },
    HostSpec {
        name: "ubuntu-wsl",
        os: "linux",
        arch: "x86_64",
        wsl: true,
        distro: Some("ubuntu"),
        systemd: true,
    },
];

#[derive(Debug, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    pub users: Vec<String>,
    /// Why the host cannot be selected on this platform, if it cannot.
    pub unavailable: Option<String>,
}

impl Host {
    pub fn is_available(&self) -> bool {
        self.unavailable.is_none()
    }
}

fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn list_directories(path: &Path) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;

    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let is_directory = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?
            .is_dir();
        if let (true, Some(name)) = (is_directory, entry.file_name().to_str())
            && is_safe_name(name)
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn incompatibility(spec: Option<&HostSpec>, platform: &Platform) -> Option<String> {
    let Some(spec) = spec else {
        return Some("bootstrap does not support this host".to_owned());
    };

    let distro_matches = spec
        .distro
        .is_none_or(|distro| platform.distro.as_deref() == Some(distro));
    let systemd_matches = !spec.systemd || platform.systemd;

    if spec.os != platform.os
        || spec.arch != platform.arch
        || spec.wsl != platform.wsl
        || !distro_matches
        || !systemd_matches
    {
        let mut required = format!("{}/{}", spec.os, spec.arch);
        if spec.wsl {
            required.push_str(" WSL");
        }
        if let Some(distro) = spec.distro {
            required.push(' ');
            required.push_str(distro);
        }
        if spec.systemd {
            required.push_str(" systemd");
        }
        return Some(format!("requires {required}, running on {platform}"));
    }

    None
}

pub fn discover(dotfiles_dir: &Path, platform: &Platform) -> Result<Vec<Host>, String> {
    let hosts_dir = dotfiles_dir.join("nix/hosts");
    let mut hosts = Vec::new();

    for name in list_directories(&hosts_dir)? {
        let users_dir = hosts_dir.join(&name).join("users");
        let users = if users_dir.is_dir() {
            list_directories(&users_dir)?
        } else {
            Vec::new()
        };

        let spec = HOST_SPECS.iter().find(|spec| spec.name == name);
        let unavailable = incompatibility(spec, platform).or_else(|| {
            users
                .is_empty()
                .then(|| "no users are defined for this host".to_owned())
        });

        hosts.push(Host {
            name,
            users,
            unavailable,
        });
    }

    Ok(hosts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn mac() -> Platform {
        Platform {
            os: "macos".into(),
            arch: "aarch64".into(),
            wsl: false,
            distro: None,
            systemd: false,
        }
    }

    fn wsl() -> Platform {
        Platform {
            os: "linux".into(),
            arch: "x86_64".into(),
            wsl: true,
            distro: Some("ubuntu".into()),
            systemd: true,
        }
    }

    fn fixture() -> TempDir {
        let temp = TempDir::new();
        for path in [
            "nix/hosts/macbook-pro/users/k0ch4nx",
            "nix/hosts/ubuntu-wsl/users/k0ch4nx",
            "nix/hosts/ubuntu-wsl/users/guest",
            "nix/hosts/unknown-box/users/k0ch4nx",
            "nix/hosts/empty-host",
            "nix/hosts/.hidden/users/k0ch4nx",
        ] {
            std::fs::create_dir_all(temp.path().join(path)).unwrap();
        }
        std::fs::write(temp.path().join("nix/hosts/README"), "").unwrap();
        temp
    }

    fn availability(hosts: &[Host]) -> Vec<(&str, bool)> {
        hosts
            .iter()
            .map(|host| (host.name.as_str(), host.is_available()))
            .collect()
    }

    #[test]
    fn gates_hosts_on_macos() {
        let temp = fixture();
        let hosts = discover(temp.path(), &mac()).unwrap();
        assert_eq!(
            availability(&hosts),
            [
                ("empty-host", false),
                ("macbook-pro", true),
                ("ubuntu-wsl", false),
                ("unknown-box", false),
            ]
        );
        assert_eq!(hosts[2].users, ["guest", "k0ch4nx"]);
    }

    #[test]
    fn gates_hosts_on_wsl() {
        let temp = fixture();
        let hosts = discover(temp.path(), &wsl()).unwrap();
        let available: Vec<_> = hosts.iter().filter(|h| h.is_available()).collect();
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].name, "ubuntu-wsl");
    }

    #[test]
    fn plain_linux_and_wrong_arch_are_rejected() {
        let temp = fixture();
        for platform in [
            Platform {
                wsl: false,
                ..wsl()
            },
            Platform {
                arch: "aarch64".into(),
                ..wsl()
            },
            Platform {
                arch: "x86_64".into(),
                ..mac()
            },
        ] {
            let hosts = discover(temp.path(), &platform).unwrap();
            assert!(hosts.iter().all(|host| !host.is_available()), "{platform}");
        }
    }

    #[test]
    fn missing_hosts_directory_is_an_error() {
        let temp = TempDir::new();
        assert!(discover(temp.path(), &mac()).is_err());
    }

    #[test]
    fn rejects_unsafe_names() {
        assert!(is_safe_name("ubuntu-wsl"));
        assert!(!is_safe_name(".git"));
        assert!(!is_safe_name("a b"));
        assert!(!is_safe_name("a$b"));
        assert!(!is_safe_name(""));
    }
}
