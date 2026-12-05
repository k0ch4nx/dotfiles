//! 170: collect Nix garbage for the user and for root.

use crate::context::Context;

const FLAGS: [&str; 8] = [
    "--delete-older-than",
    "1d",
    "--option",
    "keep-outputs",
    "false",
    "--option",
    "keep-derivations",
    "false",
];

pub fn run(context: &mut Context) -> Result<(), String> {
    context
        .command("nix-collect-garbage")
        .args(FLAGS)
        .status()?;

    let root = context.nix_profile_bin("nix-collect-garbage");
    let executable = std::os::unix::fs::PermissionsExt::mode(
        &root
            .metadata()
            .map_err(|error| format!("{} is unavailable: {error}", root.display()))?
            .permissions(),
    ) & 0o111
        != 0;
    if !executable {
        return Err(format!("{} is not executable", root.display()));
    }

    context.command("sudo").arg(&root).args(FLAGS).status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support;
    use crate::exec::fake;
    use crate::testing::TempDir;

    #[test]
    fn collects_for_the_user_then_root() {
        let temp = TempDir::new();
        let log = temp.path().join("log");
        fake::logger(&temp.path().join("bin"), "nix-collect-garbage", &log, 0);
        fake::logger(&temp.path().join("bin"), "sudo", &log, 0);
        fake::logger(
            &temp.path().join("profile/bin"),
            "nix-collect-garbage",
            &log,
            0,
        );
        let mut context = test_support::context(&temp, "macos");
        run(&mut context).unwrap();
        let flags =
            "--delete-older-than 1d --option keep-outputs false --option keep-derivations false";
        assert_eq!(
            std::fs::read_to_string(log).unwrap(),
            format!(
                "nix-collect-garbage {flags}\nsudo {} {flags}\n",
                temp.path()
                    .join("profile/bin/nix-collect-garbage")
                    .display()
            )
        );
    }

    #[test]
    fn missing_root_tool_fails_before_sudo() {
        let temp = TempDir::new();
        let log = temp.path().join("log");
        fake::logger(&temp.path().join("bin"), "nix-collect-garbage", &log, 0);
        fake::logger(&temp.path().join("bin"), "sudo", &log, 0);
        let mut context = test_support::context(&temp, "linux");
        assert!(run(&mut context).is_err());
        assert!(!std::fs::read_to_string(log).unwrap().contains("sudo"));
    }
}
