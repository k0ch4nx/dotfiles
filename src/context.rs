//! State shared by the steps of one run.
//!
//! The shell steps used to pass state through one Bash process (exports and
//! plain variables). Here it lives in [`Context`]; a CI job that runs a single
//! step builds the same state from the environment variables it already sets.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::exec::{Cmd, Runner};
use crate::platform::Platform;

/// A secret value. `Debug` never shows it, and [`crate::exec`] only passes it
/// to children through the environment or stdin.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

/// Credentials produced by 020 (or provided by CI).
#[derive(Clone, Debug, Default)]
pub struct Secrets {
    /// `TF_TOKEN_k0ch4nx_scalr_io`
    pub scalr_token: Option<Secret>,
    /// `NIX_CACHE_PRIVATE_KEY`; dropped after 081 like `unset` did.
    pub nix_cache_private_key: Option<Secret>,
    /// `GH_TOKEN`
    pub github_token: Option<Secret>,
}

pub const SCALR_TOKEN_VAR: &str = "TF_TOKEN_k0ch4nx_scalr_io";
pub const NIX_CACHE_PRIVATE_KEY_VAR: &str = "NIX_CACHE_PRIVATE_KEY";
pub const GITHUB_TOKEN_VAR: &str = "GH_TOKEN";

/// A validated `/nix/store/<hash>-<name>` path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePath(PathBuf);

impl StorePath {
    /// Mirrors `^/nix/store/[0-9a-z]{32}-[^/]+$` from the shell steps.
    pub fn parse(value: &str) -> Result<Self, String> {
        let invalid = || format!("not a Nix store path: {value:?}");
        let name = value.strip_prefix("/nix/store/").ok_or_else(invalid)?;
        let (hash, rest) = name.split_at_checked(32).ok_or_else(invalid)?;
        let valid = hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
            && rest.len() > 1
            && rest.starts_with('-')
            && !rest.contains('/')
            && !rest.contains('\n');
        if valid {
            Ok(Self(PathBuf::from(value)))
        } else {
            Err(invalid())
        }
    }

