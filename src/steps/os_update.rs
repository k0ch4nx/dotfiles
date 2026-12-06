use anyhow::Result;

use crate::context::Context;

pub fn update_macos(context: &mut Context) -> Result<()> {
    if context.skip_updates || !context.is_darwin() {
        return Ok(());
    }
    context
        .command("softwareupdate")
        .args(["--install", "--all"])
        .status()
}

pub fn update_ubuntu(context: &mut Context) -> Result<()> {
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
