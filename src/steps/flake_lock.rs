use crate::context::{
    Context, GITHUB_TOKEN_VAR, NIX_CACHE_PRIVATE_KEY_VAR, SCALR_TOKEN_VAR, Secret,
};
use crate::exec::{NIX_FEATURES, Runner};

pub const WITHHELD: [&str; 4] = [
    SCALR_TOKEN_VAR,
    NIX_CACHE_PRIVATE_KEY_VAR,
    "NIX_CACHE_PRIVATE_KEY_FILE",
    GITHUB_TOKEN_VAR,
];

pub fn run(ctx: &mut Context) -> Result<(), String> {
    let nix_config = match std::env::var("NIX_CONFIG") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("NIX_CONFIG is not valid UTF-8".to_owned());
        }
    };
    run_with(ctx, nix_config)
}

const INVALID_TOKEN: &str = "The GitHub token has an invalid format.";

fn valid_github_token(token: &str) -> bool {
    (1..=255).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

pub(crate) fn nix_config(
    existing: Option<String>,
    token: Option<&Secret>,
) -> Result<Option<Secret>, String> {
    let Some(token) = token else {
        return Ok(None);
    };
    if !valid_github_token(token.expose()) {
        return Err(INVALID_TOKEN.to_owned());
    }
    let mut config = existing.unwrap_or_default();
    if !config.is_empty() {
        config.push('\n');
    }
    config.push_str(NIX_FEATURES);
    config.push_str("\naccess-tokens = github.com=");
    config.push_str(token.expose());
    Ok(Some(Secret::new(config)))
}

fn run_with(ctx: &Context, existing_nix_config: Option<String>) -> Result<(), String> {
    if ctx.skip_updates {
        return Ok(());
    }

    if ctx.dotfiles_dir.as_os_str().is_empty() {
        return Err("DOTFILES_DIR is not set".to_owned());
    }

    let runner = if ctx.ci {
        Runner::new(ctx.runner.path(), false)
    } else {
        ctx.runner.clone()
    };
    let config = nix_config(existing_nix_config, ctx.secrets.github_token.as_ref())?;

    let nix = |args: &[&str]| {
        let command = WITHHELD.iter().fold(
            runner
                .command("nix")
                .args(args)
                .current_dir(&ctx.dotfiles_dir),
            |command, name| command.env_remove(name),
        );
        match &config {
            Some(config) => command.secret_env("NIX_CONFIG", config),
            None => command,
        }
    };

    nix(&["flake", "update", "--accept-flake-config"]).status()?;
    nix(&[
        "run",
        "--accept-flake-config",
        "--set-env-var",
        "NIX_CONFIG",
        NIX_FEATURES,
        "--unset-env-var",
        GITHUB_TOKEN_VAR,
        ".#write-flake",
    ])
    .status()?;
    nix(&["flake", "lock", "--accept-flake-config"]).status()
}
