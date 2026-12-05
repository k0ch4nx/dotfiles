use crate::context::{Context, Secret};

const SCALR_HOST: &str = "k0ch4nx.scalr.io";
const ENVIRONMENT_ID: &str = "env-v0pgfafrhal0sb1mm";
const WORKSPACE_NAME: &str = "nix-cache";
pub const EXPECTED_S3_ENDPOINT: &str =
    "https://6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com";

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
    pub endpoint: String,
    pub access_key_id: Secret,
    pub secret_access_key: Secret,
}

impl R2Credentials {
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

pub mod json {
    use std::collections::HashSet;
    use std::fmt;

    use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};

    pub use serde_json::Value;

    pub fn get<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a Value> {
        object.get(key)
    }

    pub fn parse(text: &str) -> Result<Value, String> {
        serde_json::from_str::<NoDuplicateKeys>(text).map_err(|error| error.to_string())?;
        serde_json::from_str(text).map_err(|error| error.to_string())
    }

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
