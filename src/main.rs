mod cli;
mod context;
mod exec;
mod flake;
mod http;
mod inventory;
mod minecraft;
mod plan;
mod platform;
mod prompt;
mod scalr;
mod steps;

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, Result, anyhow, bail};
use cli::Args;
use inventory::Host;
use plan::Plan;
use platform::Platform;
use prompt::Prompt;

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

fn dotfiles_dir(argument: Option<PathBuf>) -> Result<PathBuf> {
    let directory = argument
        .or_else(|| std::env::var_os("DOTFILES_DIR").map(PathBuf::from))
        .filter(|directory| !directory.as_os_str().is_empty())
        .context("pass --dotfiles-dir or set DOTFILES_DIR")?;

    let directory = directory
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", directory.display()))?;

    if !directory.join("flake.nix").is_file()
        || !directory.join("nix/bootstrap/default.nix").is_file()
    {
        bail!("{} is not a dotfiles checkout", directory.display());
    }
    Ok(directory)
}

fn resolve<R: BufRead, W: Write>(
    args: &Args,
    dotfiles_dir: PathBuf,
    hosts: &[Host],
    current_user: Option<&str>,
    mut prompt: Option<&mut Prompt<R, W>>,
) -> Result<Plan> {
    let host = match (&args.host, prompt.as_deref_mut()) {
        (Some(name), _) => plan::select_host(hosts, name)?,
        (None, Some(prompt)) => prompt.host(hosts)?,
        (None, None) => plan::default_host(hosts)
            .context("pass --host: no unique host is available on this platform")?,
    };

    let user = match (&args.user, prompt.as_deref_mut()) {
        (Some(name), _) => plan::select_user(host, name, current_user)?,
        (None, Some(prompt)) => prompt.user(host, current_user)?,
        (None, None) => plan::default_user(host, current_user)
            .context("pass --user: the current user is not defined for this host")?,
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

fn terminal() -> Result<Prompt<BufReader<File>, File>> {
    let tty = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|error| {
            anyhow!(
                "no terminal is available ({error}); pass --non-interactive with the needed options"
            )
        })?;
    let output = tty.try_clone()?;
    Ok(Prompt::new(BufReader::new(tty), output))
}

fn run(args: Args) -> Result<()> {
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
                bail!("cancelled");
            }
        }
        (false, None) => bail!("pass --yes to run without a confirmation prompt"),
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

fn run_step(step: &str, dotfiles_dir_argument: Option<PathBuf>) -> Result<()> {
    require_ci(std::env::var("GITHUB_ACTIONS").ok().as_deref())?;
    let selection = plan::parse_selection(step)?;
    let [step] = selection.as_slice() else {
        bail!("{step} does not name exactly one step");
    };
    let directory = dotfiles_dir(dotfiles_dir_argument)?;
    let mut context = context::Context::from_env(directory, Platform::detect())?;
    steps::run(&mut context, step)
}

fn require_ci(github_actions: Option<&str>) -> Result<()> {
    if github_actions == Some("true") {
        Ok(())
    } else {
        bail!(
            "`bootstrap step` only runs in CI (GITHUB_ACTIONS=true); run scripts/bootstrap.sh --steps STEP instead"
        )
    }
}

fn main() -> ExitCode {
    let invocation = match cli::parse_invocation(std::env::args_os()) {
        Ok(invocation) => invocation,
        Err(error) => error.exit(),
    };

    let result = match invocation {
        cli::Invocation::Select(args) => run(args),
        cli::Invocation::Step { step, dotfiles_dir } => run_step(&step, dotfiles_dir),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("bootstrap: {error:#}");
            ExitCode::FAILURE
        }
    }
}
