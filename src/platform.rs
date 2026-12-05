//! The platform the tool runs on, used to gate host selection.

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Platform {
    /// `std::env::consts::OS`, e.g. `macos` or `linux`.
    pub os: String,
    /// `std::env::consts::ARCH`, e.g. `aarch64` or `x86_64`.
    pub arch: String,
    /// Whether the Linux kernel reports itself as WSL.
    pub wsl: bool,
    /// `ID` from `/etc/os-release` on Linux, e.g. `ubuntu`.
    pub distro: Option<String>,
    /// Whether systemd is the running init system (`/run/systemd/system`).
    pub systemd: bool,
}

impl Platform {
    pub fn detect() -> Self {
        let os = std::env::consts::OS.to_owned();
        let linux = os == "linux";
        let wsl = linux
            && std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .map(|release| is_wsl_release(&release))
                .unwrap_or(false);
        let distro = if linux {
            std::fs::read_to_string("/etc/os-release")
                .ok()
                .and_then(|release| os_release_id(&release))
        } else {
            None
        };
        let systemd = linux && std::path::Path::new("/run/systemd/system").is_dir();

        Self {
            os,
            arch: std::env::consts::ARCH.to_owned(),
            wsl,
            distro,
            systemd,
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.os, self.arch)?;
        if self.wsl {
            write!(formatter, " WSL")?;
        }
        if let Some(distro) = &self.distro {
            write!(formatter, " {distro}")?;
        }
        if self.systemd {
            write!(formatter, " systemd")?;
        }
        Ok(())
    }
}

/// Mirrors `grep -qi microsoft /proc/sys/kernel/osrelease` in the shell steps.
pub fn is_wsl_release(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

/// The `ID` field of an os-release file, without quotes.
pub fn os_release_id(release: &str) -> Option<String> {
    release
        .lines()
        .find_map(|line| line.strip_prefix("ID="))
        .map(|value| {
            value
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_owned()
        })
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_wsl_kernel_releases() {
        assert!(is_wsl_release("5.15.167.4-microsoft-standard-WSL2\n"));
        assert!(is_wsl_release("4.4.0-19041-Microsoft"));
        assert!(!is_wsl_release("6.8.0-45-generic"));
    }

    #[test]
    fn reads_the_os_release_id() {
        assert_eq!(
            os_release_id("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n").as_deref(),
            Some("ubuntu")
        );
        assert_eq!(os_release_id("ID=\"fedora\"\n").as_deref(), Some("fedora"));
        assert_eq!(os_release_id("ID_LIKE=debian\n"), None);
        assert_eq!(os_release_id("ID=\n"), None);
    }

    #[test]
    fn displays_linux_details() {
        let platform = Platform {
            os: "linux".into(),
            arch: "x86_64".into(),
            wsl: true,
            distro: Some("ubuntu".into()),
            systemd: true,
        };
        assert_eq!(platform.to_string(), "linux/x86_64 WSL ubuntu systemd");
    }
}
