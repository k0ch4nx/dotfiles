use anyhow::{Result, bail};
use ureq::Proxy;
use ureq::tls::{RootCerts, TlsConfig};

pub const BODY_LIMIT: u64 = 64 * 1024 * 1024;

pub fn tls_config() -> TlsConfig {
    TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build()
}

pub fn check_proxy_env() -> Result<()> {
    for name in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        let Some(value) = std::env::var_os(name) else {
            continue;
        };
        let valid = value
            .to_str()
            .is_some_and(|value| value.is_empty() || Proxy::new(value).is_ok());
        if !valid {
            bail!("The proxy setting {name} is invalid.");
        }
    }
    Ok(())
}
