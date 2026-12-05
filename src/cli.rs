//! Command-line arguments.

use std::path::PathBuf;

pub const USAGE: &str = "\
Usage: bootstrap [OPTIONS]
       bootstrap step STEP [--dotfiles-dir DIR]

Select a host, user and steps, then run the selected steps in order in this
process. Missing choices are asked on the terminal.

`step` runs one step (number or name) without selection or dependency
checks, taking its inputs from the environment variables the shell steps
used (DOTFILES_DIR, DOTFILES_HOST, DOTFILES_USER, DOTFILES_*_RESULT,
NIX_CACHE_CLOSURE_FILE, credentials, GITHUB_ACTIONS, SKIP_UPDATES). It only
runs when GITHUB_ACTIONS=true.

Options:
  --dotfiles-dir DIR   dotfiles checkout (default: $DOTFILES_DIR)
  --host HOST          host under nix/hosts/
  --user USER          user under nix/hosts/HOST/users/ (must be the current user)
  --steps SELECTION    `all`, step numbers, names or ranges such as 060-070
  --non-interactive    never prompt for these choices; use defaults only when
                       unambiguous (the steps themselves may still ask for
                       sudo passwords, YubiKey PIN/touch and similar input)
  --yes                skip the final confirmation
  --dry-run            print the plan without running any step
                       (scripts/bootstrap.sh may already have installed Nix,
                       cloned the checkout and built this tool)
  --list               list hosts and steps, then exit
  -h, --help           show this help
";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub dotfiles_dir: Option<PathBuf>,
    pub host: Option<String>,
    pub user: Option<String>,
    pub steps: Option<String>,
    pub non_interactive: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub list: bool,
    pub help: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Select(Args),
    Step {
        step: String,
        dotfiles_dir: Option<PathBuf>,
        help: bool,
    },
}

pub fn parse_invocation(arguments: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut arguments = arguments.into_iter().peekable();
    if arguments.peek().map(String::as_str) != Some("step") {
        return parse(arguments).map(Invocation::Select);
    }
    arguments.next();

    let mut step = None;
    let mut dotfiles_dir = None;
    let mut help = false;
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (argument, None),
        };
        match flag.as_str() {
            "--dotfiles-dir" => {
                if dotfiles_dir.is_some() {
                    return Err("--dotfiles-dir was given more than once".to_owned());
                }
                let value = match inline {
                    Some(value) => value,
                    None => arguments.next().ok_or("--dotfiles-dir requires a value")?,
                };
                if value.is_empty() {
                    return Err("--dotfiles-dir requires a non-empty value".to_owned());
                }
                dotfiles_dir = Some(PathBuf::from(value));
            }
            "--help" | "-h" if inline.is_none() => help = true,
            _ if !flag.starts_with('-') && inline.is_none() && step.is_none() => step = Some(flag),
            _ => return Err(format!("unexpected argument: {flag}")),
        }
    }

    match (step, help) {
        (Some(step), _) => Ok(Invocation::Step {
            step,
            dotfiles_dir,
            help,
        }),
        (None, true) => Ok(Invocation::Step {
            step: String::new(),
            dotfiles_dir,
            help,
        }),
        (None, false) => Err("step requires a step number or name".to_owned()),
    }
}

pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    let mut arguments = arguments.into_iter();

    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (argument, None),
        };

        let mut value = |name: &str| -> Result<String, String> {
            let value = match inline.clone() {
                Some(value) => value,
                None => arguments
                    .next()
                    .ok_or_else(|| format!("{name} requires a value"))?,
            };
            if value.is_empty() {
                return Err(format!("{name} requires a non-empty value"));
            }
            Ok(value)
        };

        let switch = |enabled: &mut bool| -> Result<(), String> {
            if inline.is_some() {
                return Err(format!("{flag} does not take a value"));
            }
            if *enabled {
                return Err(format!("{flag} was given more than once"));
            }
            *enabled = true;
            Ok(())
        };

        // A repeated option is rejected rather than letting the last one win,
        // so a user-supplied --dotfiles-dir cannot override the checkout the
        // shell entry passes.
        fn once<T>(slot: &mut Option<T>, name: &str, value: T) -> Result<(), String> {
            if slot.is_some() {
                return Err(format!("{name} was given more than once"));
            }
            *slot = Some(value);
            Ok(())
        }

        match flag.as_str() {
            "--dotfiles-dir" => once(
                &mut args.dotfiles_dir,
                "--dotfiles-dir",
                PathBuf::from(value("--dotfiles-dir")?),
            )?,
            "--host" => once(&mut args.host, "--host", value("--host")?)?,
            "--user" => once(&mut args.user, "--user", value("--user")?)?,
            "--steps" => once(&mut args.steps, "--steps", value("--steps")?)?,
            "--non-interactive" => switch(&mut args.non_interactive)?,
            "--yes" | "-y" => switch(&mut args.yes)?,
            "--dry-run" => switch(&mut args.dry_run)?,
            "--list" => switch(&mut args.list)?,
            "--help" | "-h" => switch(&mut args.help)?,
            _ => return Err(format!("unknown argument: {flag}")),
        }
    }

    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(arguments: &[&str]) -> Result<Args, String> {
        parse(arguments.iter().map(|argument| argument.to_string()))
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
            "-h",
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
                help: true,
            }
        );
    }

    #[test]
    fn steps_value_may_contain_spaces() {
        let args = parse_strs(&["--steps", "020 030"]).unwrap();
        assert_eq!(args.steps.as_deref(), Some("020 030"));
    }

    fn invocation(arguments: &[&str]) -> Result<Invocation, String> {
        parse_invocation(arguments.iter().map(|argument| argument.to_string()))
    }

    #[test]
    fn parses_the_step_subcommand() {
        assert_eq!(
            invocation(&["step", "060", "--dotfiles-dir=/d"]).unwrap(),
            Invocation::Step {
                step: "060".into(),
                dotfiles_dir: Some("/d".into()),
                help: false
            }
        );
        assert!(matches!(
            invocation(&["--host", "x"]).unwrap(),
            Invocation::Select(_)
        ));
        assert!(invocation(&["step"]).is_err());
        assert!(invocation(&["step", "060", "070"]).is_err());
        assert!(invocation(&["step", "060", "--host", "x"]).is_err());
        assert!(
            invocation(&[
                "step",
                "060",
                "--dotfiles-dir",
                "/a",
                "--dotfiles-dir",
                "/b"
            ])
            .is_err()
        );
        assert!(matches!(
            invocation(&["step", "--help"]).unwrap(),
            Invocation::Step { help: true, .. }
        ));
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
        ] {
            let error = parse_strs(arguments).unwrap_err();
            assert!(error.contains("more than once"), "{arguments:?}");
        }
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse_strs(&["--host"]).is_err());
        assert!(parse_strs(&["--host="]).is_err());
        assert!(parse_strs(&["--yes=no"]).is_err());
        assert!(parse_strs(&["--unknown"]).is_err());
        assert!(parse_strs(&["positional"]).is_err());
    }
}
