//! 070: activate the configuration built by 060, then make the activated
//! generation's packages visible to the steps that follow in this run.

use std::path::PathBuf;

use crate::context::{Context, StorePath};

const DARWIN_SYSTEM_PROFILE: &str = "/nix/var/nix/profiles/system";

pub fn run(context: &mut Context) -> Result<(), String> {
    let system = context
        .results
        .system
        .clone()
        .ok_or("DOTFILES_SYSTEM_RESULT is not set; run 060 first")?;

    if context.is_darwin() {
        context
            .command("sudo")
            .arg("-H")
            .arg(context.nix_profile_bin("nix-env"))
            .args(["--profile", DARWIN_SYSTEM_PROFILE, "--set"])
            .arg(system.path())
            .status()?;
        context
            .command("sudo")
            .arg(system.path().join("sw/bin/darwin-rebuild"))
            .arg("activate")
            .status()?;
        assert_agenix_env_files_live(context)?;
    } else if context.is_linux() {
        let home = context
            .results
            .home
            .clone()
            .ok_or("DOTFILES_HOME_RESULT is not set; run 060 first")?;
        context
            .command("sudo")
            .arg(system.path().join("bin/register-profile"))
            .status()?;
        context
            .command("sudo")
            .arg(system.path().join("bin/activate"))
            .status()?;
        context.command(home.path().join("activate")).status()?;
    } else {
        return Err(format!("cannot activate on {}", context.platform));
    }

    use_activated_profiles(context, &system)
}

/// Every `secrets/env/*.age` must be live as a symlink to a regular file in
/// `~/.config/zsh/env/` after a Darwin activation.
fn assert_agenix_env_files_live(context: &Context) -> Result<(), String> {
    let directory = context.dotfiles_dir.join("secrets/env");
    let mut names = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries {
            let entry =
                entry.map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
            if let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(".age"))
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();

    for name in names {
        let path = context.home.join(".config/zsh/env").join(&name);
        let is_link = path
            .symlink_metadata()
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false);
        let is_file = path
            .metadata()
            .map(|metadata| metadata.is_file())
            .unwrap_or(false);
        if !is_link || !is_file {
            return Err(format!("agenix environment secret is unavailable: {name}"));
        }
    }
    Ok(())
}

