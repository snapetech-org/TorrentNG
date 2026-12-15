//! Async HTTP client for the TorrentNG native API (`/api/v1`).
//!
//! Auth is a Bearer token; the daemon skips CSRF for requests that carry no
//! browser headers, which is exactly what this client sends.

use std::time::Duration;

use reqwest::{header, Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;

use crate::model::{
    Facets, ListResponse, LiveResponse, LiveRow, TorrentDetail, TransferInfo, ViewSpec,
};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ApiError {
    #[error("authentication failed (check the API token)")]
    Unauthorized,
    #[error("This device does not have permission for that action.")]
    Forbidden,
    #[error("server returned {status}: {message}")]
    Http { status: u16, message: String },
    #[error("cannot reach the server: {0}")]
    Network(String),
    #[error("storage job: {0}")]
    Cleanup(String),
    #[error("unexpected response: {0}")]
    Decode(String),
}

#[derive(serde::Deserialize, Debug)]
pub struct Impact {
    pub shared_files: usize,
    pub shared_with_selection: usize,
    pub linked_files: usize,
    pub unmeasured_files: usize,
    pub estimated_reclaim_bytes: Option<u64>,
}
impl Impact {
    pub fn can_delete(&self) -> bool {
        self.shared_files == 0 && self.shared_with_selection == 0
    }
}
impl ApiError {
    /// Snapshot cursors expire server-side (410); callers restart pagination.
    pub fn is_gone(&self) -> bool {
        matches!(self, ApiError::Http { status: 410, .. })
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_decode() {
            ApiError::Decode(e.to_string())
        } else {
            ApiError::Network(e.without_url().to_string())
        }
    }
}

/// Add-torrent source.
#[derive(Debug, Clone)]
pub enum AddSource {
    Magnet(String),
    File { name: String, bytes: Vec<u8> },
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
    pub(crate) journal: Option<crate::recovery::Journal>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

/// Accept `host:port` and trailing slashes; default to plain http.
pub fn normalize_base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if url.contains("://") {
        url.to_owned()
    } else {
        format!("http://{url}")
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct Rates {
    pub speed_limits_mode: bool,
    pub download_limit: i64,
    pub upload_limit: i64,
}

mod advice;
pub use advice::Advice;
impl Client {
    pub(crate) async fn peer_port(&self) -> Result<u16, ApiError> {
        #[derive(serde::Deserialize)]
        struct Settings {
            listen_port: u16,
        }
        let settings: Settings =
            Self::json(self.req(Method::GET, "/api/v1/session/settings")).await?;
        if settings.listen_port == 0 {
            return Err(ApiError::Decode("No bound peer port".into()));
        }
        Ok(settings.listen_port)
    }

    pub async fn rates(&self) -> Result<Rates, ApiError> {
        Self::json(self.req(Method::GET, "/api/v1/transfer/limits")).await
    }

    pub async fn set_rates(&self, rates: Rates) -> Result<(), ApiError> {
        Self::check(
            self.req(Method::PUT, "/api/v1/transfer/limits")
                .json(&rates)
                .send()
                .await?,
        )
        .await?;
        if self.rates().await? != rates {
            return Err(ApiError::Decode(
                "server did not confirm these limits".into(),
            ));
        }
        Ok(())
    }

    pub async fn order(&self, hashes: &[String], direction: &str) -> Result<(), ApiError> {
        Self::check(
            self.req(Method::POST, "/api/v1/torrents/queue")
                .json(&serde_json::json!({"hashes":hashes, "move":direction}))
                .send()
                .await?,
        )
        .await?;
        Ok(())
    }

    pub async fn apply_selection(
        &self,
        hash: &str,
        files: &[crate::model::FileInfo],
        start: bool,
    ) -> Result<(), ApiError> {
        let current = self.detail(hash).await?;
        if current.summary.state != "paused"
            || !files.iter().any(|f| f.priority > 0)
            || files.len() != current.files.len()
            || files
                .iter()
                .zip(&current.files)
                .any(|(a, b)| a.path != b.path || a.file_index != b.file_index)
        {
            return Err(ApiError::Decode("the paused file list changed".into()));
        }
        for priority in [1u8, 0] {
            let updates = files
                .iter()
                .zip(&current.files)
                .filter(|(a, b)| a.priority == priority && a.priority != b.priority)
                .map(|(f, _)| serde_json::json!({"index": f.file_index, "priority":priority}))
                .collect::<Vec<_>>();
            for chunk in updates.chunks(1024) {
                Self::check(
                    self.req(Method::PATCH, &format!("/api/v1/torrents/{hash}/files"))
                        .json(&serde_json::json!({"files":chunk}))
                        .send()
                        .await?,
                )
                .await?;
            }
        }
        let after = self.detail(hash).await?;
        if after.summary.state != "paused"
            || after.files.len() != files.len()
            || after
                .files
                .iter()
                .zip(files)
                .any(|(a, b)| a.file_index != b.file_index || a.priority != b.priority)
        {
            return Err(ApiError::Decode("selection could not be confirmed".into()));
        }
        if start {
            self.action(hash, "start").await?;
        }
        Ok(())
    }

    pub fn new(base: &str, token: &str) -> Result<Self, ApiError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(30))
            .user_agent(format!("torrentng-desktop/{}", rt_api_model::BUILD_VERSION))
            .build()?;
        Ok(Self {
            http,
            base: normalize_base(base),
            token: token.trim().to_owned(),
            journal: None,
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub(crate) fn req(&self, method: Method, path: &str) -> RequestBuilder {
        let r = self.http.request(method, format!("{}{}", self.base, path));
        if self.token.is_empty() {
            r
        } else {
            r.bearer_auth(&self.token)
        }
    }

    async fn check(resp: Response) -> Result<Response, ApiError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(ApiError::Unauthorized);
        }
        if status == StatusCode::FORBIDDEN {
            return Err(ApiError::Forbidden);
        }
        let body = resp.text().await.unwrap_or_default();
        let message = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str().map(str::to_owned)))
            .unwrap_or_else(|| body.chars().take(200).collect());
        Err(ApiError::Http {
            status: status.as_u16(),
            message,
        })
    }

    async fn json<T: DeserializeOwned>(rb: RequestBuilder) -> Result<T, ApiError> {
        let resp = Self::check(rb.send().await?).await?;
        resp.json::<T>()
            .await
            .map_err(|e| ApiError::Decode(e.to_string()))
    }

    /// Public liveness probe (no auth needed).
    pub async fn health(&self) -> Result<(), ApiError> {
        Self::check(self.req(Method::GET, "/health").send().await?)
            .await
            .map(|_| ())
    }

    /// Verifies the token against an authenticated endpoint.
    pub async fn verify(&self) -> Result<(), ApiError> {
        self.transfer_info().await.map(|_| ())
    }

    pub async fn list(
        &self,
        spec: &ViewSpec,
        offset: usize,
        limit: usize,
        snapshot: Option<u64>,
    ) -> Result<ListResponse, ApiError> {
        Self::json(
            self.req(Method::GET, "/api/v1/torrents")
                .query(&spec.query(offset, limit, snapshot)),
        )
        .await
    }

    pub async fn live(&self, hashes: &[String]) -> Result<Vec<LiveRow>, ApiError> {
        let mut out = Vec::with_capacity(hashes.len());
        // The daemon caps one request at 128 hashes.
        for chunk in hashes.chunks(128) {
            let r: LiveResponse = Self::json(
                self.req(Method::GET, "/api/v1/torrents/live")
                    .query(&[("hashes", chunk.join(","))]),
            )
            .await?;
            out.extend(r.torrents);
        }
        Ok(out)
    }

    pub async fn transfer_info(&self) -> Result<TransferInfo, ApiError> {
        use crate::model::Access;
        let response = Self::check(
            self.req(Method::GET, "/api/v1/transfer/info")
                .send()
                .await?,
        )
        .await?;
        let access = match response
            .headers()
            .get("x-torrentng-role")
            .map(|v| v.as_bytes())
        {
            None => Access::Full,
            Some(b"operator") => Access::Operator,
            Some(_) => Access::Viewer,
        };
        let mut info = response.json::<TransferInfo>().await?;
        info.access = access;
        Ok(info)
    }

    pub(crate) async fn scoped_files(
        &self,
        hash: &str,
    ) -> Result<Vec<crate::model::FileInfo>, ApiError> {
        let mut files: Vec<crate::model::FileInfo> =
            Self::json(self.req(Method::GET, &format!("/api/v1/torrents/{hash}/files"))).await?;
        files.retain(|file| !file.padding);
        Ok(files)
    }

    pub async fn storage_status(&self, id: &str) -> Result<String, ApiError> {
        if !crate::recovery::valid_id(id) {
            return Err(ApiError::Decode("invalid storage job id".into()));
        }
        #[derive(serde::Deserialize)]
        struct Status {
            kind: String,
            state: String,
            done: i64,
            total: i64,
            verified_bytes: i64,
        }
        let row: Status = Self::json(self.req(Method::GET, &format!("/api/v1/jobs/{id}"))).await?;
        Ok(format!(
            "{} · {} · {}/{} · {} verified",
            row.kind,
            row.state,
            row.done,
            row.total,
            crate::fmt::size(row.verified_bytes)
        ))
    }
    pub async fn alert_events(&self) -> Result<Vec<crate::history::Transition>, ApiError> {
        Self::json(
            self.req(Method::GET, "/api/v1/session-events")
                .query(&[("kind", "torrent_state_changed"), ("limit", "1000")]),
        )
        .await
    }
    pub async fn transitions(&self) -> Result<Vec<crate::history::Transition>, ApiError> {
        Self::json(
            self.req(Method::GET, "/api/v1/session-events")
                .query(&[("kind", "torrent_state_changed"), ("limit", "200")]),
        )
        .await
    }

    pub async fn facets(&self) -> Result<Facets, ApiError> {
        Self::json(self.req(Method::GET, "/api/v1/sidebar-facets")).await
    }

    pub async fn detail(&self, hash: &str) -> Result<TorrentDetail, ApiError> {
        let mut detail: TorrentDetail =
            Self::json(self.req(Method::GET, &format!("/api/v1/torrents/{hash}"))).await?;
        detail.files.retain(|f| !f.padding);
        Ok(detail)
    }

    /// `action` is one of `start`, `stop`, `recheck`, `reannounce`.
    pub async fn action(&self, hash: &str, action: &str) -> Result<(), ApiError> {
        Self::check(
            self.req(Method::POST, &format!("/api/v1/torrents/{hash}/{action}"))
                .send()
                .await?,
        )
        .await
        .map(|_| ())
    }

    pub async fn editor(&self, hash: &str) -> Result<crate::editor::Editor, ApiError> {
        let engine: serde_json::Value = Self::json(self.req(Method::GET, "/api/v1/engine")).await?;
        Ok(crate::editor::Editor::new(
            self.detail(hash).await?,
            engine["backend"]["capabilities"].clone(),
        ))
    }

    pub async fn apply_edit(&self, edit: &crate::editor::Editor) -> Result<(), ApiError> {
        let (method, suffix, body) = edit
            .request(&self.detail(&edit.hash).await?)
            .map_err(|s| ApiError::Decode(s.into()))?;
        let response = self
            .req(method, &format!("/api/v1/torrents/{}{suffix}", edit.hash))
            .json(&body)
            .send()
            .await?;
        if edit.op.tracker() && !response.status().is_success() {
            return Err(ApiError::Http {
                status: response.status().as_u16(),
                message: "Tracker edit rejected. Check the URL and site rules.".into(),
            });
        }
        self.finish_storage_job(Self::check(response).await?).await
    }

    pub async fn impact(&self, hashes: &[String]) -> Result<Impact, ApiError> {
        Self::json(
            self.req(Method::POST, "/api/v1/torrents/removal-impact")
                .json(&serde_json::json!({"hashes":hashes})),
        )
        .await
    }

    pub async fn remove(&self, hash: &str, delete_files: bool) -> Result<(), ApiError> {
        let response = Self::check(
            self.req(Method::DELETE, &format!("/api/v1/torrents/{hash}"))
                .query(&[("delete_files", delete_files)])
                .send()
                .await?,
        )
        .await?;
        self.finish_storage_job(response).await
    }
    async fn finish_storage_job(&self, response: Response) -> Result<(), ApiError> {
        if response.status() != StatusCode::ACCEPTED {
            return Ok(());
        }
        #[derive(serde::Deserialize)]
        struct Receipt {
            job_id: String,
        }
        #[derive(serde::Deserialize)]
        struct Job {
            state: String,
            error: Option<String>,
        }
        let id = response.json::<Receipt>().await?.job_id;
        if !crate::recovery::valid_id(&id) {
            return Err(ApiError::Decode("invalid storage job id".into()));
        }
        if let Some(journal) = &self.journal {
            journal.update(|s|s.job(&id)).map_err(|_|ApiError::Cleanup(format!("Job {id} was accepted but its receipt could not be saved. Check its status before retrying.")))?;
        }
        for _ in 0..20 {
            let job: Job = Self::json(self.req(Method::GET, &format!("/api/v1/jobs/{id}"))).await?;
            match job.state.as_str() {
                "completed" => return Ok(()),
                "failed" | "cancelled" => {
                    return Err(ApiError::Cleanup(job.error.unwrap_or(job.state)))
                }
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
        Err(ApiError::Cleanup(format!(
            "Storage job {id} is still pending. Check its status before retrying."
        )))
    }

    pub async fn file_priority(
        &self,
        hash: &str,
        index: u32,
        priority: u8,
    ) -> Result<(), ApiError> {
        Self::check(
            self.req(Method::PATCH, &format!("/api/v1/torrents/{hash}/files"))
                .json(&serde_json::json!({"files":[{"index":index,"priority":priority}]}))
                .send()
                .await?,
        )
        .await
        .map(|_| ())
    }

    pub async fn add(
        &self,
        source: AddSource,
        save_path: &str,
        start: bool,
    ) -> Result<(), ApiError> {
        self.stage(source, save_path, start, false)
            .await
            .map(|_| ())
    }

    pub async fn stage(
        &self,
        source: AddSource,
        save_path: &str,
        start: bool,
        review: bool,
    ) -> Result<String, ApiError> {
        use reqwest::multipart::{Form, Part};
        let mut form = Form::new().text("start", (start && !review).to_string());
        if review && matches!(&source, AddSource::Magnet(_)) {
            form = form.text("metadata_only", "true");
        }
        if !save_path.trim().is_empty() {
            form = form.text("save_path", save_path.trim().to_owned());
        }
        form = match source {
            AddSource::Magnet(m) => form.text("magnet", m.trim().to_owned()),
            AddSource::File { name, bytes } => form.part(
                "torrent",
                Part::bytes(bytes)
                    .file_name(name)
                    .mime_str("application/x-bittorrent")
                    .map_err(|e| ApiError::Decode(e.to_string()))?,
            ),
        };
        #[derive(serde::Deserialize)]
        struct Receipt {
            info_hash: String,
        }
        let receipt: Receipt =
            Self::json(self.req(Method::POST, "/api/v1/torrents").multipart(form)).await?;
        if !matches!(receipt.info_hash.len(), 40 | 64)
            || !receipt.info_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ApiError::Decode("invalid torrent hash".into()));
        }
        Ok(receipt.info_hash)
    }

    /// Open the SSE delta stream, resuming from `revision` so only changes
    /// after the page we already hold are sent.
    pub async fn events(&self, revision: u64) -> Result<Response, ApiError> {
        // No overall timeout on a long-lived stream.
        let rb = self
            .req(Method::GET, "/api/v1/events")
            .query(&[
                ("last_known_revision", revision.to_string()),
                ("batch_size", "500".to_owned()),
            ])
            .header(header::ACCEPT, "text/event-stream")
            .timeout(Duration::from_secs(60 * 60 * 24));
        Self::check(rb.send().await?).await
    }
}

