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
