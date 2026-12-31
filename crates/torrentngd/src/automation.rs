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
    #[serde(default)]
    calendar: Vec<Quiet>,
    temporary: Option<Temporary>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Temporary {
    expires_at: i64,
    download_kib: u32,
    upload_kib: u32,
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
        #[serde(default)]
        save_results: bool,
        #[serde(default)]
        inbox_only: bool,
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
    on_battery: Option<bool>,
    interface_up: Option<String>,
    #[serde(default)]
    audio_playing: bool,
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
        if let Some(name) = &self.interface_up {
            let path = Path::new("/sys/class/net").join(name).join("operstate");
            if !std::fs::read_to_string(path).is_ok_and(|v| v.trim() == "up") {
                return Ok(false);
            }
        }
        if self
            .on_battery
            .is_some_and(|required| battery_state() != Some(required))
        {
            return Ok(false);
        }
        if self.audio_playing && !audio_playing() {
            return Ok(false);
        }
        Ok(true)
    }
    fn limits(&self) -> Value {
        json!({"speed_limits_mode":true,"download_limit":i64::from(self.download_kib)*1024,"upload_limit":i64::from(self.upload_kib)*1024})
    }
}
fn battery_state() -> Option<bool> {
    let mut detected = false;
    for entry in std::fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let dir = entry.path();
        if !std::fs::read_to_string(dir.join("type")).is_ok_and(|v| v.trim() == "Battery") {
            continue;
        }
        if let Ok(status) = std::fs::read_to_string(dir.join("status")) {
            match status.trim() {
                "Discharging" => return Some(true),
                "Charging" | "Full" | "Not charging" => detected = true,
                _ => {}
            }
        }
    }
    detected.then_some(false)
}
pub(crate) fn watch_playback(
    marker: Option<PathBuf>,
    audio: bool,
    devices: Option<Arc<rt_api_native::access::Grants>>,
) -> Result<()> {
    if marker.is_none() && !audio && devices.is_none() {
        return Ok(());
    }
    let active = move || {
        marker
            .as_ref()
            .is_some_and(|p| p.try_exists().unwrap_or(true))
            || (audio && audio_playing())
            || devices
                .as_ref()
                .is_some_and(|grants| grants.playback_active())
    };
    rt_storage::scheduler::set_playback_active(active());
    std::thread::Builder::new()
        .name("playback-monitor".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            rt_storage::scheduler::set_playback_active(active());
        })?;
    Ok(())
}