    /// For tests that need a result outside the real store.
    #[cfg(test)]
    pub fn unchecked(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Outputs of 060, consumed by 070 (`DOTFILES_{SYSTEM,HOME}_RESULT`).
#[derive(Clone, Debug, Default)]
pub struct Results {
    pub system: Option<StorePath>,
    pub home: Option<StorePath>,
}

#[derive(Debug)]
pub struct Context {
    pub dotfiles_dir: PathBuf,
    /// `DOTFILES_HOST`
    pub host: Option<String>,
    /// `DOTFILES_USER`
    pub user: Option<String>,
    pub home: PathBuf,
    pub platform: Platform,
    /// `GITHUB_ACTIONS=true`
    pub ci: bool,
    /// `SKIP_UPDATES=1`
    pub skip_updates: bool,
    pub secrets: Secrets,
    pub results: Results,
    /// `NIX_CACHE_CLOSURE_FILE`
    pub closure_file: Option<PathBuf>,
    /// `NIX_CACHE_DISABLE_FILE` (default `/tmp/dotfiles-disable-r2-cache`)
    pub cache_disable_file: PathBuf,
    /// `/nix/var/nix/profiles/default`, home of the root-run Nix tools.
    pub nix_profile: PathBuf,
    pub runner: Runner,
}

impl Context {
    /// Builds the context from environment variables looked up by `var`.
    pub fn from_vars(
        dotfiles_dir: PathBuf,
        platform: Platform,
        runner: Runner,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let non_empty = |name: &str| var(name).filter(|value| !value.is_empty());
        let secret = |name: &str| non_empty(name).map(Secret::new);
        let result = |name: &str| {
            non_empty(name)
                .map(|value| StorePath::parse(&value))
                .transpose()
        };

        Ok(Self {
            dotfiles_dir,
            host: non_empty("DOTFILES_HOST"),
            user: non_empty("DOTFILES_USER"),
            home: non_empty("HOME")
                .map(PathBuf::from)
                .ok_or("HOME is not set")?,
            platform,
            ci: var("GITHUB_ACTIONS").as_deref() == Some("true"),
            skip_updates: var("SKIP_UPDATES").as_deref() == Some("1"),
            secrets: Secrets {
                scalr_token: secret(SCALR_TOKEN_VAR),
                nix_cache_private_key: secret(NIX_CACHE_PRIVATE_KEY_VAR),
                github_token: secret(GITHUB_TOKEN_VAR),
            },
            results: Results {
                system: result("DOTFILES_SYSTEM_RESULT")?,
                home: result("DOTFILES_HOME_RESULT")?,
            },
            closure_file: non_empty("NIX_CACHE_CLOSURE_FILE").map(PathBuf::from),
            cache_disable_file: non_empty("NIX_CACHE_DISABLE_FILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp/dotfiles-disable-r2-cache")),
            nix_profile: PathBuf::from("/nix/var/nix/profiles/default"),
            runner,
        })
    }

    pub fn from_env(dotfiles_dir: PathBuf, platform: Platform) -> Result<Self, String> {
        Self::from_vars(dotfiles_dir, platform, Runner::from_env(), |name| {
            std::env::var(name).ok()
        })
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Cmd<'_> {
        self.runner.command(program)
    }

    pub fn require_host(&self) -> Result<&str, String> {
        self.host
            .as_deref()
            .ok_or_else(|| "DOTFILES_HOST is not set".to_owned())
    }

    pub fn require_user(&self) -> Result<&str, String> {
        self.user
            .as_deref()
            .ok_or_else(|| "DOTFILES_USER is not set".to_owned())
    }

    pub fn is_darwin(&self) -> bool {
        self.platform.os == "macos"
    }

    pub fn is_linux(&self) -> bool {
        self.platform.os == "linux"
    }

    /// A program from the root Nix profile, e.g. `nix-collect-garbage`.
    pub fn nix_profile_bin(&self, program: &str) -> PathBuf {
        self.nix_profile.join("bin").join(program)
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;
    use crate::testing::TempDir;

    pub fn platform(os: &str) -> Platform {
        Platform {
            os: os.into(),
            arch: if os == "macos" { "aarch64" } else { "x86_64" }.into(),
            wsl: os == "linux",
            distro: (os == "linux").then(|| "ubuntu".into()),
            systemd: os == "linux",
        }
    }

    /// A context whose children see only `temp/bin` and bash on PATH, with
    /// the root Nix profile at `temp/profile`.
    pub fn context(temp: &TempDir, os: &str) -> Context {
        let runner = Runner::new(crate::exec::fake::path(&temp.path().join("bin")), false);
        let home = temp.path().join("home");
        let mut context = Context::from_vars(
            temp.path().join("dotfiles"),
            platform(os),
            runner,
            |name| match name {
                "HOME" => Some(home.display().to_string()),
                "DOTFILES_HOST" => Some("fake-host".into()),
                "DOTFILES_USER" => Some("fake-user".into()),
                _ => None,
            },
        )
        .unwrap();
        context.nix_profile = temp.path().join("profile");
        context.cache_disable_file = temp.path().join("cache-disabled");
        context
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdfghijklmnpqrsvwxyz";

    #[test]
    fn store_paths_are_validated() {
        assert!(StorePath::parse(&format!("/nix/store/{HASH}-darwin-system")).is_ok());
        for invalid in [
            "",
            "/nix/store/",
            &format!("/nix/store/{HASH}"),
            &format!("/nix/store/{HASH}-"),
            &format!("/nix/store/{HASH}-a/b"),
            &format!("/nix/store/{HASH}-a\nb"),
            &format!("/nix/store/{}-a", HASH.to_uppercase()),
            &format!("/tmp/{HASH}-a"),
            "/nix/store/short-a",
        ] {
            assert!(StorePath::parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn secrets_are_redacted_in_debug() {
        let secrets = Secrets {
            scalr_token: Some(Secret::new("hunter2".into())),
            ..Secrets::default()
        };
        assert!(!format!("{secrets:?}").contains("hunter2"));
    }

    #[test]
    fn reads_the_environment_of_the_shell_steps() {
        let vars = |name: &str| -> Option<String> {
            match name {
                "HOME" => Some("/home/u".into()),
                "DOTFILES_HOST" => Some("ubuntu-wsl".into()),
                "GITHUB_ACTIONS" => Some("true".into()),
                "SKIP_UPDATES" => Some("1".into()),
                SCALR_TOKEN_VAR => Some("t".into()),
                GITHUB_TOKEN_VAR => Some("".into()),
                "DOTFILES_SYSTEM_RESULT" => Some(format!("/nix/store/{HASH}-system")),
                "NIX_CACHE_CLOSURE_FILE" => Some("/tmp/closure".into()),
                _ => None,
            }
        };
        let context = Context::from_vars(
            "/dotfiles".into(),
            test_support::platform("linux"),
            Runner::new("", false),
            vars,
        )
        .unwrap();
        assert_eq!(context.host.as_deref(), Some("ubuntu-wsl"));
        assert!(context.user.is_none());
        assert!(context.ci && context.skip_updates);
        assert_eq!(context.secrets.scalr_token.as_ref().unwrap().expose(), "t");
        assert!(context.secrets.github_token.is_none());
        assert!(context.results.system.is_some() && context.results.home.is_none());
        assert_eq!(
            context.closure_file.as_deref(),
            Some(Path::new("/tmp/closure"))
        );
        assert_eq!(
            context.cache_disable_file,
            Path::new("/tmp/dotfiles-disable-r2-cache")
        );
    }

    #[test]
    fn invalid_results_and_missing_home_fail() {
        let bad = |name: &str| -> Option<String> {
            match name {
                "HOME" => Some("/h".into()),
                "DOTFILES_HOME_RESULT" => Some("/tmp/x".into()),
                _ => None,
            }
        };
        let platform = test_support::platform("linux");
        assert!(
            Context::from_vars("/d".into(), platform.clone(), Runner::new("", false), bad).is_err()
        );
        assert!(
            Context::from_vars("/d".into(), platform, Runner::new("", false), |_| None).is_err()
        );
    }
}
