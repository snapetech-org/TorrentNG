use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{io::Read, net::SocketAddr, path::PathBuf, time::Duration};

use crate::safe_file::open_regular_read;

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const LEGACY_DEFAULT_PEER_ID: &str = "-lt100B-000000000000";
const MAX_AUTH_TOKENS: usize = 256;
const MAX_AUTH_TOKEN_BYTES: usize = 4096;
const MAX_AUTH_SECRET_BYTES: usize = 4096;

/// Keep tracker-facing user-agent mutations bounded independently of the
/// ordinary JSON request limit. A user-agent is carried through XML-RPC and
/// HTTP headers, so accepting megabytes here only moves the allocation and
/// failure point deeper into the backend boundary.
pub(crate) const MAX_RUNTIME_USER_AGENT_BYTES: usize = 1024;

/// Default user-agent announced to trackers via rTorrent.
///
/// Keep this paired with DEFAULT_PEER_ID. Do not strip it to
/// "rtorrent/0.16.31"; rTorrent 0.16.31 appends libtorrent's 0.16.31 version.
pub const DEFAULT_USER_AGENT: &str = "rtorrent/0.16.31/0.16.31";

/// Historical fully-pinned peer ID, used only as a sentinel meaning "not yet
/// resolved to a real per-install identity" (see `Config::resolve_peer_id`).
///
/// Never ship this as a live peer_id: its suffix is all zeros, so every
/// install that skips resolution presents the exact same 20 bytes. A
/// tracker's client/peer verification reads the same peer_id appearing from
/// many different IPs as one client running multiple simultaneous
/// instances — a bannable multi-client signature on trackers like MAM, even
/// though each install is actually a different, unrelated user. The
/// `-lt101F-` prefix itself is libtorrent 0.16.31's PEER_NAME and must stay
/// fixed; only the 12-byte suffix needs to be unique per install. Do not
/// replace the prefix with "rtorrent/0.16.31/000" or a guessed "-lt1011-"
/// prefix. See docs/TRACKER-IDENTITY.md.
pub const DEFAULT_PEER_ID: &str = "-lt101F-000000000000";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen_addr")]
    pub listen_addr: String,

    #[serde(default)]
    pub debug: bool,

    #[serde(default = "default_sync_interval_secs")]
    pub sync_interval_secs: u64,

    #[serde(default)]
    pub data_dir: Option<PathBuf>,

    #[serde(default)]
    pub storage_roots: Vec<PathBuf>,

    #[serde(default)]
    pub backend: BackendConfig,

    #[serde(default)]
    pub rtorrent: RtorrentConfig,

    #[serde(default)]
    pub qbittorrent: QbittorrentConfig,

    #[serde(default)]
    pub transmission: TransmissionConfig,

    #[serde(default)]
    pub deluge: DelugeConfig,

    #[serde(default)]
    pub torrentng: TorrentngConfig,

    #[serde(default)]
    pub auth: AuthConfig,

    #[serde(default)]
    pub workflows: WorkflowConfig,

    #[serde(default)]
    pub identity: IdentityConfig,

    #[serde(default)]
    pub logging: rt_logging::LoggingConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RtorrentConfig {
    /// Path to rTorrent SCGI Unix socket.
    /// Mutually exclusive with scgi_addr.
    pub scgi_socket: Option<String>,

    /// host:port for TCP SCGI (trusted local only).
    pub scgi_addr: Option<String>,

    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,

    /// Timeout for the startup identity rewrite, which can touch thousands of
    /// session downloads on a large rTorrent installation.
    #[serde(default = "default_identity_timeout_secs")]
    pub identity_timeout_secs: u64,

    /// User-agent string pushed to rTorrent's network.http.user_agent on startup.
    /// Override with TNG_USER_AGENT env var.
    /// See docs/TRACKER-IDENTITY.md before changing the default pair.
    #[serde(default = "default_user_agent")]
    pub user_agent: String,

    /// Peer ID pushed to rTorrent download local_id values on startup.
    /// Override with TNG_PEER_ID env var.
    /// See docs/TRACKER-IDENTITY.md before changing the default pair.
    #[serde(default = "default_peer_id")]
    pub peer_id: String,

    #[serde(default)]
    pub logs: RtorrentLogConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackendConfig {
    #[serde(rename = "type")]
    pub backend_type: BackendKind,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Rtorrent,
    Qbittorrent,
    Transmission,
    Deluge,
    Torrentng,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct QbittorrentConfig {
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub timeout_secs: u64,
    pub no_auth: bool,
    pub accept_invalid_certs: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct TransmissionConfig {
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub timeout_secs: u64,
    pub accept_invalid_certs: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct DelugeConfig {
    pub url: String,
    pub password: Option<String>,
    pub timeout_secs: u64,
    pub accept_invalid_certs: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct TorrentngConfig {
    pub url: String,
    pub api_token: Option<String>,
    pub timeout_secs: u64,
    pub accept_invalid_certs: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct RtorrentLogConfig {
    pub enabled: bool,
    pub paths: Vec<PathBuf>,
    pub poll_interval_secs: u64,
    pub read_from_start: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeRole {
    Viewer,
    Operator,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScopedToken {
    pub actor: String,
    pub sha256: String,
    pub role: BridgeRole,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct AuthConfig {
    pub username: String,
    pub password: String,
    pub secret_key: Option<String>,
    pub api_tokens: Vec<String>,
    pub scoped_tokens: Vec<ScopedToken>,
    pub trust_proxy_header: bool,
    pub secure_cookies: bool,
    pub oidc: OidcConfig,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct OidcConfig {
    pub provider: String,
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    pub allowed_emails: Vec<String>,
    pub allowed_email_domains: Vec<String>,
    pub allow_any_verified_user: bool,
    pub allow_private_issuer: bool,
}

impl Default for OidcConfig {
    fn default() -> Self {
        Self {
            provider: "generic".to_owned(),
            issuer_url: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            redirect_uri: String::new(),
            allowed_emails: Vec::new(),
            allowed_email_domains: Vec::new(),
            allow_any_verified_user: false,
            allow_private_issuer: false,
        }
    }
}

impl std::fmt::Debug for OidcConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OidcConfig")
            .field("provider", &self.provider)
            .field("issuer_url", &self.issuer_url)
            .field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]")
            .field("redirect_uri", &self.redirect_uri)
            .field("allowed_emails", &self.allowed_emails)
            .field("allowed_email_domains", &self.allowed_email_domains)
            .field("allow_any_verified_user", &self.allow_any_verified_user)
            .field("allow_private_issuer", &self.allow_private_issuer)
            .finish()
    }
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            username: "torrentng".to_owned(),
            // Empty selects a private per-install bootstrap password created
            // by the service in its data directory at startup.
            password: String::new(),
            secret_key: None,
            api_tokens: Vec::new(),
            scoped_tokens: Vec::new(),
            trust_proxy_header: false,
            secure_cookies: true,
            oidc: OidcConfig::default(),
        }
    }
}

impl std::fmt::Debug for AuthConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthConfig")
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field(
                "secret_key",
                &self.secret_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "api_tokens",
                &format_args!("[{} configured]", self.api_tokens.len()),
            )
            .field("trust_proxy_header", &self.trust_proxy_header)
            .field("secure_cookies", &self.secure_cookies)
            .field("oidc", &self.oidc)
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct WorkflowConfig {
    pub allow_scripts: bool,
    pub script_timeout_secs: u64,
    pub allowed_script_dirs: Vec<PathBuf>,
    pub allow_private_webhooks: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct IdentityConfig {
    pub qbittorrent_version: String,
    pub qbittorrent_webapi_version: String,
    pub qbittorrent_build_libtorrent: String,
    pub qbittorrent_build_qt: String,
}

impl Default for IdentityConfig {
    fn default() -> Self {
        Self {
            qbittorrent_version: "5.0.0".to_owned(),
            qbittorrent_webapi_version: "2.11.0".to_owned(),
            qbittorrent_build_libtorrent: "0.16.31".to_owned(),
            qbittorrent_build_qt: "6.7.0".to_owned(),
        }
    }
}

impl Default for WorkflowConfig {
    fn default() -> Self {
        Self {
            allow_scripts: false,
            script_timeout_secs: 30,
            allowed_script_dirs: Vec::new(),
            allow_private_webhooks: false,
        }
    }
}

impl Default for BackendConfig {
    fn default() -> Self {
        Self {
            backend_type: BackendKind::Rtorrent,
        }
    }
}

impl Default for RtorrentConfig {
    fn default() -> Self {
        Self {
            scgi_socket: Some("/run/rtorrent/rpc.sock".to_owned()),
            scgi_addr: None,
            timeout_secs: default_timeout_secs(),
            identity_timeout_secs: default_identity_timeout_secs(),
            user_agent: default_user_agent(),
            peer_id: default_peer_id(),
            logs: RtorrentLogConfig::default(),
        }
    }
}

impl Default for QbittorrentConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8080".to_owned(),
            username: None,
            password: None,
            timeout_secs: default_timeout_secs(),
            no_auth: false,
            accept_invalid_certs: false,
        }
    }
}

impl Default for TransmissionConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:9091/transmission/rpc".to_owned(),
            username: None,
            password: None,
            timeout_secs: default_timeout_secs(),
            accept_invalid_certs: false,
        }
    }
}