fn audio_playing() -> bool {
    fn children(dir: &Path, prefix: &'static str) -> impl Iterator<Item = PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(move |e| e.file_name().to_string_lossy().starts_with(prefix))
            .map(|e| e.path())
    }
    children(Path::new("/proc/asound"), "card")
        .flat_map(|p| children(&p, "pcm"))
        .filter(|p| p.to_string_lossy().ends_with('p'))
        .flat_map(|p| children(&p, "sub"))
        .any(|s| {
            std::fs::read_to_string(s.join("status"))
                .is_ok_and(|v| v.lines().any(|line| line.trim() == "state: RUNNING"))
        })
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
        Self::read(Path::new(&path)).map(Some)
    }
    fn read(path: &Path) -> Result<Self> {
        let raw = rt_storage::read_file_no_follow_limited(path, 256 * 1024)?;
        Self::parse(&raw)
    }
    pub(crate) fn parse(raw: &[u8]) -> Result<Self> {
        // Keep feed credentials and paths out of startup errors.
        let plan: Self = serde_json::from_slice(raw)
            .map_err(|e| anyhow::anyhow!("invalid automation settings at line {}", e.line()))?;
        plan.validate()?;
        Ok(plan)
    }
    fn target(&self, now: Timestamp) -> Result<Option<Value>> {
        // The tightest nonzero cap wins independently in each direction.
        let mut active = self
            .temporary
            .as_ref()
            .filter(|t| now.as_second() < t.expires_at)
            .map(|t| {
                json!({"speed_limits_mode":true,"download_limit":i64::from(t.download_kib)*1024,
                            "upload_limit":i64::from(t.upload_kib)*1024})
            });
        for q in self.quiet.iter().chain(&self.calendar) {
            if !q.active(now)? {
                continue;
            }
            let limits = q.limits();
            if let Some(ref mut merged) = active {
                for field in ["download_limit", "upload_limit"] {
                    let old = merged[field].as_i64().unwrap_or_default();
                    let new = limits[field].as_i64().unwrap_or_default();
                    if old == 0 || (new > 0 && new < old) {
                        merged[field] = json!(new);
                    }
                }
            } else {
                active = Some(limits)
            }
        }
        Ok(active)
    }
    fn validate(&self) -> Result<()> {
        if let Some(t) = &self.temporary {
            ensure!(
                t.expires_at > 0 && (t.upload_kib > 0 || t.download_kib > 0),
                "invalid temporary limit"
            );
            Timestamp::from_second(t.expires_at)?;
        }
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
                Task::Feed {
                    url,
                    save_results,
                    inbox_only,
                } => {
                    ensure!(
                        !*inbox_only || *save_results,
                        "inbox-only feeds need saved results"
                    );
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
        ensure!(self.calendar.len() <= 32, "too many calendar windows");
        for q in self.quiet.iter().chain(&self.calendar) {
            ensure!(
                q.interface_up.as_deref().is_none_or(valid_id),
                "invalid interface"
            );
            ensure!(
                cfg!(target_os = "linux")
                    || (q.interface_up.is_none() && q.on_battery.is_none() && !q.audio_playing),
                "hardware conditions require Linux"
            );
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
    fn workflow_ids(&self) -> Vec<String> {
        self.jobs
            .iter()
            .filter_map(|j| match &j.task {
                Task::Workflow { rule } => Some(rule.clone()),
                _ => None,
            })
            .collect()
    }
    pub(crate) fn launch(
        self,
        mut state: rt_api_native::AppState,
        dir: &Path,
    ) -> Result<tokio::sync::oneshot::Sender<()>> {
        let db = ledger(dir)?;
        let submission = dir.join(".automation-submit.lock");
        let token = uuid::Uuid::new_v4().simple().to_string();
        state.api_tokens = Arc::new(vec![token.clone()]);
        let egress = state.egress_policy;
        let api = Api {
            router: rt_api_native::build_router(state),
            token,
            workflow_ids: self.workflow_ids(),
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
                        submission,
                        seen: HashMap::new(),
                        processed: HashMap::new(),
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
    workflow_ids: Vec<String>,
}
impl Api {
    async fn call(&self, method: &str, path: &str, data: Value) -> Result<Value> {
        self.dispatch(method, path, data, None).await
    }
    async fn dispatch(
        &self,
        method: &str,
        path: &str,
        data: Value,
        origin: Option<rt_api_native::handlers::AutomationOrigin>,
    ) -> Result<Value> {
        let body = if data.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&data)?)
        };
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/{path}"))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(body)?;
        if let Some(context) = origin {
            req.extensions_mut().insert(context);
        }
        let response = self.router.clone().oneshot(req).await.unwrap();
        ensure!(response.status().is_success(), "job rejected");
        // Successful control writes (including speed limits) return 204.
        // Treating that as a JSON error left a stale override in the ledger
        // and could suppress the very next timer as a manual change.
        if response.status() == axum::http::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let raw = to_bytes(response.into_body(), 1024 * 1024).await?;
        Ok(serde_json::from_slice(&raw)?)
    }
}
pub(crate) fn ledger(root: &Path) -> Result<Connection> {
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
        CREATE TABLE IF NOT EXISTS quiet(id INTEGER PRIMARY KEY, value TEXT);
        CREATE TABLE IF NOT EXISTS feed_results(key TEXT PRIMARY KEY, job TEXT, stamp INTEGER, title TEXT, hash TEXT);
        CREATE TABLE IF NOT EXISTS actions(receipt TEXT, subject TEXT, outcome TEXT, PRIMARY KEY(receipt,subject,outcome));
        CREATE INDEX IF NOT EXISTS feed_age ON feed_results(stamp);
        CREATE INDEX IF NOT EXISTS receipts_age ON receipts(kind,status,stamp);
        CREATE TRIGGER IF NOT EXISTS clear_receipt_actions AFTER DELETE ON receipts BEGIN
          DELETE FROM actions WHERE receipt=old.key;
        END;")?;
    prune_inbox(&conn, Timestamp::now().as_second())?;
    Ok(conn)
}

// Keep receipts independent. Expiry must never enable another submission.
fn prune_inbox(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "DELETE FROM feed_results WHERE stamp <= ?1 OR rowid IN (
           SELECT rowid FROM feed_results ORDER BY stamp DESC, rowid DESC LIMIT -1 OFFSET 5000
        )",
        [now - 30 * 86400],
    )?;
    Ok(())
}

