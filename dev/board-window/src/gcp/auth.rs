use super::{Clock, GcpError};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair;
use aws_lc_rs::signature::RSA_PKCS1_SHA256;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const SERVICE_GCP_SA: &str = "prw-dev-gcp-sa";
pub const ACCOUNT_GCP_SA: &str = "service-account";
pub const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const COMPUTE_SCOPE: &str = "https://www.googleapis.com/auth/compute";
const TOKEN_TTL_SECS: i64 = 3600;
const REFRESH_MARGIN_SECS: i64 = 60;

pub trait SecretStore: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, GcpError>;
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), GcpError>;
    fn delete(&self, service: &str, account: &str) -> Result<(), GcpError>;
}

pub struct SystemStore;

impl SystemStore {
    pub fn get_with(
        program: &str,
        service: &str,
        account: &str,
    ) -> Result<Option<String>, GcpError> {
        let out = Command::new(program)
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stdin(Stdio::null())
            .output()?;
        if out.status.success() {
            let value = decode_keychain_output(&String::from_utf8_lossy(&out.stdout));
            return Ok((!value.is_empty()).then_some(value));
        }
        let code = out.status.code().unwrap_or(1);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if code == 44 || stderr.to_ascii_lowercase().contains("not found") {
            return Ok(None);
        }
        Err(GcpError::Keychain(first_line(&stderr)))
    }

    pub fn put_with(
        program: &str,
        service: &str,
        account: &str,
        value: &str,
    ) -> Result<(), GcpError> {
        check_keychain_arg("service", service)?;
        check_keychain_arg("account", account)?;
        let payload = compact_if_json(value);
        let mut cmd = Command::new(program);
        cmd.args(["add-generic-password", "-U", "-s", service, "-a", account]);
        if payload.chars().any(char::is_control) {
            let hex = encode_hex(payload.as_bytes());
            cmd.args(["-X", &hex]);
        } else {
            cmd.args(["-w", &payload]);
        }
        let out = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()?;
        if out.status.success() {
            return Ok(());
        }
        Err(GcpError::Keychain(first_line(&String::from_utf8_lossy(
            &out.stderr,
        ))))
    }

    pub fn delete_with(program: &str, service: &str, account: &str) -> Result<(), GcpError> {
        let out = Command::new(program)
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .output()?;
        let code = out.status.code().unwrap_or(1);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || code == 44 || stderr.to_ascii_lowercase().contains("not found") {
            return Ok(());
        }
        Err(GcpError::Keychain(first_line(&stderr)))
    }
}

impl SecretStore for SystemStore {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, GcpError> {
        let Some(program) = security_program() else {
            return Err(GcpError::Keychain(
                "OS keychain requires macOS /usr/bin/security".to_string(),
            ));
        };
        Self::get_with(&program, service, account)
    }

    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), GcpError> {
        let Some(program) = security_program() else {
            return Err(GcpError::Keychain(
                "OS keychain requires macOS /usr/bin/security".to_string(),
            ));
        };
        Self::put_with(&program, service, account, value)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), GcpError> {
        let Some(program) = security_program() else {
            return Err(GcpError::Keychain(
                "OS keychain requires macOS /usr/bin/security".to_string(),
            ));
        };
        Self::delete_with(&program, service, account)
    }
}

fn security_program() -> Option<String> {
    if let Ok(program) = std::env::var("PRW_SECURITY_COMMAND") {
        if !program.is_empty() {
            return Some(program);
        }
    }
    if cfg!(target_os = "macos") {
        Some("/usr/bin/security".to_string())
    } else {
        None
    }
}

fn check_keychain_arg(label: &str, value: &str) -> Result<(), GcpError> {
    if value.is_empty()
        || value.starts_with('-')
        || value.chars().any(|ch| {
            ch.is_whitespace() || ch.is_control() || matches!(ch, '"' | '\'' | '\\' | '#')
        })
    {
        return Err(GcpError::Keychain(format!(
            "{label} contains disallowed characters"
        )));
    }
    Ok(())
}

