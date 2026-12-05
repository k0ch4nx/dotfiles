use std::time::Duration;

use crate::context::Context;

pub fn update_rust(context: &mut Context) -> Result<(), String> {
    if context.skip_updates {
        return Ok(());
    }
    context.command("rustup").arg("update").status()
}

pub fn update_opencode_plugins(context: &mut Context) -> Result<(), String> {
    update_opencode_plugins_with(context, Duration::from_secs(2))
}

const OPENCODE: &str = "opencode2";
const MAX_ATTEMPTS: u32 = 15;

fn update_opencode_plugins_with(context: &mut Context, delay: Duration) -> Result<(), String> {
    if context.skip_updates || context.runner.find(OPENCODE).is_none() {
        return Ok(());
    }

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
