//! Dotfiles bootstrap: select a host, user and steps, then run them.
//! `scripts/bootstrap.sh` installs Nix, makes sure the checkout exists and
//! then builds and runs this tool.

mod cli;
mod context;
mod exec;
mod flake;
mod inventory;
mod minecraft;
mod plan;
mod platform;
mod prompt;
mod scalr;
mod steps;
#[cfg(test)]
mod testing;

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use cli::Args;
use inventory::Host;
use plan::Plan;
use platform::Platform;
use prompt::Prompt;

/// The account the process runs as, from `id -un` rather than the
/// overridable USER/LOGNAME variables.
fn current_user() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8(output.stdout).ok()?;
    let name = name.trim_end_matches('\n');
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_owned())
}

fn dotfiles_dir(argument: Option<PathBuf>) -> Result<PathBuf, String> {
    let directory = argument
        .or_else(|| std::env::var_os("DOTFILES_DIR").map(PathBuf::from))
        .filter(|directory| !directory.as_os_str().is_empty())
        .ok_or("pass --dotfiles-dir or set DOTFILES_DIR")?;

    let directory = directory
        .canonicalize()
        .map_err(|error| format!("cannot resolve {}: {error}", directory.display()))?;

    if !directory.join("flake.nix").is_file()
        || !directory.join("nix/bootstrap/default.nix").is_file()
    {
        return Err(format!(
            "{} is not a dotfiles checkout",
            directory.display()
        ));
    }
    Ok(directory)
}

/// Resolves every choice from the arguments first; anything still missing is
/// asked through `prompt`, or defaulted only when unambiguous without one.
fn resolve<R: BufRead, W: Write>(
    args: &Args,
    dotfiles_dir: PathBuf,
    hosts: &[Host],
    current_user: Option<&str>,
    mut prompt: Option<&mut Prompt<R, W>>,
) -> Result<Plan, String> {
    let host = match (&args.host, prompt.as_deref_mut()) {
        (Some(name), _) => plan::select_host(hosts, name)?,
        (None, Some(prompt)) => prompt.host(hosts)?,
        (None, None) => plan::default_host(hosts)
            .ok_or("pass --host: no unique host is available on this platform")?,
    };

    let user = match (&args.user, prompt.as_deref_mut()) {
        (Some(name), _) => plan::select_user(host, name, current_user)?,
        (None, Some(prompt)) => prompt.user(host, current_user)?,
        (None, None) => plan::default_user(host, current_user)
            .ok_or("pass --user: the current user is not defined for this host")?,
    };

    let steps = match (&args.steps, prompt) {
        (Some(selection), _) => plan::select_steps(selection)?,
        (None, Some(prompt)) => prompt.steps()?,
        (None, None) => plan::select_steps("all")?,
    };

    Ok(Plan {
        dotfiles_dir,
        host: host.name.clone(),
        user,
        steps,
    })
}

fn list(hosts: &[Host], platform: &Platform) {
    println!("Platform: {platform}");
    println!("Hosts:");
    for host in hosts {
        let state = match &host.unavailable {
            Some(reason) => format!("unavailable: {reason}"),
            None => format!("users: {}", host.users.join(", ")),
        };
        println!("  {} ({state})", host.name);
    }
    println!("Steps:");
    for step in steps::STEPS {
        println!("  {}", step.label());
    }
}

fn terminal() -> Result<Prompt<BufReader<File>, File>, String> {
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|error| {
            format!(
                "no terminal is available ({error}); pass --non-interactive with the needed options"
            )
        })?;
    let output = tty.try_clone().map_err(|error| error.to_string())?;
    Ok(Prompt::new(BufReader::new(tty), output))
}

