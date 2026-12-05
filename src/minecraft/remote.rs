//! The external programs of the step: `curl`, `nix` and, through
//! `nix run`, `jq` and `packwiz`.
//!
//! Like the shell step, a failed `curl | jq` is not an error by itself: it
//! yields an empty value, which the callers report.
//!
//! Credentials: Nix authenticates to GitHub only through `access-tokens` in
//! `NIX_CONFIG` (it never reads `GH_TOKEN`), so with a GitHub token in the
//! context the `nix` commands get the caller's `NIX_CONFIG`, the features
//! and `access-tokens = github.com=…` (Nix sends it to github.com only).
//! `nix run` hands its own environment to the program it starts, so `jq` and
//! `packwiz` run with `--unset-env-var NIX_CONFIG --unset-env-var GH_TOKEN`,
//! which Nix applies to the program only, after fetching and building it.
//! `curl` only reads public metadata from the Fabric, Quilt, NeoForge and
//! Forge servers without an `Authorization` header, so it gets no token.
//! No child gets `GH_TOKEN` or the [`WITHHELD`] credentials, even inherited.

use std::os::unix::process::ExitStatusExt;
use std::path::Path;

use crate::context::{
    GITHUB_TOKEN_VAR, NIX_CACHE_PRIVATE_KEY_VAR, SCALR_TOKEN_VAR, Secret, Secrets,
};
use crate::exec::{Cmd, NIX_FEATURES, Runner};

/// The lookups the generated `loaders.nix`/`installers.nix` need.
pub trait Remote {
    fn latest_loader_version(
        &self,
        loader: &str,
        minecraft_version: &str,
    ) -> Result<String, String>;
    fn installer_version(&self, loader: &str, loader_version: &str) -> Result<String, String>;
    fn installer_hash(&self, url: &str) -> Result<String, String>;
}

const NIXPKGS_REV_EXPR: &str = "
            let
                lock = builtins.fromJSON (builtins.readFile ./flake.lock);
                root = lock.nodes.${lock.root};
            in
            lock.nodes.${root.inputs.nixpkgs}.locked.rev
        ";

/// `$(...)`: stdout without trailing newlines, empty when the program could
/// not be started.
fn text(command: Cmd<'_>) -> String {
    match command.read() {
        Ok((_, stdout)) => stdout.trim_end_matches('\n').to_owned(),
        Err(_) => String::new(),
    }
}

fn usable(value: &str) -> bool {
    !value.is_empty() && value != "null"
}

pub struct Tools {
    runner: Runner,
    nixpkgs_rev: String,
    /// `NIX_CONFIG` for the `nix` commands when there is a GitHub token.
    nix_config: Option<Secret>,
}

/// Credentials no command of this step needs. They are removed from every
/// child even when the bootstrap inherited them (least privilege).
pub const WITHHELD: [&str; 4] = [
    SCALR_TOKEN_VAR,
    NIX_CACHE_PRIVATE_KEY_VAR,
    "NIX_CACHE_PRIVATE_KEY_FILE",
    GITHUB_TOKEN_VAR,
];

