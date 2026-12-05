//! Every external command goes through here.
//!
//! - Each command is traced to stderr like `set -x` (`+ prog args`).
//! - Secrets never appear on the command line: they travel only in
//!   environment variables or on stdin, and the trace prints them redacted.
//! - Credentials in this process's environment are never inherited: every
//!   name in [`INHERITED_SECRETS`] (and any `TF_TOKEN_*`) is removed from
//!   each child unless that command passes it explicitly with
//!   [`Cmd::secret_env`] or [`Cmd::env`]. Steps read credentials from
//!   [`crate::context::Context`] and inject only what a command needs.
//! - `NIX_CONFIG` may hold `access-tokens`, so the caller's value only
//!   reaches Nix itself (`nix`, `nix-*`). Every other child gets just
//!   [`NIX_FEATURES`], which nested Nix calls (e.g. activation scripts)
//!   need on an install without them in `/etc/nix/nix.conf`.
//!   `NIX_EXTRA_CONF` is for the Nix installer only and is never passed on.
//! - Children search the runner's `PATH`, so steps see directories added
//!   after activation and tests can substitute fake programs.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::context::Secret;

/// Credentials the bootstrap (or CI) may hold in its environment.
pub const INHERITED_SECRETS: &[&str] = &[
    "TF_TOKEN_k0ch4nx_scalr_io",
    "NIX_CACHE_PRIVATE_KEY",
    "NIX_CACHE_PRIVATE_KEY_FILE",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "NIX_EXTRA_CONF",
];

/// The only Nix configuration children other than Nix itself receive.
pub const NIX_FEATURES: &str = "extra-experimental-features = nix-command flakes";

/// `nix`, `nix-env`, `nix-collect-garbage`, ... by file name.
fn is_nix_program(program: &OsStr) -> bool {
    Path::new(program)
        .file_name()
        .map(|name| name.to_string_lossy())
        .is_some_and(|name| name == "nix" || name.starts_with("nix-"))
}

fn is_inherited_secret(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    INHERITED_SECRETS.contains(&name.as_ref()) || name.starts_with("TF_TOKEN_")
}

/// Where children get their environment from.
#[derive(Clone, Debug)]
enum Base {
    /// This process's environment (minus credentials).
    Process,
    /// A fixed environment, for tests that simulate an inherited one.
    #[cfg(test)]
    Fixed(Vec<(OsString, OsString)>),
}

#[derive(Clone, Debug)]
pub struct Runner {
    path: OsString,
    trace: bool,
    base: Base,
}

impl Runner {
    /// Uses the process `PATH` and traces commands.
    pub fn from_env() -> Self {
        Self::new(std::env::var_os("PATH").unwrap_or_default(), true)
    }

    pub fn new(path: impl Into<OsString>, trace: bool) -> Self {
        Self {
            path: path.into(),
            trace,
            base: Base::Process,
        }
    }

    /// Children start from exactly `variables` (still minus credentials)
    /// instead of this process's environment.
    #[cfg(test)]
    pub fn with_base_environment(mut self, variables: &[(&str, &str)]) -> Self {
        self.base = Base::Fixed(
            variables
                .iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        );
        self
    }

    pub fn path(&self) -> &OsStr {
        &self.path
    }

    /// Puts `directories` in front of `PATH`, in the given order.
    pub fn prepend_path(&mut self, directories: &[PathBuf]) -> Result<(), String> {
        let mut entries: Vec<PathBuf> = directories.to_vec();
        entries.extend(std::env::split_paths(&self.path));
        self.path = std::env::join_paths(entries)
            .map_err(|error| format!("cannot extend PATH: {error}"))?;
        Ok(())
    }

    /// The first executable named `program` on this runner's `PATH`.
    pub fn find(&self, program: &str) -> Option<PathBuf> {
        std::env::split_paths(&self.path)
            .map(|directory| directory.join(program))
            .find(|candidate| is_executable(candidate))
    }

    pub fn command(&self, program: impl AsRef<OsStr>) -> Cmd<'_> {
        Cmd {
            runner: self,
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            envs: Vec::new(),
            removed: Vec::new(),
            directory: None,
            stdin: Input::Inherit,
            stdout_null: false,
            stderr_null: false,
        }
    }
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

enum EnvValue {
    Plain(OsString),
    Secret(Secret),
}

enum Input {
    Inherit,
    Null,
    Bytes(Vec<u8>),
    Secret(Secret),
}

