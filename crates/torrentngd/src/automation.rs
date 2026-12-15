//! Opt-in daemon jobs. The in-process router is never bound to a socket.
//! Reserve each side effect before dispatch and don't repeat uncertain writes.
use anyhow::{bail, ensure, Context, Result};
use axum::{
    body::{to_bytes, Body},
    http::Request,
    Router,
};
use base64::Engine as _;
use jiff::{tz::TimeZone, Timestamp};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tower::ServiceExt;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    #[serde(default)]
    jobs: Vec<Job>,
    quiet: Option<Quiet>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    id: String,
    every_seconds: i64,
    task: Task,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Task {
    Watch {
        directory: PathBuf,
        save_path: PathBuf,
        category: Option<String>,
        #[serde(default)]
        start: bool,
    },
    Feed {
        url: String,
    },
    Workflow {
        rule: String,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Quiet {
    timezone: String,
    days: Vec<i8>,
    start: String,
    end: String,
    download_kib: u32,
    upload_kib: u32,
    #[serde(default)]
    when_present: Vec<PathBuf>,
}
fn minute(text: &str) -> Result<i16> {
    let (h, m) = text.split_once(':').context("use HH:MM")?;
    let (h, m) = (h.parse::<u8>()?, m.parse::<u8>()?);
    ensure!(h < 24 && m < 60, "invalid quiet hours");
    Ok(i16::from(h) * 60 + i16::from(m))
}
impl Quiet {
    fn active(&self, now: Timestamp) -> Result<bool> {
        let local = now.to_zoned(TimeZone::get(&self.timezone)?);
        let day = local.weekday().to_monday_one_offset();
        let clock = i16::from(local.hour()) * 60 + i16::from(local.minute());
        let (start, end) = (minute(&self.start)?, minute(&self.end)?);
        let (inside, day) = if start < end {
            ((start..end).contains(&clock), day)
        } else if clock < end {
            (true, if day == 1 { 7 } else { day - 1 })
        } else {
            (clock >= start, day)
        };
        if !inside || !self.days.contains(&day) {
            return Ok(false);
        }
        for p in &self.when_present {
            if !p.try_exists()? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn limits(&self) -> Value {
        json!({"speed_limits_mode":true,"download_limit":i64::from(self.download_kib)*1024,"upload_limit":i64::from(self.upload_kib)*1024})
    }
}
fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
impl Plan {
    pub(crate) fn load() -> Result<Option<Self>> {
        let Some(path) = std::env::var_os("TORRENTNG_AUTOMATION_FILE") else {
            return Ok(None);
        };
        let raw = rt_storage::read_file_no_follow_limited(Path::new(&path), 256 * 1024)?;
        // Keep feed credentials and paths out of startup errors.
        let plan: Self = serde_json::from_slice(&raw)
            .map_err(|e| anyhow::anyhow!("invalid automation settings at line {}", e.line()))?;
        plan.validate()?;
        Ok(Some(plan))
    }
    fn validate(&self) -> Result<()> {
        ensure!(self.jobs.len() <= 32, "too many automation jobs");
        let mut ids = HashSet::new();
        for j in &self.jobs {
            ensure!(
                valid_id(&j.id) && ids.insert(&j.id) && (5..=604800).contains(&j.every_seconds),
                "invalid job ID, duplicate or interval"
            );
            match &j.task {
                Task::Watch {
                    directory,
                    save_path,
                    category,
                    ..
                } => ensure!(
                    directory.is_absolute()
                        && save_path.is_absolute()
                        && category.as_ref().is_none_or(|s| s.len() <= 128),
                    "invalid watch paths or category"
                ),
                Task::Feed { url } => {
                    let parsed = url::Url::parse(url)?;
                    ensure!(
                        parsed.username().is_empty()
                            && parsed.password().is_none()
                            && parsed.host().is_some()
                            && (parsed.scheme() == "https"
                                || (parsed.scheme() == "http"
                                    && matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]")))),
                        "feed requires HTTPS or literal loopback"
                    );
                }
                Task::Workflow { rule } => ensure!(valid_id(rule), "invalid workflow ID"),
            }
        }
        if let Some(q) = &self.quiet {
            TimeZone::get(&q.timezone)?;
            ensure!(
                !q.days.is_empty()
                    && q.days.iter().all(|d| (1..=7).contains(d))
                    && minute(&q.start)? != minute(&q.end)?
                    && q.when_present.iter().all(|p| p.is_absolute()),
                "invalid quiet schedule"
            );
        }
        Ok(())
    }
    pub(crate) fn launch(
        self,
        mut state: rt_api_native::AppState,
        dir: &Path,
    ) -> Result<tokio::sync::oneshot::Sender<()>> {
        let db = ledger(dir)?;
        let token = uuid::Uuid::new_v4().simple().to_string();
        state.api_tokens = Arc::new(vec![token.clone()]);
        let egress = state.egress_policy;
        let api = Api {
            router: rt_api_native::build_router(state),
            token,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let runtime = tokio::runtime::Handle::current();
        // All directory scans and FULL-synchronous ledger writes happen on
        // this worker, never on the engine executor.
        std::thread::Builder::new()
            .name("native-jobs".into())
            .spawn(move || {
                runtime.block_on(async move {
                    let runner = Runner {
                        db,
                        api,
                        egress,
                        seen: HashMap::new(),
                    };
                    tokio::select! {biased; _=rx=>{},_=runner.run(self)=>{}}
                });
            })?;
        Ok(tx)
    }
}
struct Api {
    router: Router,
    token: String,
}
impl Api {
    async fn call(&self, method: &str, path: &str, data: Value) -> Result<Value> {
        let body = if data.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&data)?)
        };
        let req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/{path}"))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(body)?;
        let response = self.router.clone().oneshot(req).await.unwrap();
        ensure!(response.status().is_success(), "job rejected");
        let raw = to_bytes(response.into_body(), 1024 * 1024).await?;
        Ok(serde_json::from_slice(&raw)?)
    }
}
fn ledger(root: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        root.join("automation.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(3))?;
    conn.execute_batch("PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS receipts(key TEXT PRIMARY KEY, job TEXT, kind TEXT, status TEXT, stamp INTEGER);
        CREATE TABLE IF NOT EXISTS runs(job TEXT PRIMARY KEY, stamp INTEGER, status TEXT);
        CREATE TABLE IF NOT EXISTS quiet(id INTEGER PRIMARY KEY, value TEXT);")?;
    Ok(conn)
}
pub(crate) fn inspect(root: &Path, args: &[String]) -> Result<()> {
    let db = ledger(root)?;
    match args {
        [] => {
            for sql in [
                "SELECT job,status,stamp,'' FROM runs ORDER BY job",
                "SELECT job,status,stamp,key FROM receipts ORDER BY stamp DESC LIMIT 100",
            ] {
                let mut query = db.prepare(sql)?;
                let mut rows = query.query([])?;
                while let Some(r) = rows.next()? {
                    println!(
                        "{} {} {} {}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?
                    );
                }
            }
        }
        [cmd, key] if cmd == "retry" => {
            ensure!(db.execute("DELETE FROM receipts WHERE key=?1 AND kind IN ('feed','watch') AND status IN ('unconfirmed','review')",[key])?==1,"no eligible receipt");
            println!("Released for the next scheduled scan.");
        }
        _ => bail!("usage: torrentngd automation [retry RECEIPT]"),
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
struct Override {
    before: Value,
    target: Value,
    manual: bool,
}
struct Runner {
    api: Api,
    db: Connection,
    egress: rt_engine::OutboundEgressPolicy,
    seen: HashMap<String, HashMap<PathBuf, (u64, std::time::SystemTime)>>,
}
impl Runner {
    async fn quiet(&self, quiet: Option<&Quiet>, now: Timestamp) -> Result<()> {
        let saved: Option<String> = self
            .db
            .query_row("SELECT value FROM quiet WHERE id=1", [], |r| r.get(0))
            .optional()?;
        let target = match quiet {
            Some(q) if q.active(now)? => Some(q.limits()),
            _ => None,
        };
        if saved.is_none() && target.is_none() {
            return Ok(());
        }
        let current = self.api.call("GET", "transfer/limits", Value::Null).await?;
        let store = |record: &Override| -> Result<()> {
            self.db.execute(
                "INSERT OR REPLACE INTO quiet VALUES (1,?1)",
                [serde_json::to_string(record)?],
            )?;
            Ok(())
        };
        if let Some(saved) = saved {
            let mut record: Override = serde_json::from_str(&saved)?;
            if current != record.target && !record.manual {
                record.manual = true;
                store(&record)?;
            }
            if let Some(next) = target {
                if next != record.target && !record.manual {
                    record.target = next;
                    store(&record)?;
                    self.api
                        .call("PUT", "transfer/limits", record.target)
                        .await?;
                }
            } else {
                if !record.manual {
                    self.api
                        .call("PUT", "transfer/limits", record.before)
                        .await?;
                }
                self.db.execute("DELETE FROM quiet", [])?;
            }
        } else if let Some(target) = target {
            store(&Override {
                before: current,
                target: target.clone(),
                manual: false,
            })?;
            self.api.call("PUT", "transfer/limits", target).await?;
        }
        Ok(())
    }
    async fn run(mut self, plan: Plan) {
        loop {
            let now = Timestamp::now();
            if self.quiet(plan.quiet.as_ref(), now).await.is_err() {
                tracing::warn!("could not reconcile scheduled speed limits");
            }
            for job in &plan.jobs {
                if self.tick(job, now.as_second()).await.is_err() {
                    tracing::warn!(job=%job.id,"automation job needs review");
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    async fn tick(&mut self, job: &Job, now: i64) -> Result<()> {
        let due=self.db.execute("INSERT INTO runs VALUES(?1,?2,'running') ON CONFLICT(job) DO UPDATE SET stamp=?2,status='running' WHERE stamp<=?2-?3 OR stamp>?2",params![job.id,now,job.every_seconds])?;
        if due == 0 {
            return Ok(());
        }
        let result = match &job.task {
            Task::Workflow { rule } => {
                let path = format!("workflows/{rule}");
                self.apply(
                    &job.id,
                    "workflow",
                    now.to_string().as_bytes(),
                    &path,
                    json!({"dry_run":false}),
                )
                .await
                .map(|_| ())
            }
            Task::Watch {
                directory,
                save_path,
                category,
                start,
            } => {
                self.watch(&job.id, directory, save_path, category, *start)
                    .await
            }
            Task::Feed { url } => self.feed(&job.id, url).await,
        };
        self.db.execute(
            "UPDATE runs SET status=?2 WHERE job=?1",
            params![job.id, if result.is_ok() { "ok" } else { "review" }],
        )?;
        self.db.execute(
            "DELETE FROM receipts WHERE kind='workflow' AND stamp<?1 AND status='applied'",
            [now - 604800],
        )?;
        result
    }
    async fn apply(
        &self,
        job: &str,
        kind: &str,
        identity: &[u8],
        path: &str,
        body: Value,
    ) -> Result<bool> {
        let key = receipt_key(job, identity);
        let n = self.db.execute(
            "INSERT OR IGNORE INTO receipts VALUES(?1,?2,?3,'unconfirmed',?4)",
            params![key, job, kind, Timestamp::now().as_second()],
        )?;
        if n == 0 {
            return Ok(false);
        }
        let response = self.api.call("POST", path, body).await?;
        let good = response["errors_total"].as_u64().unwrap_or(0) == 0
            && (kind != "feed" || response["applied_total"].as_u64().unwrap_or(0) > 0);
        self.db.execute(
            "UPDATE receipts SET status=?2 WHERE key=?1",
            params![key, if good { "applied" } else { "review" }],
        )?;
        ensure!(good, "action needs review");
        Ok(true)
    }
    async fn watch(
        &mut self,
        id: &str,
        directory: &Path,
        dest: &Path,
        category: &Option<String>,
        start: bool,
    ) -> Result<()> {
        ensure!(
            directory.symlink_metadata()?.is_dir() && dest.symlink_metadata()?.is_dir(),
            "missing watch folder or destination"
        );
        let mut current = HashMap::new();
        for (i, entry) in directory.read_dir()?.enumerate() {
            ensure!(i < 4096, "watch folder exceeds the supported entry count");
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("torrent"))
            {
                let m = entry.metadata()?;
                if m.len() > 16 * 1024 * 1024 {
                    tracing::warn!(job=%id,"skipping oversized watch input");
                    continue;
                }
                current.insert(path, (m.len(), m.modified()?));
            }
        }
        let prior = self
            .seen
            .insert(id.into(), current.clone())
            .unwrap_or_default();
        let mut count = 0;
        let mut review = false;
        for (path, sig) in current {
            if prior.get(&path) != Some(&sig) {
                continue;
            }
            let Ok(raw) = rt_storage::read_file_no_follow_limited(&path, 16 * 1024 * 1024) else {
                review = true;
                continue;
            };
            let meta = path.symlink_metadata()?;
            if (meta.len(), meta.modified()?) != sig || !meta.is_file() {
                continue;
            }
            if self.known(id, &raw)? {
                continue;
            }
            let body = json!({"save_path":dest,"category":category,"start":start,"torrent_b64":base64::engine::general_purpose::STANDARD.encode(&raw)});
            review |= self
                .apply(id, "watch", &raw, "torrents", body)
                .await
                .is_err();
            count += 1;
            if count >= 32 {
                break;
            }
        }
        ensure!(!review, "watch action needs review");
        Ok(())
    }
    fn known(&self, id: &str, identity: &[u8]) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM receipts WHERE key=?1)",
            [receipt_key(id, identity)],
            |r| r.get(0),
        )?)
    }
    async fn feed(&self, id: &str, url: &str) -> Result<()> {
        let bytes = self
            .egress
            .fetch_torrent_url(url)
            .await
            .map_err(|_| anyhow::anyhow!("feed unavailable"))?;
        ensure!(bytes.len() <= 4 * 1024 * 1024, "oversized feed");
        let items = feed_items(std::str::from_utf8(&bytes)?)?;
        let mut review = false;
        let mut count = 0;
        for (title, link) in items {
            let Ok(magnet) = rt_metainfo::parse_magnet(&link) else {
                continue;
            };
            let hash = match (&magnet.info_hash_v1, &magnet.info_hash_v2) {
                (Some(hash), _) => hash.as_slice(),
                (_, Some(hash)) => hash.as_slice(),
                _ => continue,
            };
            if self.known(id, hash)? {
                continue;
            }
            let mut data = json!({"title":title,"link":link,"dry_run":true});
            let preview = self
                .api
                .call("POST", "rss-rules/test", data.clone())
                .await?;
            if preview["matches"].as_array().is_none_or(Vec::is_empty) {
                continue;
            }
            data["dry_run"] = json!(false);
            review |= self
                .apply(id, "feed", hash, "rss-rules/apply", data)
                .await
                .is_err();
            count += 1;
            if count >= 32 {
                break;
            }
        }
        ensure!(!review, "feed action needs review");
        Ok(())
    }
}
fn receipt_key(job: &str, identity: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(job.as_bytes());
    hash.update([0]);
    hash.update(identity);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash.finalize())
}
fn feed_items(text: &str) -> Result<Vec<(String, String)>> {
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 50000,
            ..Default::default()
        },
    )?;
    let mut entries = Vec::new();
    for item in doc
        .descendants()
        .filter(|n| matches!(n.tag_name().name(), "item" | "entry"))
        .take(512)
    {
        let mut title = "";
        let mut magnet = "";
        for child in item.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "title" => title = child.text().unwrap_or_default().trim(),
                "link" | "enclosure" | "magnetURI" => {
                    let link = child
                        .attribute("href")
                        .or_else(|| child.attribute("url"))
                        .or_else(|| child.text())
                        .unwrap_or_default()
                        .trim();
                    if link.starts_with("magnet:?") && link.len() <= 8192 {
                        magnet = link;
                    }
                }
                _ => {}
            }
        }
        if !title.is_empty() && title.len() <= 4096 && !magnet.is_empty() {
            entries.push((title.to_owned(), magnet.to_owned()));
        }
    }
    Ok(entries)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overnight_is_owned_by_the_start_day_across_dst() {
        let q:Quiet=serde_json::from_value(json!({"timezone":"America/New_York","days":[6],"start":"23:00","end":"03:30","download_kib":8,"upload_kib":1})).unwrap();
        assert!(q.active("2026-03-08T07:29:00Z".parse().unwrap()).unwrap());
        assert!(!q.active("2026-03-08T07:30:00Z".parse().unwrap()).unwrap());
        assert!(!q.active("2026-03-09T06:30:00Z".parse().unwrap()).unwrap());
    }
    #[test]
    fn xml_never_resolves_entities_and_accepts_atom() {
        assert!(feed_items(r#"<!DOCTYPE x [<!ENTITY test "text">]><x>&test;</x>"#).is_err());
        assert_eq!(feed_items(r#"<feed xmlns="https://example.invalid"><entry><title>A</title><link href="magnet:?xt=1&amp;dn=A"/></entry></feed>"#).unwrap(),vec![("A".to_owned(),"magnet:?xt=1&dn=A".to_owned())]);
    }
    #[test]
    fn reject_dynamic_routes_and_unencrypted_feeds() {
        for task in [
            json!({"kind":"workflow","rule":"../torrents"}),
            json!({"kind":"feed","url":"http://example.org"}),
        ] {
            let plan: Plan = serde_json::from_value(
                json!({"jobs":[{"id":"sample","every_seconds":10,"task":task}]}),
            )
            .unwrap();
            assert!(plan.validate().is_err());
        }
    }
}