/// GitHub tokens are ASCII letters, digits and `_`; anything else could add
/// directives to the line-based `NIX_CONFIG`.
fn valid_github_token(token: &str) -> bool {
    (1..=255).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// The caller's `NIX_CONFIG`, the features and the access token; `None`
/// without a usable token (the runner then gives Nix its default). The
/// original step fetched without authentication, so a malformed token only
/// warns (without the value) instead of failing the update.
fn nix_config(caller: Option<String>, token: Option<&Secret>) -> Option<Secret> {
    let token = token?;
    if !valid_github_token(token.expose()) {
        eprintln!(
            "warning: the GitHub token has an invalid format; fetching from GitHub without it"
        );
        return None;
    }
    let mut config = caller.unwrap_or_default();
    if !config.is_empty() {
        config.push('\n');
    }
    config.push_str(NIX_FEATURES);
    config.push_str("\naccess-tokens = github.com=");
    config.push_str(token.expose());
    Some(Secret::new(config))
}

impl Tools {
    /// Commands are not traced (the script runs with `set +x`). See the
    /// module documentation for the credentials each command gets.
    pub fn new(runner: &Runner, secrets: &Secrets, caller_nix_config: Option<String>) -> Self {
        Self {
            runner: Runner::new(runner.path(), false),
            nixpkgs_rev: String::new(),
            nix_config: nix_config(caller_nix_config, secrets.github_token.as_ref()),
        }
    }

    fn command(&self, program: &str) -> Cmd<'_> {
        let command = WITHHELD
            .iter()
            .fold(self.runner.command(program), |command, name| {
                command.env_remove(name)
            });
        match (&self.nix_config, program) {
            (Some(config), "nix") => command.secret_env("NIX_CONFIG", config),
            _ => command,
        }
    }

    /// Pins `nix run` to the nixpkgs revision of `flake.lock` in `repository`.
    pub fn resolve_nixpkgs_rev(&mut self, repository: &Path, ci: bool) -> Result<(), String> {
        let rev = match self
            .command("nix")
            .args(["eval", "--impure", "--raw", "--expr", NIXPKGS_REV_EXPR])
            .current_dir(repository)
            .stderr_null()
            .read()
        {
            Ok((true, stdout)) => stdout.trim_end_matches('\n').to_owned(),
            _ => String::new(),
        };

        if rev.is_empty() {
            if ci {
                return Err("Could not resolve the nixpkgs revision from flake.lock".to_owned());
            }
            eprintln!(
                "warning: could not resolve the nixpkgs revision from flake.lock; using the nixpkgs registry"
            );
        }
        self.nixpkgs_rev = rev;
        Ok(())
    }

    fn nixpkgs_run(&self, package: &str) -> Cmd<'_> {
        let installable = if self.nixpkgs_rev.is_empty() {
            format!("nixpkgs#{package}")
        } else {
            format!("github:NixOS/nixpkgs/{}#{package}", self.nixpkgs_rev)
        };
        self.command("nix")
            .args([
                "run",
                "--unset-env-var",
                "NIX_CONFIG",
                "--unset-env-var",
                GITHUB_TOKEN_VAR,
            ])
            .arg(installable)
            .arg("--")
    }

    /// `curl … url | nixpkgs_run jq args…`
    fn fetch(&self, url: &str, jq: &[&str]) -> String {
        let json = text_raw(self.command("curl").args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            url,
        ]));
        text(self.nixpkgs_run("jq").args(jq).stdin_bytes(json))
    }

    fn latest_installer(&self, loader: &str, url: &str) -> Result<String, String> {
        let filter = if loader == "fabric" {
            "[.[] | select(.stable)][0].version"
        } else {
            ".[0].version"
        };
        let version = self.fetch(url, &["--raw-output", filter]);
        if usable(&version) {
            Ok(version)
        } else {
            Err(format!(
                "Could not determine the latest {loader} installer version"
            ))
        }
    }

    fn latest_neoforge_installer(&self, minecraft_version: &str) -> Result<String, String> {
        let prefix = neoforge_prefix(minecraft_version)?;
        let version = self.fetch(
            "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
            &[
                "--arg",
                "prefix",
                &prefix,
                "--raw-output",
                "[.versions[] | select(startswith($prefix))] | last",
            ],
        );
        if usable(&version) {
            Ok(version)
        } else {
            Err("Could not determine the latest neoforge installer version".to_owned())
        }
    }

    fn latest_forge_installer(&self, minecraft_version: &str) -> Result<String, String> {
        let version = self.fetch(
            "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
            &[
                "--arg",
                "key",
                &format!("{minecraft_version}-latest"),
                "--raw-output",
                ".promos[$key]",
            ],
        );
        if usable(&version) {
            Ok(version)
        } else {
            Err("Could not determine the latest forge installer version".to_owned())
        }
    }

    /// `nixpkgs_run packwiz args…` in `pack`, printing its combined output.
    pub fn packwiz(&self, pack: &Path, args: &[&std::ffi::OsStr]) -> Result<(), String> {
        let joined = args
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        let failed = |code: i32| format!("packwiz {joined} failed with exit status {code}");

        let output = match self
            .nixpkgs_run("packwiz")
            .args(args)
            .current_dir(pack)
            .capture()
        {
            Ok(output) => output,
            Err(error) => {
                eprintln!("{error}");
                return Err(failed(127));
            }
        };
        let mut combined = output.stdout_text();
        combined.push_str(&output.stderr_text());
        let combined = combined.trim_end_matches('\n');
        if !combined.is_empty() {
            println!("{combined}");
        }
        if output.success() {
            Ok(())
        } else {
            let code = output
                .status
                .code()
                .unwrap_or_else(|| 128 + output.status.signal().unwrap_or(0));
            Err(failed(code))
        }
    }
}

/// Like [`text`] but keeps the bytes as they are (the `curl` side of a pipe).
fn text_raw(command: Cmd<'_>) -> String {
    match command.read() {
        Ok((_, stdout)) => stdout,
        Err(_) => String::new(),
    }
}

