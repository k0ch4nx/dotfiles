use std::io::{BufRead, Write};

use crate::inventory::Host;
use crate::plan::{self, Plan};
use crate::steps::{STEPS, Step};

pub struct Prompt<R, W> {
    input: R,
    output: W,
}

impl<R: BufRead, W: Write> Prompt<R, W> {
    pub fn new(input: R, output: W) -> Self {
        Self { input, output }
    }

    fn ask(&mut self, question: &str) -> Result<String, String> {
        write!(self.output, "{question}").map_err(|error| error.to_string())?;
        self.output.flush().map_err(|error| error.to_string())?;

        let mut line = String::new();
        let read = self
            .input
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("input ended before a selection was made".to_owned());
        }
        Ok(line.trim().to_owned())
    }

    fn say(&mut self, text: &str) -> Result<(), String> {
        writeln!(self.output, "{text}").map_err(|error| error.to_string())
    }

    fn choose<T>(
        &mut self,
        question: &str,
        default: Option<&str>,
        mut choose: impl FnMut(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        let question = match default {
            Some(default) => format!("{question} [{default}]: "),
            None => format!("{question}: "),
        };
        loop {
            let answer = self.ask(&question)?;
            let answer = match (answer.is_empty(), default) {
                (true, Some(default)) => default.to_owned(),
                (true, None) => continue,
                (false, _) => answer,
            };
            match choose(&answer) {
                Ok(value) => return Ok(value),
                Err(error) => self.say(&format!("error: {error}"))?,
            }
        }
    }

    pub fn host<'a>(&mut self, hosts: &'a [Host]) -> Result<&'a Host, String> {
        self.say("Hosts:")?;
        for (index, host) in hosts.iter().enumerate() {
            let note = match &host.unavailable {
                Some(reason) => format!(" (unavailable: {reason})"),
                None => String::new(),
            };
            self.say(&format!("  {}) {}{note}", index + 1, host.name))?;
        }

        let default = plan::default_host(hosts).map(|host| host.name.clone());
        self.choose("Host", default.as_deref(), |answer| {
            let name = answer
                .parse::<usize>()
                .ok()
                .and_then(|number| hosts.get(number.checked_sub(1)?))
                .map_or(answer, |host| host.name.as_str());
            plan::select_host(hosts, name)
        })
    }

    pub fn user(&mut self, host: &Host, current_user: Option<&str>) -> Result<String, String> {
        self.say(&format!(
            "Users of {}: {}",
            host.name,
            host.users.join(", ")
        ))?;
        let default = plan::default_user(host, current_user);
        self.choose("User", default.as_deref(), |answer| {
            plan::select_user(host, answer, current_user)
        })
    }

    pub fn steps(&mut self) -> Result<Vec<&'static Step>, String> {
        self.say("Steps (010 install-nix and the checkout already ran):")?;
        for step in STEPS {
            let requires = if step.requires.is_empty() {
                String::new()
            } else {
                format!(" (requires {})", step.requires.join(", "))
            };
            self.say(&format!("  {}{requires}", step.label()))?;
        }
        self.say("Enter `all`, step numbers, names or ranges such as 060-070.")?;
        self.choose("Steps", Some("all"), plan::select_steps)
    }

    pub fn confirm(&mut self, plan: &Plan) -> Result<bool, String> {
        self.say(&summary(plan))?;
        let answer = self.ask("Run these steps? [y/N]: ")?;
        Ok(matches!(answer.as_str(), "y" | "Y" | "yes" | "YES" | "Yes"))
    }
}

pub fn summary(plan: &Plan) -> String {
    let mut text = format!(
        "Bootstrap {}@{} in {}:",
        plan.user,
        plan.host,
        plan.dotfiles_dir.display()
    );
    for step in &plan.steps {
        text.push_str(&format!("\n  {}", step.label()));
    }
    text
}
