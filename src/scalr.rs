//! Cloudflare R2 credentials published as outputs of the `nix-cache` Scalr
//! workspace (formerly `scripts/lib/r2-terraform-outputs.sh`).
//!
//! - The Scalr token reaches curl only on stdin (`--config -`), never on the
//!   command line or on disk.
//! - Responses stay in memory; credentials are wrapped in [`Secret`] and
//!   never appear in error messages.
//! - Anything unexpected fails closed: a second page, zero or several
//!   matches, non-string or malformed values.

use crate::context::{Context, Secret};

const SCALR_HOST: &str = "k0ch4nx.scalr.io";
const ENVIRONMENT_ID: &str = "env-v0pgfafrhal0sb1mm";
const WORKSPACE_NAME: &str = "nix-cache";
pub const EXPECTED_S3_ENDPOINT: &str =
    "https://6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com";

/// Which R2 API token to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    ReadWrite,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::ReadOnly => "ro",
            Mode::ReadWrite => "rw",
        }
    }
}

#[derive(Clone, Debug)]
pub struct R2Credentials {
    pub bucket: String,
    /// Always [`EXPECTED_S3_ENDPOINT`].
    pub endpoint: String,
    pub access_key_id: Secret,
    pub secret_access_key: Secret,
}

impl R2Credentials {
    /// `s3://bucket?endpoint=<host>&scheme=https&region=auto` plus `extra`
    /// query parameters (e.g. `&priority=30`).
    pub fn cache_url(&self, extra: &str) -> String {
        let host = self
            .endpoint
            .strip_prefix("https://")
            .unwrap_or(&self.endpoint);
        format!(
            "s3://{}?endpoint={host}&scheme=https&region=auto{extra}",
            self.bucket
        )
    }
}

/// Reads the bucket, endpoint and `mode` access key from Scalr.
///
/// Uses `ctx.secrets.scalr_token`, decrypting it like 020 when unset.
pub fn read_r2_outputs(ctx: &Context, mode: Mode) -> Result<R2Credentials, String> {
    let token = match &ctx.secrets.scalr_token {
        Some(token) => token.clone(),
        None => crate::steps::secrets::scalr_token(ctx)
            .map_err(|error| format!("Failed to read the Scalr token: {error}"))?,
    };
    read_with_token(ctx, &token, mode)
}

fn read_with_token(ctx: &Context, token: &Secret, mode: Mode) -> Result<R2Credentials, String> {
    let config = curl_config(token)?;

    let workspaces = get_json(
        ctx,
        &config,
        &format!(
            "https://{SCALR_HOST}/api/iacp/v3/workspaces?filter%5Benvironment%5D={ENVIRONMENT_ID}&filter%5Bname%5D={WORKSPACE_NAME}&page%5Bsize%5D=100"
        ),
    )?;
    let workspace_id = find_workspace(&workspaces).map_err(|error| {
        format!("Scalr workspace lookup failed for environment {ENVIRONMENT_ID}: {error}")
    })?;
    if !is_workspace_id(&workspace_id) {
        return Err("Scalr returned an invalid workspace ID.".into());
    }

    let outputs = get_json(
        ctx,
        &config,
        &format!(
            "https://{SCALR_HOST}/api/iacp/v3/workspaces/{workspace_id}/outputs?sensitive=true"
        ),
    )?;
    credentials_from_outputs(&outputs, mode)
}

/// The curl configuration fed on stdin; it holds the token.
fn curl_config(token: &Secret) -> Result<Secret, String> {
    let token = token.expose();
    if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The Scalr token has an invalid value.".into());
    }
    let escaped = token.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(Secret::new(format!(
        "header = \"Authorization: Bearer {escaped}\"\n"
    )))
}

fn get_json(ctx: &Context, config: &Secret, url: &str) -> Result<json::Value, String> {
    let (ok, stdout) = ctx
        .command("curl")
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--max-redirs",
            "0",
            "--connect-timeout",
            "10",
            "--max-time",
            "60",
            "--config",
            "-",
            "--header",
            "Accept: application/vnd.api+json",
            "--header",
            "Content-Type: application/vnd.api+json",
            "--write-out",
            "\\n%{http_code}",
            url,
        ])
        .stdin_secret(config)
        .read()?;
    if !ok {
        return Err(format!("Scalr API request failed: {url}"));
    }
    let (body, status) = stdout
        .rsplit_once('\n')
        .ok_or_else(|| format!("Scalr API request failed: {url}"))?;
    if status != "200" {
        return Err(format!("Scalr API returned HTTP {status}: {url}"));
    }
    json::parse(body).map_err(|error| format!("Scalr API returned invalid JSON ({error}): {url}"))
}

