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

pub(crate) const INVALID_TOKEN: &str = "The GitHub token has an invalid format.";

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support::context;
    use crate::exec::fake;
    use crate::testing::TempDir;

    fn setup(status: i32) -> (TempDir, Context, std::path::PathBuf) {
        let temp = TempDir::new();
        let log = temp.path().join("log");
        let expected = temp.path().join("expected-config");
        let features = temp.path().join("features");
        std::fs::write(&features, NIX_FEATURES).unwrap();
        fake::program(
            &temp.path().join("bin"),
            "nix",
            &format!(
                r#"probe() {{ if [[ -z "${{!1+x}}" ]]; then printf unset; elif [[ "${{!1}}" == "$2" ]]; then printf ok; else printf other; fi; }}
probes() {{ printf 'cfg=%s gh=%s tf=%s key=%s keyfile=%s' "$(probe NIX_CONFIG "$1")" "$(probe GH_TOKEN ghp_fake)" "$(probe TF_TOKEN_k0ch4nx_scalr_io tf_fake)" "$(probe NIX_CACHE_PRIVATE_KEY key_fake)" "$(probe NIX_CACHE_PRIVATE_KEY_FILE /fake/key)"; }}
printf '%s|%s|%s\n' "$PWD" "$*" "$(probes "$(cat '{expected}')")" >>'{log}'
if [[ "$1" == run ]]; then
    shift
    while [[ $# -gt 0 ]]; do
        case "$1" in
        --set-env-var) export "$2=$3"; shift 3 ;;
        --unset-env-var) unset "$2"; shift 2 ;;
        *) shift ;;
        esac
    done
    printf 'app|%s\n' "$(probes "$(cat '{features}')")" >>'{log}'
    exit {status}
fi"#,
                expected = expected.display(),
                features = features.display(),
                log = log.display()
            ),
        );
        let ctx = context(&temp, "macos");
        std::fs::create_dir_all(&ctx.dotfiles_dir).unwrap();
        (temp, ctx, log)
    }

    fn expect_config(temp: &TempDir, config: &str) {
        std::fs::write(temp.path().join("expected-config"), config).unwrap();
    }

    fn default_config() -> String {
        match std::env::var("NIX_CONFIG") {
            Ok(caller) if !caller.is_empty() => format!("{caller}\n{NIX_FEATURES}"),
            _ => NIX_FEATURES.to_owned(),
        }
    }

    fn token_config() -> String {
        format!("substituters = x\n{NIX_FEATURES}\naccess-tokens = github.com=ghp_fake")
    }

    fn expected_log(dir: &std::path::Path) -> String {
        let dir = dir.display();
        let nix = "cfg=ok gh=unset tf=unset key=unset keyfile=unset";
        format!(
            "{dir}|flake update --accept-flake-config|{nix}\n\
             {dir}|run --accept-flake-config --set-env-var NIX_CONFIG {NIX_FEATURES} --unset-env-var GH_TOKEN .#write-flake|{nix}\n\
             app|{nix}\n\
             {dir}|flake lock --accept-flake-config|{nix}\n"
        )
    }

    #[test]
    fn runs_the_three_commands_in_the_checkout() {
        let (temp, ctx, log) = setup(0);
        expect_config(&temp, &default_config());
        run_with(&ctx, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(log).unwrap(),
            expected_log(&ctx.dotfiles_dir)
        );
    }

    fn passes_only_the_nix_access_token() {
        let (temp, mut ctx, log) = setup(0);
        ctx.ci = true;
        ctx.secrets.github_token = Some(Secret::new("ghp_fake".into()));
        ctx.secrets.scalr_token = Some(Secret::new("tf_fake".into()));
        ctx.secrets.nix_cache_private_key = Some(Secret::new("key_fake".into()));
        expect_config(&temp, &token_config());
        run_with(&ctx, Some("substituters = x".into())).unwrap();

        let log = std::fs::read_to_string(log).unwrap();
        assert_eq!(log, expected_log(&ctx.dotfiles_dir));
        for secret in ["ghp_fake", "tf_fake", "key_fake", "/fake/key"] {
            assert!(!log.contains(secret));
        }
    }

    #[test]
    fn passes_the_access_token_out_of_band() {
        passes_only_the_nix_access_token();

        let ctx_runner = Runner::new("", true);
        let token = Secret::new("ghp_fake".into());
        let config = nix_config(Some("a".into()), Some(&token)).unwrap().unwrap();
        let display = ctx_runner
            .command("nix")
            .secret_env("NIX_CONFIG", &config)
            .display();
        assert_eq!(display, "NIX_CONFIG=<redacted> nix");

        let ctx = context(&TempDir::new(), "macos");

        assert!(ctx.secrets.github_token.is_none());
        assert_eq!(
            nix_config(None, Some(&token)).unwrap().unwrap().expose(),
            format!("{NIX_FEATURES}\naccess-tokens = github.com=ghp_fake")
        );
        assert!(nix_config(Some("a".into()), None).unwrap().is_none());
    }

    #[test]
    fn accepts_github_token_formats() {
        for token in [
            "ghp_0123456789abcdefghijABCDEFGHIJ012345",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz",
            "gho_abc",
            "0123456789abcdef0123456789abcdef01234567",
        ] {
            let config = nix_config(Some("x = y".into()), Some(&Secret::new(token.into())))
                .unwrap()
                .unwrap();
            assert_eq!(
                config.expose(),
                format!("x = y\n{NIX_FEATURES}\naccess-tokens = github.com={token}")
            );
        }
    }

    #[test]
    fn rejects_tokens_that_could_inject_nix_config() {
        for token in [
            "",
            "ghp_fake\nextra-substituters = https://evil.example",
            "ghp_fake\rpost-build-hook = /tmp/x",
            "ghp_fake extra-trusted-public-keys",
            "ghp_fake\tx",
            "ghp_fake # comment",
            "ghp_fake=x",
            "ghp_fake\u{0}",
            "ghp_fake\u{7f}",
            "ghp_fäke",
            &"a".repeat(256),
        ] {
            let error = nix_config(None, Some(&Secret::new(token.into()))).unwrap_err();
            assert_eq!(error, INVALID_TOKEN);
        }

        let (_temp, mut ctx, log) = setup(0);
        ctx.secrets.github_token = Some(Secret::new("ghp_fake\nextra-x = injected".into()));
        let error = run_with(&ctx, None).unwrap_err();
        assert_eq!(error, INVALID_TOKEN);
        assert!(!error.contains("ghp_fake") && !error.contains("injected"));
        assert!(!log.exists());
    }

    const INHERITED_MARKER: &str = "BOOTSTRAP_TEST_FLAKE_LOCK_INHERITED";

    #[test]
    fn inherited_credentials_are_withheld() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "steps::flake_lock::tests::inherited_environment_child",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(INHERITED_MARKER, "1")
            .env("GH_TOKEN", "ghp_fake")
            .env("TF_TOKEN_k0ch4nx_scalr_io", "tf_fake")
            .env("NIX_CACHE_PRIVATE_KEY", "key_fake")
            .env("NIX_CACHE_PRIVATE_KEY_FILE", "/fake/key")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        for secret in ["ghp_fake", "tf_fake", "key_fake", "/fake/key"] {
            assert!(!stdout.contains(secret) && !stderr.contains(secret));
        }
    }

    #[test]
    #[ignore = "run by inherited_credentials_are_withheld"]
    fn inherited_environment_child() {
        if std::env::var_os(INHERITED_MARKER).is_none() {
            return;
        }
        passes_only_the_nix_access_token();

        let (temp, ctx, log) = setup(0);
        expect_config(&temp, &default_config());
        run_with(&ctx, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(log).unwrap(),
            expected_log(&ctx.dotfiles_dir)
        );
    }

    #[test]
    fn stops_at_the_first_failure_and_honours_skip_updates() {
        let (temp, mut ctx, log) = setup(4);
        expect_config(&temp, &default_config());
        let error = run_with(&ctx, None).unwrap_err();
        assert_eq!(
            error,
            format!(
                "nix run --accept-flake-config --set-env-var NIX_CONFIG '{NIX_FEATURES}' --unset-env-var GH_TOKEN .#write-flake exited with status 4"
            )
        );
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 3);

        std::fs::remove_file(&log).unwrap();
        ctx.skip_updates = true;
        run_with(&ctx, None).unwrap();
        assert!(!log.exists());
    }
}
