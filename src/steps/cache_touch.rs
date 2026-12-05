//! 081: refresh the R2 objects of the configuration closure so lifecycle
//! rules keep them (formerly `scripts/steps/081-touch-nix-cache.sh`).
//!
//! - A per-scope marker object (`_touch/<scope>`) limits refreshes to one
//!   per day; it is only written after every object was refreshed.
//! - Objects are resolved and refreshed by 32 workers with three attempts
//!   each. A NAR that disappeared (`NoSuchKey`) is repaired by deleting its
//!   `.narinfo`, copying the store path again and verifying the upload.
//! - R2 keys reach `aws` and `nix` only through the environment.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::context::{Context, Secret, StorePath};
use crate::exec::{Cmd, Runner};
use crate::scalr::{self, Mode};
use crate::steps::cache_push;

const MIN_INTERVAL: u64 = 86_400;
const WORKERS: usize = 32;
const ATTEMPTS: usize = 3;

/// Inputs that live outside [`Context`], plus seams for tests.
pub(crate) struct Options {
    /// `NIX_CACHE_TARGET`
    pub target: Option<String>,
    /// `R2_TOUCH_SCOPE`
    pub scope: Option<String>,
    /// `R2_TOUCH_ID`
    pub touch_id: Option<String>,
    /// The `aws` program; `None` builds `nixpkgs#awscli2` like the
    /// `nix shell nixpkgs#awscli2` re-exec did.
    pub aws: Option<PathBuf>,
    pub sleep: fn(Duration),
    pub now: fn() -> u64,
}

impl Options {
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            target: var("NIX_CACHE_TARGET"),
            scope: var("R2_TOUCH_SCOPE"),
            touch_id: var("R2_TOUCH_ID"),
            aws: None,
            sleep: std::thread::sleep,
            now: unix_now,
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

pub fn run(ctx: &mut Context) -> Result<(), String> {
    run_with(ctx, &Options::from_env())
}

pub(crate) fn run_with(ctx: &Context, options: &Options) -> Result<(), String> {
    let r2 = scalr::read_r2_outputs(ctx, Mode::ReadWrite)?;

    let touch_id = match &options.touch_id {
        Some(id) => id.clone(),
        None => default_touch_id((options.now)()),
    };
    if !is_touch_id(&touch_id) {
        return Err("R2_TOUCH_ID must contain 1-128 letters, numbers, periods, colons, underscores, or hyphens.".into());
    }

    let aws = match &options.aws {
        Some(aws) => aws.clone(),
        None => build_aws(ctx)?,
    };

    let touch = Touch {
        // Per-object commands are not traced, as `set +x` did.
        runner: Runner::new(ctx.runner.path().to_owned(), false),
        aws,
        endpoint: r2.endpoint.clone(),
        bucket: r2.bucket.clone(),
        access_key_id: r2.access_key_id.clone(),
        secret_access_key: r2.secret_access_key.clone(),
        touch_id,
        sleep: options.sleep,
        now: options.now,
    };

    let scope = match &options.scope {
        Some(scope) => scope.clone(),
        None if ctx.is_darwin() => "darwin".into(),
        None if ctx.platform.wsl => "wsl".into(),
        None => "linux".into(),
    };
    if scope.is_empty()
        || !scope
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(
            "R2_TOUCH_SCOPE must contain only letters, numbers, periods, underscores, or hyphens."
                .into(),
        );
    }
    let marker = format!("_touch/{scope}");

    if let Some(age) = touch.marker_age(&marker)
        && age < MIN_INTERVAL
    {
        println!(
            "Skipping touch: last refresh was {age}s ago (marker {marker}, interval {MIN_INTERVAL}s)."
        );
        return Ok(());
    }

    let closure = cache_push::closure(ctx, options.target.as_deref(), "cache-touch")?;
    touch.refresh_closure(ctx, &closure, &marker)
}