/// The single page of a JSON:API list response.
fn single_page<'a>(response: &'a json::Value, what: &str) -> Result<&'a [json::Value], String> {
    let response = response
        .as_object()
        .ok_or_else(|| format!("Expected a Scalr {what} list"))?;
    if let Some(links) = json::get(response, "links")
        && let Some(links) = links.as_object()
        && let Some(next) = json::get(links, "next")
        && !next.is_null()
    {
        return Err(format!("Expected a single page of Scalr {what}"));
    }
    json::get(response, "data")
        .and_then(json::Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Expected a Scalr {what} list"))
}

fn find_workspace(response: &json::Value) -> Result<String, String> {
    let data = single_page(response, "workspaces")?;
    let is_match = |workspace: &&json::Value| -> bool {
        let Some(workspace) = workspace.as_object() else {
            return false;
        };
        let string_at = |path: &[&str]| -> Option<&str> {
            let mut value = json::get(workspace, path[0])?;
            for key in &path[1..] {
                value = json::get(value.as_object()?, key)?;
            }
            value.as_str()
        };
        string_at(&["type"]) == Some("workspaces")
            && string_at(&["attributes", "name"]) == Some(WORKSPACE_NAME)
            && string_at(&["relationships", "environment", "data", "id"]) == Some(ENVIRONMENT_ID)
    };
    let matches: Vec<&json::Value> = data.iter().filter(is_match).collect();
    let [workspace] = matches.as_slice() else {
        return Err("Expected exactly one matching Scalr workspace".into());
    };
    workspace
        .as_object()
        .and_then(|workspace| json::get(workspace, "id"))
        .and_then(json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Scalr returned an invalid workspace ID.".into())
}

fn is_workspace_id(id: &str) -> bool {
    id.strip_prefix("ws-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
    })
}

fn read_output(data: &[json::Value], name: &str) -> Result<String, String> {
    let invalid = || format!("Scalr workspace output {name} is unavailable or invalid.");
    let matches: Vec<&json::Value> = data
        .iter()
        .filter(|output| {
            output
                .as_object()
                .and_then(|output| json::get(output, "name"))
                .and_then(json::Value::as_str)
                == Some(name)
        })
        .collect();
    let [output] = matches.as_slice() else {
        return Err(invalid());
    };
    let value = output
        .as_object()
        .and_then(|output| json::get(output, "value"))
        .and_then(json::Value::as_str)
        .ok_or_else(invalid)?;
    if value.is_empty() || value.contains(['\n', '\r', '\t']) {
        return Err(invalid());
    }
    Ok(value.to_owned())
}

fn credentials_from_outputs(response: &json::Value, mode: Mode) -> Result<R2Credentials, String> {
    let data = single_page(response, "workspace outputs")?;
    let bucket = read_output(data, "bucket_name")?;
    let endpoint = read_output(data, "s3_endpoint")?;
    let access_key_id = read_output(data, &format!("r2_{}_access_key_id", mode.name()))?;
    let secret_access_key = read_output(data, &format!("r2_{}_secret_access_key", mode.name()))?;

    if !is_bucket_name(&bucket) {
        return Err("Scalr output bucket_name is not a valid R2 bucket name.".into());
    }
    if endpoint != EXPECTED_S3_ENDPOINT {
        return Err("Scalr output s3_endpoint is not the expected Cloudflare R2 endpoint.".into());
    }
    if !is_hex(&access_key_id, 32) {
        return Err(format!(
            "Scalr returned an invalid R2 {} access key ID.",
            mode.name()
        ));
    }
    if !is_hex(&secret_access_key, 64) {
        return Err(format!(
            "Scalr returned an invalid R2 {} secret access key.",
            mode.name()
        ));
    }

    Ok(R2Credentials {
        bucket,
        endpoint,
        access_key_id: Secret::new(access_key_id),
        secret_access_key: Secret::new(secret_access_key),
    })
}

/// `^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$`
fn is_bucket_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let edge = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (3..=63).contains(&bytes.len())
        && edge(&bytes[0])
        && edge(&bytes[bytes.len() - 1])
        && bytes.iter().all(|b| edge(b) || *b == b'-')
}

fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// JSON parsing with `serde_json`. Duplicate object keys are rejected (serde_json
/// would keep the last one); serde_json already rejects trailing characters,
/// lone surrogates, control characters in strings and nesting deeper than 128.
pub mod json {
    use std::collections::HashSet;
    use std::fmt;

    use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};

    pub use serde_json::Value;

    pub fn get<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a Value> {
        object.get(key)
    }

    /// Parses `text`, failing on duplicate object keys at any depth. Error
    /// messages never quote the input, which may hold secrets.
    pub fn parse(text: &str) -> Result<Value, String> {
        serde_json::from_str::<NoDuplicateKeys>(text).map_err(|error| error.to_string())?;
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

    /// Validates a JSON document without keeping it.
    struct NoDuplicateKeys;

    impl<'de> Deserialize<'de> for NoDuplicateKeys {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_any(Checker)
        }
    }

    struct Checker;

    impl<'de> Visitor<'de> for Checker {
        type Value = NoDuplicateKeys;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("any JSON value")
        }

        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(NoDuplicateKeys)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<NoDuplicateKeys>()?.is_some() {}
            Ok(NoDuplicateKeys)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut seen = HashSet::new();
            while let Some(key) = map.next_key::<String>()? {
                if !seen.insert(key) {
                    return Err(A::Error::custom("duplicate object key"));
                }
                map.next_value::<NoDuplicateKeys>()?;
            }
            Ok(NoDuplicateKeys)
        }
    }
}

#[cfg(test)]
pub mod test_support {
    //! Fixtures for a fake `curl` that answers the two Scalr requests.

    use std::path::Path;

    pub const WORKSPACE_ID: &str = "ws-fake0123";
    pub const BUCKET: &str = "fake-bucket";

    pub fn key_id(mode: &str) -> String {
        format!("{:0>32}", if mode == "ro" { "a1" } else { "b2" })
    }

    pub fn secret_key(mode: &str) -> String {
        format!("{:0>64}", if mode == "ro" { "c3" } else { "d4" })
    }

    pub fn workspaces_json() -> String {
        format!(
            r#"{{"data":[{{"id":"{WORKSPACE_ID}","type":"workspaces","attributes":{{"name":"nix-cache"}},"relationships":{{"environment":{{"data":{{"id":"env-v0pgfafrhal0sb1mm","type":"environments"}}}}}}}},{{"id":"ws-other","type":"workspaces","attributes":{{"name":"other"}},"relationships":{{"environment":{{"data":{{"id":"env-v0pgfafrhal0sb1mm"}}}}}}}}],"links":{{"next":null}}}}"#
        )
    }

