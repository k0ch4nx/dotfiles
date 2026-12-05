//! The fixed table of bootstrap steps, each a Rust function.

mod activate;
mod build;
pub(crate) mod cache_push;
mod cache_touch;
mod flake_lock;
mod gc;
mod neovim;
mod nix_cache;
mod os_update;
pub(crate) mod secrets;
mod tools;

use crate::context::Context;

pub type StepFn = fn(&mut Context) -> Result<(), String>;

pub struct Step {
    pub number: &'static str,
    pub name: &'static str,
    /// Steps whose state (credentials, build results) this step consumes.
    pub requires: &'static [&'static str],
    /// Commands the step runs unconditionally; checked on PATH right before
    /// the step runs, so a missing tool fails with a clear message.
    pub commands: &'static [&'static str],
    /// Whether the step returns early when `SKIP_UPDATES=1`, in which case
    /// its commands are not needed.
    pub skippable: bool,
    pub run: StepFn,
}

impl std::fmt::Debug for Step {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label())
    }
}

impl PartialEq for Step {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

impl Eq for Step {}

impl Step {
    pub fn label(&self) -> String {
        format!("{} {}", self.number, self.name)
    }
}

const AUTH: &str = "020";
const BUILD: &str = "060";

/// Installing Nix (formerly step 010) is done by `scripts/bootstrap.sh`
/// before this tool exists, so it is not selectable here.
pub const STEPS: &[Step] = &[
    Step {
        number: AUTH,
        name: "prepare-terraform-auth",
        requires: &[],
        commands: &[],
        skippable: false,
        run: secrets::run,
    },
    Step {
        number: "030",
        name: "prepare-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
        run: nix_cache::run,
    },
    Step {
        number: "040",
        name: "update-minecraft",
        requires: &[],
        commands: &[],
        skippable: false,
        run: crate::minecraft::run,
    },
    Step {
        number: "050",
        name: "update-flake-lock",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
        run: flake_lock::run,
    },
    Step {
        number: BUILD,
        name: "build-nix-configuration",
        requires: &[],
        commands: &[],
        skippable: false,
        run: build::run,
    },
    Step {
        number: "070",
        name: "activate-nix-configuration",
        requires: &[BUILD],
        commands: &[],
        skippable: false,
        run: activate::run,
    },
    Step {
        number: "080",
        name: "push-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
        run: cache_push::run,
    },
    Step {
        number: "081",
        name: "touch-nix-cache",
        requires: &[AUTH],
        commands: &[],
        skippable: false,
        run: cache_touch::run,
    },
    Step {
        number: "090",
        name: "update-rust",
        requires: &[],
        commands: &["rustup"],
        skippable: true,
        run: tools::update_rust,
    },
    Step {
        number: "100",
        name: "update-neovim-plugins",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
        run: neovim::update_plugins,
    },
    Step {
        number: "110",
        name: "install-neovim-treesitter-parsers",
        requires: &[],
        commands: &["nvim"],
        skippable: false,
        run: neovim::install_treesitter_parsers,
    },
    Step {
        number: "120",
        name: "update-neovim-treesitter-parsers",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
        run: neovim::update_treesitter_parsers,
    },
    Step {
        number: "130",
        name: "update-neovim-codediff",
        requires: &[],
        commands: &["nvim"],
        skippable: true,
        run: neovim::update_codediff,
    },
    Step {
        number: "140",
        name: "update-opencode-plugins",
        requires: &[],
        commands: &[],
        skippable: false,
        run: tools::update_opencode_plugins,
    },
    Step {
        number: "150",
        name: "update-macos",
        requires: &[],
        commands: &[],
        skippable: false,
        run: os_update::update_macos,
    },
    Step {
        number: "160",
        name: "update-ubuntu",
        requires: &[],
        commands: &[],
        skippable: false,
        run: os_update::update_ubuntu,
    },
    Step {
        number: "170",
        name: "collect-nix-garbage",
        requires: &[],
        commands: &[],
        skippable: false,
        run: gc::run,
    },
];

pub fn find(number: &str) -> Option<&'static Step> {
    STEPS.iter().find(|step| step.number == number)
}

/// Runs one step after checking the commands it needs.
pub fn run(context: &mut Context, step: &Step) -> Result<(), String> {
    if !(step.skippable && context.skip_updates) {
        for command in step.commands {
            if context.runner.find(command).is_none() {
                return Err(format!(
                    "step {} requires {command}, which is not on PATH",
                    step.label()
                ));
            }
        }
    }

    (step.run)(context).map_err(|error| format!("step {} failed: {error}", step.label()))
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

    fn noop(_: &mut Context) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn missing_commands_fail_before_the_step_unless_skipped() {
        let temp = TempDir::new();
        let mut context = crate::context::test_support::context(&temp, "macos");
        let step = Step {
            number: "100",
            name: "fake",
            requires: &[],
            commands: &["nvim"],
            skippable: true,
            run: noop,
        };
        assert_eq!(
            run(&mut context, &step).unwrap_err(),
            "step 100 fake requires nvim, which is not on PATH"
        );
        context.skip_updates = true;
        run(&mut context, &step).unwrap();

        crate::exec::fake::program(&temp.path().join("bin"), "nvim", "true");
        context.skip_updates = false;
        run(&mut context, &step).unwrap();
    }
}
