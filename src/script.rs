//! Runs the selected steps the way `scripts/bootstrap.sh` always has: every
//! step is sourced into one Bash process, so exports and shell variables set
//! by earlier steps (020 → 030/050/080/081, 060 → 070) reach later ones.

use std::process::Command;

use crate::plan::Plan;
use crate::steps::Step;

const ACTIVATE: &str = "070";

/// Builds the Bash program. It contains only fixed text and step file names
/// from the built-in table; host, user and directory travel in the
/// environment.
pub fn generate(steps: &[&Step]) -> String {
    let mut script = String::from(PRELUDE);
    script.push_str("\nfunction main() {\n");
    for step in steps {
        if !step.commands.is_empty() {
            script.push_str(&format!(
                "    bootstrap_require_commands {} {} {}\n",
                step.file_name(),
                step.skippable,
                step.commands.join(" ")
            ));
        }
        script.push_str(&format!(
            "    source \"${{DOTFILES_DIR}}/scripts/steps/{}\"\n",
            step.file_name()
        ));
        if step.number == ACTIVATE {
            script.push_str("    bootstrap_use_activated_profiles\n");
        }
    }
    script.push_str("}\n\nmain\n");
    script
}

const PRELUDE: &str = r#"set -xeuo pipefail

function bootstrap_require_commands() {
    local step="$1"
    local skippable="$2"
    shift 2

    if [[ "${skippable}" == 'true' && "${SKIP_UPDATES:-}" == '1' ]]; then
        return 0
    fi

    local command
    for command in "$@"; do
        if ! command -v "${command}" >/dev/null 2>&1; then
            printf 'bootstrap: step %s requires %s, which is not on PATH\n' "${step}" "${command}" >&2
            return 1
        fi
    done
}

# Activation does not change this process's PATH, so tools it just installed
# (nvim, rustup, ...) would stay invisible to later steps. Put the activated
# generation's own package directories first: the nix-darwin system's
# per-user profile (home-manager useUserPackages) and system packages, or the
# standalone home-manager generation's home-path. 070 has already validated
# both results as Nix store paths. No shell init files are sourced.
function bootstrap_use_activated_profiles() {
    local -a directories
    case "$(uname -s)" in
    Darwin)
        directories=(
            "${DOTFILES_SYSTEM_RESULT}/etc/profiles/per-user/${DOTFILES_USER}/bin"
            "${DOTFILES_SYSTEM_RESULT}/sw/bin"
        )
        ;;
    Linux)
        directories=("${DOTFILES_HOME_RESULT}/home-path/bin")
        ;;
    *)
        printf 'bootstrap: the activated generation has no known profile on %s\n' "$(uname -s)" >&2
        return 1
        ;;
    esac

    local directory
    for directory in "${directories[@]}"; do
        if [[ ! -d "${directory}" ]]; then
            printf 'bootstrap: the activated generation has no %s\n' "${directory}" >&2
            return 1
        fi
    done

    PATH="$(
        IFS=:
        printf '%s' "${directories[*]}"
    ):${PATH}"
    export PATH
}
"#;

