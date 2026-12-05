//! 090 (rustup) and 140 (opencode plugins).

use std::time::Duration;

use crate::context::Context;

/// 090.
pub fn update_rust(context: &mut Context) -> Result<(), String> {
    if context.skip_updates {
        return Ok(());
    }
    context.command("rustup").arg("update").status()
}

/// 140.
pub fn update_opencode_plugins(context: &mut Context) -> Result<(), String> {
    update_opencode_plugins_with(context, Duration::from_secs(2))
}

const OPENCODE: &str = "opencode2";
const MAX_ATTEMPTS: u32 = 15;

fn update_opencode_plugins_with(context: &mut Context, delay: Duration) -> Result<(), String> {
    if context.skip_updates || context.runner.find(OPENCODE).is_none() {
        return Ok(());
    }

    // `[[ "$(opencode2 service status)" == http* ]]`
    let (_, status) = context
        .command(OPENCODE)
        .args(["service", "status"])
        .read()?;
    let was_running = status.trim_end_matches('\n').starts_with("http");
    if !was_running {
        context
            .command(OPENCODE)
            .args(["service", "start"])
            .stdout_null()
            .status()?;
    }

    // `opencode2 plugin check 2>/dev/null | grep -q '^Server'`
    for _ in 0..MAX_ATTEMPTS {
        let (_, check) = context
            .command(OPENCODE)
            .args(["plugin", "check"])
            .stderr_null()
            .read()?;
        if check.lines().any(|line| line.starts_with("Server")) {
            break;
        }
        std::thread::sleep(delay);
    }

    context
        .command(OPENCODE)
        .args(["plugin", "update"])
        .status()?;

    let restore = if was_running { "restart" } else { "stop" };
    context
        .command(OPENCODE)
        .args(["service", restore])
        .stdout_null()
        .status()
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
    fn rustup_update_honours_skip_updates() {
        let temp = TempDir::new();
        fake::logger(
            &temp.path().join("bin"),
            "rustup",
            &temp.path().join("log"),
            0,
        );
        let mut context = test_support::context(&temp, "macos");
        context.skip_updates = true;
        update_rust(&mut context).unwrap();
        assert_eq!(log(&temp), "");
        context.skip_updates = false;
        update_rust(&mut context).unwrap();
        assert_eq!(log(&temp), "rustup update\n");
    }

    /// A fake opencode2: `service status` prints `$STATUS`, `plugin check`
    /// prints `Server` from the `$READY_AFTER`th call on.
    fn opencode(temp: &TempDir, status: &str, ready_after: u32) {
        let log = temp.path().join("log");
        let count = temp.path().join("count");
        fake::program(
            &temp.path().join("bin"),
            OPENCODE,
            &format!(
                r#"printf '%s\n' "$*" >>'{log}'
case "$*" in
"service status") echo '{status}' ;;
"plugin check")
  n=$(( $(cat '{count}' 2>/dev/null || echo 0) + 1 )); echo "$n" >'{count}'
  echo 'Plugins'; [ "$n" -ge {ready_after} ] && echo 'Server ok'; echo noise >&2 ;;
"service start"|"service stop"|"service restart") echo ignored ;;
esac"#,
                log = log.display(),
                count = count.display()
            ),
        );
    }

    #[test]
    fn absent_opencode_is_skipped() {
        let temp = TempDir::new();
        let mut context = test_support::context(&temp, "macos");
        update_opencode_plugins_with(&mut context, Duration::ZERO).unwrap();
    }

    #[test]
    fn starts_and_stops_a_stopped_service() {
        let temp = TempDir::new();
        opencode(&temp, "not running", 3);
        let mut context = test_support::context(&temp, "macos");
        update_opencode_plugins_with(&mut context, Duration::ZERO).unwrap();
        assert_eq!(
            log(&temp),
            "service status\nservice start\nplugin check\nplugin check\nplugin check\nplugin update\nservice stop\n"
        );
    }

    #[test]
    fn restarts_a_running_service_and_gives_up_waiting_after_15_checks() {
        let temp = TempDir::new();
        opencode(&temp, "http://127.0.0.1:4096", 99);
        let mut context = test_support::context(&temp, "macos");
        update_opencode_plugins_with(&mut context, Duration::ZERO).unwrap();
        let log = log(&temp);
        assert_eq!(log.matches("plugin check").count(), 15);
        assert!(log.starts_with("service status\nplugin check\n"));
        assert!(log.ends_with("plugin update\nservice restart\n"));
    }

    #[test]
    fn skip_updates_skips() {
        let temp = TempDir::new();
        opencode(&temp, "x", 1);
        let mut context = test_support::context(&temp, "macos");
        context.skip_updates = true;
        update_opencode_plugins_with(&mut context, Duration::ZERO).unwrap();
        assert_eq!(log(&temp), "");
    }
}
