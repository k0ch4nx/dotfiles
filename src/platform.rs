use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub arch: String,
    pub wsl: bool,
    pub distro: Option<String>,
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

pub fn is_wsl_release(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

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