fn build_aws(ctx: &Context) -> Result<PathBuf, String> {
    let out = ctx
        .command("nix")
        .args([
            "build",
            "--accept-flake-config",
            "--no-link",
            "--print-out-paths",
            "nixpkgs#awscli2^out",
        ])
        .output()?;
    let aws = StorePath::parse(out.trim_end_matches('\n'))?
        .path()
        .join("bin/aws");
    if !aws.is_file() {
        return Err(format!("{} is not executable", aws.display()));
    }
    Ok(aws)
}

/// `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`
fn is_touch_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(b))
}

/// `date -u +%Y%m%dT%H%M%SZ` followed by the process ID and a nonce.
fn default_touch_id(now: u64) -> String {
    let (year, month, day) = civil_from_days((now / 86_400) as i64);
    let seconds = now % 86_400;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z-{}-{nonce}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        std::process::id()
    )
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Runs `job` on every item with up to [`WORKERS`] threads, keeping order.
fn parallel<T: Sync, R: Send>(items: &[T], job: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut results: Vec<(usize, R)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS.min(items.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            break done;
                        };
                        done.push((index, job(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("touch worker panicked"))
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

fn one_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\n', " ")
}

/// The `URL:` field of a narinfo; it becomes an object key.
fn narinfo_url(narinfo: &str) -> Option<String> {
    let url = narinfo
        .lines()
        .find_map(|line| line.strip_prefix("URL: "))?;
    let url = url.split(": ").next().unwrap_or_default();
    let valid = !url.is_empty()
        && !url.starts_with('/')
        && !url.split('/').any(|part| part == "..")
        && url.chars().all(|c| c.is_ascii_graphic());
    valid.then(|| url.to_owned())
}

fn store_hash(path: &StorePath) -> &str {
    let name = path
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    &name[..32.min(name.len())]
}

struct Touch {
    runner: Runner,
    aws: PathBuf,
    endpoint: String,
    bucket: String,
    access_key_id: Secret,
    secret_access_key: Secret,
    touch_id: String,
    sleep: fn(Duration),
    now: fn() -> u64,
}

struct Failure {
    key: String,
    message: String,
}

impl Touch {
    fn credentials<'a>(&self, command: Cmd<'a>) -> Cmd<'a> {
        command
            .secret_env("AWS_ACCESS_KEY_ID", &self.access_key_id)
            .secret_env("AWS_SECRET_ACCESS_KEY", &self.secret_access_key)
            .env("AWS_ENDPOINT_URL", &self.endpoint)
    }

    fn aws<'a>(&'a self, kind: &str, operation: &str) -> Cmd<'a> {
        self.credentials(self.runner.command(&self.aws))
            .args([kind, operation, "--endpoint-url", &self.endpoint])
            .stdin_null()
    }

    /// Retries `attempt` up to [`ATTEMPTS`] times, sleeping a second between
    /// failures; returns the last error.
    fn retry<T>(&self, mut attempt: impl FnMut() -> Result<T, String>) -> Result<T, String> {
        let mut last = String::new();
        for index in 0..ATTEMPTS {
            match attempt() {
                Ok(value) => return Ok(value),
                Err(error) => last = error,
            }
            if index + 1 < ATTEMPTS {
                (self.sleep)(Duration::from_secs(1));
            }
        }
        Err(last)
    }

    fn run_aws(&self, command: Cmd<'_>) -> Result<String, String> {
        let output = command.capture()?;
        if output.success() {
            Ok(output.stdout_text())
        } else {
            Err(one_line(&output.stderr))
        }
    }

    fn marker_age(&self, marker: &str) -> Option<u64> {
        let command = self.aws("s3api", "head-object").args([
            "--bucket",
            &self.bucket,
            "--key",
            marker,
            "--query",
            "Metadata.unixepoch",
            "--output",
            "text",
        ]);
        let epoch = match self.run_aws(command) {
            Ok(epoch) => epoch,
            Err(error) => {
                if !error.contains("404") && !error.contains("NoSuchKey") {
                    eprintln!("Warning: failed to read the touch marker {marker}: {error}");
                }
                return None;
            }
        };
        let epoch = epoch.trim_end_matches('\n');
        let valid = epoch.len() == 10
            && !epoch.starts_with('0')
            && epoch.bytes().all(|b| b.is_ascii_digit());
        if !valid {
            return None;
        }
        // A marker from the future is not trusted.
        (self.now)().checked_sub(epoch.parse().ok()?)
    }

    fn read_narinfo(&self, hash: &str) -> Result<String, String> {
        self.retry(|| {
            self.aws("s3", "cp")
                .arg(format!("s3://{}/{hash}.narinfo", self.bucket))
                .arg("-")
                .stderr_null()
                .read()
                .and_then(|(ok, text)| if ok { Ok(text) } else { Err(String::new()) })
        })
    }

    fn copy_object(&self, key: &str) -> Result<(), String> {
        self.retry(|| {
            // R2 MERGE retains source standard and custom metadata.
            let command = self.aws("s3api", "copy-object").args([
                "--bucket",
                &self.bucket,
                "--key",
                key,
                "--copy-source",
                &format!("{}/{key}", self.bucket),
                "--metadata-directive",
                "MERGE",
                "--metadata",
                &format!("nix-cache-touch={}", self.touch_id),
            ]);
            self.run_aws(command.stdout_null()).map(drop)
        })
    }

    fn head_object(&self, key: &str) -> Result<(), String> {
        let command =
            self.aws("s3api", "head-object")
                .args(["--bucket", &self.bucket, "--key", key]);
        self.run_aws(command).map(drop)
    }

    fn refresh_closure(
        &self,
        ctx: &Context,
        closure: &[StorePath],
        marker: &str,
    ) -> Result<(), String> {
        // Resolve `<hash>.narinfo` and the NAR it points to.
        let resolved = parallel(closure, |path| {
            let hash = store_hash(path);
            let narinfo = self.read_narinfo(hash).unwrap_or_default();
            narinfo_url(&narinfo)
                .map(|url| (hash.to_owned(), url))
                .ok_or_else(|| format!("read {hash}.narinfo"))
        });
        let (resolved, unresolved): (Vec<_>, Vec<_>) =
            resolved.into_iter().partition(Result::is_ok);
        if !unresolved.is_empty() {
            eprintln!("Failed to resolve cache objects:");
            for error in unresolved.into_iter().filter_map(Result::err) {
                eprintln!("{error}");
            }
            return Err("Failed to resolve cache objects.".into());
        }

        let mut keys = BTreeSet::new();
        let mut parents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (hash, url) in resolved.into_iter().filter_map(Result::ok) {
            keys.insert(format!("{hash}.narinfo"));
            keys.insert(url.clone());
            parents.entry(url).or_default().insert(hash);
        }
        let keys: Vec<String> = keys.into_iter().collect();
        let total = keys.len();
        println!("Refreshing {total} objects...");

        let failures: Vec<Failure> = parallel(&keys, |key| {
            self.copy_object(key).err().map(|error| Failure {
                key: key.clone(),
                message: if error.is_empty() {
                    format!("refresh {key}")
                } else {
                    format!("refresh {key}: {error}")
                },
            })
        })
        .into_iter()
        .flatten()
        .collect();

        let mut log: Vec<String> = failures.iter().map(|f| f.message.clone()).collect();
        let (missing, others): (Vec<&Failure>, Vec<&Failure>) = failures
            .iter()
            .partition(|f| f.key.starts_with("nar/") && f.message.contains("NoSuchKey"));
        let missing: BTreeSet<&str> = missing.iter().map(|f| f.key.as_str()).collect();

        let mut repaired = true;
        if !missing.is_empty() {
            println!("Repairing {} stale objects...", missing.len());
            for nar_key in &missing {
                let hashes = parents.get(*nar_key).cloned().unwrap_or_default();
                repaired &= self.repair(ctx, closure, nar_key, &hashes, &mut log);
            }
        }

        if !failures.is_empty() {
            // Unlike the shell version, a failure that is not a repairable
            // missing NAR (e.g. a missing `.narinfo`) is never ignored.
            if repaired && others.is_empty() {
                println!("Repaired {} stale objects.", missing.len());
            } else {
                eprintln!("Failed to refresh cache objects:");
                for line in &log {
                    eprintln!("{line}");
                }
                return Err("Failed to refresh cache objects.".into());
            }
        }

        if total == 0 {
            return Err("No cache objects were refreshed; not updating the touch marker.".into());
        }

        self.retry(|| {
            let command = self.aws("s3api", "put-object").args([
                "--bucket",
                &self.bucket,
                "--key",
                marker,
                "--metadata",
                &format!(
                    "nix-cache-touch={},unixepoch={}",
                    self.touch_id,
                    (self.now)()
                ),
            ]);
            self.run_aws(command.stdout_null()).map(drop)
        })
        .map_err(|error| {
            eprintln!("put-object {marker}: {error}");
            format!("Failed to update the touch marker {marker}.")
        })?;

        println!("Refreshed {total} objects (marker {marker} updated).");
        Ok(())
    }

    /// Re-uploads the store paths whose narinfo points at the missing
    /// `nar_key`, then refreshes the new objects. Progress goes to `log`.
    fn repair(
        &self,
        ctx: &Context,
        closure: &[StorePath],
        nar_key: &str,
        hashes: &BTreeSet<String>,
        log: &mut Vec<String>,
    ) -> bool {
        if hashes.is_empty() {
            log.push(format!("repair {nar_key}: no parent mapping"));
            return false;
        }
        let mut ok = true;
        let mut store_paths = Vec::new();
        for hash in hashes {
            let Some(path) = closure.iter().find(|path| store_hash(path) == hash) else {
                log.push(format!("repair {nar_key}: no store path for parent {hash}"));
                ok = false;
                continue;
            };
            store_paths.push(path.clone());
            let removed = self.retry(|| {
                let command = self
                    .aws("s3", "rm")
                    .arg(format!("s3://{}/{hash}.narinfo", self.bucket));
                self.run_aws(command.stdout_null()).map(drop)
            });
            match removed {
                Ok(()) => log.push(format!("repair {nar_key}: removed {hash}.narinfo")),
                Err(error) if error.is_empty() => {
                    log.push(format!("repair {nar_key}: remove {hash}.narinfo failed"));
                    ok = false;
                }
                Err(error) => {
                    log.push(format!(
                        "repair {nar_key}: remove {hash}.narinfo failed: {error}"
                    ));
                    ok = false;
                }
            }
        }
        if store_paths.is_empty() {
            log.push(format!("repair {nar_key}: no store paths to copy"));
            return false;
        }

        let cache = format!(
            "s3://{}?endpoint={}&scheme=https&region=auto",
            self.bucket, self.endpoint
        );
        let manifest = cache_push::manifest(&store_paths);
        let copied = self.retry(|| {
            let copy = self
                .credentials(self.runner.command("nix"))
                .args([
                    "copy",
                    "--accept-flake-config",
                    "--impure",
                    "--no-update-lock-file",
                    "--option",
                    "narinfo-cache-positive-ttl",
                    "0",
                    "--option",
                    "narinfo-cache-negative-ttl",
                    "0",
                    "--to",
                    &cache,
                    "--stdin",
                ])
                .current_dir(&ctx.dotfiles_dir)
                .stdin_bytes(manifest.clone())
                .capture()?;
            if !copy.success() {
                return Err(format!("copy failed: {}", one_line(&copy.stderr)));
            }
            self.verify(hashes)
                .map_err(|error| format!("verify failed: {error}"))
        });
        let retouch = match copied {
            Ok(retouch) => retouch,
            Err(error) => {
                log.push(format!("repair {nar_key}: {error}"));
                return false;
            }
        };
        log.push(format!(
            "repair {nar_key}: copied {}",
            manifest.replace('\n', " ")
        ));

        for key in &retouch {
            match self.copy_object(key) {
                Ok(()) => log.push(format!("repair {nar_key}: retouched {key}")),
                Err(error) => {
                    log.push(format!("repair {nar_key}: retouch {key} failed: {error}"));
                    ok = false;
                }
            }
        }
        if ok {
            log.push(format!("repair {nar_key}: ok"));
        }
        ok
    }

    /// Checks every uploaded narinfo and its NAR; returns the keys to retouch.
    fn verify(&self, hashes: &BTreeSet<String>) -> Result<BTreeSet<String>, String> {
        let mut keys = BTreeSet::new();
        for hash in hashes {
            let narinfo = format!("{hash}.narinfo");
            self.head_object(&narinfo)
                .map_err(|error| format!("head-object {narinfo}: {error}"))?;
            let text = self
                .aws("s3", "cp")
                .arg(format!("s3://{}/{narinfo}", self.bucket))
                .arg("-")
                .stderr_null()
                .read()?
                .1;
            let url = narinfo_url(&text).ok_or_else(|| format!("no URL in {narinfo}"))?;
            self.head_object(&url)
                .map_err(|error| format!("head-object {url}: {error}"))?;
            keys.insert(narinfo);
            keys.insert(url);
        }
        Ok(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::test_support::context;
    use crate::exec::fake;
    use crate::scalr::test_support as scalr_fixture;
    use crate::steps::cache_push::tests::PATHS;
    use crate::testing::TempDir;

    const NOW: u64 = 1_800_000_000;

    fn no_sleep(_: Duration) {}
    fn now() -> u64 {
        NOW
    }

    /// A fake S3 backed by `store/<key>` files, logging to `aws.log`.
    /// `copy-object` of a key listed in `missing` fails with NoSuchKey until
    /// the key is uploaded again by the fake `nix copy`.
    fn setup(temp: &TempDir) -> (Context, Options) {
        let bin = temp.path().join("bin");
        let d = temp.path().display().to_string();
        scalr_fixture::fake_curl(&bin, temp.path());
        let aws = fake::program(
            &temp.path().join("aws-bin"),
            "aws",
            &format!(
                r#"d='{d}'
[ "$AWS_SECRET_ACCESS_KEY" = '{secret}' ] || exit 99
[ "$AWS_ENDPOINT_URL" = "$4" ] || exit 98
printf '%s\n' "$*" >>"$d/aws.log"
key=''; prev=''
for a; do [ "$prev" = --key ] && key="$a"; prev="$a"; done
case "$1 $2" in
  's3 cp') f="$d/store/${{5#s3://fake-bucket/}}"; [ -f "$f" ] && cat "$f" ;;
  's3 rm') rm -f "$d/store/${{5#s3://fake-bucket/}}" ;;
  's3api head-object')
    case "$key" in
      _touch/*) [ -f "$d/marker" ] && cat "$d/marker" || {{ echo 'An error occurred (404) when calling the HeadObject operation: Not Found' >&2; exit 254; }} ;;
      *) [ -f "$d/store/$key" ] || {{ echo 404 >&2; exit 254; }} ;;
    esac ;;
  's3api copy-object')
    [ -f "$d/store/$key" ] || {{ echo "An error occurred (NoSuchKey) for $key" >&2; exit 254; }} ;;
  's3api put-object') printf '%s\n' "$*" >"$d/put" ;;
  *) exit 97 ;;
esac"#,
                secret = scalr_fixture::secret_key("rw"),
            ),
        );
        // `nix copy` restores the deleted narinfo and NAR.
        fake::program(
            &bin,
            "nix",
            &format!(
                r#"d='{d}'
printf '%s|%s\n' "$*" "$(cat)" >>"$d/nix.log"
[ "$AWS_SECRET_ACCESS_KEY" = '{secret}' ] || exit 99
cp "$d/restore/"* "$d/store/" 2>/dev/null; mkdir -p "$d/store/nar" && cp "$d/restore-nar/"* "$d/store/nar/" 2>/dev/null; exit 0"#,
                secret = scalr_fixture::secret_key("rw"),
            ),
        );
        let store = temp.path().join("store");
        std::fs::create_dir_all(store.join("nar")).unwrap();
        for (index, path) in PATHS.iter().enumerate() {
            let hash = &path["/nix/store/".len().."/nix/store/".len() + 32];
            std::fs::write(
                store.join(format!("{hash}.narinfo")),
                format!("StorePath: {path}\nURL: nar/{index}.nar.xz\nCompression: xz\n"),
            )
            .unwrap();
            std::fs::write(store.join(format!("nar/{index}.nar.xz")), "nar").unwrap();
        }
        let closure = temp.path().join("closure");
        std::fs::write(&closure, format!("{}\n{}\n", PATHS[0], PATHS[1])).unwrap();

        let mut ctx = context(temp, "macos");
        std::fs::create_dir_all(&ctx.dotfiles_dir).unwrap();
        ctx.closure_file = Some(closure);
        ctx.secrets.scalr_token = Some(Secret::new("token".into()));
        let options = Options {
            target: None,
            scope: None,
            touch_id: Some("fixed-id".into()),
            aws: Some(aws),
            sleep: no_sleep,
            now,
        };
        (ctx, options)
    }

    fn read(temp: &TempDir, name: &str) -> String {
        std::fs::read_to_string(temp.path().join(name)).unwrap_or_default()
    }

    #[test]
    fn refreshes_every_object_and_writes_the_marker() {
        let temp = TempDir::new();
        let (ctx, options) = setup(&temp);
        run_with(&ctx, &options).unwrap();

        let log = read(&temp, "aws.log");
        for key in ["nar/0.nar.xz", "nar/1.nar.xz"] {
            assert!(log.contains(&format!("--key {key} --copy-source fake-bucket/{key} --metadata-directive MERGE --metadata nix-cache-touch=fixed-id")));
        }
        assert_eq!(log.matches("copy-object").count(), 4);
        assert!(log.contains("head-object --endpoint-url https://6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com --bucket fake-bucket --key _touch/darwin --query Metadata.unixepoch --output text"));
        assert!(read(&temp, "put").contains(&format!(
            "--key _touch/darwin --metadata nix-cache-touch=fixed-id,unixepoch={NOW}"
        )));
        assert!(!log.contains(&scalr_fixture::secret_key("rw")));
    }

    #[test]
    fn a_recent_marker_skips_the_refresh() {
        let temp = TempDir::new();
        let (ctx, options) = setup(&temp);
        std::fs::write(temp.path().join("marker"), format!("{}\n", NOW - 100)).unwrap();
        run_with(&ctx, &options).unwrap();
        assert!(!read(&temp, "aws.log").contains("copy-object"));

        std::fs::write(
            temp.path().join("marker"),
            format!("{}\n", NOW - MIN_INTERVAL),
        )
        .unwrap();
        run_with(&ctx, &options).unwrap();
        assert!(read(&temp, "aws.log").contains("copy-object"));
    }

    #[test]
    fn missing_nars_are_repaired() {
        let temp = TempDir::new();
        let (ctx, options) = setup(&temp);
        let store = temp.path().join("store");
        let restore = temp.path().join("restore-nar");
        std::fs::create_dir_all(&restore).unwrap();
        std::fs::rename(store.join("nar/1.nar.xz"), restore.join("1.nar.xz")).unwrap();
        let hash = &PATHS[1]["/nix/store/".len().."/nix/store/".len() + 32];
        let narinfo = format!("{hash}.narinfo");
        std::fs::create_dir_all(temp.path().join("restore")).unwrap();
        std::fs::copy(
            store.join(&narinfo),
            temp.path().join("restore").join(&narinfo),
        )
        .unwrap();

        run_with(&ctx, &options).unwrap();

        let nix = read(&temp, "nix.log");
        assert!(nix.starts_with("copy --accept-flake-config --impure --no-update-lock-file --option narinfo-cache-positive-ttl 0 --option narinfo-cache-negative-ttl 0 --to s3://fake-bucket?endpoint=https://6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com&scheme=https&region=auto --stdin|"));
        assert!(nix.contains(PATHS[1]) && !nix.contains(PATHS[0]));
        let log = read(&temp, "aws.log");
        assert!(log.contains(&format!("s3 rm --endpoint-url https://6118f982b348f7b37129655ee4160301.r2.cloudflarestorage.com s3://fake-bucket/{hash}.narinfo")));
        assert!(!read(&temp, "put").is_empty());
    }

    #[test]
    fn failures_fail_closed_without_a_marker() {
        let temp = TempDir::new();
        let (ctx, options) = setup(&temp);
        // A NAR that the copy cannot restore.
        std::fs::remove_file(temp.path().join("store/nar/1.nar.xz")).unwrap();
        assert_eq!(
            run_with(&ctx, &options).unwrap_err(),
            "Failed to refresh cache objects."
        );
        assert!(read(&temp, "put").is_empty());

        // An unreadable narinfo.
        let temp = TempDir::new();
        let (ctx, options) = setup(&temp);
        for entry in std::fs::read_dir(temp.path().join("store")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "narinfo") {
                std::fs::write(path, "no url").unwrap();
            }
        }
        assert_eq!(
            run_with(&ctx, &options).unwrap_err(),
            "Failed to resolve cache objects."
        );
        assert!(read(&temp, "put").is_empty());

        // An empty closure.
        let temp = TempDir::new();
        let (mut ctx, options) = setup(&temp);
        let empty = temp.path().join("empty");
        std::fs::write(&empty, "").unwrap();
        ctx.closure_file = Some(empty);
        assert!(
            run_with(&ctx, &options)
                .unwrap_err()
                .starts_with("No cache objects")
        );
    }

    #[test]
    fn validates_ids_and_scopes() {
        let temp = TempDir::new();
        let (ctx, mut options) = setup(&temp);
        options.touch_id = Some("-bad".into());
        assert!(
            run_with(&ctx, &options)
                .unwrap_err()
                .starts_with("R2_TOUCH_ID")
        );
        options.touch_id = None;
        options.scope = Some("../x".into());
        assert!(
            run_with(&ctx, &options)
                .unwrap_err()
                .starts_with("R2_TOUCH_SCOPE")
        );

        assert!(is_touch_id(&default_touch_id(NOW)));
        assert!(default_touch_id(NOW).starts_with("20270115T080000Z-"));
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn credential_bearing_targets_fail_before_nix() {
        use crate::steps::cache_push::tests::{SENTINEL, credential_targets};
        let temp = TempDir::new();
        let (mut ctx, mut options) = setup(&temp);
        ctx.closure_file = None;
        for target in credential_targets() {
            options.target = Some(target.clone());
            let error = run_with(&ctx, &options).unwrap_err();
            assert_eq!(error, cache_push::TARGET_ERROR, "{target}");
        }
        assert!(read(&temp, "nix.log").is_empty());
        assert!(!read(&temp, "aws.log").contains(SENTINEL));
        assert!(!read(&temp, "aws.log").contains("copy-object"));
    }

    #[test]
    fn narinfo_urls_are_validated() {
        assert_eq!(
            narinfo_url("URL: nar/a.nar.xz\n").as_deref(),
            Some("nar/a.nar.xz")
        );
        for bad in [
            "",
            "URL: \n",
            "URL: /abs\n",
            "URL: nar/../x\n",
            "URL: a b\n",
            "Url: nar/x\n",
        ] {
            assert!(narinfo_url(bad).is_none(), "{bad:?}");
        }
    }
}