/// One parsed server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Incremental `text/event-stream` parser (handles chunk boundaries, CRLF,
/// comments/keep-alives and multi-line `data:`).
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: String,
    data: Vec<String>,
}

/// Upper bound for one buffered line; a misbehaving peer cannot grow memory.
const MAX_LINE: usize = 8 * 1024 * 1024;

impl SseParser {
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line);
            if line.is_empty() {
                if !self.data.is_empty() || !self.event.is_empty() {
                    out.push(SseEvent {
                        event: std::mem::take(&mut self.event),
                        data: std::mem::take(&mut self.data).join("\n"),
                    });
                }
            } else if line.starts_with(':') {
                // comment / keep-alive
            } else {
                let (field, value) = match line.split_once(':') {
                    Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                    None => (&*line, ""),
                };
                match field {
                    "event" => self.event = value.to_owned(),
                    "data" => self.data.push(value.to_owned()),
                    _ => {}
                }
            }
        }
        if self.buf.len() > MAX_LINE {
            self.buf.clear();
            self.data.clear();
            self.event.clear();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_normalization() {
        assert_eq!(normalize_base("nas:8080/"), "http://nas:8080");
        assert_eq!(
            normalize_base(" https://x.example/app// "),
            "https://x.example/app"
        );
    }

    #[test]
    fn sse_handles_split_chunks_crlf_and_keepalive() {
        let mut p = SseParser::default();
        assert!(p
            .feed(b": keep-alive\n\nevent: torrent_delta\nid: 4\nda")
            .is_empty());
        let ev = p.feed(b"ta: {\"a\":1}\r\ndata: x\r\n\r\n");
        assert_eq!(
            ev,
            vec![SseEvent {
                event: "torrent_delta".into(),
                data: "{\"a\":1}\nx".into()
            }]
        );
        let ev = p.feed(b"data: only\n\n");
        assert_eq!(ev[0].event, "");
        assert_eq!(ev[0].data, "only");
    }

    #[test]
    fn sse_caps_runaway_line() {
        let mut p = SseParser::default();
        let big = vec![b'x'; MAX_LINE + 1];
        assert!(p.feed(&big).is_empty());
        assert_eq!(p.feed(b"data: ok\n\n")[0].data, "ok");
    }

    #[test]
    fn debug_never_prints_token() {
        let c = Client::new("http://h", "supersecret").unwrap();
        assert!(!format!("{c:?}").contains("supersecret"));
    }
}
