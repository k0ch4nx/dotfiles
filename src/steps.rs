//! The fixed table of bootstrap steps under `scripts/steps/`.
//!
//! Only steps listed here can ever be sourced, so the generated script never
//! contains user-provided text.

use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    pub number: &'static str,
    pub name: &'static str,
    /// Steps whose shell state (exports, variables) this step consumes.
    pub requires: &'static [&'static str],
    /// Commands the step runs unconditionally; checked on PATH right before
    /// the step is sourced, so a missing tool fails with a clear message.
    pub commands: &'static [&'static str],
    /// Whether the step returns early when `SKIP_UPDATES=1`, in which case
    /// its commands are not needed.
    pub skippable: bool,
}

impl Step {
    pub fn file_name(&self) -> String {
        format!("{}-{}.sh", self.number, self.name)
    }

    pub fn label(&self) -> String {
        format!("{} {}", self.number, self.name)
    }
}

const AUTH: &str = "020";
const BUILD: &str = "060";

/// `010-install-nix.sh` is run by `scripts/bootstrap.sh` before this tool
/// exists, so it is not selectable here.
pub const STEPS: &[Step] = &[
    Step {
        number: AUTH,
        name: "prepare-terraform-auth",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "030",
        name: "prepare-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "040",
        name: "update-minecraft",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "050",
        name: "update-flake-lock",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
    },
    Step {
        number: BUILD,
        name: "build-nix-configuration",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "070",
        name: "activate-nix-configuration",
        requires: &[BUILD],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "080",
        name: "push-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "081",
        name: "touch-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "090",
        name: "update-rust",
        requires: &[],
        commands: &["rustup"],
        skippable: true,
    },
    Step {
        number: "100",
        name: "update-neovim-plugins",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
    },
    Step {
        number: "110",
        name: "install-neovim-treesitter-parsers",
        requires: &[],
        commands: &["nvim"],
        skippable: false,
    },
    Step {
        number: "120",
        name: "update-neovim-treesitter-parsers",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
    },
    Step {
        number: "130",
        name: "update-neovim-codediff",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
    },
    Step {
        number: "140",
        name: "update-opencode-plugins",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "150",
        name: "update-macos",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "160",
        name: "update-ubuntu",
        requires: &[],
        commands: &[],
        skippable: false,
    },
    Step {
        number: "170",
        name: "collect-nix-garbage",
        requires: &[],
        commands: &[],
        skippable: false,
    },
];

pub fn find(number: &str) -> Option<&'static Step> {
    STEPS.iter().find(|step| step.number == number)
}

/// Fails when the checkout does not provide a step file this tool expects.
pub fn check_files(dotfiles_dir: &Path) -> Result<(), String> {
    let directory = dotfiles_dir.join("scripts/steps");
    let missing: Vec<String> = STEPS
        .iter()
        .map(Step::file_name)
        .filter(|file| !directory.join(file).is_file())
        .collect();

    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} is missing step files: {}",
            directory.display(),
            missing.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn steps_are_ordered_and_unique() {
        for pair in STEPS.windows(2) {
            assert!(pair[0].number < pair[1].number, "{:?}", pair);
        }
    }

    #[test]
    fn requirements_point_to_earlier_steps() {
        for step in STEPS {
            for required in step.requires {
                let dependency = find(required).expect("known requirement");
                assert!(dependency.number < step.number, "{}", step.label());
            }
        }
    }

    #[test]
    fn command_requirements_are_plain_names() {
        for step in STEPS {
            for command in step.commands {
                assert!(
                    command
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-'),
                    "{command}"
                );
            }
        }
    }

    #[test]
    fn file_names_match_the_repository_layout() {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
        if repository.join("scripts/steps").is_dir() {
            check_files(repository).unwrap();
        }
    }

    #[test]
    fn missing_step_files_fail_closed() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.path().join("scripts/steps")).unwrap();
        let error = check_files(temp.path()).unwrap_err();
        assert!(error.contains("020-prepare-terraform-auth.sh"));
        assert!(error.contains("170-collect-nix-garbage.sh"));
    }
}