    pub fn outputs_json() -> String {
        let mut outputs = vec![
            format!(r#"{{"name":"bucket_name","value":"{BUCKET}"}}"#),
            format!(
                r#"{{"name":"s3_endpoint","value":"{}"}}"#,
                super::EXPECTED_S3_ENDPOINT
            ),
        ];
        for mode in ["ro", "rw"] {
            outputs.push(format!(
                r#"{{"name":"r2_{mode}_access_key_id","value":"{}","sensitive":true}}"#,
                key_id(mode)
            ));
            outputs.push(format!(
                r#"{{"name":"r2_{mode}_secret_access_key","value":"{}","sensitive":true}}"#,
                secret_key(mode)
            ));
        }
        format!(r#"{{"data":[{}]}}"#, outputs.join(","))
    }

    /// Installs a fake `curl` in `bin` that records its stdin config in
    /// `log_dir/curl-config` and serves the fixtures.
    pub fn fake_curl(bin: &Path, log_dir: &Path) {
        std::fs::write(log_dir.join("workspaces.json"), workspaces_json()).unwrap();
        std::fs::write(log_dir.join("outputs.json"), outputs_json()).unwrap();
        crate::exec::fake::program(
            bin,
            "curl",
            &format!(
                r#"cat >'{dir}/curl-config'
printf '%s\n' "$*" >>'{dir}/curl-args'
for url; do :; done
case "$url" in
  *'/workspaces?'*) cat '{dir}/workspaces.json' ;;
  *'/outputs?sensitive=true') cat '{dir}/outputs.json' ;;
  *) exit 22 ;;
esac
printf '\n200'"#,
                dir = log_dir.display()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::json::parse;
    use super::*;
    use crate::context::test_support::context;
    use crate::testing::TempDir;

    #[test]
    fn json_parses_strictly() {
        assert_eq!(
            parse(r#" {"a": [1, -2.5e3, true, null, "x\u00e9\ud83d\ude00\n"]} "#).unwrap(),
            serde_json::json!({"a": [1, -2.5e3, true, null, "xé😀\n"]})
        );
        for invalid in [
            "",
            "{",
            "[1,]",
            r#"{"a":1,"a":2}"#,
            "01",
            "1.",
            r#""\x""#,
            "\"a\nb\"",
            r#""\ud83d""#,
            "nul",
            "{} {}",
            "{'a':1}",
            r#"{"data":[{"name":"x","name":"y"}]}"#,
            r#"[{"a":{"b":1,"b":1}}]"#,
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
        assert!(parse(&"[".repeat(200)).is_err());
    }

    #[test]
    fn follows_the_original_page_and_type_rules() {
        let workspaces = |links: &str| {
            parse(&test_support::workspaces_json().replace(r#""links":{"next":null}"#, links))
                .unwrap()
        };
        // `links` that is absent, null, not an object or without a non-null
        // `next` means a single page.
        for links in [
            r#""links":null"#,
            r#""links":"x""#,
            r#""links":{}"#,
            r#""meta":{}"#,
        ] {
            assert_eq!(
                find_workspace(&workspaces(links)).unwrap(),
                test_support::WORKSPACE_ID
            );
        }
        for next in [r#""x""#, "1", "{}", "[]", "false"] {
            let paged = workspaces(&format!(r#""links":{{"next":{next}}}"#));
            assert!(
                find_workspace(&paged).unwrap_err().contains("single page"),
                "{next}"
            );
        }
        // The workspace ID must be a string.
        let numeric = parse(&test_support::workspaces_json().replace(
            &format!(r#""id":"{}""#, test_support::WORKSPACE_ID),
            r#""id":7"#,
        ))
        .unwrap();
        assert!(find_workspace(&numeric).is_err());
        for response in [
            r#"{"data":null}"#,
            r#"{"data":"x"}"#,
            r#"{}"#,
            "null",
            r#""data""#,
        ] {
            assert!(
                find_workspace(&parse(response).unwrap()).is_err(),
                "{response}"
            );
        }

        // Outputs: the value must be a non-empty single-line string.
        let secret = test_support::secret_key("rw");
        for value in [
            "7".to_owned(),
            "null".to_owned(),
            "{}".to_owned(),
            format!(r#"["{secret}"]"#),
        ] {
            let outputs =
                parse(&test_support::outputs_json().replace(&format!(r#""{secret}""#), &value))
                    .unwrap();
            let error = credentials_from_outputs(&outputs, Mode::ReadWrite).unwrap_err();
            assert!(!error.contains(&secret), "{error}");
        }
        // A duplicate key that would hide a second value fails before use,
        // and the parser error does not quote the secret.
        let duplicated = test_support::outputs_json().replace(
            &format!(r#""value":"{secret}""#),
            &format!(r#""value":"{secret}","value":"{secret}""#),
        );
        let error = parse(&duplicated).unwrap_err();
        assert!(
            error.contains("duplicate object key") && !error.contains(&secret),
            "{error}"
        );
    }

    #[test]
    fn finds_exactly_one_workspace_on_a_single_page() {
        let response = parse(&test_support::workspaces_json()).unwrap();
        assert_eq!(
            find_workspace(&response).unwrap(),
            test_support::WORKSPACE_ID
        );

        let paged = parse(r#"{"data":[],"links":{"next":"https://x"}}"#).unwrap();
        assert!(find_workspace(&paged).unwrap_err().contains("single page"));

        let twice = test_support::workspaces_json().replace(
            "ws-other\",\"type\":\"workspaces\",\"attributes\":{\"name\":\"other\"",
            "ws-two\",\"type\":\"workspaces\",\"attributes\":{\"name\":\"nix-cache\"",
        );
        assert!(find_workspace(&parse(&twice).unwrap()).is_err());

        let other_env = test_support::workspaces_json().replace("env-v0pgfafrhal0sb1mm", "env-x");
        assert!(find_workspace(&parse(&other_env).unwrap()).is_err());
        assert!(find_workspace(&parse(r#"{"data":{}}"#).unwrap()).is_err());
        assert!(find_workspace(&parse("[]").unwrap()).is_err());

        assert!(is_workspace_id("ws-abc123"));
        for invalid in ["ws-", "ws-ABC", "ws-a/b", "env-abc", "ws-a b"] {
            assert!(!is_workspace_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn validates_outputs() {
        let response = parse(&test_support::outputs_json()).unwrap();
        let credentials = credentials_from_outputs(&response, Mode::ReadWrite).unwrap();
        assert_eq!(credentials.bucket, test_support::BUCKET);
        assert_eq!(
            credentials.access_key_id.expose(),
            test_support::key_id("rw")
        );
        assert_eq!(
            credentials.secret_access_key.expose(),
            test_support::secret_key("rw")
        );
        assert_eq!(
            credentials.cache_url("&priority=30"),
            "s3://fake-bucket?endpoint=6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com&scheme=https&region=auto&priority=30"
        );
        assert!(!format!("{credentials:?}").contains(&test_support::secret_key("rw")));

        let ro = credentials_from_outputs(&response, Mode::ReadOnly).unwrap();
        assert_eq!(ro.access_key_id.expose(), test_support::key_id("ro"));

        let swap =
            |from: &str, to: &str| parse(&test_support::outputs_json().replace(from, to)).unwrap();
        let cases = [
            swap(test_support::BUCKET, "Bad_Bucket"),
            swap(EXPECTED_S3_ENDPOINT, "https://evil.example"),
            swap(&test_support::key_id("rw"), "zz"),
            swap(&test_support::secret_key("rw"), "00"),
            swap(&format!("\"{}\"", test_support::BUCKET), "null"),
            swap(&format!("\"{}\"", test_support::BUCKET), "\"\""),
            swap(test_support::BUCKET, "a\\tb"),
            swap("\"bucket_name\"", "\"s3_endpoint\""),
            swap("{\"data\":[", "{\"links\":{\"next\":\"x\"},\"data\":["),
        ];
        for case in &cases {
            let error = credentials_from_outputs(case, Mode::ReadWrite).unwrap_err();
            assert!(!error.contains(&test_support::secret_key("rw")));
        }
    }

    #[test]
    fn bucket_names() {
        assert!(is_bucket_name("abc"));
        assert!(is_bucket_name("a-b-c0"));
        for invalid in ["ab", "-ab", "ab-", "aBc", "a_b", &"a".repeat(64)] {
            assert!(!is_bucket_name(invalid), "{invalid}");
        }
    }

    #[test]
    fn token_only_reaches_curl_on_stdin() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        test_support::fake_curl(&bin, temp.path());
        let mut ctx = context(&temp, "linux");
        ctx.secrets.scalr_token = Some(Secret::new("tok\"en\\x".into()));

        let credentials = read_r2_outputs(&ctx, Mode::ReadOnly).unwrap();
        assert_eq!(credentials.bucket, test_support::BUCKET);

        let config = std::fs::read_to_string(temp.path().join("curl-config")).unwrap();
        assert_eq!(
            config,
            "header = \"Authorization: Bearer tok\\\"en\\\\x\"\n"
        );
        let args = std::fs::read_to_string(temp.path().join("curl-args")).unwrap();
        assert!(!args.contains("tok\"en"));
        assert!(args.starts_with("-q --fail"));
        assert!(args.contains("--proto =https --max-redirs 0"));
        assert!(args.contains(&format!(
            "/workspaces/{}/outputs?sensitive=true",
            test_support::WORKSPACE_ID
        )));
    }

    #[test]
    fn rejects_bad_tokens_and_http_failures() {
        let temp = TempDir::new();
        let bin = temp.path().join("bin");
        let mut ctx = context(&temp, "linux");
        for token in ["", "a b", "a\nb"] {
            ctx.secrets.scalr_token = Some(Secret::new(token.into()));
            assert_eq!(
                read_r2_outputs(&ctx, Mode::ReadOnly).unwrap_err(),
                "The Scalr token has an invalid value."
            );
        }

        ctx.secrets.scalr_token = Some(Secret::new("token".into()));
        crate::exec::fake::program(&bin, "curl", "cat >/dev/null; printf '{}\\n404'");
        assert!(
            read_r2_outputs(&ctx, Mode::ReadOnly)
                .unwrap_err()
                .contains("HTTP 404")
        );
        crate::exec::fake::program(&bin, "curl", "cat >/dev/null; exit 22");
        assert!(
            read_r2_outputs(&ctx, Mode::ReadOnly)
                .unwrap_err()
                .starts_with("Scalr API request failed")
        );
        crate::exec::fake::program(&bin, "curl", "cat >/dev/null; printf 'nope\\n200'");
        assert!(
            read_r2_outputs(&ctx, Mode::ReadOnly)
                .unwrap_err()
                .contains("invalid JSON")
        );
    }
}
