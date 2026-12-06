use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use secrecy::{ExposeSecret, SecretString};

use crate::exec::{Cmd, Runner};
use crate::platform::Platform;

#[derive(Clone)]
pub struct Secret(SecretString);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(SecretString::from(value))
    }

    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Secrets {
    pub scalr_token: Option<Secret>,
    pub nix_cache_private_key: Option<Secret>,
    pub github_token: Option<Secret>,
}

pub const SCALR_TOKEN_VAR: &str = "TF_TOKEN_k0ch4nx_scalr_io";
pub const NIX_CACHE_PRIVATE_KEY_VAR: &str = "NIX_CACHE_PRIVATE_KEY";
pub const GITHUB_TOKEN_VAR: &str = "GH_TOKEN";

pub const WITHHELD: [&str; 4] = [
    SCALR_TOKEN_VAR,
    NIX_CACHE_PRIVATE_KEY_VAR,
    "NIX_CACHE_PRIVATE_KEY_FILE",
    GITHUB_TOKEN_VAR,
];

pub fn valid_github_token(token: &str) -> bool {
    (1..=255).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePath(PathBuf);

impl StorePath {
    pub fn parse(value: &str) -> Result<Self> {
        let invalid = || anyhow!("not a Nix store path: {value:?}");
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

    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub system: Option<StorePath>,
    pub home: Option<StorePath>,
}

#[derive(Debug)]
pub struct Context {
    pub dotfiles_dir: PathBuf,
    pub host: Option<String>,
    pub user: Option<String>,
    pub home: PathBuf,
    pub platform: Platform,
    pub ci: bool,
    pub skip_updates: bool,
    pub secrets: Secrets,
    pub results: Results,
    pub closure_file: Option<PathBuf>,
    pub cache_disable_file: PathBuf,
    pub nix_profile: PathBuf,
    pub runner: Runner,
}

impl Context {
    pub fn from_vars(
        dotfiles_dir: PathBuf,
        platform: Platform,
        runner: Runner,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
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
                .context("HOME is not set")?,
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

    pub fn from_env(dotfiles_dir: PathBuf, platform: Platform) -> Result<Self> {
        Self::from_vars(dotfiles_dir, platform, Runner::from_env(), |name| {
            std::env::var(name).ok()
        })
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Cmd<'_> {
        self.runner.command(program)
    }

    pub fn require_host(&self) -> Result<&str> {
        self.host.as_deref().context("DOTFILES_HOST is not set")
    }

    pub fn require_user(&self) -> Result<&str> {
        self.user.as_deref().context("DOTFILES_USER is not set")
    }

    pub fn is_darwin(&self) -> bool {
        self.platform.os == "macos"
    }

    pub fn is_linux(&self) -> bool {
        self.platform.os == "linux"
    }

    pub fn nix_profile_bin(&self, program: &str) -> PathBuf {
        self.nix_profile.join("bin").join(program)
    }
}