/// `bash` is resolved from `PATH`, like the shell entry that runs this tool.
pub fn command(plan: &Plan) -> Command {
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(generate(&plan.steps))
        .arg("bootstrap")
        .env("DOTFILES_DIR", &plan.dotfiles_dir)
        .env("DOTFILES_HOST", &plan.host)
        .env("DOTFILES_USER", &plan.user);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::select_steps;
    use crate::testing::TempDir;

    const GUARD: &str =
        "[[ \"${BASH_SOURCE[0]}\" == \"$0\" && \"${GITHUB_ACTIONS:-}\" != 'true' ]] && exit 1\n";

    #[test]
    fn sources_selected_steps_in_one_function() {
        let script = generate(&select_steps("060 020 070 110").unwrap());
        let body = script.strip_prefix(PRELUDE).unwrap();
        assert_eq!(
            body,
            "\nfunction main() {\n\
             \x20   source \"${DOTFILES_DIR}/scripts/steps/020-prepare-terraform-auth.sh\"\n\
             \x20   source \"${DOTFILES_DIR}/scripts/steps/060-build-nix-configuration.sh\"\n\
             \x20   source \"${DOTFILES_DIR}/scripts/steps/070-activate-nix-configuration.sh\"\n\
             \x20   bootstrap_use_activated_profiles\n\
             \x20   bootstrap_require_commands 110-install-neovim-treesitter-parsers.sh false nvim\n\
             \x20   source \"${DOTFILES_DIR}/scripts/steps/110-install-neovim-treesitter-parsers.sh\"\n\
             }\n\nmain\n"
        );
    }

    fn run_capability_fixture(selection: &str, skip_updates: bool) -> (bool, String, String) {
        let temp = TempDir::new();
        let dir = temp.path();
        std::fs::create_dir_all(dir.join("scripts/steps")).unwrap();
        let steps = select_steps(selection).unwrap();
        for step in &steps {
            write_step(
                dir,
                &step.file_name(),
                &format!(
                    "printf '%s\\n' {} >>\"${{DOTFILES_DIR}}/log\"\n",
                    step.number
                ),
            );
        }
        let plan = Plan {
            dotfiles_dir: dir.to_path_buf(),
            host: "fake-host".into(),
            user: "fake-user".into(),
            steps,
        };
        let mut command = command(&plan);
        // Only bash itself is reachable: nvim and rustup are not.
        let bash = std::process::Command::new("bash")
            .args(["-c", "command -v bash"])
            .output()
            .unwrap();
        let bash = String::from_utf8(bash.stdout).unwrap();
        let bash_dir = std::path::Path::new(bash.trim())
            .parent()
            .unwrap()
            .to_path_buf();
        command
            .env_remove("GITHUB_ACTIONS")
            .env("PATH", bash_dir)
            .env("SKIP_UPDATES", if skip_updates { "1" } else { "" });
        let output = command.output().unwrap();
        let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
        (
            output.status.success(),
            log,
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    #[test]
    fn missing_commands_stop_before_the_step() {
        let (success, log, stderr) = run_capability_fixture("060 110", false);
        assert!(!success);
        assert_eq!(log, "060\n");
        assert!(stderr.contains(
            "bootstrap: step 110-install-neovim-treesitter-parsers.sh requires nvim, which is not on PATH"
        ));
    }

    #[test]
    fn skip_updates_waives_commands_of_skippable_steps_only() {
        let (success, log, _) = run_capability_fixture("090 100 120 130", true);
        assert!(success);
        assert_eq!(log, "090\n100\n120\n130\n");

        let (success, log, _) = run_capability_fixture("110", true);
        assert!(!success);
        assert_eq!(log, "");
    }

    fn write_step(dir: &std::path::Path, step: &str, body: &str) {
        let path = dir.join("scripts/steps").join(step);
        std::fs::write(
            path,
            format!("#!/usr/bin/env bash\nset -euo pipefail\n{GUARD}{body}"),
        )
        .unwrap();
    }

    fn fixture(fail_at_060: bool) -> (TempDir, Plan) {
        let temp = TempDir::new();
        let dir = temp.path();
        std::fs::create_dir_all(dir.join("scripts/steps")).unwrap();

        write_step(
            dir,
            "020-prepare-terraform-auth.sh",
            "main() { FAKE_TOKEN=token; export FAKE_TOKEN; FAKE_KEY=key; }\nmain\n",
        );
        write_step(
            dir,
            "030-prepare-nix-cache.sh",
            "main() ( [[ \"${FAKE_TOKEN}\" == token ]]; printf '030 %s\\n' \"${FAKE_TOKEN}\" >>\"${DOTFILES_DIR}/log\"; )\nmain\n",
        );
        let build = if fail_at_060 {
            "main() { return 1; }\nmain\n"
        } else {
            "main() { export DOTFILES_SYSTEM_RESULT=\"${DOTFILES_DIR}/system\" DOTFILES_HOME_RESULT=\"${DOTFILES_DIR}/home\"; }\nmain\n"
        };
        write_step(dir, "060-build-nix-configuration.sh", build);
        write_step(
            dir,
            "070-activate-nix-configuration.sh",
            "main() ( printf '070 %s %s %s %s\\n' \"${DOTFILES_SYSTEM_RESULT}\" \"${FAKE_KEY}\" \"${DOTFILES_HOST}\" \"${DOTFILES_USER}\" >>\"${DOTFILES_DIR}/log\"; )\nmain\n",
        );

        for profile in [
            "system/etc/profiles/per-user/fake-user/bin",
            "system/sw/bin",
            "home/home-path/bin",
        ] {
            std::fs::create_dir_all(dir.join(profile)).unwrap();
        }

        let plan = Plan {
            dotfiles_dir: dir.to_path_buf(),
            host: "fake-host".into(),
            user: "fake-user".into(),
            steps: select_steps("020 030 060 070").unwrap(),
        };
        (temp, plan)
    }

    #[test]
    fn shell_state_flows_between_sourced_steps() {
        let (temp, plan) = fixture(false);
        let output = command(&plan)
            .env_remove("GITHUB_ACTIONS")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("log")).unwrap(),
            format!(
                "030 token\n070 {}/system key fake-host fake-user\n",
                temp.path().display()
            )
        );
    }

    #[test]
    fn a_failing_step_stops_the_run() {
        let (temp, plan) = fixture(true);
        let output = command(&plan)
            .env_remove("GITHUB_ACTIONS")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            std::fs::read_to_string(temp.path().join("log")).unwrap(),
            "030 token\n"
        );
    }

    fn bash_path() -> String {
        let output = std::process::Command::new("bash")
            .args(["-c", "command -v bash"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn write_executable(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!{}\n{body}", bash_path())).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Runs fake 060 → 070 → 110 where 070 "installs" nvim only inside the
    /// activated generation, with a PATH that has neither nvim nor uname.
    fn run_activation_fixture(system: &str, nvim_in: Option<&str>) -> (bool, String, String) {
        let temp = TempDir::new();
        let dir = temp.path();
        std::fs::create_dir_all(dir.join("scripts/steps")).unwrap();

        write_step(
            dir,
            "060-build-nix-configuration.sh",
            "main() { export DOTFILES_SYSTEM_RESULT=\"${DOTFILES_DIR}/system\" DOTFILES_HOME_RESULT=\"${DOTFILES_DIR}/home\"; }\nmain\n",
        );
        write_step(
            dir,
            "070-activate-nix-configuration.sh",
            "main() { :; }\nmain\n",
        );
        write_step(
            dir,
            "110-install-neovim-treesitter-parsers.sh",
            "main() { nvim >>\"${DOTFILES_DIR}/log\"; }\nmain\n",
        );

        for profile in [
            "system/etc/profiles/per-user/fake-user/bin",
            "system/sw/bin",
            "home/home-path/bin",
        ] {
            std::fs::create_dir_all(dir.join(profile)).unwrap();
        }
        if let Some(profile) = nvim_in {
            write_executable(
                &dir.join(profile).join("nvim"),
                &format!("echo nvim-from-{profile}\n"),
            );
        }
        write_executable(&dir.join("fakebin/uname"), &format!("echo {system}\n"));

        let bash = bash_path();
        let bash_dir = std::path::Path::new(&bash)
            .parent()
            .unwrap()
            .display()
            .to_string();
        let plan = Plan {
            dotfiles_dir: dir.to_path_buf(),
            host: "fake-host".into(),
            user: "fake-user".into(),
            steps: select_steps("060 070 110").unwrap(),
        };
        let output = command(&plan)
            .env_remove("GITHUB_ACTIONS")
            .env(
                "PATH",
                format!("{}:{bash_dir}", dir.join("fakebin").display()),
            )
            .output()
            .unwrap();
        (
            output.status.success(),
            std::fs::read_to_string(dir.join("log")).unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    #[test]
    fn darwin_activation_exposes_the_per_user_profile() {
        let profile = "system/etc/profiles/per-user/fake-user/bin";
        let (success, log, stderr) = run_activation_fixture("Darwin", Some(profile));
        assert!(success, "{stderr}");
        assert_eq!(log, format!("nvim-from-{profile}\n"));
    }

    #[test]
    fn darwin_activation_exposes_system_packages() {
        let (success, log, stderr) = run_activation_fixture("Darwin", Some("system/sw/bin"));
        assert!(success, "{stderr}");
        assert_eq!(log, "nvim-from-system/sw/bin\n");
    }

    #[test]
    fn linux_activation_exposes_home_path() {
        let (success, log, stderr) = run_activation_fixture("Linux", Some("home/home-path/bin"));
        assert!(success, "{stderr}");
        assert_eq!(log, "nvim-from-home/home-path/bin\n");

        // The nix-darwin profile is not used on Linux.
        let (success, _, stderr) =
            run_activation_fixture("Linux", Some("system/etc/profiles/per-user/fake-user/bin"));
        assert!(!success);
        assert!(
            stderr.contains("requires nvim, which is not on PATH"),
            "{stderr}"
        );
    }

    #[test]
    fn missing_activated_profiles_fail_closed() {
        let temp_check = |system: &str, remove: &str| {
            let temp = TempDir::new();
            let dir = temp.path();
            std::fs::create_dir_all(dir.join("scripts/steps")).unwrap();
            write_step(
                dir,
                "060-build-nix-configuration.sh",
                "main() { export DOTFILES_SYSTEM_RESULT=\"${DOTFILES_DIR}/system\" DOTFILES_HOME_RESULT=\"${DOTFILES_DIR}/home\"; }\nmain\n",
            );
            write_step(
                dir,
                "070-activate-nix-configuration.sh",
                "main() { :; }\nmain\n",
            );
            for profile in [
                "system/etc/profiles/per-user/fake-user/bin",
                "system/sw/bin",
                "home/home-path/bin",
            ] {
                if profile != remove {
                    std::fs::create_dir_all(dir.join(profile)).unwrap();
                }
            }
            write_executable(&dir.join("fakebin/uname"), &format!("echo {system}\n"));
            let bash = bash_path();
            let bash_dir = std::path::Path::new(&bash)
                .parent()
                .unwrap()
                .display()
                .to_string();
            let plan = Plan {
                dotfiles_dir: dir.to_path_buf(),
                host: "fake-host".into(),
                user: "fake-user".into(),
                steps: select_steps("060 070").unwrap(),
            };
            let output = command(&plan)
                .env_remove("GITHUB_ACTIONS")
                .env(
                    "PATH",
                    format!("{}:{bash_dir}", dir.join("fakebin").display()),
                )
                .output()
                .unwrap();
            assert!(!output.status.success(), "{system} without {remove}");
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("bootstrap: the activated generation has no")
            );
        };
        temp_check("Darwin", "system/etc/profiles/per-user/fake-user/bin");
        temp_check("Darwin", "system/sw/bin");
        temp_check("Linux", "home/home-path/bin");
        temp_check("FreeBSD", "");
    }
}
