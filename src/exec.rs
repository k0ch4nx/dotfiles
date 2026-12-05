use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::context::Secret;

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

pub const NIX_FEATURES: &str = "extra-experimental-features = nix-command flakes";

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

#[derive(Clone, Debug)]
pub struct Runner {
    path: OsString,
    trace: bool,
}

impl Runner {
    pub fn from_env() -> Self {
        Self::new(std::env::var_os("PATH").unwrap_or_default(), true)
    }

    pub fn new(path: impl Into<OsString>, trace: bool) -> Self {
        Self {
            path: path.into(),
            trace,
        }
    }

    pub fn path(&self) -> &OsStr {
        &self.path
    }

    pub fn prepend_path(&mut self, directories: &[PathBuf]) -> Result<(), String> {
        let mut entries: Vec<PathBuf> = directories.to_vec();
        entries.extend(std::env::split_paths(&self.path));
        self.path = std::env::join_paths(entries)
            .map_err(|error| format!("cannot extend PATH: {error}"))?;
        Ok(())
    }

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

    pub fn stdin_secret(mut self, secret: &Secret) -> Self {
        self.stdin = Input::Secret(secret.clone());
        self
    }

    pub fn stdout_null(mut self) -> Self {
        self.stdout_null = true;
        self
    }

    pub fn stderr_null(mut self) -> Self {
        self.stderr_null = true;
        self
    }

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
        let inherited: Vec<OsString> = std::env::vars_os().map(|(name, _)| name).collect();
        let nix_config = std::env::var_os("NIX_CONFIG");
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

    pub fn status(self) -> Result<(), String> {
        let (status, description) = self.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(failure(&description, status))
        }
    }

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
