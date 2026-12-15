//! Optional native API grants. Tokens here never enter the admin token list,
//! compatibility servers, browser login, or session cookie generation.
use axum::http::Method;
use rt_api_model::api_token_allowed;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Viewer,
    Inbox,
    Operator,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub(crate) actor: String,
    token: String,
    role: Role,
    pub(crate) destination: Option<PathBuf>,
}

impl Grant {
    pub(crate) fn writable(&self) -> bool {
        self.role != Role::Viewer
    }

    pub(crate) fn allows(&self, method: &Method, path: &str) -> bool {
        if *method == Method::GET && path == "/health" {
            return true;
        }
        if self.role == Role::Inbox {
            return *method == Method::POST && path == "/api/v1/torrents";
        }
        if *method == Method::GET
            && matches!(
                path,
                "/api/v1/torrents"
                    | "/api/v1/torrents/live"
                    | "/api/v1/transfer/info"
                    | "/api/v1/transfer/limits"
                    | "/api/v1/sidebar-facets"
            )
        {
            return true;
        }
        let Some((hash, action)) = path
            .strip_prefix("/api/v1/torrents/")
            .and_then(|p| p.split_once('/'))
        else {
            return false;
        };
        if !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|x| x.is_ascii_hexdigit()) {
            return false;
        }
        if *method == Method::GET {
            return matches!(action, "diagnostics" | "limits" | "files");
        }
        self.role == Role::Operator
            && *method == Method::POST
            && matches!(
                action,
                "start" | "resume" | "stop" | "pause" | "recheck" | "reannounce"
            )
    }
}

#[derive(Default)]
pub struct Grants {
    configured: RwLock<Vec<Arc<Grant>>>,
    paired: RwLock<Vec<Arc<Grant>>>,
}