fn run(args: Args) -> Result<(), String> {
    if args.help {
        print!("{}", cli::USAGE);
        return Ok(());
    }

    let dotfiles_dir = dotfiles_dir(args.dotfiles_dir.clone())?;
    let platform = Platform::detect();
    let hosts = inventory::discover(&dotfiles_dir, &platform)?;

    if args.list {
        list(&hosts, &platform);
        return Ok(());
    }

    let current_user = current_user();
    let mut prompt = if args.non_interactive {
        None
    } else {
        Some(terminal()?)
    };

    let plan = resolve(
        &args,
        dotfiles_dir,
        &hosts,
        current_user.as_deref(),
        prompt.as_mut(),
    )?;

    if args.dry_run {
        println!("{}", prompt::summary(&plan));
        return Ok(());
    }

    match (args.yes, prompt.as_mut()) {
        (true, _) => eprintln!("{}", prompt::summary(&plan)),
        (false, Some(prompt)) => {
            if !prompt.confirm(&plan)? {
                return Err("cancelled".to_owned());
            }
        }
        (false, None) => return Err("pass --yes to run without a confirmation prompt".to_owned()),
    }
    drop(prompt);

    let mut context = context::Context::from_env(plan.dotfiles_dir.clone(), platform)?;
    context.host = Some(plan.host.clone());
    context.user = Some(plan.user.clone());
    for step in &plan.steps {
        steps::run(&mut context, step)?;
    }
    Ok(())
}

/// `bootstrap step STEP`: one step, state from the environment (CI).
///
/// It skips selection, host/user validation, dependency checks and the
/// confirmation, so it only runs under GitHub Actions; elsewhere use
/// `scripts/bootstrap.sh --steps STEP`.
fn run_step(step: &str, dotfiles_dir_argument: Option<PathBuf>) -> Result<(), String> {
    require_ci(std::env::var("GITHUB_ACTIONS").ok().as_deref())?;
    let selection = plan::parse_selection(step)?;
    let [step] = selection.as_slice() else {
        return Err(format!("{step} does not name exactly one step"));
    };
    let directory = dotfiles_dir(dotfiles_dir_argument)?;
    let mut context = context::Context::from_env(directory, Platform::detect())?;
    steps::run(&mut context, step)
}

fn require_ci(github_actions: Option<&str>) -> Result<(), String> {
    if github_actions == Some("true") {
        Ok(())
    } else {
        Err("`bootstrap step` only runs in CI (GITHUB_ACTIONS=true); run scripts/bootstrap.sh --steps STEP instead".to_owned())
    }
}

