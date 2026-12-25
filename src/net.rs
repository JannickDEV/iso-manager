//! Small HTTP layer: cached text pages, file sizes and ranged downloads.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body, ResponseExt, http::Response};

pub type Res<T> = Result<T, String>;

type Slot = Arc<Mutex<Option<Arc<str>>>>;

#[derive(Clone)]
pub struct Http {
    agent: Agent,
    cache: Arc<Mutex<HashMap<String, Slot>>>,
}

impl Http {
    pub fn new() -> Self {
        Self::with_patience(30)
    }

    /// The same, but with a different limit.
    pub fn with_silence(&self, seconds: u64) -> Self {
        Self { cache: self.cache.clone(), ..Self::with_patience(seconds) }
    }

    /// `seconds` is how long a server may stay silent.
    pub fn with_patience(seconds: u64) -> Self {
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .user_agent(concat!("iso-manager/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(seconds.min(20))))
            .timeout_recv_response(Some(Duration::from_secs(seconds)))
            .max_idle_connections(64)
            .max_idle_connections_per_host(16)
            .timeout_per_read(Some(Duration::from_secs(seconds)))
            .build()
            .new_agent();
        Self { agent, cache: Arc::default() }
    }

    /// Fetches a text page. Several ISOs share a source, so each URL is loaded once per scan.
    pub fn text(&self, url: &str) -> Res<Arc<str>> {
        let slot = self.cache.lock().unwrap().entry(url.to_owned()).or_default().clone();
        let mut slot = slot.lock().unwrap();
        if let Some(text) = &*slot {
            return Ok(text.clone());
        }
        let mut response = self.agent.get(url).call().map_err(|e| describe(url, e))?;
        let text = response
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .lossy_utf8(true)
            .read_to_string()
            .map_err(|e| describe(url, e))?;
        let text: Arc<str> = text.into();
        *slot = Some(text.clone());
        Ok(text)
    }

    pub fn size(&self, url: &str) -> Res<u64> {
        let response = self.agent.head(url).call().map_err(|e| describe(url, e))?;
        header_u64(&response, "content-length")
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("{} did not report a file size", host(url)))
    }

    /// Loads a web page and returns it with its address after redirects.
    pub fn page(&self, url: &str) -> Res<(String, String)> {
        let mut response = self.agent.get(url).call().map_err(|e| describe(url, e))?;
        let kind = response.headers().get("content-type").and_then(|t| t.to_str().ok()).unwrap_or("text/html");
        if !["text/", "application/xhtml", "application/json", "application/xml", "application/rss"]
            .iter()
            .any(|k| kind.starts_with(k))
        {
            return Err(format!("{} did not return a web page", host(url)));
        }
        let address = response.get_uri().to_string();
        let body = response.body_mut().with_config().limit(8 * 1024 * 1024).lossy_utf8(true).read_to_string();
        Ok((address, body.map_err(|e| describe(url, e))?))
    }

    /// Requests bytes `from..=to`. Also returns the address after redirects.
    pub fn range(&self, url: &str, from: u64, to: u64) -> Result<(String, Response<Body>), RangeError> {
        let request = self.agent.get(url).header("Range", format!("bytes={from}-{to}"));
        match request.call() {
            Ok(response) if response.status().as_u16() == 206 => Ok((response.get_uri().to_string(), response)),
            Ok(_) => Err(RangeError::Unsupported),
            Err(ureq::Error::StatusCode(code)) => Err(RangeError::Refused(code)),
            Err(e) => Err(RangeError::Failed(describe(url, e))),
        }
    }

    /// Opens a download, continuing at `offset` when it is not zero.
    pub fn open(&self, url: &str, offset: u64) -> Res<Response<Body>> {
        let mut request = self.agent.get(url);
        if offset > 0 {
            request = request.header("Range", format!("bytes={offset}-"));
        }
        request.call().map_err(|e| describe(url, e))
    }
}

pub enum RangeError {
    /// The server ignores ranges and would send the whole file.
    Unsupported,
    Refused(u16),
    Failed(String),
}

pub fn header_u64(response: &Response<Body>, name: &str) -> Option<u64> {
    response.headers().get(name)?.to_str().ok()?.trim().parse().ok()
}

pub fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

fn describe(url: &str, error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(code) => format!("{} answered with HTTP {code}", host(url)),
        other => format!("{}: {other}", host(url)),
    }
}