pub fn compact_if_json(value: &str) -> String {
    let trimmed = value.trim();
    serde_json::from_str::<serde_json::Value>(trimmed)
        .and_then(|parsed| serde_json::to_string(&parsed))
        .unwrap_or_else(|_| trimmed.to_string())
}

pub fn decode_keychain_output(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(decoded) = decode_hex_utf8(trimmed) {
        if decoded.trim_start().starts_with('{') || decoded.contains('\n') {
            return decoded;
        }
    }
    trimmed.to_string()
}

fn decode_hex_utf8(text: &str) -> Option<String> {
    if text.is_empty()
        || !text.len().is_multiple_of(2)
        || !text.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let (chunks, _) = text.as_bytes().as_chunks::<2>();
    for &[hi, lo] in chunks {
        bytes.push((hex_nibble(hi)? << 4) | hex_nibble(lo)?);
    }
    String::from_utf8(bytes).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("keychain command failed")
        .to_string()
}

#[derive(Clone, Deserialize)]
pub struct ServiceAccountKey {
    pub client_email: String,
    pub private_key: String,
    #[serde(default)]
    pub token_uri: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
}

impl fmt::Debug for ServiceAccountKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceAccountKey")
            .field("client_email", &self.client_email)
            .field("private_key", &"<redacted>")
            .field("token_uri", &self.token_uri)
            .field("project_id", &self.project_id)
            .finish()
    }
}

impl ServiceAccountKey {
    pub fn parse(raw: &str) -> Result<Self, GcpError> {
        let key: Self = serde_json::from_str(raw)?;
        if key.client_email.trim().is_empty() {
            return Err(GcpError::Auth(
                "service account JSON missing client_email".to_string(),
            ));
        }
        if key.private_key.trim().is_empty() {
            return Err(GcpError::Auth(
                "service account JSON missing private_key".to_string(),
            ));
        }
        let der = pem_to_pkcs8_der(&key.private_key)?;
        KeyPair::from_pkcs8(&der).map_err(|_| {
            GcpError::Auth("service account private_key is not valid PKCS#8 RSA".to_string())
        })?;
        Ok(key)
    }

    pub fn token_endpoint(&self) -> &str {
        self.token_uri
            .as_deref()
            .filter(|uri| !uri.trim().is_empty())
            .unwrap_or(OAUTH_TOKEN_URL)
    }
}

pub struct KeyStore<S: SecretStore> {
    store: S,
}

impl<S: SecretStore> KeyStore<S> {
    pub fn new(store: S) -> Self {
        Self { store }
    }

    pub fn save(&self, raw_json: &str) -> Result<ServiceAccountKey, GcpError> {
        let parsed = ServiceAccountKey::parse(raw_json)?;
        let compact = compact_if_json(raw_json);
        self.store.put(SERVICE_GCP_SA, ACCOUNT_GCP_SA, &compact)?;
        Ok(parsed)
    }

    pub fn load(&self) -> Result<Option<ServiceAccountKey>, GcpError> {
        let Some(raw) = self.store.get(SERVICE_GCP_SA, ACCOUNT_GCP_SA)? else {
            return Ok(None);
        };
        Ok(Some(ServiceAccountKey::parse(&raw)?))
    }

    pub fn has_key(&self) -> bool {
        self.store
            .get(SERVICE_GCP_SA, ACCOUNT_GCP_SA)
            .ok()
            .flatten()
            .is_some_and(|raw| !raw.trim().is_empty())
    }

    pub fn clear(&self) -> Result<(), GcpError> {
        self.store.delete(SERVICE_GCP_SA, ACCOUNT_GCP_SA)
    }
}

