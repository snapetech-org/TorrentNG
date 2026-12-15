//! Background controller: one task that owns the network conversation.
//!
//! The UI thread never blocks on HTTP. It sends [`Command`]s in and drains
//! [`Event`]s out; every outgoing event wakes the UI with a repaint request,
//! and nothing runs while the window is minimized.
//!
//! Update strategy (no full-refresh polling loops):
//! * page fetch -> its `snapshot` is the registry revision;
//! * SSE `/events?last_known_revision=<that revision>` delivers only deltas;
//! * in-window deltas patch rows in place; membership changes trigger one
//!   debounced page refetch;
//! * `/torrents/live` supplies rates for the visible rows only;
//! * if SSE is unavailable the controller falls back to a slow page refetch.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;

use eframe::egui;
use futures_util::StreamExt;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio::time::{interval, sleep_until, Instant, MissedTickBehavior};

use crate::api::{AddSource, ApiError, Client, SseParser};
use crate::model::{Delta, Facets, LiveRow, TorrentDetail, TorrentSummary, TransferInfo, ViewSpec};

const TICK: Duration = Duration::from_secs(2);
const FACET_EVERY_TICKS: u32 = 5;
/// The daemon may serve a list snapshot up to 750 ms old, so a refetch right
/// after a change can miss it. Follow-up refetches wait past that window.
const SNAPSHOT_STALE_MAX: Duration = Duration::from_millis(900);
/// Debounce for membership-changing deltas (removals).
const REFETCH_FAST: Duration = SNAPSHOT_STALE_MAX;
/// Debounce for "something outside/inside the window changed".
const REFETCH_SLOW: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Command {
    /// (Re)define the window of rows the table wants.
    Window {
        epoch: u64,
        spec: ViewSpec,
        offset: usize,
        limit: usize,
    },
    /// Hashes currently on screen; their rates are polled.
    Visible(Vec<String>),
    /// `false` while the window is minimized.
    Active(bool),
    Action {
        hashes: Vec<String>,
        action: &'static str,
    },
    Rotate(
        Box<crate::rotation::Request>,
        Sender<Result<crate::rotation::Reply, &'static str>>,
    ),
    OpenEditor(String),
    ApplyEdit(Box<crate::editor::Editor>),
    Diagnose(String),
    History,
    Alerts(Option<crate::locale::Language>),
    ReadRates,
    SetRates(crate::api::Rates),
    Order(Vec<String>, &'static str),
    Stage(AddSource, String, bool, usize),
    Job(String),
    Review(String),
    ApplySelection(String, Vec<crate::model::FileInfo>, bool),
    FilePriority {
        hash: String,
        index: u32,
        priority: u8,
    },
    PreviewRemoval(Vec<String>),
    Remove {
        hashes: Vec<String>,
        delete_files: bool,
    },
    Add {
        source: AddSource,
        save_path: String,
        start: bool,
    },
    Detail(String),
    Refresh,
    Shutdown,
}

#[derive(Debug)]
pub enum Event {
    Connected,
    /// Server unreachable; the controller keeps retrying.
    Offline(String),
    /// The token was rejected; the controller stops until reconfigured.
    AuthFailed,
    CatalogueDenied,
    Page {
        epoch: u64,
        offset: usize,
        total: usize,
        revision: u64,
        rows: Vec<TorrentSummary>,
    },
    Patch(Vec<TorrentSummary>),
    Live(Vec<LiveRow>),
    Transfer(TransferInfo),
    Facets(Facets),
    Detail(Box<TorrentDetail>),
    ScopedFiles(String, Result<Vec<crate::model::FileInfo>, String>),
    Rates(crate::api::Rates),
    EditReady(Box<crate::editor::Editor>),
    Diagnosis(String, Result<Box<crate::api::Advice>, String>),
    RemovalChecked(Vec<String>, Option<crate::api::Impact>),
    History(Vec<crate::history::Transition>),
    Completed,
    FolderPicked(String),
    ReviewStarted(String, bool, usize),
    Reviewed(String),
    JobStatus(String, String),
    ReviewFiles(String, Vec<crate::model::FileInfo>),
    Notice(String),
    // Not produced by the controller: results of UI-spawned async work that
    // share its channel so the UI has a single place to drain.
    EngineReady {
        url: String,
        token: String,
    },
    EngineFailed(String),
    FilePicked((String, Vec<u8>)),
    OpenInputs(Vec<String>),
}

/// Event sink that wakes the UI.
#[derive(Clone)]
pub struct Out {
    tx: Sender<Event>,
    ctx: egui::Context,
}

impl Out {
    pub fn new(tx: Sender<Event>, ctx: egui::Context) -> Self {
        Self { tx, ctx }
    }

    pub fn send(&self, ev: Event) {
        if self.tx.send(ev).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

enum SseMsg {
    Up,
    Down,
    Delta(Delta),
}

fn spawn_sse(client: Client, revision: u64, tx: UnboundedSender<SseMsg>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut rev = revision;
        let mut backoff = Duration::from_secs(1);
        loop {
            match client.events(rev).await {
                Ok(resp) => {
                    let _ = tx.send(SseMsg::Up);
                    let mut parser = SseParser::default();
                    let mut stream = resp.bytes_stream();
                    while let Some(chunk) = stream.next().await {
                        let Ok(bytes) = chunk else { break };
                        for ev in parser.feed(&bytes) {
                            if ev.event != "torrent_delta" {
                                continue;
                            }
                            if let Ok(d) = serde_json::from_str::<Delta>(&ev.data) {
                                rev = rev.max(d.cursor);
                                backoff = Duration::from_secs(1);
                                if tx.send(SseMsg::Delta(d)).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                Err(ApiError::Unauthorized | ApiError::Forbidden) => {
                    let _ = tx.send(SseMsg::Down);
                    return;
                }
                Err(_) => {}
            }
            if tx.send(SseMsg::Down).is_err() {
                return;
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(30));
        }
    })
}

#[derive(Clone)]
struct Window {
    epoch: u64,
    spec: ViewSpec,
    offset: usize,
    limit: usize,
}

/// Last value pushed to the UI for each stream. Unchanged data is not resent:
/// every event wakes the UI for a repaint, so an idle library must be silent.
#[derive(Default)]
struct Seen {
    transfer: Option<TransferInfo>,
    live: Vec<LiveRow>,
    facets: Option<Facets>,
    page: Option<(u64, usize, usize, Vec<TorrentSummary>)>,
}

struct Controller {
    client: Client,
    out: Out,
    window: Option<Window>,
    /// Last known summary of each row in the window, so deltas that change
    /// nothing visible are dropped instead of waking the UI.
    window_rows: HashMap<String, TorrentSummary>,
    visible: Vec<String>,
    online: bool,
    active: bool,
    dead: bool,
    sse: Option<JoinHandle<()>>,
    sse_rx: Option<UnboundedReceiver<SseMsg>>,
    sse_up: bool,
    refetch_at: Option<Instant>,
    alerts: Option<crate::locale::Language>,
    cursor: Option<i64>,
    ticks: u32,
    seen: Seen,
}

impl Controller {
    fn scoped(&self) -> bool {
        self.seen
            .transfer
            .as_ref()
            .is_some_and(|t| !t.access.full())
    }

    fn request_refetch(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.refetch_at = Some(self.refetch_at.map_or(at, |cur| cur.min(at)));
    }

    fn handle_err(&mut self, e: ApiError) {
        match e {
            ApiError::Unauthorized => {
                self.dead = true;
                self.out.send(Event::AuthFailed);
            }
            ApiError::Network(m) => {
                if self.online {
                    self.online = false;
                    self.out.send(Event::Offline(m));
                }
            }
            ApiError::Http { status: 410, .. } => self.request_refetch(Duration::ZERO),
            other => self.out.send(Event::Notice(other.to_string())),
        }
    }

    async fn go_online(&mut self) {
        self.online = true;
        self.out.send(Event::Connected);
        self.fetch_page().await;
        self.fetch_side().await;
    }

    /// Always deliver a page (the UI is waiting for the answer).
    async fn fetch_page(&mut self) {
        self.fetch_page_inner(true).await;
    }

    /// Periodic/debounced refresh: deliver only if something changed.
    async fn fetch_page_if_changed(&mut self) {
        self.fetch_page_inner(false).await;
    }

    async fn fetch_page_inner(&mut self, force: bool) {
        self.refetch_at = None;
        let Some(w) = self.window.clone() else { return };
        match self.client.list(&w.spec, w.offset, w.limit, None).await {
            Ok(r) => {
                self.window_rows = r
                    .torrents
                    .iter()
                    .map(|t| (t.info_hash.clone(), t.clone()))
                    .collect();
                if self.sse.is_none() && !self.scoped() {
                    let (tx, rx) = unbounded_channel();
                    self.sse = Some(spawn_sse(self.client.clone(), r.snapshot, tx));
                    self.sse_rx = Some(rx);
                }
                let key = (w.epoch, w.offset, r.total);
                let unchanged = self
                    .seen
                    .page
                    .as_ref()
                    .is_some_and(|(e, o, t, rows)| (*e, *o, *t) == key && *rows == r.torrents);
                if force || !unchanged {
                    self.seen.page = Some((key.0, key.1, key.2, r.torrents.clone()));
                    self.out.send(Event::Page {
                        epoch: w.epoch,
                        offset: w.offset,
                        total: r.total,
                        revision: r.snapshot,
                        rows: r.torrents,
                    });
                }
            }
            Err(e) => self.handle_err(e),
        }
    }

    async fn fetch_side(&mut self) {
        match self.client.transfer_info().await {
            Ok(t) => self.send_transfer(t),
            Err(e) => return self.handle_err(e),
        }
        match self.client.facets().await {
            Ok(f) => self.send_facets(f),
            Err(e) => self.handle_err(e),
        }
    }

    fn send_transfer(&mut self, mut t: TransferInfo) {
        // Never elevate a restricted session when a proxy strips a header.
        if t.access.full() {
            if let Some(previous) = &self.seen.transfer {
                t.access = previous.access;
            }
        }
        if self.seen.transfer.as_ref() != Some(&t) {
            self.seen.transfer = Some(t.clone());
            self.out.send(Event::Transfer(t));
        }
    }

    fn send_facets(&mut self, f: Facets) {
        if self.seen.facets.as_ref() != Some(&f) {
            self.seen.facets = Some(f.clone());
            self.out.send(Event::Facets(f));
        }
    }

    async fn fetch_live(&mut self) {
        if self.visible.is_empty() {
            return;
        }
        match self.client.live(&self.visible).await {
            Ok(rows) => {
                if rows != self.seen.live {
                    self.seen.live = rows.clone();
                    self.out.send(Event::Live(rows));
                }
            }
            Err(e) => self.handle_err(e),
        }
    }

    fn on_delta(&mut self, d: Delta) {
        if !self.active {
            return;
        }
        if d.snapshot {
            // Cursor expired and the server is resyncing: do not ingest the
            // chunked snapshot, just reload our window once.
            self.request_refetch(REFETCH_FAST);
            return;
        }
        if !d.removed.is_empty() {
            self.request_refetch(REFETCH_FAST);
        }
        if d.torrents.is_empty() {
            return;
        }
        let spec_sensitive = self.window.as_ref().is_some_and(|w| {
            !w.spec.status.is_empty()
                || matches!(
                    w.spec.sort,
                    crate::model::SortKey::Progress | crate::model::SortKey::Ratio
                )
        });
        let mut changed = Vec::new();
        let mut outside = false;
        for t in d.torrents {
            match self.window_rows.get_mut(&t.info_hash) {
                Some(known) if *known == t => {}
                Some(known) => {
                    *known = t.clone();
                    changed.push(t);
                }
                None => outside = true,
            }
        }
        if outside || (!changed.is_empty() && spec_sensitive) {
            self.request_refetch(REFETCH_SLOW);
        }
        if !changed.is_empty() {
            self.out.send(Event::Patch(changed));
        }
    }

    async fn on_command(&mut self, cmd: Command) -> bool {
        match cmd {
            Command::Window {
                epoch,
                spec,
                offset,
                limit,
            } => {
                self.window = Some(Window {
                    epoch,
                    spec,
                    offset,
                    limit,
                });
                if self.online {
                    self.fetch_page().await;
                }
            }
            Command::Visible(h) => {
                self.visible = h;
                if self.online && self.active {
                    self.fetch_live().await;
                }
            }
            Command::Active(a) => {
                self.active = a;
                if a && self.online {
                    self.fetch_page().await;
                    self.fetch_live().await;
                    self.fetch_side().await;
                }
            }
            Command::Action { hashes, action } => {
                let mut failed = 0;
                for h in &hashes {
                    if let Err(e) = self.client.action(h, action).await {
                        if matches!(e, ApiError::Unauthorized) {
                            return self.finish_err(e);
                        }
                        failed += 1;
                    }
                }
                if failed > 0 {
                    self.out.send(Event::Notice(format!(
                        "{action}: {failed} of {} failed",
                        hashes.len()
                    )));
                }
                self.after_mutation().await;
            }
            Command::Rotate(request, reply) => {
                let _ = reply.send(request.send(&self.client).await);
                self.out.ctx.request_repaint();
                if request.applying() {
                    self.after_mutation().await;
                }
            }
            Command::OpenEditor(hash) => match self.client.editor(&hash).await {
                Ok(editor) => self.out.send(Event::EditReady(Box::new(editor))),
                Err(e) => self
                    .out
                    .send(Event::Notice(format!("Cannot read editing options: {e}"))),
            },
            Command::ApplyEdit(edit) => {
                self.out
                    .send(Event::Notice(match self.client.apply_edit(&edit).await {
                        Ok(()) => "Change saved.".to_owned(),
                        Err(e) => format!("Could not confirm the change. {e}"),
                    }));
                self.after_mutation().await;
            }
            Command::Diagnose(hash) => {
                let report = self
                    .client
                    .diagnosis(&hash)
                    .await
                    .map(Box::new)
                    .map_err(|e| format!("Cannot read diagnostics: {e}"));
                self.out.send(Event::Diagnosis(hash, report));
            }
            Command::ReadRates => match self.client.rates().await {
                Ok(rates) => self.out.send(Event::Rates(rates)),
                Err(e) => self
                    .out
                    .send(Event::Notice(format!("Cannot read speed limits: {e}"))),
            },
            Command::SetRates(rates) => {
                let result = self.client.set_rates(rates).await;
                self.out.send(Event::Notice(match result {
                    Ok(()) => "Speed limits confirmed by the engine".into(),
                    Err(e) => format!("Speed limits not confirmed: {e}"),
                }));
                self.fetch_side().await;
            }
            Command::Order(hashes, direction) => {
                self.out.send(Event::Notice(
                    match self.client.order(&hashes, direction).await {
                        Ok(()) => "Queue order saved. Active transfers keep running.".into(),
                        Err(e) => format!("Queue order failed: {e}"),
                    },
                ));
            }
            Command::Job(id) => {
                let result = self.client.storage_status(&id).await.unwrap_or_else(|_| {
                    "Status unavailable. Check the server before retrying.".to_owned()
                });
                self.out.send(Event::JobStatus(id, result));
            }
            Command::Stage(source, path, start, ordinal) => {
                match self.client.stage(source, &path, false, true).await {
                    Ok(hash) => {
                        if let Some(j) = &self.client.journal {
                            if j.update(|s| s.stage(&hash)).is_err() {
                                self.out.send(Event::Notice(
                                    "Could not save review progress. Check disk space.".into(),
                                ));
                            }
                        }
                        self.out.send(Event::ReviewStarted(hash, start, ordinal));
                        self.fetch_page().await;
                    }
                    Err(e) => self.out.send(Event::Notice(format!(
                        "Source {ordinal} could not be staged. {e}"
                    ))),
                }
            }
            Command::Review(hash) => match self.client.detail(&hash).await {
                Ok(d) => self.out.send(Event::ReviewFiles(hash, d.files)),
                Err(e) => self
                    .out
                    .send(Event::Notice(format!("File list unavailable: {e}"))),
            },
            Command::ApplySelection(hash, files, start) => {
                let message = match self.client.apply_selection(&hash, &files, start).await {
                    Ok(()) => {
                        self.out.send(Event::Reviewed(hash));
                        "File selection confirmed".into()
                    }
                    Err(e) => format!("Selection not confirmed. Review the Files tab. {e}"),
                };
                self.out.send(Event::Notice(message));
                self.after_mutation().await;
            }
            Command::FilePriority {
                hash,
                index,
                priority,
            } => match self.client.file_priority(&hash, index, priority).await {
                Ok(()) => match self.client.detail(&hash).await {
                    Ok(d) => self.out.send(Event::Detail(Box::new(d))),
                    Err(e) => self.handle_err(e),
                },
                Err(e) => self
                    .out
                    .send(Event::Notice(format!("Priority update failed: {e}"))),
            },
            Command::PreviewRemoval(hashes) => {
                let impact = self.client.impact(&hashes).await.ok();
                self.out.send(Event::RemovalChecked(hashes, impact));
            }
            Command::Remove {
                hashes,
                delete_files,
            } => {
                if delete_files
                    && !self
                        .client
                        .impact(&hashes)
                        .await
                        .is_ok_and(|i| i.can_delete())
                {
                    self.out.send(Event::Notice(
                        "Cannot confirm ownership. Nothing removed.".to_owned(),
                    ));
                    return true;
                }
                let mut failed = 0;
                let mut first_error = String::new();
                for h in &hashes {
                    if let Err(e) = self.client.remove(h, delete_files).await {
                        if matches!(e, ApiError::Unauthorized) {
                            return self.finish_err(e);
                        }
                        if failed == 0 {
                            first_error = e.to_string();
                        }
                        failed += 1;
                    }
                }
                self.out.send(Event::Notice(if failed == 0 {
                    format!("Removed {} torrent(s)", hashes.len())
                } else {
                    format!(
                        "{failed} of {} removals unconfirmed. {first_error}",
                        hashes.len()
                    )
                }));
                self.after_mutation().await;
            }
            Command::Add {
                source,
                save_path,
                start,
            } => match self.client.add(source, &save_path, start).await {
                Ok(()) => {
                    self.out.send(Event::Notice("Torrent added".into()));
                    self.fetch_page().await;
                    self.fetch_side().await;
                }
                Err(e) => self.out.send(Event::Notice(format!("Add failed: {e}"))),
            },
            Command::Detail(hash) => {
                // Full metadata includes private tracker URLs. The narrower
                // file list is explicitly available to both catalogue roles.
                if !self.scoped() {
                    match self.client.detail(&hash).await {
                        Ok(d) => {
                            self.out.send(Event::Detail(Box::new(d)));
                            return true;
                        }
                        Err(ApiError::Forbidden) => {
                            // Older daemons and proxies may omit the role header.
                            // Restrict the UI for this connection only.
                            let mut info = self.seen.transfer.clone().unwrap_or_default();
                            info.access = crate::model::Access::Viewer;
                            self.send_transfer(info);
                        }
                        Err(e) => return self.finish_err(e),
                    }
                }
                let files = match self.client.scoped_files(&hash).await {
                    Ok(files) => Ok(files),
                    Err(ApiError::Unauthorized) => return self.finish_err(ApiError::Unauthorized),
                    Err(_) => Err("File list unavailable.".to_owned()),
                };
                self.out.send(Event::ScopedFiles(hash, files));
            }
            Command::Refresh => {
                self.fetch_page().await;
                self.fetch_side().await;
            }
            Command::History => match self.client.transitions().await {
                Ok(mut events) => {
                    events.retain(crate::history::Transition::completed);
                    events.sort_by_key(|e| std::cmp::Reverse(e.id));
                    self.out.send(Event::History(events));
                }
                Err(e) => self.out.send(Event::Notice(format!(
                    "Completion history unavailable. {e}"
                ))),
            },
            Command::Alerts(language) => {
                if language.is_none() {
                    self.cursor = None;
                    self.checkpoint_cursor();
                } else if self.alerts.is_none() {
                    self.cursor = self
                        .client
                        .journal
                        .as_ref()
                        .and_then(|j| j.snapshot().cursor);
                }
                self.alerts = language;
            }
            Command::Shutdown => return false,
        }
        !self.dead
    }

    /// Refresh now, and again once the daemon's snapshot cache has expired.
    async fn after_mutation(&mut self) {
        self.fetch_page().await;
        self.fetch_side().await;
        self.request_refetch(SNAPSHOT_STALE_MAX);
    }

    fn finish_err(&mut self, e: ApiError) -> bool {
        self.handle_err(e);
        !self.dead
    }

    fn checkpoint_cursor(&self) {
        if let Some(j) = &self.client.journal {
            if j.update(|s| s.cursor = self.cursor).is_err() {
                self.out
                    .send(Event::Notice("Could not save notification history.".into()));
            }
        }
    }

    async fn on_tick(&mut self) {
        if !self.online {
            match self.client.transfer_info().await {
                Ok(info) => {
                    self.send_transfer(info);
                    self.go_online().await;
                }
                // A playback or inbox device cannot open a catalogue.
                Err(ApiError::Forbidden) => {
                    self.dead = true;
                    self.out.send(Event::CatalogueDenied);
                }
                Err(e) => self.handle_err(e),
            }
            return;
        }
        if !self.active {
            return;
        }
        self.ticks = self.ticks.wrapping_add(1);
        if !self.sse_up {
            // No delta stream: slow full-page refresh instead.
            self.fetch_page_if_changed().await;
        }
        self.fetch_live().await;
        match self.client.transfer_info().await {
            Ok(t) => self.send_transfer(t),
            Err(e) => return self.handle_err(e),
        }
        if self.ticks.is_multiple_of(FACET_EVERY_TICKS) {
            match self.client.facets().await {
                Ok(f) => self.send_facets(f),
                Err(e) => self.handle_err(e),
            }
        }
    }
}

/// Run the controller until `Shutdown`, a dropped command channel, or an
/// authentication failure.
pub async fn run(client: Client, mut cmds: UnboundedReceiver<Command>, out: Out) {
    let mut c = Controller {
        client,
        out,
        window: None,
        window_rows: HashMap::new(),
        visible: Vec::new(),
        online: false,
        active: true,
        dead: false,
        sse: None,
        sse_up: false,
        refetch_at: None,
        alerts: None,
        cursor: None,
        ticks: 0,
        seen: Seen::default(),
        sse_rx: None,
    };
    let mut alerts = interval(Duration::from_secs(30));
    alerts.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        let refetch = c.refetch_at;
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { break };
                if !c.on_command(cmd).await { break }
            }
            msg = async {
                match c.sse_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => match msg {
                Some(SseMsg::Up) => c.sse_up = true,
                Some(SseMsg::Down) => c.sse_up = false,
                Some(SseMsg::Delta(d)) => c.on_delta(d),
                None => { c.sse_rx = None; c.sse = None; c.sse_up = false; }
            },
            _=alerts.tick(),if c.alerts.is_some() && c.online && !c.scoped()=>{
                if let Ok(events)=c.client.alert_events().await{
                    if crate::history::gap(c.cursor,&events){
                        c.out.send(Event::Notice("Some activity since your last visit is outside the available history.".into()));
                    }
                    let completed=crate::history::advance(&mut c.cursor,&events);
                    c.checkpoint_cursor();
                    if completed>0{
                        if let Some(lang)=c.alerts { crate::history::notify(lang); }
                        c.out.send(Event::Completed);
                    }
                }
            }
            _ = tick.tick() => {
                c.on_tick().await;
                if c.dead { break }
            }
            _ = async {
                match refetch {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                if c.online && c.active { c.fetch_page_if_changed().await } else { c.refetch_at = None }
                if c.dead { break }
            }
        }
    }
    if let Some(h) = c.sse.take() {
        h.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{channel, Receiver};

    use super::*;
    use crate::model::tests::summary;

    fn controller() -> (Controller, Receiver<Event>) {
        let (tx, rx) = channel();
        let c = Controller {
            client: Client::new("http://127.0.0.1:9", "t").unwrap(),
            out: Out::new(tx, egui::Context::default()),
            window: Some(Window {
                epoch: 1,
                spec: ViewSpec::default(),
                offset: 0,
                limit: 200,
            }),
            window_rows: HashMap::new(),
            visible: Vec::new(),
            online: true,
            active: true,
            dead: false,
            sse: None,
            sse_rx: None,
            sse_up: true,
            refetch_at: None,
            alerts: None,
            cursor: None,
            ticks: 0,
            seen: Seen::default(),
        };
        (c, rx)
    }

    #[test]
    fn scope_denial_is_not_an_authentication_failure() {
        use crate::model::Access;
        let (mut c, rx) = controller();
        c.send_transfer(TransferInfo {
            access: Access::Operator,
            ..Default::default()
        });
        c.send_transfer(TransferInfo::default());
        assert!(c.scoped());
        assert_eq!(c.seen.transfer.as_ref().unwrap().access, Access::Operator);
        c.handle_err(ApiError::Forbidden);
        assert!(!c.dead);
        assert!(!rx.try_iter().any(|e| matches!(e, Event::AuthFailed)));
        c.handle_err(ApiError::Unauthorized);
        assert!(c.dead);
        assert!(matches!(rx.try_recv(), Ok(Event::AuthFailed)));
    }

    #[tokio::test]
    #[ignore = "requires TORRENTNG_PAIRING=1 and TORRENTNGD_BIN in a disposable test environment"]
    async fn paired_catalogue_roles_see_files_and_respect_revocation() {
        use crate::{backend, config::LocalConfig, model::Access};
        use reqwest::Method;
        use serde_json::{json, Value};
        assert_eq!(std::env::var("TORRENTNG_PAIRING").as_deref(), Ok("1"));
        let tmp = tempfile::tempdir().unwrap();
        let local = LocalConfig {
            binary: std::env::var("TORRENTNGD_BIN").unwrap(),
            data_dir: tmp.path().join("state").display().to_string(),
            download_dir: tmp.path().join("downloads").display().to_string(),
            listen_port: 0,
            ..Default::default()
        };
        let daemon = backend::launch(&local, true).await.unwrap();
        let admin = Client::new(&daemon.url, &daemon.token).unwrap();
        assert!(admin.transfer_info().await.unwrap().access.full());
        let tracker = "https://tracker.invalid/secret/announce";
        let bytes=format!("d8:announce{}:{}4:infod6:lengthi16e4:name3:one12:piece lengthi16384e6:pieces20:abcdefghijklmnopqrst7:privatei1eee",tracker.len(),tracker).into_bytes();
        let hash = admin
            .stage(
                AddSource::File {
                    name: "one.torrent".into(),
                    bytes,
                },
                &local.download_dir,
                false,
                false,
            )
            .await
            .unwrap();
        let devices = "/api/v1/devices";
        for (name, access) in [("viewer", Access::Viewer), ("operator", Access::Operator)] {
            let invite = admin
                .req(Method::POST, devices)
                .json(&json!({"actor":name,"role":name}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            let guest = Client::new(&daemon.url, invite["invitation"].as_str().unwrap()).unwrap();
            let device = guest
                .req(Method::POST, &format!("{devices}/claim"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            let (mut c, rx) = controller();
            c.client = Client::new(&daemon.url, device["token"].as_str().unwrap()).unwrap();
            c.online = false;
            c.on_tick().await;
            assert!(c.online && c.scoped() && c.sse.is_none());
            assert_eq!(c.seen.transfer.as_ref().unwrap().access, access);
            assert!(matches!(
                c.client.detail(&hash).await,
                Err(ApiError::Forbidden)
            ));
            assert!(c.on_command(Command::Detail(hash.clone())).await);
            assert!(rx.try_iter().any(|ev|matches!(ev,Event::ScopedFiles(h,Ok(files)) if h==hash && files.len()==1 && files[0].path=="one")));
            assert!(!c.dead);
            let action = c.client.action(&hash, "stop").await;
            if access.controls() {
                action.unwrap();
            } else {
                assert_eq!(action, Err(ApiError::Forbidden));
            }
            assert!(c.client.verify().await.is_ok());
            // Exercise the compatibility path for a proxy or daemon that
            // omits the role header before opening a detail panel.
            c.seen.transfer.as_mut().unwrap().access = Access::Full;
            assert!(c.on_command(Command::Detail(hash.clone())).await);
            assert!(rx
                .try_iter()
                .any(|ev| matches!(ev, Event::ScopedFiles(_, Ok(_)))));
            assert_eq!(c.seen.transfer.as_ref().unwrap().access, Access::Viewer);
            assert!(!c.dead);
            admin
                .req(Method::DELETE, &format!("{devices}/{name}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            assert!(!c.on_command(Command::Detail(hash.clone())).await);
            assert!(c.dead);
            assert!(rx.try_iter().any(|ev| matches!(ev, Event::AuthFailed)));
        }
        daemon.stop().await;
    }

    fn delta(torrents: Vec<TorrentSummary>, removed: Vec<String>) -> Delta {
        Delta {
            cursor: 2,
            torrents,
            removed,
            ..Delta::default()
        }
    }

    #[test]
    fn unchanged_delta_for_a_visible_row_is_silent() {
        let (mut c, rx) = controller();
        let t = summary("seeding", 10, 0);
        c.window_rows.insert(t.info_hash.clone(), t.clone());
        c.on_delta(delta(vec![t.clone()], vec![]));
        assert!(rx.try_recv().is_err(), "no event, so no repaint");
        assert!(c.refetch_at.is_none());

        let mut changed = t;
        changed.state = "stopped".into();
        c.on_delta(delta(vec![changed.clone()], vec![]));
        match rx.try_recv() {
            Ok(Event::Patch(p)) => assert_eq!(p, vec![changed]),
            other => panic!("expected a patch, got {other:?}"),
        }
        // Re-sending the same change is now a no-op too.
        c.on_delta(delta(
            vec![c.window_rows.values().next().unwrap().clone()],
            vec![],
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn rows_outside_the_window_and_removals_schedule_one_refetch() {
        let (mut c, rx) = controller();
        c.on_delta(delta(vec![summary("seeding", 10, 0)], vec![]));
        assert!(
            rx.try_recv().is_err(),
            "outside the window: nothing to patch"
        );
        assert!(c.refetch_at.is_some());

        c.refetch_at = None;
        c.on_delta(delta(vec![], vec!["a".repeat(40)]));
        assert!(c.refetch_at.is_some(), "removal reloads the window");
    }

    #[test]
    fn snapshot_resync_is_not_ingested() {
        let (mut c, rx) = controller();
        let mut d = delta(vec![summary("seeding", 10, 0)], vec![]);
        d.snapshot = true;
        c.on_delta(d);
        assert!(rx.try_recv().is_err());
        assert!(c.refetch_at.is_some());
    }

    #[test]
    fn minimized_window_ignores_deltas() {
        let (mut c, rx) = controller();
        c.active = false;
        c.on_delta(delta(vec![summary("seeding", 10, 0)], vec!["x".into()]));
        assert!(rx.try_recv().is_err());
        assert!(c.refetch_at.is_none());
    }

    #[test]
    fn transfer_and_facets_resend_only_on_change() {
        let (mut c, rx) = controller();
        let t = TransferInfo::default();
        c.send_transfer(t.clone());
        c.send_transfer(t.clone());
        assert!(matches!(rx.try_recv(), Ok(Event::Transfer(_))));
        assert!(rx.try_recv().is_err());
        let mut t2 = t;
        t2.dl_info_speed = 5;
        c.send_transfer(t2);
        assert!(matches!(rx.try_recv(), Ok(Event::Transfer(_))));

        c.send_facets(Facets::default());
        c.send_facets(Facets::default());
        assert!(matches!(rx.try_recv(), Ok(Event::Facets(_))));
        assert!(rx.try_recv().is_err());
    }
}