impl Grants {
    pub fn load(path: &Path, admins: &[String]) -> Result<Self, &'static str> {
        if admins.is_empty() {
            return Err("configure an admin API token before adding scoped tokens");
        }
        let file = std::fs::File::open(path).map_err(|_| "could not open scoped token file")?;
        if !file.metadata().is_ok_and(|s| s.is_file()) {
            return Err("expected a regular scoped token file");
        }
        let mut raw = Vec::new();
        file.take(65537)
            .read_to_end(&mut raw)
            .map_err(|_| "could not read scoped token file")?;
        if raw.len() > 65536 {
            return Err("scoped token file exceeds 64 KiB");
        }
        Self::parse(&raw, admins)
    }
    fn parse(raw: &[u8], admins: &[String]) -> Result<Self, &'static str> {
        let items: Vec<Grant> =
            serde_json::from_slice(raw).map_err(|_| "invalid scoped token file")?;
        if items.len() > 128 {
            return Err("too many scoped tokens");
        }
        for (i, g) in items.iter().enumerate() {
            if g.token.len() < 32
                || g.token.len() > 256
                || !g.token.bytes().all(|b| b.is_ascii_graphic())
                || g.actor.is_empty()
                || g.actor.len() > 64
                || !g
                    .actor
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                || api_token_allowed(admins, &g.token)
                || items[..i]
                    .iter()
                    .any(|prev| prev.actor == g.actor || prev.token == g.token)
            {
                return Err("invalid or overlapping scoped token or actor");
            }
            match (&g.destination, g.role) {
                (Some(path), Role::Inbox)
                    if path.is_absolute()
                        && !path
                            .components()
                            .any(|part| matches!(part, std::path::Component::ParentDir)) => {}
                (None, Role::Viewer | Role::Operator) => (),
                _ => return Err("only inbox roles require an absolute destination"),
            }
        }
        Ok(Self {
            configured: RwLock::new(items.into_iter().map(Arc::new).collect()),
            ..Self::default()
        })
    }
    /// Publish a complete validated set to both authorization gates. I/O
    /// never holds the lock. A missing or invalid file withdraws all grants.
    pub fn reload(&self, path: &Path, admins: &[String]) -> Result<(), &'static str> {
        let fresh = Self::load(path, admins);
        let mut grants = self
            .configured
            .write()
            .map_err(|_| "scoped tokens lock failed")?;
        grants.clear();
        *grants = fresh?
            .configured
            .into_inner()
            .map_err(|_| "scoped tokens lock failed")?;
        Ok(())
    }

    /// Pairing records contain only SHA-256 digests. Never compare a digest
    /// supplied as a bearer to a stored digest without first hashing it.
    pub fn set_devices(&self, data: &[u8]) -> Result<(), &'static str> {
        let validated = Self::parse(data, &[])?;
        let items = validated
            .configured
            .into_inner()
            .map_err(|_| "device lock")?;
        if items
            .iter()
            .any(|g| g.token.len() != 64 || !g.token.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("invalid device fingerprint");
        }
        *self.paired.write().map_err(|_| "device lock")? = items;
        Ok(())
    }

    /// Check the same method and path at the outer daemon gate. Return
    /// None for credentials that should continue through normal admin auth.
    pub fn permits(&self, token: &str, method: &Method, path: &str) -> Option<bool> {
        self.find(token).map(|grant| grant.allows(method, path))
    }

    pub(crate) fn find(&self, token: &str) -> Option<Arc<Grant>> {
        if token.starts_with("tng-device-") {
            let hash = Sha256::digest(token.as_bytes()).iter().fold(
                String::with_capacity(64),
                |mut s, b| {
                    use std::fmt::Write;
                    let _ = write!(s, "{b:02x}");
                    s
                },
            );
            if let Some(device) = self
                .paired
                .read()
                .ok()?
                .iter()
                .find(|g| api_token_allowed(std::slice::from_ref(&g.token), &hash))
            {
                return Some(device.clone());
            }
        }
        self.configured
            .read()
            .ok()?
            .iter()
            .find(|g| api_token_allowed(std::slice::from_ref(&g.token), token))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppState;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use std::sync::Arc;
    use tower::ServiceExt;

    #[test]
    fn scopes_are_disjoint_and_fail_closed() {
        let token = "a".repeat(40);
        let data =
            serde_json::to_vec(&serde_json::json!([{"actor":"a","token":token,"role":"viewer"}]))
                .unwrap();
        assert!(Grants::parse(&data, &[token]).is_err());
        assert!(Grants::parse(
            br#"[{"actor":"b","role":"inbox","token":"1234567890123456789012345678901234567890"}]"#,
            &[]
        )
        .is_err());
    }

    #[tokio::test]
    async fn role_checks_run_before_native_handlers() {
        let mut state = AppState::with_tokens(None, vec!["admin".into()]);
        let raw = serde_json::to_vec(&serde_json::json!([
            {"actor":"a","role":"viewer","token":"a".repeat(40)},
            {"actor":"b","role":"operator","token":"b".repeat(40)},
            {"actor":"c","role":"inbox","destination":std::env::temp_dir(),"token":"c".repeat(40)}
        ]))
        .unwrap();
        state.grants = Arc::new(Grants::parse(&raw, &state.api_tokens).unwrap());
        let app = crate::build_router(state);
        let hash = "0".repeat(40);
        let start = format!("/api/v1/torrents/{hash}/start");
        let remove = format!("/api/v1/torrents/{hash}");
        for (who, method, path, allowed) in [
            ("a", "GET", "/api/v1/torrents", true),
            ("a", "GET", "/api/v1/auth/settings", false),
            ("a", "POST", &start, false),
            ("b", "POST", &start, true),
            ("b", "DELETE", &remove, false),
            ("b", "PUT", "/api/v1/transfer/limits", false),
            ("b", "POST", "/api/v1/auth/login", false),
            ("c", "GET", "/api/v1/torrents", false),
            ("c", "POST", "/api/v1/torrents", true),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("authorization", format!("Bearer {}", who.repeat(40)))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            if allowed {
                assert!(!matches!(
                    response.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ));
            } else {
                assert_eq!(response.status(), StatusCode::FORBIDDEN);
            }
        }
    }
}