/// Activation does not change this process's PATH, so tools it just
/// installed (nvim, rustup, ...) would stay invisible to later steps. Put
/// the activated generation's own package directories first: the nix-darwin
/// system's per-user profile (home-manager `useUserPackages`) and system
/// packages, or the standalone home-manager generation's `home-path`. No
/// shell init files are read.
fn use_activated_profiles(context: &mut Context, system: &StorePath) -> Result<(), String> {
    let directories: Vec<PathBuf> = if context.is_darwin() {
        let user = context.require_user()?;
        vec![
            system
                .path()
                .join("etc/profiles/per-user")
                .join(user)
                .join("bin"),
            system.path().join("sw/bin"),
        ]
    } else {
        let home = context
            .results
            .home
            .as_ref()
            .ok_or("DOTFILES_HOME_RESULT is not set")?;
        vec![home.path().join("home-path/bin")]
    };

    for directory in &directories {
        if !directory.is_dir() {
            return Err(format!(
                "the activated generation has no {}",
                directory.display()
            ));
        }
    }
    context.runner.prepend_path(&directories)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support;
    use crate::exec::fake;
    use crate::testing::TempDir;

    struct Fixture {
        temp: TempDir,
        context: Context,
    }

    impl Fixture {
        fn new(os: &str) -> Self {
            let temp = TempDir::new();
            let bin = temp.path().join("bin");
            let log = temp.path().join("log");
            fake::logger(&bin, "sudo", &log, 0);
            let mut context = test_support::context(&temp, os);
            let system = temp.path().join("system");
            let home = temp.path().join("home-result");
            for directory in [
                "system/etc/profiles/per-user/fake-user/bin",
                "system/sw/bin",
                "home-result/home-path/bin",
            ] {
                std::fs::create_dir_all(temp.path().join(directory)).unwrap();
            }
            fake::logger(&home, "activate", &log, 0);
            context.results.system = Some(StorePath::unchecked(system));
            context.results.home = Some(StorePath::unchecked(home));
            Self { temp, context }
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.temp.path().join("log"))
                .unwrap_or_default()
                .replace(&self.temp.path().display().to_string(), "T")
        }
    }

    #[test]
    fn darwin_sets_the_profile_activates_and_checks_secrets() {
        let mut fixture = Fixture::new("macos");
        let env = fixture.context.dotfiles_dir.join("secrets/env");
        std::fs::create_dir_all(&env).unwrap();
        std::fs::write(env.join("gh-token.age"), "").unwrap();
        let live = fixture.context.home.join(".config/zsh/env");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(fixture.temp.path().join("decrypted"), "").unwrap();
        std::os::unix::fs::symlink(fixture.temp.path().join("decrypted"), live.join("gh-token"))
            .unwrap();

        run(&mut fixture.context).unwrap();
        assert_eq!(
            fixture.log(),
            "sudo -H T/profile/bin/nix-env --profile /nix/var/nix/profiles/system --set T/system\n\
             sudo T/system/sw/bin/darwin-rebuild activate\n"
        );

        let path = std::env::split_paths(fixture.context.runner.path())
            .take(2)
            .collect::<Vec<_>>();
        assert_eq!(
            path,
            [
                fixture
                    .temp
                    .path()
                    .join("system/etc/profiles/per-user/fake-user/bin"),
                fixture.temp.path().join("system/sw/bin"),
            ]
        );
    }

    #[test]
    fn darwin_fails_when_a_secret_is_not_live() {
        let mut fixture = Fixture::new("macos");
        let env = fixture.context.dotfiles_dir.join("secrets/env");
        std::fs::create_dir_all(&env).unwrap();
        std::fs::write(env.join("gh-token.age"), "").unwrap();
        let live = fixture.context.home.join(".config/zsh/env");
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(live.join("gh-token"), "plain file, not a link").unwrap();
        let error = run(&mut fixture.context).unwrap_err();
        assert_eq!(error, "agenix environment secret is unavailable: gh-token");
    }

    #[test]
    fn linux_activates_system_and_home_and_exposes_home_path() {
        let mut fixture = Fixture::new("linux");
        run(&mut fixture.context).unwrap();
        assert_eq!(
            fixture.log(),
            "sudo T/system/bin/register-profile\nsudo T/system/bin/activate\nactivate\n"
        );
        let first = std::env::split_paths(fixture.context.runner.path())
            .next()
            .unwrap();
        assert_eq!(first, fixture.temp.path().join("home-result/home-path/bin"));
    }

    #[test]
    fn activated_tools_are_found_by_later_commands() {
        let mut fixture = Fixture::new("linux");
        fake::program(
            &fixture.temp.path().join("home-result/home-path/bin"),
            "nvim",
            "echo activated-nvim",
        );
        assert!(fixture.context.runner.find("nvim").is_none());
        run(&mut fixture.context).unwrap();
        assert_eq!(
            fixture.context.command("nvim").output().unwrap(),
            "activated-nvim\n"
        );
    }

    #[test]
    fn fails_closed() {
        let mut fixture = Fixture::new("macos");
        fixture.context.results.system = None;
        assert!(run(&mut fixture.context).is_err());
        assert_eq!(fixture.log(), "");

        let mut fixture = Fixture::new("linux");
        fixture.context.results.home = None;
        assert!(run(&mut fixture.context).is_err());
        assert_eq!(fixture.log(), "");

        let mut fixture = Fixture::new("macos");
        std::fs::remove_dir_all(fixture.temp.path().join("system/sw/bin")).unwrap();
        assert!(run(&mut fixture.context).unwrap_err().contains("has no"));

        let mut fixture = Fixture::new("linux");
        std::fs::remove_dir_all(fixture.temp.path().join("home-result/home-path/bin")).unwrap();
        assert!(run(&mut fixture.context).unwrap_err().contains("has no"));

        let mut fixture = Fixture::new("freebsd");
        assert!(run(&mut fixture.context).is_err());

        let temp = TempDir::new();
        fake::logger(
            &temp.path().join("bin"),
            "sudo",
            &temp.path().join("log"),
            1,
        );
        let mut context = test_support::context(&temp, "macos");
        context.results.system = Some(StorePath::unchecked(temp.path().join("system")));
        assert!(run(&mut context).is_err());
    }
}