impl Default for DelugeConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8112/json".to_owned(),
            password: None,
            timeout_secs: default_timeout_secs(),
            accept_invalid_certs: false,
        }
    }
}

impl Default for TorrentngConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8080".to_owned(),
            api_token: None,
            timeout_secs: default_timeout_secs(),
            accept_invalid_certs: false,
        }
    }
}

impl Config {
    /// Minimal config for unit/integration tests — no real rTorrent connection.
    pub fn test_default() -> Self {
        Self {
            listen_addr: "127.0.0.1:0".into(),
            debug: false,
            sync_interval_secs: 60,
            data_dir: None,
            storage_roots: vec![PathBuf::from("/")],
            backend: BackendConfig::default(),
            rtorrent: RtorrentConfig {
                scgi_socket: Some("/nonexistent".into()),
                scgi_addr: None,
                timeout_secs: 1,
                identity_timeout_secs: 1,
                user_agent: DEFAULT_USER_AGENT.to_owned(),
                peer_id: DEFAULT_PEER_ID.to_owned(),
                logs: RtorrentLogConfig::default(),
            },
            qbittorrent: QbittorrentConfig::default(),
            transmission: TransmissionConfig::default(),
            deluge: DelugeConfig::default(),
            torrentng: TorrentngConfig::default(),
            auth: AuthConfig::default(),
            workflows: WorkflowConfig::default(),
            identity: IdentityConfig::default(),
            logging: rt_logging::LoggingConfig::default(),
        }
    }
}

// --- defaults ---

fn default_listen_addr() -> String {
    // A missing compatible-client service config must not publish an unauthenticated control
    // plane. Container/public deployments set an explicit bind address and
    // provide credentials in their deployment environment.
    "127.0.0.1:8080".into()
}
fn default_sync_interval_secs() -> u64 {
    5
}
fn default_timeout_secs() -> u64 {
    10
}
fn default_identity_timeout_secs() -> u64 {
    300
}
fn default_user_agent() -> String {
    DEFAULT_USER_AGENT.to_owned()
}
fn default_peer_id() -> String {
    DEFAULT_PEER_ID.to_owned()
}

/// Keep the pre-rename `RTNG_*` environment names working for installed
/// systemd/container units while new deployments use the canonical `TNG_*`
/// names. The canonical name always wins when both are present.
fn env_override(primary: &str, legacy: &str) -> Option<String> {
    std::env::var(primary)
        .ok()
        .or_else(|| std::env::var(legacy).ok())
}

