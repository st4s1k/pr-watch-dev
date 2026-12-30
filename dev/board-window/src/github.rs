use crate::ship::prw::Prw;
use crate::Error;
use prw_adapters::github::GithubApi;
use prw_core::githost::GitHost;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::HeaderMap;
use reqwest::Method;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const PAGES: usize = 100;
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const API_BODY_LIMIT: u64 = 16 * 1024 * 1024;
pub const DOWNLOAD_BODY_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub enum Pages {
    Ok(Vec<Value>),
    Denied(u16),
}

pub struct Github {
    api: GithubApi,
    client: Client,
    local_client: Client,
    body_limit: u64,
    download_limit: u64,
}

impl Default for Github {
    fn default() -> Self {
        Self::new()
    }
}

impl Github {
    fn build_client(https_only: bool) -> Client {
        Client::builder()
            .https_only(https_only)
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent("prw-dev")
            .build()
            .unwrap_or_else(|_| Client::new())
    }

    pub fn new() -> Self {
        Self {
            api: GithubApi::new(),
            client: Self::build_client(true),
            local_client: Self::build_client(false),
            body_limit: API_BODY_LIMIT,
            download_limit: DOWNLOAD_BODY_LIMIT,
        }
    }

    #[must_use]
    pub fn with_body_limit(mut self, limit: u64) -> Self {
        self.body_limit = limit;
        self
    }

    #[must_use]
    pub fn with_download_limit(mut self, limit: u64) -> Self {
        self.download_limit = limit;
        self
    }

    pub fn signed_in(&self, host: &str) -> bool {
        self.api.signed_in(host)
    }

