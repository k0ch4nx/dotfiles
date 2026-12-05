use std::path::PathBuf;

use crate::inventory::Host;
use crate::steps::{self, STEPS, Step};

#[derive(Debug)]
pub struct Plan {
    pub dotfiles_dir: PathBuf,
    pub host: String,
    pub user: String,
    pub steps: Vec<&'static Step>,
}

fn lookup(token: &str) -> Result<&'static Step, String> {
    STEPS
        .iter()
        .find(|step| {
            step.number == token
                || step.name == token
                || format!("{}-{}", step.number, step.name) == token
        })
        .ok_or_else(|| format!("unknown step: {token}"))
}

fn is_step_number(token: &str) -> bool {
    token.len() == 3 && token.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn parse_selection(input: &str) -> Result<Vec<&'static Step>, String> {
    let tokens: Vec<&str> = input
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .collect();

    if tokens.is_empty() {
        return Err("no steps were selected".to_owned());
    }

    let mut selected = vec![false; STEPS.len()];
    for token in tokens {
        if token == "all" {
            selected.iter_mut().for_each(|flag| *flag = true);
            continue;
        }

        if let Some((first, last)) = token.split_once('-')
            && is_step_number(first)
            && is_step_number(last)
        {
            let first = lookup(first)?;
            let last = lookup(last)?;
            if first.number > last.number {
                return Err(format!("invalid step range: {token}"));
            }
            for (index, step) in STEPS.iter().enumerate() {
                if step.number >= first.number && step.number <= last.number {
                    selected[index] = true;
                }
            }
            continue;
        }

        let step = lookup(token)?;
        let index = STEPS
            .iter()
            .position(|candidate| candidate == step)
            .unwrap();
        selected[index] = true;
    }

    Ok(STEPS
        .iter()
        .zip(selected)
        .filter_map(|(step, selected)| selected.then_some(step))
        .collect())
}

pub fn check_requirements(selection: &[&'static Step]) -> Result<(), String> {
    let mut problems = Vec::new();
    for step in selection {
        for required in step.requires {
            if !selection
                .iter()
                .any(|candidate| candidate.number == *required)
            {
                let dependency = steps::find(required).expect("known requirement");
                problems.push(format!("{} requires {}", step.label(), dependency.label()));
            }
        }
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the step selection is incomplete: {}",
            problems.join("; ")
        ))
    }
}

pub fn select_steps(input: &str) -> Result<Vec<&'static Step>, String> {
    let selection = parse_selection(input)?;
    check_requirements(&selection)?;
    Ok(selection)
}

pub fn select_host<'a>(hosts: &'a [Host], name: &str) -> Result<&'a Host, String> {
    let host = hosts
        .iter()
        .find(|host| host.name == name)
        .ok_or_else(|| format!("unknown host: {name}"))?;

    match &host.unavailable {
        Some(reason) => Err(format!("host {name} is unavailable: {reason}")),
        None => Ok(host),
    }
}

pub fn default_host(hosts: &[Host]) -> Option<&Host> {
    let mut available = hosts.iter().filter(|host| host.is_available());
    match (available.next(), available.next()) {
        (Some(host), None) => Some(host),
        _ => None,
    }
}

pub fn select_user(host: &Host, name: &str, current_user: Option<&str>) -> Result<String, String> {
    if !host.users.iter().any(|user| user == name) {
        return Err(format!("host {} has no user {name}", host.name));
    }

    match current_user {
        Some(current) if current == name => Ok(name.to_owned()),
        Some(current) => Err(format!(
            "user {name} does not match the current user {current}"
        )),
        None => Err("cannot determine the current user with `id -un`".to_owned()),
    }
}

pub fn default_user(host: &Host, current_user: Option<&str>) -> Option<String> {
    let current = current_user?;
    select_user(host, current, Some(current)).ok()
}