/// A command under construction; see the module documentation.
pub struct Cmd<'a> {
    runner: &'a Runner,
    program: OsString,
    args: Vec<OsString>,
    envs: Vec<(OsString, EnvValue)>,
    removed: Vec<OsString>,
    directory: Option<PathBuf>,
    stdin: Input,
    stdout_null: bool,
    stderr_null: bool,
}

/// Captured output of a command that may have failed.
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn success(&self) -> bool {
        self.status.success()
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

impl<'a> Cmd<'a> {
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    pub fn env(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.envs.push((
            name.as_ref().to_owned(),
            EnvValue::Plain(value.as_ref().to_owned()),
        ));
        self
    }

    /// Passes a secret in the environment; the trace shows `NAME=<redacted>`.
    pub fn secret_env(mut self, name: impl AsRef<OsStr>, value: &Secret) -> Self {
        self.envs
            .push((name.as_ref().to_owned(), EnvValue::Secret(value.clone())));
        self
    }

    pub fn env_remove(mut self, name: impl AsRef<OsStr>) -> Self {
        self.removed.push(name.as_ref().to_owned());
        self
    }

    pub fn current_dir(mut self, directory: impl AsRef<Path>) -> Self {
        self.directory = Some(directory.as_ref().to_owned());
        self
    }

    pub fn stdin_null(mut self) -> Self {
        self.stdin = Input::Null;
        self
    }

    pub fn stdin_bytes(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Input::Bytes(bytes.into());
        self
    }

    /// Feeds a secret on stdin; it is never traced.
    pub fn stdin_secret(mut self, secret: &Secret) -> Self {
        self.stdin = Input::Secret(secret.clone());
        self
    }

    /// Discards stdout (`>/dev/null`) for `status`/`succeeds`.
    pub fn stdout_null(mut self) -> Self {
        self.stdout_null = true;
        self
    }

    /// Discards stderr (`2>/dev/null`) for `status`/`succeeds`/`output`.
    pub fn stderr_null(mut self) -> Self {
        self.stderr_null = true;
        self
    }

    /// The trace line, without the leading `+ `.
    pub fn display(&self) -> String {
        let mut words = Vec::new();
        for (name, value) in &self.envs {
            let value = match value {
                EnvValue::Plain(value) => quote(value),
                EnvValue::Secret(_) => "<redacted>".to_owned(),
            };
            words.push(format!("{}={value}", name.to_string_lossy()));
        }
        words.push(quote(&self.program));
        words.extend(self.args.iter().map(|arg| quote(arg)));
        words.join(" ")
    }

    fn describe(&self) -> String {
        let mut words = vec![quote(&self.program)];
        words.extend(self.args.iter().map(|arg| quote(arg)));
        words.join(" ")
    }

    fn build(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args);

        let explicit = |name: &OsStr| self.envs.iter().any(|(set, _)| set == name);
        let (inherited, nix_config): (Vec<OsString>, Option<OsString>) = match &self.runner.base {
            Base::Process => (
                std::env::vars_os().map(|(name, _)| name).collect(),
                std::env::var_os("NIX_CONFIG"),
            ),
            #[cfg(test)]
            Base::Fixed(variables) => {
                command.env_clear();
                command.envs(variables.iter().map(|(name, value)| (name, value)));
                (
                    variables.iter().map(|(name, _)| name.clone()).collect(),
                    variables
                        .iter()
                        .find(|(name, _)| name == "NIX_CONFIG")
                        .map(|(_, value)| value.clone()),
                )
            }
        };
        for name in inherited
            .iter()
            .map(OsString::as_os_str)
            .chain(INHERITED_SECRETS.iter().map(OsStr::new))
        {
            if is_inherited_secret(name) && !explicit(name) {
                command.env_remove(name);
            }
        }

        if !explicit(OsStr::new("NIX_CONFIG")) {
            let mut config = OsString::new();
            if let Some(caller) =
                nix_config.filter(|caller| !caller.is_empty() && is_nix_program(&self.program))
            {
                config.push(caller);
                config.push("\n");
            }
            config.push(NIX_FEATURES);
            command.env("NIX_CONFIG", config);
        }

        command.env("PATH", self.runner.path());
        for name in &self.removed {
            command.env_remove(name);
        }
        for (name, value) in &self.envs {
            match value {
                EnvValue::Plain(value) => command.env(name, value),
                EnvValue::Secret(secret) => command.env(name, secret.expose()),
            };
        }
        if let Some(directory) = &self.directory {
            command.current_dir(directory);
        }
        command
    }

    fn spawn(self, stdout: Stdio, stderr: Stdio) -> Result<(std::process::Child, String), String> {
        if self.runner.trace {
            eprintln!("+ {}", self.display());
        }
        let description = self.describe();
        let mut command = self.build();
        command.stdout(stdout).stderr(stderr);

        let feed: Option<Vec<u8>> = match &self.stdin {
            Input::Inherit => {
                command.stdin(Stdio::inherit());
                None
            }
            Input::Null => {
                command.stdin(Stdio::null());
                None
            }
            Input::Bytes(bytes) => {
                command.stdin(Stdio::piped());
                Some(bytes.clone())
            }
            Input::Secret(secret) => {
                command.stdin(Stdio::piped());
                Some(secret.expose().as_bytes().to_vec())
            }
        };

        let mut child = command
            .spawn()
            .map_err(|error| format!("cannot run {description}: {error}"))?;

        if let Some(bytes) = feed {
            let mut stdin = child.stdin.take().expect("piped stdin");
            // A thread avoids a deadlock when the child fills its stdout
            // before reading all of stdin.
            std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            });
        }

        Ok((child, description))
    }

    fn redirect(null: bool) -> Stdio {
        if null {
            Stdio::null()
        } else {
            Stdio::inherit()
        }
    }

    /// Runs the command; a non-zero exit is an error.
    pub fn status(self) -> Result<(), String> {
        let (status, description) = self.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(failure(&description, status))
        }
    }

    /// Runs the command; `Ok(false)` for a non-zero exit, `Err` only when it
    /// cannot be started.
    pub fn succeeds(self) -> Result<bool, String> {
        Ok(self.wait()?.0.success())
    }

    fn wait(self) -> Result<(ExitStatus, String), String> {
        let stdout = Self::redirect(self.stdout_null);
        let stderr = Self::redirect(self.stderr_null);
        let (mut child, description) = self.spawn(stdout, stderr)?;
        let status = child
            .wait()
            .map_err(|error| format!("cannot wait for {description}: {error}"))?;
        Ok((status, description))
    }

    /// Captures stdout as UTF-8 (stderr is inherited unless discarded); a
    /// non-zero exit is an error.
    pub fn output(self) -> Result<String, String> {
        let stderr = Self::redirect(self.stderr_null);
        let (child, description) = self.spawn(Stdio::piped(), stderr)?;
        let output = child
            .wait_with_output()
            .map_err(|error| format!("cannot wait for {description}: {error}"))?;
        if !output.status.success() {
            return Err(failure(&description, output.status));
        }
        String::from_utf8(output.stdout).map_err(|_| format!("{description} printed invalid UTF-8"))
    }

    /// Captures stdout (stderr is inherited unless discarded) without judging
    /// the exit status, like `$(command)` inside a condition.
    pub fn read(self) -> Result<(bool, String), String> {
        let stderr = Self::redirect(self.stderr_null);
        let (child, description) = self.spawn(Stdio::piped(), stderr)?;
        let output = child
            .wait_with_output()
            .map_err(|error| format!("cannot wait for {description}: {error}"))?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    }

    /// Captures stdout and stderr without judging the exit status.
    pub fn capture(self) -> Result<Output, String> {
        let (child, description) = self.spawn(Stdio::piped(), Stdio::piped())?;
        let output = child
            .wait_with_output()
            .map_err(|error| format!("cannot wait for {description}: {error}"))?;
        Ok(Output {
            status: output.status,
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

fn failure(description: &str, status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("{description} exited with status {code}"),
        None => format!("{description} was terminated by a signal"),
    }
}

/// Shell-style quoting for trace lines only; never used to build commands.
fn quote(word: &OsStr) -> String {
    let word = word.to_string_lossy();
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,#^".contains(c));
    if plain {
        word.into_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
pub mod fake {
    //! Fake programs for tests: each logs its arguments and stdin.

    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    /// Writes an executable `name` into `directory` running `body` (bash).
    pub fn program(directory: &Path, name: &str, body: &str) -> PathBuf {
        std::fs::create_dir_all(directory).unwrap();
        let path = directory.join(name);
        std::fs::write(&path, format!("#!{}\n{body}\n", bash())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A program that appends `name arg...` to `log` and exits with `status`.
    pub fn logger(directory: &Path, name: &str, log: &Path, status: i32) -> PathBuf {
        program(
            directory,
            name,
            &format!(
                "printf '%s' {name} >>'{log}'\nfor a in \"$@\"; do printf ' %s' \"$a\" >>'{log}'; done\nprintf '\\n' >>'{log}'\nexit {status}",
                log = log.display()
            ),
        )
    }

    pub fn bash() -> String {
        for candidate in ["/bin/bash", "/usr/bin/bash"] {
            if Path::new(candidate).exists() {
                return candidate.to_owned();
            }
        }
        let output = std::process::Command::new("bash")
            .args(["-c", "command -v bash"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// A PATH holding `directory` and the directory of bash only.
    pub fn path(directory: &Path) -> String {
        let bash = bash();
        let bash_dir = Path::new(&bash).parent().unwrap();
        format!("{}:{}", directory.display(), bash_dir.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn runner(temp: &TempDir) -> Runner {
        Runner::new(fake::path(&temp.path().join("bin")), false)
    }

    #[test]
    fn traces_without_secrets() {
        let temp = TempDir::new();
        let runner = runner(&temp);
        let secret = Secret::new("hunter2".into());
        let command = runner
            .command("tool")
            .arg("a b")
            .arg("it's")
            .env("PLAIN", "x")
            .secret_env("TOKEN", &secret)
            .stdin_secret(&secret);
        assert_eq!(
            command.display(),
            "PLAIN=x TOKEN=<redacted> tool 'a b' 'it'\\''s'"
        );
        assert!(!command.display().contains("hunter2"));
    }

    #[test]
    fn children_use_the_runner_path_and_receive_secrets_out_of_band() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        let log = temp.path().join("log");
        fake::program(
            &bin,
            "tool",
            &format!(
                "printf '%s|%s|' \"$*\" \"$TOKEN\" >'{0}'\ncat >>'{0}'",
                log.display()
            ),
        );
        let secret = Secret::new("s3cr3t".into());
        runner(&temp)
            .command("tool")
            .arg("x")
            .secret_env("TOKEN", &secret)
            .stdin_secret(&secret)
            .status()
            .unwrap();
        assert_eq!(std::fs::read_to_string(log).unwrap(), "x|s3cr3t|s3cr3t");
    }

    #[test]
    fn statuses_and_output() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        fake::program(&bin, "ok", "echo out; echo err >&2");
        fake::program(&bin, "fail", "echo partial; exit 3");
        let runner = runner(&temp);

        assert_eq!(
            runner.command("ok").stderr_null().output().unwrap(),
            "out\n"
        );
        assert!(
            runner
                .command("ok")
                .stdout_null()
                .stderr_null()
                .succeeds()
                .unwrap()
        );
        assert!(!runner.command("fail").stdout_null().succeeds().unwrap());
        assert_eq!(
            runner
                .command("fail")
                .arg("x")
                .stdout_null()
                .status()
                .unwrap_err(),
            "fail x exited with status 3"
        );
        assert!(runner.command("fail").output().is_err());

        let output = runner.command("ok").capture().unwrap();
        assert!(output.success());
        assert_eq!(
            (output.stdout_text(), output.stderr_text()),
            ("out\n".into(), "err\n".into())
        );

        assert!(
            runner
                .command("missing")
                .status()
                .unwrap_err()
                .starts_with("cannot run missing")
        );
    }

    #[test]
    fn stdin_and_directory_and_env_removal() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        fake::program(&bin, "show", "pwd; printf '%s\\n' \"${GONE-unset}\"; cat");
        let input = temp.path().join("input");
        std::fs::write(&input, "from-file").unwrap();
        let runner = runner(&temp);

        let out = runner
            .command("show")
            .current_dir(temp.path())
            .env("GONE", "here")
            .stdin_bytes("bytes")
            .output()
            .unwrap();
        assert_eq!(out, format!("{}\nhere\nbytes", temp.path().display()));

        let out = runner
            .command("show")
            .env_remove("GONE")
            .stdin_bytes(std::fs::read(&input).unwrap())
            .output()
            .unwrap();
        assert!(out.ends_with("unset\nfrom-file"));

        let out = runner.command("show").stdin_null().output().unwrap();
        assert!(out.ends_with("unset\n"));
    }

    #[test]
    fn prepend_path_and_find() {
        let temp = TempDir::new();
        let first = temp.path().join("first");
        let mut runner = runner(&temp);
        assert!(runner.find("tool").is_none());

        fake::program(&first, "tool", "echo first");
        std::fs::write(temp.path().join("bin-not-exec"), "").unwrap();
        runner.prepend_path(std::slice::from_ref(&first)).unwrap();
        assert_eq!(runner.find("tool"), Some(first.join("tool")));
        assert_eq!(runner.command("tool").output().unwrap(), "first\n");
    }

    #[test]
    fn inherited_credentials_never_reach_children() {
        let temp = TempDir::new();
        let log = temp.path().join("env");
        fake::program(
            &temp.path().join("bin"),
            "show",
            &format!(
                "for v in $(compgen -e); do printf '%s=%s\\n' \"$v\" \"${{!v}}\"; done >'{}'",
                log.display()
            ),
        );
        let mut inherited: Vec<(&str, &str)> = INHERITED_SECRETS
            .iter()
            .map(|name| (*name, "leaked"))
            .collect();
        inherited.extend([
            ("TF_TOKEN_app_terraform_io", "leaked"),
            ("HOME", "/home/u"),
            ("NIX_CONFIG", "access-tokens = github.com=leaked"),
        ]);
        let runner = runner(&temp).with_base_environment(&inherited);
        let secret = Secret::new("injected".into());

        runner
            .command("show")
            .secret_env("GH_TOKEN", &secret)
            .status()
            .unwrap();
        let env = std::fs::read_to_string(&log).unwrap();
        assert!(!env.contains("leaked"), "{env}");
        assert!(env.contains("GH_TOKEN=injected\n"));
        assert!(env.contains("HOME=/home/u\n"));
        assert!(env.contains(&format!("NIX_CONFIG={NIX_FEATURES}\n")));
        assert!(env.contains(&format!("PATH={}\n", runner.path().to_string_lossy())));

        runner.command("show").status().unwrap();
        let env = std::fs::read_to_string(&log).unwrap();
        assert!(!env.contains("GH_TOKEN") && !env.contains("TF_TOKEN") && !env.contains("AWS_"));
        assert!(!env.contains("NIX_CACHE_PRIVATE_KEY"));
    }

    #[test]
    fn caller_nix_configuration_only_reaches_nix() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        for name in ["nix", "nix-env", "curl", "nvim", "nixos-looking-tool"] {
            fake::program(
                &bin,
                name,
                &format!(
                    "printf '%s|%s\\n' \"${{NIX_CONFIG-unset}}\" \"${{NIX_EXTRA_CONF-unset}}\" >'{}'",
                    temp.path().join(name).display()
                ),
            );
        }
        let caller = "access-tokens = github.com=CANARY_CONFIG\nsubstituters = x";
        let runner = runner(&temp).with_base_environment(&[
            ("NIX_CONFIG", caller),
            ("NIX_EXTRA_CONF", "access-tokens = github.com=CANARY_EXTRA"),
        ]);
        let read = |name: &str| std::fs::read_to_string(temp.path().join(name)).unwrap();

        for name in ["nix", "nix-env"] {
            runner.command(bin.join(name)).status().unwrap();
            assert_eq!(
                read(name),
                format!("{caller}\n{NIX_FEATURES}|unset\n"),
                "{name}"
            );
        }
        for name in ["curl", "nvim", "nixos-looking-tool"] {
            runner.command(name).status().unwrap();
            assert_eq!(read(name), format!("{NIX_FEATURES}|unset\n"), "{name}");
        }

        // An explicit value (050 adds the GitHub token) replaces the default.
        let secret = Secret::new("explicit".into());
        runner
            .command("nix")
            .secret_env("NIX_CONFIG", &secret)
            .status()
            .unwrap();
        assert_eq!(read("nix"), "explicit|unset\n");

        // Without a caller value Nix gets the features too.
        let runner = super::Runner::new(fake::path(&bin), false).with_base_environment(&[]);
        runner.command("nix").status().unwrap();
        assert_eq!(read("nix"), format!("{NIX_FEATURES}|unset\n"));
    }

    #[test]
    fn credentials_of_this_process_are_removed_too() {
        // Without a fixed base the deny list applies to the real process
        // environment; at least the fixed names are always removed.
        let temp = TempDir::new();
        let runner = runner(&temp);
        let built = runner.command("x").build();
        let removed: Vec<_> = built
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for name in INHERITED_SECRETS {
            assert!(removed.iter().any(|removed| removed == name), "{name}");
        }
    }

    #[test]
    fn large_stdin_and_stdout_do_not_deadlock() {
        let temp = TempDir::new();
        fake::program(&temp.path().join("bin"), "echoall", "cat");
        let input = "x".repeat(1 << 20);
        let output = runner(&temp)
            .command("echoall")
            .stdin_bytes(input.clone())
            .output()
            .unwrap();
        assert_eq!(output.len(), input.len());
    }
}
