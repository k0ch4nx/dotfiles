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

struct Options {
    pub target: Option<String>,
    pub scope: Option<String>,
    pub touch_id: Option<String>,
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

fn run_with(ctx: &Context, options: &Options) -> Result<(), String> {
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

fn is_touch_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(b))
}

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
