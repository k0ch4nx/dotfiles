use anyhow::{Context as _, Result, bail};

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

pub fn run(context: &mut Context) -> Result<()> {
    context
        .command("nix-collect-garbage")
        .args(FLAGS)
        .status()?;

    let root = context.nix_profile_bin("nix-collect-garbage");
    let executable = std::os::unix::fs::PermissionsExt::mode(
        &root
            .metadata()
            .with_context(|| format!("{} is unavailable", root.display()))?
            .permissions(),
    ) & 0o111
        != 0;
    if !executable {
        bail!("{} is not executable", root.display());
    }

    context.command("sudo").arg(&root).args(FLAGS).status()
}