impl Remote for Tools {
    fn latest_loader_version(
        &self,
        loader: &str,
        minecraft_version: &str,
    ) -> Result<String, String> {
        let nested = |result: Result<String, String>| {
            result.unwrap_or_else(|message| {
                eprintln!("{message}");
                String::new()
            })
        };
        let version = match loader {
            "fabric" => self.fetch(
                &format!("https://meta.fabricmc.net/v2/versions/loader/{minecraft_version}"),
                &[
                    "--raw-output",
                    "([.[] | select(.loader.stable)][0] // .[0]).loader.version",
                ],
            ),
            "quilt" => self.fetch(
                &format!("https://meta.quiltmc.org/v3/versions/loader/{minecraft_version}"),
                &["--raw-output", ".[0].loader.version"],
            ),
            "neoforge" => nested(self.latest_neoforge_installer(minecraft_version)),
            "forge" => nested(self.latest_forge_installer(minecraft_version)),
            _ => return Err(format!("Unsupported loader: {loader}")),
        };
        if usable(&version) {
            Ok(version)
        } else {
            Err(format!(
                "Could not determine the latest {loader} loader version for {minecraft_version}"
            ))
        }
    }

    fn installer_version(&self, loader: &str, loader_version: &str) -> Result<String, String> {
        match loader {
            "fabric" => {
                self.latest_installer(loader, "https://meta.fabricmc.net/v2/versions/installer")
            }
            "quilt" => {
                self.latest_installer(loader, "https://meta.quiltmc.org/v3/versions/installer")
            }
            "neoforge" | "forge" => Ok(loader_version.to_owned()),
            _ => Err(format!("Unsupported loader: {loader}")),
        }
    }

    fn installer_hash(&self, url: &str) -> Result<String, String> {
        let json = text_raw(self.command("nix").args([
            "store",
            "prefetch-file",
            "--json",
            "--hash-type",
            "sha256",
            url,
        ]));
        let hash = text(
            self.nixpkgs_run("jq")
                .args(["--raw-output", ".hash"])
                .stdin_bytes(json),
        );
        if usable(&hash) {
            Ok(hash)
        } else {
            Err(format!("Could not fetch the installer hash for {url}"))
        }
    }
}

/// The NeoForge version prefix for a Minecraft version (`1.21.1` → `21.1.`).
pub fn neoforge_prefix(minecraft_version: &str) -> Result<String, String> {
    let numbers: Vec<&str> = minecraft_version.split('.').collect();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if numbers.iter().all(|part| digits(part)) {
        match numbers.as_slice() {
            ["1", a, b] => return Ok(format!("{a}.{b}.")),
            ["1", a] => return Ok(format!("{a}.0.")),
            [a, b] => return Ok(format!("{a}.{b}.")),
            _ => {}
        }
    }
    Err(format!(
        "Unsupported Minecraft version for neoforge: {minecraft_version}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nix_gets_the_access_token_redacted() {
        let secrets = Secrets {
            scalr_token: Some(Secret::new("tf_fake".into())),
            nix_cache_private_key: Some(Secret::new("key_fake".into())),
            github_token: Some(Secret::new("ghp_fake".into())),
        };
        let tools = Tools::new(&Runner::new("", true), &secrets, Some("x = y".into()));
        assert_eq!(
            tools.nix_config.as_ref().unwrap().expose(),
            format!("x = y\n{NIX_FEATURES}\naccess-tokens = github.com=ghp_fake")
        );
        assert_eq!(tools.command("curl").arg("u").display(), "curl u");
        let display = tools.nixpkgs_run("jq").arg(".").display();
        assert_eq!(
            display,
            "NIX_CONFIG=<redacted> nix run --unset-env-var NIX_CONFIG --unset-env-var GH_TOKEN nixpkgs#jq -- ."
        );
        for secret in ["ghp_fake", "tf_fake", "key_fake"] {
            assert!(!display.contains(secret));
        }

        let tools = Tools::new(&Runner::new("", true), &Secrets::default(), None);
        assert_eq!(tools.command("nix").display(), "nix");
    }

    #[test]
    fn malformed_tokens_are_not_used() {
        for token in [
            "",
            "ghp_x\nsubstituters = evil",
            "ghp x",
            "ghp_x#",
            "a=b",
            "ghp_\u{7f}",
        ] {
            assert!(nix_config(None, Some(&Secret::new(token.into()))).is_none());
        }
        assert!(nix_config(None, Some(&Secret::new("github_pat_1A_b".into()))).is_some());
    }

    #[test]
    fn neoforge_prefixes() {
        assert_eq!(neoforge_prefix("1.21.1").unwrap(), "21.1.");
        assert_eq!(neoforge_prefix("1.21").unwrap(), "21.0.");
        assert_eq!(neoforge_prefix("26.3").unwrap(), "26.3.");
        for invalid in ["1.21.1.1", "26", "1.x", "a.b", "", "1..2", "2.1.3"] {
            assert!(neoforge_prefix(invalid).is_err(), "{invalid}");
        }
    }
}
