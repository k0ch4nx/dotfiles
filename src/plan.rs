//! Validation of host, user and step selections. Everything fails closed.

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

/// Parses `all`, step numbers, step names and number ranges such as
/// `060-070`, separated by commas or whitespace. Returns the steps in
/// execution order without duplicates.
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

/// Rejects a selection that omits a step whose shell state another selected
/// step consumes, instead of silently adding or dropping steps.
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

/// The only selectable host, when exactly one is selectable.
pub fn default_host(hosts: &[Host]) -> Option<&Host> {
    let mut available = hosts.iter().filter(|host| host.is_available());
    match (available.next(), available.next()) {
        (Some(host), None) => Some(host),
        _ => None,
    }
}

/// The activation steps run as the invoking user, so only that user's Home
/// configuration can be selected.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(selection: &[&Step]) -> Vec<&'static str> {
        selection.iter().map(|step| step.number).collect()
    }

    fn host(name: &str, users: &[&str], unavailable: Option<&str>) -> Host {
        Host {
            name: name.into(),
            users: users.iter().map(|user| user.to_string()).collect(),
            unavailable: unavailable.map(Into::into),
        }
    }

    #[test]
    fn all_selects_every_step_in_order() {
        assert_eq!(parse_selection("all").unwrap().len(), STEPS.len());
        assert!(select_steps("all").is_ok());
    }

    #[test]
    fn accepts_numbers_names_and_ranges_in_execution_order() {
        let selection =
            parse_selection("170 060-070, prepare-terraform-auth 030-prepare-nix-cache 060")
                .unwrap();
        assert_eq!(numbers(&selection), ["020", "030", "060", "070", "170"]);
    }

    #[test]
    fn rejects_unknown_and_empty_selections() {
        assert!(parse_selection("").is_err());
        assert!(parse_selection(" , ").is_err());
        assert!(parse_selection("010").is_err());
        assert!(parse_selection("999-998").is_err());
        assert!(parse_selection("070-060").is_err());
        assert!(parse_selection("060;rm").is_err());
    }

    #[test]
    fn requirements_fail_closed() {
        let error = select_steps("070").unwrap_err();
        assert!(
            error.contains("070 activate-nix-configuration requires 060 build-nix-configuration")
        );

        for selection in ["030", "050", "080", "081", "030 050 080 081"] {
            let error = select_steps(selection).unwrap_err();
            assert!(
                error.contains("requires 020 prepare-terraform-auth"),
                "{selection}"
            );
        }

        assert!(select_steps("020 030 050 060 070 080 081").is_ok());
        assert!(select_steps("060").is_ok());
        assert!(select_steps("090-170").is_ok());
    }

    #[test]
    fn host_selection_fails_closed() {
        let hosts = [
            host("macbook-pro", &["k0ch4nx"], None),
            host("ubuntu-wsl", &["k0ch4nx"], Some("requires linux")),
        ];
        assert_eq!(
            select_host(&hosts, "macbook-pro").unwrap().name,
            "macbook-pro"
        );
        assert!(select_host(&hosts, "ubuntu-wsl").is_err());
        assert!(select_host(&hosts, "other").is_err());
        assert_eq!(default_host(&hosts).unwrap().name, "macbook-pro");
    }

    #[test]
    fn default_host_requires_a_unique_candidate() {
        let none = [host("a", &["u"], Some("no"))];
        assert!(default_host(&none).is_none());
        let two = [host("a", &["u"], None), host("b", &["u"], None)];
        assert!(default_host(&two).is_none());
    }

    #[test]
    fn user_must_exist_and_match_the_current_user() {
        let host = host("ubuntu-wsl", &["guest", "k0ch4nx"], None);
        assert_eq!(
            select_user(&host, "k0ch4nx", Some("k0ch4nx")).unwrap(),
            "k0ch4nx"
        );
        assert!(select_user(&host, "guest", Some("k0ch4nx")).is_err());
        assert!(select_user(&host, "nobody", Some("nobody")).is_err());
        assert!(select_user(&host, "k0ch4nx", None).is_err());
        assert_eq!(
            default_user(&host, Some("k0ch4nx")).as_deref(),
            Some("k0ch4nx")
        );
        assert_eq!(default_user(&host, Some("root")), None);
        assert_eq!(default_user(&host, None), None);
    }
}
