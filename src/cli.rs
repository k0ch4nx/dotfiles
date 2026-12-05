use std::path::PathBuf;

use clap::builder::NonEmptyStringValueParser;
use clap::{Parser, Subcommand};

const ABOUT: &str = "\
Select a host, user and steps, then run the selected steps in order in this
process. Missing choices are asked on the terminal.";

const STEP_ABOUT: &str = "\
Run one step (number or name) without selection or dependency checks, taking
its inputs from the environment variables the shell steps used (DOTFILES_DIR,
DOTFILES_HOST, DOTFILES_USER, DOTFILES_*_RESULT, NIX_CACHE_CLOSURE_FILE,
credentials, GITHUB_ACTIONS, SKIP_UPDATES). It only runs when
GITHUB_ACTIONS=true.";

#[derive(Debug, Parser)]
#[command(
    name = "bootstrap",
    about = ABOUT,
    args_conflicts_with_subcommands = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(flatten)]
    args: Args,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(about = STEP_ABOUT)]
    Step {
        #[arg(value_name = "STEP")]
        step: String,
        #[arg(long, value_name = "DIR", value_parser = non_empty_path, help = "dotfiles checkout (default: $DOTFILES_DIR)")]
        dotfiles_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Default, PartialEq, Eq, clap::Args)]
pub struct Args {
    #[arg(long, value_name = "DIR", value_parser = non_empty_path, help = "dotfiles checkout (default: $DOTFILES_DIR)")]
    pub dotfiles_dir: Option<PathBuf>,
    #[arg(long, value_name = "HOST", value_parser = NonEmptyStringValueParser::new(), help = "host under nix/hosts/")]
    pub host: Option<String>,
    #[arg(long, value_name = "USER", value_parser = NonEmptyStringValueParser::new(), help = "user under nix/hosts/HOST/users/ (must be the current user)")]
    pub user: Option<String>,
    #[arg(long, value_name = "SELECTION", value_parser = NonEmptyStringValueParser::new(), help = "`all`, step numbers, names or ranges such as 060-070")]
    pub steps: Option<String>,
    #[arg(
        long,
        help = "never prompt for these choices; use defaults only when unambiguous (the steps themselves may still ask for sudo passwords, YubiKey PIN/touch and similar input)"
    )]
    pub non_interactive: bool,
    #[arg(short, long, help = "skip the final confirmation")]
    pub yes: bool,
    #[arg(
        long,
        help = "print the plan without running any step (scripts/bootstrap.sh may already have installed Nix, cloned the checkout and built this tool)"
    )]
    pub dry_run: bool,
    #[arg(long, help = "list hosts and steps, then exit")]
    pub list: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Select(Args),
    Step {
        step: String,
        dotfiles_dir: Option<PathBuf>,
    },
}

fn non_empty_path(value: &str) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err("requires a non-empty value".to_owned());
    }
    Ok(PathBuf::from(value))
}

pub fn parse_invocation<I, T>(arguments: I) -> Result<Invocation, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let cli = Cli::try_parse_from(arguments)?;
    Ok(match cli.command {
        Some(Command::Step { step, dotfiles_dir }) => Invocation::Step { step, dotfiles_dir },
        None => Invocation::Select(cli.args),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    fn invocation(arguments: &[&str]) -> Result<Invocation, clap::Error> {
        parse_invocation(std::iter::once("bootstrap").chain(arguments.iter().copied()))
    }

    fn parse_strs(arguments: &[&str]) -> Result<Args, clap::Error> {
        match invocation(arguments)? {
            Invocation::Select(args) => Ok(args),
            other => panic!("unexpected invocation: {other:?}"),
        }
    }

    #[test]
    fn command_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_every_option() {
        let args = parse_strs(&[
            "--dotfiles-dir",
            "/dotfiles",
            "--host=macbook-pro",
            "--user",
            "k0ch4nx",
            "--steps=060-070",
            "--non-interactive",
            "-y",
            "--dry-run",
            "--list",
        ])
        .unwrap();
        assert_eq!(
            args,
            Args {
                dotfiles_dir: Some("/dotfiles".into()),
                host: Some("macbook-pro".into()),
                user: Some("k0ch4nx".into()),
                steps: Some("060-070".into()),
                non_interactive: true,
                yes: true,
                dry_run: true,
                list: true,
            }
        );
    }

    #[test]
    fn no_arguments_select_defaults() {
        assert_eq!(parse_strs(&[]).unwrap(), Args::default());
    }

    #[test]
    fn steps_value_may_contain_spaces() {
        let args = parse_strs(&["--steps", "020 030"]).unwrap();
        assert_eq!(args.steps.as_deref(), Some("020 030"));
    }

    #[test]
    fn help_is_displayed() {
        for arguments in [
            &["-h"][..],
            &["--help"],
            &["--host", "x", "--help"],
            &["step", "--help"],
            &["step", "060", "-h"],
        ] {
            let error = invocation(arguments).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::DisplayHelp, "{arguments:?}");
            assert_eq!(error.exit_code(), 0, "{arguments:?}");
        }
    }

    #[test]
    fn parses_the_step_subcommand() {
        assert_eq!(
            invocation(&["step", "060", "--dotfiles-dir=/d"]).unwrap(),
            Invocation::Step {
                step: "060".into(),
                dotfiles_dir: Some("/d".into()),
            }
        );
        assert_eq!(
            invocation(&["step", "--dotfiles-dir", "/d", "build"]).unwrap(),
            Invocation::Step {
                step: "build".into(),
                dotfiles_dir: Some("/d".into()),
            }
        );
        assert!(matches!(
            invocation(&["--host", "x"]).unwrap(),
            Invocation::Select(_)
        ));
    }

    #[test]
    fn rejects_bad_step_invocations() {
        for arguments in [
            &["step"][..],
            &["step", "060", "070"],
            &["step", "060", "--host", "x"],
            &["step", "060", "--yes"],
            &["step", "060", "--dotfiles-dir"],
            &["step", "060", "--dotfiles-dir="],
            &[
                "step",
                "060",
                "--dotfiles-dir",
                "/a",
                "--dotfiles-dir",
                "/b",
            ],
            &["step", "-x"],
            &["--host", "x", "step", "060"],
            &["--dotfiles-dir", "/d", "step", "060"],
            &["--yes", "step", "060"],
            &["help"],
        ] {
            let error = invocation(arguments).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{arguments:?}");
        }
    }

    #[test]
    fn rejects_repeated_options() {
        for arguments in [
            &["--dotfiles-dir", "/a", "--dotfiles-dir", "/b"][..],
            &["--dotfiles-dir", "/a", "--dotfiles-dir=/b"],
            &["--host", "a", "--host", "b"],
            &["--user=a", "--user=b"],
            &["--steps", "060", "--steps", "070"],
            &["--yes", "-y"],
            &["--dry-run", "--dry-run"],
            &["--non-interactive", "--non-interactive"],
            &["--list", "--list"],
        ] {
            let error = parse_strs(arguments).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ArgumentConflict, "{arguments:?}");
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        for arguments in [
            &["--host"][..],
            &["--host="],
            &["--host", ""],
            &["--user="],
            &["--steps="],
            &["--dotfiles-dir="],
            &["--dotfiles-dir", ""],
            &["--yes=no"],
            &["-y=no"],
            &["--unknown"],
            &["positional"],
            &["--version"],
        ] {
            let error = invocation(arguments).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{arguments:?}");
        }
    }
}