    pub fn base(host: &str) -> String {
        if let Ok(base) = std::env::var("PRW_GITHUB_API") {
            let trimmed = base.trim().trim_end_matches('/');
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if host.is_empty() || host == "github.com" {
            "https://api.github.com".to_string()
        } else {
            format!("https://{host}/api/v3")
        }
    }

    pub fn url(host: &str, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}/{}", Self::base(host), path.trim_start_matches('/'))
        }
    }

    pub fn git_credential_args(tools: &Path) -> Vec<String> {
        let program = Prw::path(tools);
        let quoted = program.to_string_lossy().replace('\'', "'\\''");
        vec![
            "-c".to_string(),
            "credential.helper=".to_string(),
            "-c".to_string(),
            format!("credential.helper=!'{quoted}' git-credential"),
        ]
    }

    fn is_loopback_http(url: &str) -> bool {
        reqwest::Url::parse(url).is_ok_and(|parsed| {
            if parsed.scheme() != "http" {
                return false;
            }
            let Some(host) = parsed.host_str() else {
                return false;
            };
            if host.eq_ignore_ascii_case("localhost") {
                return true;
            }
            let bare = host
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(host);
            bare.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        })
    }

    fn allow_local_http(url: &str) -> bool {
        std::env::var("PRW_GITHUB_API").is_ok_and(|base| !base.trim().is_empty())
            && Self::is_loopback_http(url)
    }

    fn read_bytes(resp: Response, limit: u64, label: &str) -> Result<Vec<u8>, Error> {
        if resp.content_length().is_some_and(|len| len > limit) {
            return Err(Error::Failed(format!(
                "GitHub {label}: response body exceeded {limit} bytes"
            )));
        }
        let mut buf = Vec::new();
        resp.take(limit.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|why| Error::Failed(format!("GitHub {label}: {why}")))?;
        if u64::try_from(buf.len()).unwrap_or(u64::MAX) > limit {
            return Err(Error::Failed(format!(
                "GitHub {label}: response body exceeded {limit} bytes"
            )));
        }
        Ok(buf)
    }

    fn read_text(resp: Response, limit: u64, label: &str) -> Result<String, Error> {
        let bytes = Self::read_bytes(resp, limit, label)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn request(&self, host: &str, method: Method, path: &str, timeout: Duration) -> RequestBuilder {
        let url = Self::url(host, path);
        let client = if Self::allow_local_http(&url) {
            &self.local_client
        } else {
            &self.client
        };
        let mut req = client
            .request(method, &url)
            .timeout(timeout)
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = self
            .api
            .credential(host)
            .filter(|_| GithubApi::token_goes_to(host, &url))
        {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        req
    }

    pub fn get(&self, host: &str, path: &str, timeout: Duration) -> Result<String, Error> {
        let resp = self
            .request(host, Method::GET, path, timeout)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|why| Error::Failed(format!("GitHub {path}: {why}")))?;
        if !resp.status().is_success() {
            return Err(Error::Failed(format!(
                "GitHub {path}: HTTP {}",
                resp.status().as_u16()
            )));
        }
        Self::read_text(resp, self.body_limit, path)
    }

    pub fn get_optional(
        &self,
        host: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<Option<String>, Error> {
        let resp = self
            .request(host, Method::GET, path, timeout)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|why| Error::Failed(format!("GitHub {path}: {why}")))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(Error::Failed(format!(
                "GitHub {path}: HTTP {}",
                resp.status().as_u16()
            )));
        }
        Self::read_text(resp, self.body_limit, path).map(Some)
    }

    pub fn get_bytes(
        &self,
        host: &str,
        url: &str,
        accept: &str,
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let resp = self
            .request(host, Method::GET, url, timeout)
            .header("Accept", accept)
            .send()
            .map_err(|why| Error::Failed(format!("GitHub {url}: {why}")))?;
        if !resp.status().is_success() {
            return Err(Error::Failed(format!(
                "GitHub {url}: HTTP {}",
                resp.status().as_u16()
            )));
        }
        Self::read_bytes(resp, self.download_limit, url)
    }

    pub fn find_in_pages<F>(
        &self,
        host: &str,
        path: &str,
        timeout: Duration,
        mut matches: F,
    ) -> Result<Option<Value>, Error>
    where
        F: FnMut(&Value) -> bool,
    {
        let mut current = Self::url(host, path);
        for _ in 0..PAGES {
            let resp = self
                .request(host, Method::GET, &current, timeout)
                .header("Accept", "application/vnd.github+json")
                .send()
                .map_err(|why| Error::Failed(format!("GitHub {current}: {why}")))?;
            if !resp.status().is_success() {
                return Err(Error::Failed(format!(
                    "GitHub {current}: HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let next = next_link(resp.headers());
            let body = Self::read_text(resp, self.body_limit, &current)?;
            let page: Vec<Value> = serde_json::from_str(&body)
                .map_err(|why| Error::Unread(format!("GitHub {current}: {why}")))?;
            if let Some(found) = page.into_iter().find(&mut matches) {
                return Ok(Some(found));
            }
            let Some(next) =
                next.and_then(|link| reqwest::Url::parse(&current).ok()?.join(&link).ok())
            else {
                break;
            };
            current = next.into();
        }
        Ok(None)
    }

    pub fn get_pages_checked(
        &self,
        host: &str,
        path: &str,
        timeout: Duration,
    ) -> Result<Pages, Error> {
        let mut all = Vec::new();
        let mut current = Self::url(host, path);
        for _ in 0..PAGES {
            let resp = self
                .request(host, Method::GET, &current, timeout)
                .header("Accept", "application/vnd.github+json")
                .send()
                .map_err(|why| Error::Failed(format!("GitHub {current}: {why}")))?;
            if matches!(
                resp.status(),
                reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::NOT_FOUND
            ) {
                return Ok(Pages::Denied(resp.status().as_u16()));
            }
            if !resp.status().is_success() {
                return Err(Error::Failed(format!(
                    "GitHub {current}: HTTP {}",
                    resp.status().as_u16()
                )));
            }
            let next = next_link(resp.headers());
            let body = Self::read_text(resp, self.body_limit, &current)?;
            let page: Vec<Value> = serde_json::from_str(&body)
                .map_err(|why| Error::Unread(format!("GitHub {current}: {why}")))?;
            all.extend(page);
            let Some(next) =
                next.and_then(|link| reqwest::Url::parse(&current).ok()?.join(&link).ok())
            else {
                break;
            };
            current = next.into();
        }
        Ok(Pages::Ok(all))
    }

    pub fn write(
        &self,
        host: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<String, Error> {
        let mut req = self
            .request(host, method, path, timeout)
            .header("Accept", "application/vnd.github+json");
        if let Some(json) = body {
            req = req.json(json);
        }
        let resp = req
            .send()
            .map_err(|why| Error::Failed(format!("GitHub {path}: {why}")))?;
        if !resp.status().is_success() {
            return Err(Error::Failed(format!(
                "GitHub {path}: HTTP {}",
                resp.status().as_u16()
            )));
        }
        Self::read_text(resp, self.body_limit, path)
    }

    pub fn upload_asset(
        &self,
        host: &str,
        upload_url: &str,
        name: &str,
        content_type: &str,
        bytes: Vec<u8>,
        timeout: Duration,
    ) -> Result<(), Error> {
        let base = upload_url.split('{').next().unwrap_or(upload_url);
        let url = format!("{base}?name={}", encode_query(name));
        let mime = if content_type.is_empty() {
            "application/octet-stream"
        } else {
            content_type
        };
        let resp = self
            .request(host, Method::POST, &url, timeout)
            .header("Accept", "application/vnd.github+json")
            .header("Content-Type", mime)
            .body(bytes)
            .send()
            .map_err(|why| Error::Failed(format!("GitHub upload {name}: {why}")))?;
        if !resp.status().is_success() {
            return Err(Error::Failed(format!(
                "GitHub upload {name}: HTTP {}",
                resp.status().as_u16()
            )));
        }
        Ok(())
    }
}

fn next_link(headers: &HeaderMap) -> Option<String> {
    let header = headers.get("link")?.to_str().ok()?;
    for part in header.split(',') {
        let trimmed = part.trim();
        let Some(after_open) = trimmed.strip_prefix('<') else {
            continue;
        };
        let Some((target, params)) = after_open.split_once('>') else {
            continue;
        };
        let is_next = params.split(';').skip(1).any(|param| {
            let p = param.trim();
            p.eq_ignore_ascii_case("rel=\"next\"") || p.eq_ignore_ascii_case("rel=next")
        });
        if is_next && !target.trim().is_empty() {
            return Some(target.trim().to_string());
        }
    }
    None
}

fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => {
                let encoded = format!("%{other:02X}");
                out.push_str(&encoded);
            }
        }
    }
    out
}