// A rowid cursor keeps a new scan from shifting the next page. The inbox is
// bounded, so match Unicode titles in Rust instead of SQLite's ASCII lower().
pub(crate) fn inbox_page(db: &Connection, query: &str, before: i64) -> Result<Vec<Value>> {
    ensure!(query.len() <= 4096 && before > 0, "invalid inbox search");
    let needle = query.trim().to_lowercase();
    let mut stmt = db.prepare(
        "SELECT f.job,f.stamp,f.title,f.hash,coalesce(r.status,'saved'),f.key,f.rowid
         FROM feed_results f LEFT JOIN receipts r ON r.key=f.key
         WHERE f.rowid < ?1 ORDER BY f.rowid DESC",
    )?;
    let mut rows = stmt.query([before])?;
    let mut page: Vec<Value> = Vec::new();
    let mut cursor = 0_i64;
    while let Some(row) = rows.next()? {
        let title: String = row.get(2)?;
        if !needle.is_empty() && !title.to_lowercase().contains(&needle) {
            continue;
        }
        if page.len() == 200 {
            page[199]["next_before"] = json!(cursor);
            break;
        }
        cursor = row.get(6)?;
        page.push(json!({
            "job": row.get::<_,String>(0)?, "timestamp": row.get::<_,i64>(1)?,
            "title": title, "hash": row.get::<_,String>(3)?,
            "status": row.get::<_,String>(4)?, "receipt": row.get::<_,String>(5)?
        }));
    }
    Ok(page)
}
pub(crate) fn inspect(root: &Path, args: &[String]) -> Result<()> {
    if let [cmd, path] = args {
        if cmd == "validate" {
            let plan = Plan::read(Path::new(path))?;
            println!(
                "{} jobs, {} windows",
                plan.jobs.len(),
                plan.calendar.len()
                    + usize::from(plan.quiet.is_some())
                    + usize::from(plan.temporary.is_some())
            );
            return Ok(());
        }
    }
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
        [cmd] if cmd == "review" => {
            let mut stmt=db.prepare("SELECT key,job,kind,status,stamp FROM receipts WHERE status IN ('unconfirmed','review') ORDER BY stamp DESC LIMIT 200")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                println!(
                    "{}",
                    json!({"receipt":r.get::<_,String>(0)?,"job":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?,"timestamp":r.get::<_,i64>(4)?})
                );
            }
        }
        [cmd, search @ ..]
            if (cmd == "inbox" && search.len() <= 2)
                || (cmd == "inbox-stdin" && search.len() <= 1) =>
        {
            let (query, cursor) = if cmd == "inbox-stdin" {
                use std::io::Read;
                let mut input = String::new();
                std::io::stdin().take(4097).read_to_string(&mut input)?;
                (input, search.first())
            } else {
                (search.first().cloned().unwrap_or_default(), search.get(1))
            };
            let before = cursor
                .map(|s| s.parse::<i64>())
                .transpose()?
                .unwrap_or(i64::MAX);
            for row in inbox_page(&db, &query, before)? {
                println!("{row}");
            }
        }
        [cmd, key] if cmd == "actions" => {
            let mut stmt = db.prepare(
                "SELECT subject,outcome FROM actions WHERE receipt=?1 ORDER BY subject LIMIT 1000",
            )?;
            let mut rows = stmt.query([key])?;
            while let Some(row) = rows.next()? {
                println!("{} {}", row.get::<_, String>(0)?, row.get::<_, String>(1)?);
            }
        }
        [cmd, key] if cmd == "retry" => {
            let _idle = rt_storage::acquire_lease(&root.join(".automation-submit.lock"))
                .context("automation submission in progress")?;
            ensure!(db.execute("DELETE FROM receipts WHERE key=?1 AND kind IN ('feed','watch') AND status IN ('unconfirmed','review')",[key])?==1,"no eligible receipt");
            println!("Released for the next scheduled scan.");
        }
        _ => {
            bail!(
                "usage: torrentngd automation [inbox [QUERY [BEFORE]] | inbox-stdin [BEFORE] | review | actions RECEIPT | retry RECEIPT]"
            )
        }
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
struct Override {
    before: Value,
    target: Value,
    manual: bool,
}
#[derive(Copy, Clone, Eq, PartialEq)]
struct WatchSignature {
    len: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
fn watch_signature(m: &std::fs::Metadata) -> std::io::Result<WatchSignature> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(WatchSignature {
        len: m.len(),
        modified: m.modified()?,
        #[cfg(unix)]
        identity: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
    })
}
struct Runner {
    api: Api,
    submission: PathBuf,
    db: Connection,
    egress: rt_engine::OutboundEgressPolicy,
    seen: HashMap<String, HashMap<PathBuf, WatchSignature>>,
    processed: HashMap<String, HashMap<PathBuf, WatchSignature>>,
}
impl Runner {
    async fn quiet(&self, plan: &Plan, now: Timestamp) -> Result<()> {
        let saved: Option<String> = self
            .db
            .query_row("SELECT value FROM quiet WHERE id=1", [], |r| r.get(0))
            .optional()?;
        let target = plan.target(now)?;
        if saved.is_none() && target.is_none() {
            return Ok(());
        }
        // Derived ceiling fields are not operator edits or writable settings.
        let writable = |value: &mut Value| {
            if let Some(map) = value.as_object_mut() {
                map.remove("effective_download_limit");
                map.remove("effective_upload_limit");
            }
        };
        let mut current = self.api.call("GET", "transfer/limits", Value::Null).await?;
        writable(&mut current);
        let store = |record: &Override| -> Result<()> {
            self.db.execute(
                "INSERT OR REPLACE INTO quiet VALUES (1,?1)",
                [serde_json::to_string(record)?],
            )?;
            Ok(())
        };
        if let Some(saved) = saved {
            let mut record: Override = serde_json::from_str(&saved)?;
            writable(&mut record.before);
            writable(&mut record.target);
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
    fn reload(
        &mut self,
        path: &Path,
        plan: &mut Plan,
        digest: &mut Option<[u8; 32]>,
    ) -> Result<()> {
        let bytes = rt_storage::read_file_no_follow_limited(path, 256 * 1024)?;
        let fingerprint: [u8; 32] = Sha256::digest(&bytes).into();
        if *digest == Some(fingerprint) {
            return Ok(());
        }
        let next = Plan::parse(&bytes)?;
        self.api.workflow_ids = next.workflow_ids();
        // Never carry a watch-folder stability observation to a new plan.
        self.seen.clear();
        self.processed.clear();
        *plan = next;
        *digest = Some(fingerprint);
        Ok(())
    }
    async fn run(mut self, mut plan: Plan) {
        let source = std::env::var_os("TORRENTNG_AUTOMATION_FILE")
            .map(PathBuf::from)
            .filter(|_| std::env::var("TORRENTNG_AUTOMATION_RELOAD").as_deref() == Ok("1"));
        let mut digest = None;
        let mut invalid = false;
        let mut next_prune = std::time::Instant::now() + Duration::from_secs(3600);
        loop {
            if let Some(path) = &source {
                let error = self.reload(path, &mut plan, &mut digest).is_err();
                if error && !invalid {
                    self.seen.clear();
                    self.processed.clear();
                    tracing::warn!(
                        "automation reload refused, jobs suspended until a valid file returns"
                    );
                } else if !error && invalid {
                    tracing::info!("automation plan valid, jobs resumed");
                }
                invalid = error;
            }
            let now = Timestamp::now();
            if std::time::Instant::now() >= next_prune {
                let delay = if prune_inbox(&self.db, now.as_second()).is_err() {
                    tracing::warn!("could not expire old feed results");
                    60
                } else {
                    3600
                };
                next_prune = std::time::Instant::now() + Duration::from_secs(delay);
            }
            if self.quiet(&plan, now).await.is_err() {
                tracing::warn!("could not reconcile scheduled speed limits");
            }
            // Keep the last valid rate policy including expiration, but
            // never submit work using a deleted or invalid plan.
            if invalid {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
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
            Task::Feed {
                url,
                save_results,
                inbox_only,
            } => self.feed(&job.id, url, *save_results, *inbox_only).await,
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
        // A simultaneous recovery request must never release a live submission.
        let _submitting = rt_storage::acquire_lease(&self.submission)?;
        let key = receipt_key(job, identity);
        let n = self.db.execute(
            "INSERT OR IGNORE INTO receipts VALUES(?1,?2,?3,'unconfirmed',?4)",
            params![key, job, kind, Timestamp::now().as_second()],
        )?;
        if n == 0 {
            return Ok(false);
        }
        let origin = (kind == "workflow").then(|| rt_api_native::handlers::AutomationOrigin {
            job: job.into(),
            receipt: key.clone(),
            scheduled: self.api.workflow_ids.clone(),
        });
        let response = match self.api.dispatch("POST", path, body, origin).await {
            Ok(v) => v,
            Err(e) => {
                if kind == "workflow" {
                    self.db
                        .execute("UPDATE receipts SET status='review' WHERE key=?1", [&key])?;
                }
                return Err(e);
            }
        };
        let tx = self.db.unchecked_transaction()?;
        for field in ["applied", "pending_jobs", "matched"] {
            for subject in response[field]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| valid_id(s))
            {
                tx.execute(
                    "INSERT OR IGNORE INTO actions VALUES(?1,?2,?3)",
                    params![key, subject, field],
                )?;
            }
        }
        let good = response["errors_total"].as_u64().unwrap_or(0) == 0
            && (kind != "feed" || response["applied_total"].as_u64().unwrap_or(0) > 0);
        tx.execute(
            "UPDATE receipts SET status=?2 WHERE key=?1",
            params![key, if good { "applied" } else { "review" }],
        )?;
        tx.commit()?;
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
            ensure!(i < 65536, "watch folder contains at least {} entries, maximum 65536. Archive processed inputs", i+1);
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
                current.insert(path, watch_signature(&m)?);
            }
        }
        self.processed
            .entry(id.into())
            .or_default()
            .retain(|path, sig| current.get(path) == Some(sig));
        let prior = self
            .seen
            .insert(id.into(), current.clone())
            .unwrap_or_default();
        let mut count = 0;
        let mut review = false;
        for (path, sig) in current {
            if prior.get(&path) != Some(&sig)
                || self.processed.get(id).and_then(|known| known.get(&path)) == Some(&sig)
            {
                continue;
            }
            let Ok(raw) = rt_storage::read_file_no_follow_limited(&path, 16 * 1024 * 1024) else {
                review = true;
                continue;
            };
            let meta = path.symlink_metadata()?;
            if watch_signature(&meta)? != sig || !meta.is_file() {
                continue;
            }
            if self.known(id, &raw)? {
                // Cache only durable successes. Reviewed and unconfirmed
                // actions can be explicitly released by the operator.
                #[cfg(unix)]
                if self
                    .db
                    .query_row(
                        "SELECT status='applied' FROM receipts WHERE key=?1",
                        [receipt_key(id, &raw)],
                        |r| r.get::<_, bool>(0),
                    )
                    .optional()?
                    .unwrap_or(false)
                {
                    self.processed
                        .entry(id.into())
                        .or_default()
                        .insert(path, sig);
                }
                continue;
            }
            let body = json!({"save_path":dest,"category":category,"start":start,"torrent_b64":base64::engine::general_purpose::STANDARD.encode(&raw)});
            match self.apply(id, "watch", &raw, "torrents", body).await {
                Ok(true) => {
                    #[cfg(unix)]
                    self.processed
                        .entry(id.into())
                        .or_default()
                        .insert(path, sig);
                }
                Ok(false) => (),
                Err(_) => review = true,
            }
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
    async fn feed(&self, id: &str, url: &str, save_results: bool, inbox_only: bool) -> Result<()> {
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
            if save_results {
                // Retain neither magnet URLs nor source URLs. Keep the first sighting.
                let safe = title
                    .split_whitespace()
                    .filter(|v| !v.contains("://") && !v.contains('?') && !v.contains('='))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect::<String>();
                let hex = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
                self.db.execute(
                    "INSERT OR IGNORE INTO feed_results VALUES(?1,?2,?3,?4,?5)",
                    params![
                        receipt_key(id, hash),
                        id,
                        Timestamp::now().as_second(),
                        safe,
                        hex
                    ],
                )?;
            }
            if inbox_only || self.known(id, hash)? {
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
        if save_results {
            prune_inbox(&self.db, Timestamp::now().as_second())?;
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
    fn temporary_cap_expires_on_the_boundary_and_combines_with_calendar() {
        let now: Timestamp = "2026-03-09T06:00:00Z".parse().unwrap();
        let plan: Plan=serde_json::from_value(json!({
            "temporary":{"expires_at":now.as_second()+1,"download_kib":16,"upload_kib":40},
            "calendar":[{"timezone":"UTC","days":[1],"start":"05:00","end":"08:00","download_kib":0,"upload_kib":20}]
        })).unwrap();
        plan.validate().unwrap();
        let active = plan.target(now).unwrap().unwrap();
        assert_eq!(active["download_limit"], 16384);
        assert_eq!(active["upload_limit"], 20480);
        let end = plan
            .target(Timestamp::from_second(now.as_second() + 1).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(end["download_limit"], 0);
        assert_eq!(end["upload_limit"], 20480);
        assert!(
            Plan::parse(br#"{"temporary":{"expires_at":0,"upload_kib":0,"download_kib":0}}"#)
                .is_err()
        );
    }
    #[test]
    fn calendar_combines_limits_and_rejects_invalid_conditions() {
        let first = json!({"timezone":"UTC","days":[1],"start":"05:00","end":"08:00","download_kib":0,"upload_kib":30});
        let mut second = first.clone();
        second["download_kib"] = json!(10);
        second["upload_kib"] = json!(80);
        let mut plan: Plan =
            serde_json::from_value(json!({"quiet":first,"calendar":[second]})).unwrap();
        plan.validate().unwrap();
        let limits = plan
            .target("2026-03-09T06:00:00Z".parse().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(limits["upload_limit"], 30720);
        assert_eq!(limits["download_limit"], 10240);
        assert!(plan
            .target("2026-03-09T08:00:00Z".parse().unwrap())
            .unwrap()
            .is_none());
        plan.calendar[0].interface_up = Some("../net".into());
        assert!(plan.validate().is_err());
    }
    #[test]
    fn overnight_is_owned_by_the_start_day_across_dst() {
        let q:Quiet=serde_json::from_value(json!({"timezone":"America/New_York","days":[6],"start":"23:00","end":"03:30","download_kib":8,"upload_kib":1})).unwrap();
        assert!(q.active("2026-03-08T07:29:00Z".parse().unwrap()).unwrap());
        assert!(!q.active("2026-03-08T07:30:00Z".parse().unwrap()).unwrap());
        assert!(!q.active("2026-03-09T06:30:00Z".parse().unwrap()).unwrap());
    }
    #[test]
    fn inbox_retention_paging_and_unicode_search_preserve_receipts() {
        let root = tempfile::tempdir().unwrap();
        let db = ledger(root.path()).unwrap();
        let now = Timestamp::now().as_second();
        db.execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < 5201)
            INSERT INTO feed_results SELECT x,'one',?1,'Été ' || x,x FROM n",
            [now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO receipts VALUES('5201','one','feed','ok',?1)",
            [now],
        )
        .unwrap();
        prune_inbox(&db, now).unwrap();
        let first = inbox_page(&db, "été", i64::MAX).unwrap();
        assert_eq!(first.len(), 200);
        assert_eq!(first[0]["status"], "ok");
        assert_eq!(first[0]["title"], "Été 5201");
        db.execute(
            "INSERT INTO feed_results VALUES('new','two',?1,'Été waiting','new')",
            [now],
        )
        .unwrap();
        let mut last = first;
        let mut ids = HashSet::new();
        loop {
            for item in &last {
                assert!(ids.insert(item["receipt"].as_str().unwrap().to_string()));
            }
            let Some(next) = last.last().unwrap()["next_before"].as_i64() else {
                break;
            };
            last = inbox_page(&db, "ÉTÉ", next).unwrap();
        }
        assert_eq!(ids.len(), 5000);
        assert!(ids.contains("202") && !ids.contains("201") && !ids.contains("new"));
        assert!(inbox_page(&db, "", 0).is_err());
        assert!(inbox_page(&db, &"x".repeat(4097), i64::MAX).is_err());
        db.execute("UPDATE feed_results SET stamp=?1", [now - 30 * 86400])
            .unwrap();
        drop(db);
        // Reopening with all feeds disabled must still discard expired titles.
        let db = ledger(root.path()).unwrap();
        assert!(inbox_page(&db, "", i64::MAX).unwrap().is_empty());
        assert_eq!(
            db.query_row("SELECT count(*) FROM receipts", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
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