fn main() -> ExitCode {
    let invocation = match cli::parse_invocation(std::env::args().skip(1)) {
        Ok(invocation) => invocation,
        Err(error) => {
            eprintln!("bootstrap: {error}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };

    let result = match invocation {
        cli::Invocation::Select(args) => run(args),
        cli::Invocation::Step { help: true, .. } => {
            print!("{}", cli::USAGE);
            Ok(())
        }
        cli::Invocation::Step {
            step, dotfiles_dir, ..
        } => run_step(&step, dotfiles_dir),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bootstrap: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn hosts() -> Vec<Host> {
        vec![
            Host {
                name: "macbook-pro".into(),
                users: vec!["k0ch4nx".into()],
                unavailable: None,
            },
            Host {
                name: "ubuntu-wsl".into(),
                users: vec!["k0ch4nx".into()],
                unavailable: Some("requires linux".into()),
            },
        ]
    }

    type NoPrompt = Prompt<Cursor<Vec<u8>>, Vec<u8>>;

    fn resolve_without_prompt(args: &Args, current_user: Option<&str>) -> Result<Plan, String> {
        resolve::<Cursor<Vec<u8>>, Vec<u8>>(
            args,
            "/dotfiles".into(),
            &hosts(),
            current_user,
            None::<&mut NoPrompt>,
        )
    }

    #[test]
    fn non_interactive_defaults_when_unambiguous() {
        let plan = resolve_without_prompt(&Args::default(), Some("k0ch4nx")).unwrap();
        assert_eq!(plan.host, "macbook-pro");
        assert_eq!(plan.user, "k0ch4nx");
        assert_eq!(plan.steps.len(), steps::STEPS.len());
    }

    #[test]
    fn non_interactive_fails_closed() {
        assert!(resolve_without_prompt(&Args::default(), Some("root")).is_err());
        assert!(resolve_without_prompt(&Args::default(), None).is_err());

        let args = Args {
            host: Some("ubuntu-wsl".into()),
            ..Args::default()
        };
        assert!(resolve_without_prompt(&args, Some("k0ch4nx")).is_err());

        let args = Args {
            steps: Some("070".into()),
            ..Args::default()
        };
        assert!(resolve_without_prompt(&args, Some("k0ch4nx")).is_err());
    }

    #[test]
    fn explicit_arguments_are_not_prompted() {
        let args = Args {
            host: Some("macbook-pro".into()),
            user: Some("k0ch4nx".into()),
            steps: Some("060-070".into()),
            ..Args::default()
        };
        let mut prompt = Prompt::new(Cursor::new(Vec::new()), Vec::new());
        let plan = resolve(
            &args,
            "/dotfiles".into(),
            &hosts(),
            Some("k0ch4nx"),
            Some(&mut prompt),
        )
        .unwrap();
        assert_eq!(plan.steps.len(), 2);
    }

    #[test]
    fn missing_choices_are_prompted() {
        let mut prompt = Prompt::new(Cursor::new(b"\n\n060 070\n".to_vec()), Vec::new());
        let plan = resolve(
            &Args::default(),
            "/dotfiles".into(),
            &hosts(),
            Some("k0ch4nx"),
            Some(&mut prompt),
        )
        .unwrap();
        assert_eq!(
            (plan.host.as_str(), plan.user.as_str(), plan.steps.len()),
            ("macbook-pro", "k0ch4nx", 2)
        );
    }

    /// nix/bootstrap/package.nix copies an explicit list of source files; a
    /// module added here without updating that list would break the Nix build.
    /// Skipped inside the Nix build, whose source has no nix/ directory.
    #[test]
    fn nix_source_allowlist_matches_src() {
        let repository = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let Ok(package) = std::fs::read_to_string(repository.join("nix/bootstrap/package.nix"))
        else {
            return;
        };

        let start = package.find("sourceFiles = [").expect("sourceFiles list");
        let end = start + package[start..].find("];").expect("end of sourceFiles");
        let mut listed: Vec<&str> = package[start..end].split('"').skip(1).step_by(2).collect();
        listed.sort_unstable();

        fn collect(directory: &std::path::Path, prefix: &str, sources: &mut Vec<String>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                if entry.file_type().unwrap().is_dir() {
                    collect(&entry.path(), &format!("{prefix}{name}/"), sources);
                } else if name.ends_with(".rs") {
                    sources.push(format!("{prefix}{name}"));
                }
            }
        }
        let mut sources = Vec::new();
        collect(&repository.join("src"), "", &mut sources);
        sources.sort_unstable();

        assert_eq!(listed, sources);
    }

    #[test]
    fn single_steps_only_run_in_ci() {
        assert!(require_ci(Some("true")).is_ok());
        for value in [None, Some(""), Some("false"), Some("1"), Some("TRUE")] {
            assert!(require_ci(value).is_err(), "{value:?}");
        }
    }

    #[test]
    fn dotfiles_dir_must_be_a_checkout() {
        let temp = testing::TempDir::new();
        assert!(dotfiles_dir(Some(temp.path().to_path_buf())).is_err());
        assert!(dotfiles_dir(Some(temp.path().join("missing"))).is_err());

        std::fs::write(temp.path().join("flake.nix"), "{}").unwrap();
        assert!(dotfiles_dir(Some(temp.path().to_path_buf())).is_err());

        std::fs::create_dir_all(temp.path().join("nix/bootstrap")).unwrap();
        std::fs::write(temp.path().join("nix/bootstrap/default.nix"), "{ }").unwrap();
        assert_eq!(
            dotfiles_dir(Some(temp.path().to_path_buf())).unwrap(),
            temp.path()
        );
    }
}