fn split_auth_values(value: &str) -> Vec<String> {
    value
        .split([',', ';', ' ', '\t', '\r', '\n'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_env_bool(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
}

fn validate_oidc_config(config: &OidcConfig) -> Result<()> {
    let core = [
        config.issuer_url.trim(),
        config.client_id.trim(),
        config.client_secret.trim(),
        config.redirect_uri.trim(),
    ];
    let extras_configured = !config.allowed_emails.is_empty()
        || !config.allowed_email_domains.is_empty()
        || config.allow_any_verified_user
        || config.allow_private_issuer;
    if core.iter().all(|value| value.is_empty()) {
        anyhow::ensure!(
            !extras_configured,
            "auth.oidc allowlist and flags require issuer, client ID, secret, and redirect URI"
        );
        return Ok(());
    }
    anyhow::ensure!(
        core.iter().all(|value| !value.is_empty()),
        "auth.oidc issuer, client ID, client secret, and redirect URI must be configured together"
    );
    anyhow::ensure!(
        config.client_id.len() <= 512 && config.client_secret.len() <= 4096,
        "auth.oidc client ID and secret exceed the supported length"
    );
    let issuer = openidconnect::url::Url::parse(&config.issuer_url)
        .context("auth.oidc.issuer_url must be an absolute URL")?;
    anyhow::ensure!(
        issuer.host_str().is_some()
            && issuer.username().is_empty()
            && issuer.password().is_none()
            && issuer.query().is_none()
            && issuer.fragment().is_none()
            && (issuer.scheme() == "https"
                || (config.allow_private_issuer && issuer.scheme() == "http")),
        "auth.oidc issuer must use HTTPS (or HTTP with allow_private_issuer) and have no credentials, query, or fragment"
    );
    let callback = openidconnect::url::Url::parse(&config.redirect_uri)
        .context("auth.oidc.redirect_uri must be an absolute URL")?;
    anyhow::ensure!(
        callback.scheme() == "https"
            && callback.host_str().is_some()
            && callback.username().is_empty()
            && callback.password().is_none()
            && callback.query().is_none()
            && callback.fragment().is_none()
            && callback.path() == "/api/v1/auth/oidc/callback",
        "auth.oidc.redirect_uri must be HTTPS and end at /api/v1/auth/oidc/callback"
    );
    Ok(())
}

// --- loading ---

impl Config {
    pub fn load(path: Option<&str>) -> Result<Self> {
        let path = match path {
            Some(p) => PathBuf::from(p),
            None => {
                let home = dirs_next::home_dir().context("cannot determine home directory")?;
                home.join(".config").join("torrentng").join("config.toml")
            }
        };

        let mut cfg: Config = if path.exists() {
            let raw = read_bounded_text(&path, MAX_CONFIG_BYTES)
                .with_context(|| format!("read config {}", path.display()))?;
            toml::from_str(&raw).with_context(|| format!("parse config {}", path.display()))?
        } else {
            // No config file — synthesize a minimal default.
            // rtorrent.scgi_socket is required; will be caught in validate().
            toml::from_str(
                r#"
                [rtorrent]
                scgi_socket = "/run/rtorrent/rpc.sock"
            "#,
            )?
        };

        // Env overrides — highest priority.
        cfg.apply_env();

        cfg.resolve_peer_id();

        cfg.validate()?;
        Ok(cfg)
    }

    /// Replace the current or legacy shared peer_id sentinel after file + env
    /// overrides with this install's persisted, randomly-generated identity.
    /// Any other `peer_id` value set by the operator is left untouched.
    ///
    /// Runs after `apply_env()` (so an explicit TNG_PEER_ID override always
    /// wins) and before `validate()`. Persistence failures are logged and
    /// fall back to an unpersisted random id rather than silently keeping
    /// the shared sentinel, so a read-only data dir degrades to "unique but
    /// not stable across restarts" instead of "identical to every other
    /// unconfigured install".
    fn resolve_peer_id(&mut self) {
        if self.backend.backend_type != BackendKind::Rtorrent {
            return;
        }
        if self.rtorrent.peer_id != DEFAULT_PEER_ID
            && self.rtorrent.peer_id != LEGACY_DEFAULT_PEER_ID
        {
            return;
        }
        let dir = self.resolved_data_dir();
        match crate::identity::load_or_generate_peer_id(&dir) {
            Ok(peer_id) => self.rtorrent.peer_id = peer_id,
            Err(error) => {
                tracing::warn!(
                    component = "config",
                    operation = "resolve_peer_id",
                    result = "error",
                    data_dir = %crate::url_redaction::redact_display(&dir.display()),
                    %error,
                    "could not persist per-install peer id; using an unpersisted random one for this run"
                );
                self.rtorrent.peer_id = format!("{}{}", crate::identity::PEER_ID_PREFIX, {
                    use rand::distr::{Alphanumeric, SampleString};
                    Alphanumeric.sample_string(&mut rand::rng(), 12)
                });
            }
        }
    }

    fn resolved_data_dir(&self) -> PathBuf {
        self.data_dir.clone().unwrap_or_else(|| {
            dirs_next::data_local_dir()
                .unwrap_or_else(|| PathBuf::from("/var/lib"))
                .join("torrentng")
        })
    }

    fn apply_env(&mut self) {
        if let Some(v) = env_override("TNG_LISTEN_ADDR", "RTNG_LISTEN_ADDR") {
            self.listen_addr = v;
        }
        if let Some(v) = env_override("TNG_DEBUG", "RTNG_DEBUG") {
            self.debug = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_LOG_FORMAT", "RTNG_LOG_FORMAT") {
            self.logging.format = if v.eq_ignore_ascii_case("pretty") {
                rt_logging::LogFormat::Pretty
            } else {
                rt_logging::LogFormat::Json
            };
        }
        if let Some(v) = env_override("TNG_LOG_PROFILE", "RTNG_LOG_PROFILE") {
            self.logging.profile = match v.to_ascii_lowercase().as_str() {
                "detailed" => rt_logging::LogProfile::Detailed,
                "verbose" => rt_logging::LogProfile::Verbose,
                _ => rt_logging::LogProfile::Basic,
            };
        }
        if let Some(v) = env_override("TNG_LOG_FILTER", "RTNG_LOG_FILTER") {
            self.logging.filter = v;
        }
        if let Some(v) = env_override("TNG_LOG_EVENT_RETENTION", "RTNG_LOG_EVENT_RETENTION") {
            if let Ok(retention) = v.parse() {
                self.logging.event_retention = retention;
            }
        }
        if let Some(v) = env_override("TNG_SYNC_INTERVAL_SECS", "RTNG_SYNC_INTERVAL_SECS") {
            if let Ok(secs) = v.parse() {
                self.sync_interval_secs = secs;
            }
        }
        if let Some(v) = env_override("TNG_DATA_DIR", "RTNG_DATA_DIR") {
            self.data_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = env_override("TNG_USER_AGENT", "RTNG_USER_AGENT") {
            self.rtorrent.user_agent = v;
        }
        if let Some(v) = env_override("TNG_PEER_ID", "RTNG_PEER_ID") {
            self.rtorrent.peer_id = v;
        }
        if let Some(v) = env_override("TNG_BACKEND", "RTNG_BACKEND") {
            self.backend.backend_type = match v.to_ascii_lowercase().as_str() {
                "qbittorrent" | "qbit" => BackendKind::Qbittorrent,
                "transmission" => BackendKind::Transmission,
                "deluge" => BackendKind::Deluge,
                "torrentng" | "native" => BackendKind::Torrentng,
                _ => BackendKind::Rtorrent,
            };
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_URL", "RTNG_QBITTORRENT_URL") {
            self.qbittorrent.url = v;
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_USERNAME", "RTNG_QBITTORRENT_USERNAME") {
            self.qbittorrent.username = Some(v);
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_PASSWORD", "RTNG_QBITTORRENT_PASSWORD") {
            self.qbittorrent.password = Some(v);
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_NO_AUTH", "RTNG_QBITTORRENT_NO_AUTH") {
            self.qbittorrent.no_auth = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_TRANSMISSION_URL", "RTNG_TRANSMISSION_URL") {
            self.transmission.url = v;
        }
        if let Some(v) = env_override("TNG_TRANSMISSION_USERNAME", "RTNG_TRANSMISSION_USERNAME") {
            self.transmission.username = Some(v);
        }
        if let Some(v) = env_override("TNG_TRANSMISSION_PASSWORD", "RTNG_TRANSMISSION_PASSWORD") {
            self.transmission.password = Some(v);
        }
        if let Some(v) = env_override("TNG_DELUGE_URL", "RTNG_DELUGE_URL") {
            self.deluge.url = v;
        }
        if let Some(v) = env_override("TNG_DELUGE_PASSWORD", "RTNG_DELUGE_PASSWORD") {
            self.deluge.password = Some(v);
        }
        if let Some(v) = env_override("TNG_TORRENTNG_URL", "RTNG_TORRENTNG_URL") {
            self.torrentng.url = v;
        }
        if let Some(v) = env_override("TNG_TORRENTNG_API_TOKEN", "RTNG_TORRENTNG_API_TOKEN") {
            self.torrentng.api_token = Some(v);
        }
        if let Some(v) = env_override("TNG_RTORRENT_LOGS_ENABLED", "RTNG_RTORRENT_LOGS_ENABLED") {
            self.rtorrent.logs.enabled = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_RTORRENT_LOG_PATHS", "RTNG_RTORRENT_LOG_PATHS") {
            self.rtorrent.logs.paths = v
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .collect();
        }
        if let Some(v) = env_override(
            "TNG_RTORRENT_LOG_POLL_INTERVAL_SECS",
            "RTNG_RTORRENT_LOG_POLL_INTERVAL_SECS",
        ) {
            if let Ok(secs) = v.parse() {
                self.rtorrent.logs.poll_interval_secs = secs;
            }
        }
        if let Some(v) = env_override(
            "TNG_RTORRENT_LOG_READ_FROM_START",
            "RTNG_RTORRENT_LOG_READ_FROM_START",
        ) {
            self.rtorrent.logs.read_from_start = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_SCGI_SOCKET", "RTNG_SCGI_SOCKET") {
            self.rtorrent.scgi_socket = Some(v);
            self.rtorrent.scgi_addr = None;
        }
        if let Some(v) = env_override("TNG_SCGI_ADDR", "RTNG_SCGI_ADDR") {
            self.rtorrent.scgi_addr = Some(v);
            self.rtorrent.scgi_socket = None;
        }
        if let Some(v) = env_override("TNG_SECRET_KEY", "RTNG_SECRET_KEY") {
            self.auth.secret_key = Some(v);
        }
        if let Some(v) = env_override("TNG_USERNAME", "RTNG_USERNAME") {
            self.auth.username = v;
        }
        if let Some(v) = env_override("TNG_PASSWORD", "RTNG_PASSWORD") {
            self.auth.password = v;
        }
        if let Some(v) = env_override("TNG_API_TOKENS", "RTNG_API_TOKENS") {
            self.auth.api_tokens = v
                .split(',')
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(ToOwned::to_owned)
                .collect();
        }
        if let Some(v) = env_override("TNG_OIDC_PROVIDER", "RTNG_OIDC_PROVIDER") {
            self.auth.oidc.provider = v;
        }
        if let Some(v) = env_override("TNG_OIDC_ISSUER_URL", "RTNG_OIDC_ISSUER_URL") {
            self.auth.oidc.issuer_url = v;
        }
        if let Some(v) = env_override("TNG_OIDC_CLIENT_ID", "RTNG_OIDC_CLIENT_ID") {
            self.auth.oidc.client_id = v;
        }
        if let Some(v) = env_override("TNG_OIDC_CLIENT_SECRET", "RTNG_OIDC_CLIENT_SECRET") {
            self.auth.oidc.client_secret = v;
        }
        if let Some(v) = env_override("TNG_OIDC_REDIRECT_URI", "RTNG_OIDC_REDIRECT_URI") {
            self.auth.oidc.redirect_uri = v;
        }
        if let Some(v) = env_override("TNG_OIDC_ALLOWED_EMAILS", "RTNG_OIDC_ALLOWED_EMAILS") {
            self.auth.oidc.allowed_emails = split_auth_values(&v);
        }
        if let Some(v) = env_override(
            "TNG_OIDC_ALLOWED_EMAIL_DOMAINS",
            "RTNG_OIDC_ALLOWED_EMAIL_DOMAINS",
        ) {
            self.auth.oidc.allowed_email_domains = split_auth_values(&v);
        }
        if let Some(v) = env_override(
            "TNG_OIDC_ALLOW_ANY_VERIFIED_USER",
            "RTNG_OIDC_ALLOW_ANY_VERIFIED_USER",
        ) {
            self.auth.oidc.allow_any_verified_user = parse_env_bool(&v);
        }
        if let Some(v) = env_override(
            "TNG_OIDC_ALLOW_PRIVATE_ISSUER",
            "RTNG_OIDC_ALLOW_PRIVATE_ISSUER",
        ) {
            self.auth.oidc.allow_private_issuer = parse_env_bool(&v);
        }
        if let Some(v) = env_override("TNG_ALLOW_SCRIPTS", "RTNG_ALLOW_SCRIPTS") {
            self.workflows.allow_scripts = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_ALLOW_PRIVATE_WEBHOOKS", "RTNG_ALLOW_PRIVATE_WEBHOOKS") {
            self.workflows.allow_private_webhooks = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_VERSION", "RTNG_QBITTORRENT_VERSION") {
            self.identity.qbittorrent_version = v;
        }
        if let Some(v) = env_override(
            "TNG_QBITTORRENT_WEBAPI_VERSION",
            "RTNG_QBITTORRENT_WEBAPI_VERSION",
        ) {
            self.identity.qbittorrent_webapi_version = v;
        }
        if let Some(v) = env_override(
            "TNG_QBITTORRENT_BUILD_LIBTORRENT",
            "RTNG_QBITTORRENT_BUILD_LIBTORRENT",
        ) {
            self.identity.qbittorrent_build_libtorrent = v;
        }
        if let Some(v) = env_override("TNG_QBITTORRENT_BUILD_QT", "RTNG_QBITTORRENT_BUILD_QT") {
            self.identity.qbittorrent_build_qt = v;
        }
    }

    fn validate(&self) -> Result<()> {
        let listen_addr: SocketAddr = self
            .listen_addr
            .parse()
            .with_context(|| format!("parse listen_addr {}", self.listen_addr))?;

        if self.sync_interval_secs == 0 {
            bail!("sync_interval_secs must be greater than zero");
        }

        match self.backend.backend_type {
            BackendKind::Rtorrent => match (&self.rtorrent.scgi_socket, &self.rtorrent.scgi_addr) {
                (None, None) => bail!("rtorrent: one of scgi_socket or scgi_addr must be set"),
                (Some(_), Some(_)) => {
                    bail!("rtorrent: only one of scgi_socket or scgi_addr may be set")
                }
                _ => {
                    normalize_runtime_user_agent(&self.rtorrent.user_agent)
                        .context("rtorrent: validate user_agent")?;
                    if self.rtorrent.peer_id.len() != 20 || !self.rtorrent.peer_id.is_ascii() {
                        bail!("rtorrent: peer_id must be exactly 20 ASCII bytes");
                    }
                }
            },
            BackendKind::Qbittorrent => {
                if self.qbittorrent.url.trim().is_empty() {
                    bail!("qbittorrent: url must be set");
                }
            }
            BackendKind::Transmission => {
                if self.transmission.url.trim().is_empty() {
                    bail!("transmission: url must be set");
                }
            }
            BackendKind::Deluge => {
                if self.deluge.url.trim().is_empty() {
                    bail!("deluge: url must be set");
                }
            }
            BackendKind::Torrentng => {
                if self.torrentng.url.trim().is_empty() {
                    bail!("torrentng: url must be set");
                }
            }
        }
        if self.workflows.allow_scripts && self.workflows.allowed_script_dirs.is_empty() {
            bail!("workflows: allowed_script_dirs must be non-empty when allow_scripts is enabled");
        }
        if self.auth.username.trim().is_empty() || self.auth.username.len() > 256 {
            bail!("auth.username must contain 1-256 bytes");
        }
        validate_oidc_config(&self.auth.oidc)?;
        if !self.auth.password.is_empty()
            && (self.auth.password.trim().len() < 8 || self.auth.password.len() > 1024)
        {
            bail!("auth.password must be empty for a generated password or contain 8-1024 bytes");
        }
        if !self.auth.scoped_tokens.is_empty() {
            if self.auth.api_tokens.is_empty() || self.auth.scoped_tokens.len() > 128 {
                bail!("scoped Bridge access requires admin tokens and at most 128 grants");
            }
            for (i, grant) in self.auth.scoped_tokens.iter().enumerate() {
                if grant.actor.is_empty()
                    || grant.actor.len() > 64
                    || !grant
                        .actor
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    || grant.sha256.len() != 64
                    || !grant
                        .sha256
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    || self.auth.scoped_tokens[..i]
                        .iter()
                        .any(|g| g.actor == grant.actor || g.sha256 == grant.sha256)
                    || self
                        .auth
                        .api_tokens
                        .iter()
                        .any(|t| crate::auth::token_digest(t) == grant.sha256)
                {
                    bail!("invalid or overlapping Bridge grant");
                }
            }
        }
        if self.auth.api_tokens.len() > MAX_AUTH_TOKENS {
            bail!("auth.api_tokens must contain at most {MAX_AUTH_TOKENS} tokens");
        }
        for token in &self.auth.api_tokens {
            if token.trim().is_empty() {
                bail!("auth.api_tokens must not contain empty tokens");
            }
            if token.len() > MAX_AUTH_TOKEN_BYTES {
                bail!("auth.api_tokens entries must be <= {MAX_AUTH_TOKEN_BYTES} bytes");
            }
            if is_placeholder_secret(token) {
                bail!("auth.api_tokens must not contain an example token");
            }
        }
        if !self.auth.api_tokens.is_empty() {
            if let Some(secret) = self.auth.secret_key.as_deref() {
                if secret.len() > MAX_AUTH_SECRET_BYTES {
                    bail!("auth.secret_key must be <= {MAX_AUTH_SECRET_BYTES} bytes");
                }
                if is_placeholder_secret(secret) {
                    bail!("auth.secret_key must not contain an example secret");
                }
            }
        }
        if self.auth.trust_proxy_header && !listen_addr.ip().is_loopback() {
            bail!("auth.trust_proxy_header requires a loopback listen_addr");
        }
        if !self.auth.secure_cookies && !listen_addr.ip().is_loopback() {
            bail!("auth.secure_cookies must be enabled for a non-loopback listen_addr");
        }
        if !listen_addr.ip().is_loopback() {
            if self.auth.api_tokens.is_empty() {
                bail!("public listen_addr requires at least one API token");
            }
            if self
                .auth
                .api_tokens
                .iter()
                .any(|token| token.trim().len() < 16)
            {
                bail!("public listen_addr requires API tokens of at least 16 characters");
            }
            let Some(secret) = self.auth.secret_key.as_deref() else {
                bail!("public listen_addr requires auth.secret_key for signed sessions");
            };
            if secret.trim().len() < 32 {
                bail!("public listen_addr requires auth.secret_key of at least 32 characters");
            }
        }
        Ok(())
    }

    pub fn backend_name(&self) -> &'static str {
        match self.backend.backend_type {
            BackendKind::Rtorrent => "rtorrent",
            BackendKind::Qbittorrent => "qbittorrent",
            BackendKind::Transmission => "transmission",
            BackendKind::Deluge => "deluge",
            BackendKind::Torrentng => "torrentng",
        }
    }

    pub fn cache_path(&self) -> PathBuf {
        self.resolved_data_dir().join("cache.db")
    }

    pub fn sync_interval(&self) -> Duration {
        // Config::validate rejects zero for normal startup. Keep the accessor
        // defensive as well because tests and embedding callers can construct
        // Config values without going through Config::load.
        Duration::from_secs(self.sync_interval_secs.max(1))
    }

    pub fn rtorrent_timeout(&self) -> Duration {
        Duration::from_secs(self.rtorrent.timeout_secs)
    }

    pub fn rtorrent_log_poll_interval(&self) -> Duration {
        Duration::from_secs(self.rtorrent.logs.poll_interval_secs.max(1))
    }
}

pub(crate) fn normalize_runtime_user_agent(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        bail!("user_agent must not be empty");
    }
    if value.len() > MAX_RUNTIME_USER_AGENT_BYTES {
        bail!("user_agent must be at most {MAX_RUNTIME_USER_AGENT_BYTES} UTF-8 bytes");
    }
    if value.chars().any(|character| character.is_control()) {
        bail!("user_agent must not contain control characters");
    }
    Ok(value.to_owned())
}

fn is_placeholder_secret(value: &str) -> bool {
    let normalized = value.trim().to_ascii_lowercase();
    normalized.is_empty()
        || normalized.contains("change-me")
        || normalized.contains("replace_with")
        || normalized.contains("your-")
        || normalized.contains("cert-token")
        || normalized.contains("certification-only")
}

fn read_bounded_text(path: &std::path::Path, max_bytes: u64) -> Result<String> {
    let file = open_regular_read(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        bail!("file exceeds {max_bytes} bytes");
    }
    String::from_utf8(bytes).context("file is not valid UTF-8")
}

impl Default for RtorrentLogConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            paths: Vec::new(),
            poll_interval_secs: 2,
            read_from_start: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn auth_env_overrides_file_values() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_secret = std::env::var("TNG_SECRET_KEY").ok();
        let old_tokens = std::env::var("TNG_API_TOKENS").ok();
        let old_username = std::env::var("TNG_USERNAME").ok();
        let old_password = std::env::var("TNG_PASSWORD").ok();

        std::env::set_var("TNG_SECRET_KEY", "runtime-secret");
        std::env::set_var("TNG_API_TOKENS", "alpha, beta ,,gamma");
        std::env::set_var("TNG_USERNAME", "runtime-user");
        std::env::set_var("TNG_PASSWORD", "runtime-password");

        let mut cfg = Config::test_default();
        cfg.auth.secret_key = Some("file-secret".to_owned());
        cfg.auth.api_tokens = vec!["file-token".to_owned()];
        cfg.auth.username = "file-user".to_owned();
        cfg.auth.password = "file-password".to_owned();
        cfg.apply_env();

        assert_eq!(cfg.auth.secret_key.as_deref(), Some("runtime-secret"));
        assert_eq!(cfg.auth.api_tokens, ["alpha", "beta", "gamma"]);
        assert_eq!(cfg.auth.username, "runtime-user");
        assert_eq!(cfg.auth.password, "runtime-password");

        restore_env("TNG_SECRET_KEY", old_secret);
        restore_env("TNG_API_TOKENS", old_tokens);
        restore_env("TNG_USERNAME", old_username);
        restore_env("TNG_PASSWORD", old_password);
    }

    #[test]
    fn identity_env_overrides_defaults() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_qb = std::env::var("TNG_QBITTORRENT_VERSION").ok();
        let old_api = std::env::var("TNG_QBITTORRENT_WEBAPI_VERSION").ok();
        let old_lt = std::env::var("TNG_QBITTORRENT_BUILD_LIBTORRENT").ok();
        let old_qt = std::env::var("TNG_QBITTORRENT_BUILD_QT").ok();

        std::env::set_var("TNG_QBITTORRENT_VERSION", "4.6.7");
        std::env::set_var("TNG_QBITTORRENT_WEBAPI_VERSION", "2.10.4");
        std::env::set_var("TNG_QBITTORRENT_BUILD_LIBTORRENT", "2.0.10.0");
        std::env::set_var("TNG_QBITTORRENT_BUILD_QT", "6.6.3");

        let mut cfg = Config::test_default();
        cfg.apply_env();

        assert_eq!(cfg.identity.qbittorrent_version, "4.6.7");
        assert_eq!(cfg.identity.qbittorrent_webapi_version, "2.10.4");
        assert_eq!(cfg.identity.qbittorrent_build_libtorrent, "2.0.10.0");
        assert_eq!(cfg.identity.qbittorrent_build_qt, "6.6.3");

        restore_env("TNG_QBITTORRENT_VERSION", old_qb);
        restore_env("TNG_QBITTORRENT_WEBAPI_VERSION", old_api);
        restore_env("TNG_QBITTORRENT_BUILD_LIBTORRENT", old_lt);
        restore_env("TNG_QBITTORRENT_BUILD_QT", old_qt);
    }

    #[test]
    fn backend_env_selects_all_supported_backends() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_backend = std::env::var("TNG_BACKEND").ok();
        for (raw, expected) in [
            ("rtorrent", BackendKind::Rtorrent),
            ("qbittorrent", BackendKind::Qbittorrent),
            ("qbit", BackendKind::Qbittorrent),
            ("transmission", BackendKind::Transmission),
            ("deluge", BackendKind::Deluge),
            ("torrentng", BackendKind::Torrentng),
            ("native", BackendKind::Torrentng),
        ] {
            std::env::set_var("TNG_BACKEND", raw);
            let mut cfg = Config::test_default();
            cfg.apply_env();
            assert_eq!(cfg.backend.backend_type, expected, "{raw}");
        }
        restore_env("TNG_BACKEND", old_backend);
    }

    #[test]
    fn scripts_require_an_explicit_directory_allowlist() {
        let mut cfg = Config::test_default();
        cfg.workflows.allow_scripts = true;
        let error = cfg.validate().unwrap_err().to_string();
        assert!(error.contains("allowed_script_dirs"));

        cfg.workflows
            .allowed_script_dirs
            .push(PathBuf::from("/bin"));
        cfg.validate().unwrap();
    }

    #[test]
    fn missing_config_defaults_to_loopback() {
        assert_eq!(default_listen_addr(), "127.0.0.1:8080");
        let cfg = Config::test_default();
        assert!(cfg
            .listen_addr
            .parse::<SocketAddr>()
            .unwrap()
            .ip()
            .is_loopback());
    }

    #[test]
    fn public_bind_requires_strong_authentication_material() {
        let mut cfg = Config::test_default();
        cfg.listen_addr = "0.0.0.0:8080".to_owned();
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("API token"));

        cfg.auth.api_tokens = vec!["short-token".to_owned()];
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("16 characters"));

        cfg.auth.api_tokens = vec!["sidecar-api-token-20260904".to_owned()];
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("auth.secret_key"));

        cfg.auth.secret_key = Some("sidecar-session-secret-20260904-0123456789abcdef".to_owned());
        cfg.validate().unwrap();

        cfg.auth.secure_cookies = false;
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("auth.secure_cookies"));
        cfg.auth.secure_cookies = true;
        cfg.validate().unwrap();
    }

    #[test]
    fn secure_session_cookies_default_on_and_can_be_disabled_explicitly() {
        assert!(AuthConfig::default().secure_cookies);

        let existing_config: AuthConfig = toml::from_str("api_tokens = []").unwrap();
        assert!(existing_config.secure_cookies);

        let local_http_config: AuthConfig = toml::from_str("secure_cookies = false").unwrap();
        assert!(!local_http_config.secure_cookies);
    }

    #[test]
    fn example_auth_material_is_rejected_when_auth_is_enabled() {
        let mut cfg = Config::test_default();
        cfg.auth.api_tokens = vec!["cert-token".to_owned()];
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("example token"));

        cfg.auth.api_tokens = vec!["sidecar-api-token-20260904".to_owned()];
        cfg.auth.secret_key = Some("change-me".to_owned());
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("example secret"));
    }

    #[test]
    fn auth_material_limits_bound_comparison_work() {
        let mut cfg = Config::test_default();
        cfg.auth.api_tokens = vec!["x".repeat(MAX_AUTH_TOKEN_BYTES + 1)];
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("4096 bytes"));

        cfg.auth.api_tokens = vec!["sidecar-api-token-20260904".to_owned()];
        cfg.auth.secret_key = Some("x".repeat(MAX_AUTH_SECRET_BYTES + 1));
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("auth.secret_key"));

        cfg.auth.secret_key = None;
        cfg.auth.api_tokens = (0..=MAX_AUTH_TOKENS)
            .map(|index| format!("token-{index:03}-long-enough"))
            .collect();
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("256 tokens"));
    }

    #[test]
    fn proxy_header_auth_requires_a_loopback_listener() {
        let mut cfg = Config::test_default();
        cfg.auth.trust_proxy_header = true;
        cfg.validate().unwrap();

        cfg.listen_addr = "0.0.0.0:8080".to_owned();
        assert!(cfg.validate().unwrap_err().to_string().contains("loopback"));
    }

    #[test]
    fn config_file_size_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, vec![b' '; (MAX_CONFIG_BYTES + 1) as usize]).unwrap();
        assert!(Config::load(Some(path.to_str().unwrap())).is_err());
    }

    #[test]
    fn runtime_user_agent_is_trimmed_and_bounded() {
        assert_eq!(
            normalize_runtime_user_agent("  TorrentNG/test  ").unwrap(),
            "TorrentNG/test"
        );
        assert!(normalize_runtime_user_agent(" \t ").is_err());
        assert!(normalize_runtime_user_agent("line\nbreak").is_err());
        assert!(
            normalize_runtime_user_agent(&"x".repeat(MAX_RUNTIME_USER_AGENT_BYTES + 1)).is_err()
        );

        let mut cfg = Config::test_default();
        cfg.rtorrent.user_agent = "x".repeat(MAX_RUNTIME_USER_AGENT_BYTES + 1);
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("user_agent"));
    }

    #[test]
    fn external_backend_env_overrides_connection_fields() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_qb_url = std::env::var("TNG_QBITTORRENT_URL").ok();
        let old_qb_user = std::env::var("TNG_QBITTORRENT_USERNAME").ok();
        let old_qb_pass = std::env::var("TNG_QBITTORRENT_PASSWORD").ok();
        let old_tr_url = std::env::var("TNG_TRANSMISSION_URL").ok();
        let old_tr_user = std::env::var("TNG_TRANSMISSION_USERNAME").ok();
        let old_tr_pass = std::env::var("TNG_TRANSMISSION_PASSWORD").ok();
        let old_de_url = std::env::var("TNG_DELUGE_URL").ok();
        let old_de_pass = std::env::var("TNG_DELUGE_PASSWORD").ok();
        let old_tng_url = std::env::var("TNG_TORRENTNG_URL").ok();
        let old_tng_token = std::env::var("TNG_TORRENTNG_API_TOKEN").ok();

        std::env::set_var("TNG_QBITTORRENT_URL", "http://qbit:8080");
        std::env::set_var("TNG_QBITTORRENT_USERNAME", "qb-user");
        std::env::set_var("TNG_QBITTORRENT_PASSWORD", "qb-pass");
        std::env::set_var("TNG_TRANSMISSION_URL", "http://tr:9091/transmission/rpc");
        std::env::set_var("TNG_TRANSMISSION_USERNAME", "tr-user");
        std::env::set_var("TNG_TRANSMISSION_PASSWORD", "tr-pass");
        std::env::set_var("TNG_DELUGE_URL", "http://deluge:8112/json");
        std::env::set_var("TNG_DELUGE_PASSWORD", "deluge-pass");
        std::env::set_var("TNG_TORRENTNG_URL", "http://torrentngd:8080");
        std::env::set_var("TNG_TORRENTNG_API_TOKEN", "torrentng-token");

        let mut cfg = Config::test_default();
        cfg.apply_env();

        assert_eq!(cfg.qbittorrent.url, "http://qbit:8080");
        assert_eq!(cfg.qbittorrent.username.as_deref(), Some("qb-user"));
        assert_eq!(cfg.qbittorrent.password.as_deref(), Some("qb-pass"));
        assert_eq!(cfg.transmission.url, "http://tr:9091/transmission/rpc");
        assert_eq!(cfg.transmission.username.as_deref(), Some("tr-user"));
        assert_eq!(cfg.transmission.password.as_deref(), Some("tr-pass"));
        assert_eq!(cfg.deluge.url, "http://deluge:8112/json");
        assert_eq!(cfg.deluge.password.as_deref(), Some("deluge-pass"));
        assert_eq!(cfg.torrentng.url, "http://torrentngd:8080");
        assert_eq!(cfg.torrentng.api_token.as_deref(), Some("torrentng-token"));

        restore_env("TNG_QBITTORRENT_URL", old_qb_url);
        restore_env("TNG_QBITTORRENT_USERNAME", old_qb_user);
        restore_env("TNG_QBITTORRENT_PASSWORD", old_qb_pass);
        restore_env("TNG_TRANSMISSION_URL", old_tr_url);
        restore_env("TNG_TRANSMISSION_USERNAME", old_tr_user);
        restore_env("TNG_TRANSMISSION_PASSWORD", old_tr_pass);
        restore_env("TNG_DELUGE_URL", old_de_url);
        restore_env("TNG_DELUGE_PASSWORD", old_de_pass);
        restore_env("TNG_TORRENTNG_URL", old_tng_url);
        restore_env("TNG_TORRENTNG_API_TOKEN", old_tng_token);
    }

    #[test]
    fn rtorrent_log_env_overrides_defaults() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_enabled = std::env::var("TNG_RTORRENT_LOGS_ENABLED").ok();
        let old_paths = std::env::var("TNG_RTORRENT_LOG_PATHS").ok();
        let old_poll = std::env::var("TNG_RTORRENT_LOG_POLL_INTERVAL_SECS").ok();
        let old_start = std::env::var("TNG_RTORRENT_LOG_READ_FROM_START").ok();

        std::env::set_var("TNG_RTORRENT_LOGS_ENABLED", "true");
        std::env::set_var(
            "TNG_RTORRENT_LOG_PATHS",
            "/var/log/rtorrent.log, /tmp/rtorrent.log",
        );
        std::env::set_var("TNG_RTORRENT_LOG_POLL_INTERVAL_SECS", "9");
        std::env::set_var("TNG_RTORRENT_LOG_READ_FROM_START", "1");

        let mut cfg = Config::test_default();
        cfg.apply_env();

        assert!(cfg.rtorrent.logs.enabled);
        assert_eq!(
            cfg.rtorrent.logs.paths,
            [
                PathBuf::from("/var/log/rtorrent.log"),
                PathBuf::from("/tmp/rtorrent.log")
            ]
        );
        assert_eq!(cfg.rtorrent.logs.poll_interval_secs, 9);
        assert!(cfg.rtorrent.logs.read_from_start);

        restore_env("TNG_RTORRENT_LOGS_ENABLED", old_enabled);
        restore_env("TNG_RTORRENT_LOG_PATHS", old_paths);
        restore_env("TNG_RTORRENT_LOG_POLL_INTERVAL_SECS", old_poll);
        restore_env("TNG_RTORRENT_LOG_READ_FROM_START", old_start);
    }

    #[test]
    fn rtorrent_log_poll_interval_has_floor() {
        let mut cfg = Config::test_default();
        cfg.rtorrent.logs.poll_interval_secs = 0;
        assert_eq!(cfg.rtorrent_log_poll_interval(), Duration::from_secs(1));
    }

    #[test]
    fn sync_interval_rejects_zero_and_accessor_has_a_floor() {
        let mut cfg = Config::test_default();
        cfg.sync_interval_secs = 0;
        assert!(cfg
            .validate()
            .unwrap_err()
            .to_string()
            .contains("greater than zero"));
        assert_eq!(cfg.sync_interval(), Duration::from_secs(1));
    }

    fn restore_env(key: &str, value: Option<String>) {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }

    #[test]
    fn sync_and_data_dir_env_override_file_values() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_sync = std::env::var("TNG_SYNC_INTERVAL_SECS").ok();
        let old_data_dir = std::env::var("TNG_DATA_DIR").ok();
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
listen_addr = "127.0.0.1:8080"
sync_interval_secs = 2
data_dir = "/tmp/file-data"