pub fn pem_to_pkcs8_der(pem: &str) -> Result<Vec<u8>, GcpError> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    if body.is_empty() {
        return Err(GcpError::Auth("empty PEM private key".to_string()));
    }
    STANDARD
        .decode(body.as_bytes())
        .map_err(|err| GcpError::Auth(format!("invalid PEM base64: {err}")))
}

#[derive(Serialize)]
struct JwtHeader<'a> {
    alg: &'a str,
    typ: &'a str,
}

#[derive(Serialize)]
struct JwtClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
}

pub fn sign_rs256_jwt(
    sa: &ServiceAccountKey,
    scope: &str,
    now_secs: i64,
) -> Result<String, GcpError> {
    let der = pem_to_pkcs8_der(&sa.private_key)?;
    let key_pair = KeyPair::from_pkcs8(&der)
        .map_err(|_| GcpError::Auth("invalid RSA PKCS#8 private key".to_string()))?;
    let header = serde_json::to_vec(&JwtHeader {
        alg: "RS256",
        typ: "JWT",
    })?;
    let claims = serde_json::to_vec(&JwtClaims {
        iss: &sa.client_email,
        scope,
        aud: sa.token_endpoint(),
        iat: now_secs,
        exp: now_secs + TOKEN_TTL_SECS,
    })?;
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let mut signature = vec![0u8; key_pair.public_modulus_len()];
    let rng = SystemRandom::new();
    key_pair
        .sign(
            &RSA_PKCS1_SHA256,
            &rng,
            signing_input.as_bytes(),
            &mut signature,
        )
        .map_err(|_| GcpError::Auth("RS256 JWT signing failed".to_string()))?;
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature)
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

pub trait AuthHttp: Send + Sync {
    fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<HttpResponse, GcpError>;
}

pub trait TokenProvider: Send + Sync {
    fn access_token(&self) -> Result<String, GcpError>;
}

#[derive(Deserialize)]
struct OAuthTokenResponse {
    access_token: String,
    #[serde(default = "default_expires_in")]
    expires_in: i64,
}

fn default_expires_in() -> i64 {
    TOKEN_TTL_SECS
}

struct CachedToken {
    token: String,
    expires_at: i64,
}

pub struct TokenCache<S: SecretStore, H: AuthHttp, C: Clock> {
    keys: KeyStore<S>,
    http: H,
    clock: C,
    cached: Mutex<Option<CachedToken>>,
}

impl<S: SecretStore, H: AuthHttp, C: Clock> TokenCache<S, H, C> {
    pub fn new(store: S, http: H, clock: C) -> Self {
        Self {
            keys: KeyStore::new(store),
            http,
            clock,
            cached: Mutex::new(None),
        }
    }

    pub fn clear_cache(&self) {
        let mut guard = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
    }
}

impl<S: SecretStore, H: AuthHttp, C: Clock> TokenProvider for TokenCache<S, H, C> {
    fn access_token(&self) -> Result<String, GcpError> {
        let now = self.clock.now_secs();
        {
            let guard = self
                .cached
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = guard.as_ref() {
                if now + REFRESH_MARGIN_SECS < entry.expires_at {
                    return Ok(entry.token.clone());
                }
            }
        }
        let sa = self.keys.load()?.ok_or(GcpError::NoCredentials)?;
        let jwt = sign_rs256_jwt(&sa, COMPUTE_SCOPE, now)?;
        let resp = self.http.post_form(
            sa.token_endpoint(),
            &[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", &jwt),
            ],
        )?;
        if !(200..300).contains(&resp.status) {
            return Err(GcpError::Http {
                status: resp.status,
                body: resp.body,
            });
        }
        let parsed: OAuthTokenResponse = serde_json::from_str(&resp.body)?;
        if parsed.access_token.trim().is_empty() {
            return Err(GcpError::Auth("empty access_token from OAuth".to_string()));
        }
        let expires_at = now + parsed.expires_in.max(60);
        let mut guard = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(CachedToken {
            token: parsed.access_token.clone(),
            expires_at,
        });
        Ok(parsed.access_token)
    }
}
