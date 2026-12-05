//! 150 (macOS software updates) and 160 (Ubuntu packages and releases).

use crate::context::Context;

/// 150.
pub fn update_macos(context: &mut Context) -> Result<(), String> {
    if context.skip_updates || !context.is_darwin() {
        return Ok(());
    }
    context
        .command("softwareupdate")
        .args(["--install", "--all"])
        .status()
}

/// 160.
pub fn update_ubuntu(context: &mut Context) -> Result<(), String> {
    if context.skip_updates || !context.is_linux() {
        return Ok(());
    }

    for args in [
        &["apt-get", "update"][..],
        &["apt-get", "full-upgrade", "-y"],
        &["apt-get", "autoremove", "--purge", "-y"],
    ] {
        context.command("sudo").args(args).status()?;
    }

    if context
        .command("sudo")
        .args(["do-release-upgrade", "--check-dist-upgrade-only"])
        .succeeds()?
    {
        context.command("sudo").arg("do-release-upgrade").status()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support;
    use crate::exec::fake;
    use crate::testing::TempDir;

    fn log(temp: &TempDir) -> String {
        std::fs::read_to_string(temp.path().join("log")).unwrap_or_default()
    }

    #[test]
    fn macos_only_on_darwin() {
        for (os, expected) in [("macos", "softwareupdate --install --all\n"), ("linux", "")] {
            let temp = TempDir::new();
            fake::logger(
                &temp.path().join("bin"),
                "softwareupdate",
                &temp.path().join("log"),
                0,
            );
            let mut context = test_support::context(&temp, os);
            update_macos(&mut context).unwrap();
            assert_eq!(log(&temp), expected);
        }
    }

    /// `sudo do-release-upgrade --check-dist-upgrade-only` exits with
    /// `check_status`.
    fn ubuntu(os: &str, check_status: i32) -> (Result<(), String>, String) {
        let temp = TempDir::new();
        let log = temp.path().join("log");
        fake::program(
            &temp.path().join("bin"),
            "sudo",
            &format!(
                "printf '%s\\n' \"$*\" >>'{}'\n[ \"$*\" = 'do-release-upgrade --check-dist-upgrade-only' ] && exit {check_status}\nexit 0",
                log.display()
            ),
        );
        let mut context = test_support::context(&temp, os);
        let result = update_ubuntu(&mut context);
        (result, std::fs::read_to_string(log).unwrap_or_default())
    }

    #[test]
    fn ubuntu_upgrades_and_only_releases_when_available() {
        let base = "apt-get update\napt-get full-upgrade -y\napt-get autoremove --purge -y\ndo-release-upgrade --check-dist-upgrade-only\n";
        let (result, log) = ubuntu("linux", 1);
        result.unwrap();
        assert_eq!(log, base);
        let (result, log) = ubuntu("linux", 0);
        result.unwrap();
        assert_eq!(log, format!("{base}do-release-upgrade\n"));
        let (result, log) = ubuntu("macos", 0);
        result.unwrap();
        assert_eq!(log, "");
    }

    #[test]
    fn skip_updates_skips_both() {
        let temp = TempDir::new();
        fake::logger(
            &temp.path().join("bin"),
            "sudo",
            &temp.path().join("log"),
            0,
        );
        fake::logger(
            &temp.path().join("bin"),
            "softwareupdate",
            &temp.path().join("log"),
            0,
        );
        for os in ["macos", "linux"] {
            let mut context = test_support::context(&temp, os);
            context.skip_updates = true;
            update_macos(&mut context).unwrap();
            update_ubuntu(&mut context).unwrap();
        }
        assert_eq!(log(&temp), "");
    }
}