[rtorrent]
scgi_socket = "/tmp/rtorrent.sock"
"#,
        )
        .unwrap();

        std::env::set_var("TNG_SYNC_INTERVAL_SECS", "86400");
        std::env::set_var("TNG_DATA_DIR", "/tmp/env-data");

        let cfg = Config::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_eq!(cfg.sync_interval_secs, 86400);
        assert_eq!(cfg.data_dir, Some(PathBuf::from("/tmp/env-data")));

        restore_env("TNG_SYNC_INTERVAL_SECS", old_sync);
        restore_env("TNG_DATA_DIR", old_data_dir);
    }

    #[test]
    fn legacy_rtng_env_aliases_keep_existing_units_compatible() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let keys = [
            "TNG_SYNC_INTERVAL_SECS",
            "RTNG_SYNC_INTERVAL_SECS",
            "TNG_DATA_DIR",
            "RTNG_DATA_DIR",
            "TNG_SECRET_KEY",
            "RTNG_SECRET_KEY",
            "TNG_USERNAME",
            "RTNG_USERNAME",
            "TNG_PASSWORD",
            "RTNG_PASSWORD",
            "TNG_API_TOKENS",
            "RTNG_API_TOKENS",
            "TNG_USER_AGENT",
            "RTNG_USER_AGENT",
            "TNG_QBITTORRENT_VERSION",
            "RTNG_QBITTORRENT_VERSION",
        ];
        let old = keys
            .iter()
            .map(|key| (*key, std::env::var(key).ok()))
            .collect::<Vec<_>>();
        for key in keys {
            std::env::remove_var(key);
        }

        std::env::set_var("RTNG_SYNC_INTERVAL_SECS", "17");
        std::env::set_var("RTNG_DATA_DIR", "/legacy-data");
        std::env::set_var("RTNG_SECRET_KEY", "legacy-secret");
        std::env::set_var("RTNG_API_TOKENS", "legacy-one, legacy-two");
        std::env::set_var("RTNG_USER_AGENT", "legacy-agent");
        std::env::set_var("RTNG_QBITTORRENT_VERSION", "legacy-qbit");

        let mut cfg = Config::test_default();
        cfg.apply_env();

        assert_eq!(cfg.sync_interval_secs, 17);
        assert_eq!(cfg.data_dir, Some(PathBuf::from("/legacy-data")));
        assert_eq!(cfg.auth.secret_key.as_deref(), Some("legacy-secret"));
        assert_eq!(cfg.auth.api_tokens, ["legacy-one", "legacy-two"]);
        assert_eq!(cfg.auth.username, "torrentng");
        assert!(cfg.auth.password.is_empty());
        assert_eq!(cfg.rtorrent.user_agent, "legacy-agent");
        assert_eq!(cfg.identity.qbittorrent_version, "legacy-qbit");

        for (key, value) in old {
            restore_env(key, value);
        }
    }

    #[test]
    fn load_replaces_shared_default_peer_id_with_a_persisted_unique_one() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_data_dir = std::env::var("TNG_DATA_DIR").ok();
        let old_peer_id = std::env::var("TNG_PEER_ID").ok();
        std::env::remove_var("TNG_PEER_ID");
        std::env::remove_var("RTNG_PEER_ID");

        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("TNG_DATA_DIR", data_dir.path());

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[rtorrent]
scgi_socket = "/tmp/rtorrent.sock"
"#,
        )
        .unwrap();

        let cfg = Config::load(Some(config_path.to_str().unwrap())).unwrap();

        assert_ne!(
            cfg.rtorrent.peer_id, DEFAULT_PEER_ID,
            "an unconfigured install must not keep the shared sentinel peer_id"
        );
        assert_eq!(cfg.rtorrent.peer_id.len(), 20);
        assert!(cfg.rtorrent.peer_id.starts_with("-lt101F-"));

        // Restarting (reloading) the same install must reuse the same id.
        let cfg2 = Config::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_eq!(cfg.rtorrent.peer_id, cfg2.rtorrent.peer_id);

        restore_env("TNG_DATA_DIR", old_data_dir);
        restore_env("TNG_PEER_ID", old_peer_id);
    }

    #[test]
    fn load_migrates_the_previous_release_peer_id_sentinel() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_data_dir = std::env::var("TNG_DATA_DIR").ok();
        let old_peer_id = std::env::var("TNG_PEER_ID").ok();
        let old_legacy_peer_id = std::env::var("RTNG_PEER_ID").ok();
        std::env::remove_var("TNG_PEER_ID");
        std::env::remove_var("RTNG_PEER_ID");

        let data_dir = tempfile::tempdir().unwrap();
        std::env::set_var("TNG_DATA_DIR", data_dir.path());
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[rtorrent]
scgi_socket = "/tmp/rtorrent.sock"
peer_id = "-lt100B-000000000000"
"#,
        )
        .unwrap();

        let cfg = Config::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_ne!(cfg.rtorrent.peer_id, LEGACY_DEFAULT_PEER_ID);
        assert!(cfg.rtorrent.peer_id.starts_with("-lt101F-"));
        let cfg2 = Config::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_eq!(cfg.rtorrent.peer_id, cfg2.rtorrent.peer_id);

        restore_env("TNG_DATA_DIR", old_data_dir);
        restore_env("TNG_PEER_ID", old_peer_id);
        restore_env("RTNG_PEER_ID", old_legacy_peer_id);
    }

    #[test]
    fn load_respects_an_explicit_peer_id_override() {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        let old_peer_id = std::env::var("TNG_PEER_ID").ok();
        std::env::set_var("TNG_PEER_ID", "-lt101F-aaaaaaaaaaaa");

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        std::fs::write(
            &config_path,
            r#"
[rtorrent]
scgi_socket = "/tmp/rtorrent.sock"
"#,
        )
        .unwrap();

        let cfg = Config::load(Some(config_path.to_str().unwrap())).unwrap();
        assert_eq!(cfg.rtorrent.peer_id, "-lt101F-aaaaaaaaaaaa");

        restore_env("TNG_PEER_ID", old_peer_id);
    }
}
