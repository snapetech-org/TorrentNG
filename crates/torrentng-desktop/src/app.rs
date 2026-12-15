//! Application state, connection lifecycle and per-frame orchestration.
//! Panels live in `ui.rs`.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::api::{AddSource, Client};
use crate::backend::{self, LocalEngine};
use crate::config::{self, BackendMode, Config};
use crate::model::{status, SortKey, TorrentDetail, TransferInfo, ViewSpec};
use crate::sync::{self, Command, Event, Out};
use crate::theme;
use crate::view::{ViewState, PAGE};

#[derive(Debug, Clone, PartialEq)]
pub enum Conn {
    /// First run: no connection chosen yet.
    Setup,
    /// Launching the bundled engine.
    Starting,
    Connecting,
    Online,
    Offline(String),
    AuthFailed,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    General,
    Files,
    Trackers,
}

#[derive(Default)]
pub struct AddDialog {
    pub text: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub save_path: String,
    pub start: bool,
}

pub struct Review {
    pub folder: String,
    pub hash: String,
    pub start: bool,
    pub files: Vec<crate::model::FileInfo>,
    pub next_poll: Instant,
    pub filter: String,
}

pub struct SettingsDraft {
    pub profiles: crate::profiles::Editor,
    pub cfg: Config,
}

pub struct RemoveDialog {
    pub hashes: Vec<String>,
    pub delete_files: bool,
    pub checking: bool,
    pub impact: Option<crate::api::Impact>,
    pub deadline: Option<Instant>,
    pub names: Vec<String>,
}

pub struct App {
    pub rt: tokio::runtime::Runtime,
    pub cfg: Config,
    pub cfg_path: PathBuf,
    pub journal: crate::recovery::Journal,
    pub activity: bool,
    pub schedule: crate::schedule::Schedule,
    pub job_states: HashMap<String, String>,
    pub review_start: HashMap<String, bool>,
    pub source_results: Vec<String>,
    pub conn: Conn,
    pub cmd: Option<UnboundedSender<Command>>,
    ctrl: Option<JoinHandle<()>>,
    events: Receiver<Event>,
    ev_tx: Sender<Event>,
    engine: Arc<AsyncMutex<Option<LocalEngine>>>,

    pub history: Option<Vec<crate::history::Transition>>,
    pub(crate) rotation: Option<crate::rotation::Dialog>,
    pub(crate) scoped_files: Option<Result<Vec<crate::model::FileInfo>, String>>,
    pub editor: Option<Box<crate::editor::Editor>>,
    pub tools: crate::tools::Toolbox,
    pub confirm_close: bool,
    pub quit: bool,
    pub view: ViewState,
    pub facets: HashMap<String, u64>,
    pub transfer: TransferInfo,
    pub selected: BTreeSet<String>,
    pub anchor: Option<usize>,
    pub diagnosis: Option<Result<Box<crate::api::Advice>, String>>,
    pub detail: Option<TorrentDetail>,
    pub detail_tab: DetailTab,
    pub toasts: Vec<(String, Instant)>,

    pub search: String,
    search_applied: String,
    search_changed: Option<Instant>,
    pub focus_search: bool,

    pub add: Option<AddDialog>,
    pub review: Option<Review>,
    pub rates: Option<crate::api::Rates>,
    pub settings: Option<SettingsDraft>,
    pub remove: Option<RemoveDialog>,

    pending_offset: Option<usize>,
    last_visible: Option<(usize, usize, usize)>,
    visible_dirty: bool,
    sent_active: bool,
    deferred_input: Navigation,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let cfg_path = config::config_path();
        let cfg = Config::load(&cfg_path);
        theme::apply(&cc.egui_ctx, cfg.theme);
        if let Some(zoom) = cfg.zoom_percent {
            cc.egui_ctx
                .set_zoom_factor(f32::from(zoom.clamp(80, 200)) / 100.);
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tng-net")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (ev_tx, events) = channel();
        let mut app = Self {
            rt,
            conn: Conn::Setup,
            journal: crate::recovery::Journal::open(&config::config_dir(), &cfg),
            activity: false,
            schedule: Default::default(),
            job_states: HashMap::new(),
            review_start: HashMap::new(),
            source_results: Vec::new(),
            cfg_path,
            cmd: None,
            ctrl: None,
            events,
            ev_tx,
            engine: Arc::new(AsyncMutex::new(None)),
            confirm_close: false,
            quit: false,
            view: ViewState {
                spec: ViewSpec {
                    descending: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            facets: HashMap::new(),
            transfer: TransferInfo::default(),
            selected: BTreeSet::new(),
            anchor: None,
            diagnosis: None,
            detail: None,
            detail_tab: DetailTab::General,
            toasts: Vec::new(),
            search: String::new(),
            search_applied: String::new(),
            search_changed: None,
            focus_search: false,
            add: None,
            rates: None,
            review: None,
            history: None,
            rotation: None,
            scoped_files: None,
            editor: None,
            tools: Default::default(),
            settings: None,
            remove: None,
            pending_offset: None,
            last_visible: None,
            visible_dirty: true,
            sent_active: true,
            deferred_input: Navigation::default(),
            cfg,
        };
        let out = Out::new(app.ev_tx.clone(), cc.egui_ctx.clone());
        let dir = config::config_dir();
        app.rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                for args in crate::open::take_requests(&dir) {
                    out.send(Event::OpenInputs(args));
                }
            }
        });
        if app.cfg.setup_done && (app.cfg.mode == BackendMode::Remote || app.cfg.local.autostart) {
            app.connect(&cc.egui_ctx);
        } else if app.cfg.setup_done {
            app.conn = Conn::Failed("Engine stopped. Use Start engine to launch it.".into());
        }
        app
    }

    pub fn save_config(&self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            tracing::warn!(error = %e, "could not save desktop config");
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toasts.push((msg.into(), Instant::now()));
        if self.toasts.len() > 6 {
            self.toasts.remove(0);
        }
    }

    pub fn send(&self, c: Command) {
        if let Some(tx) = &self.cmd {
            let _ = tx.send(c);
        }
    }

    pub fn is_local(&self) -> bool {
        self.cfg.mode == BackendMode::Local
    }

    // ---- connection lifecycle -------------------------------------------

    fn stop_controller(&mut self) {
        self.send(Command::Shutdown);
        self.cmd = None;
        if let Some(h) = self.ctrl.take() {
            h.abort();
        }
    }

    /// (Re)establish the backend from the current config.
    pub fn connect(&mut self, ctx: &egui::Context) {
        self.stop_controller();
        // Queued responses from the previous backend cannot change this session.
        (self.ev_tx, self.events) = channel();
        self.journal = crate::recovery::Journal::open(&config::config_dir(), &self.cfg);
        self.review_start.clear();
        self.source_results.clear();
        self.job_states.clear();
        self.activity = false;
        self.schedule.open = false;
        self.history = None;
        self.remove = None;
        self.transfer = Default::default();
        self.scoped_files = None;
        self.rotation = None;
        self.editor = None;
        self.review = None;
        self.diagnosis = None;
        self.rates = None;
        self.view.loaded = false;
        self.view.rows.clear();
        self.view.total = 0;
        self.view.epoch += 1;
        self.pending_offset = None;
        self.selected.clear();
        self.detail = None;
        self.facets.clear();
        let out = Out::new(self.ev_tx.clone(), ctx.clone());
        let slot = self.engine.clone();
        match self.cfg.mode {
            BackendMode::Local => {
                self.conn = Conn::Starting;
                let local = self.cfg.local.clone();
                self.rt.spawn(async move {
                    if let Some(old) = slot.lock().await.take() {
                        old.stop().await;
                    }
                    match backend::start(&local).await {
                        Ok(engine) => {
                            let (url, token) = (engine.url.clone(), engine.token.clone());
                            *slot.lock().await = Some(engine);
                            out.send(Event::EngineReady { url, token });
                        }
                        Err(m) => out.send(Event::EngineFailed(m)),
                    }
                });
            }
            BackendMode::Remote => {
                self.rt.spawn(async move {
                    if let Some(old) = slot.lock().await.take() {
                        old.stop().await;
                    }
                });
                let remote = self.cfg.remote.clone();
                if remote.profile.is_empty() {
                    self.start_controller(ctx, &remote.url, &remote.token);
                } else {
                    self.conn = Conn::Connecting;
                    self.rt.spawn(async move {
                        match crate::profiles::token(&crate::profiles::path(), &remote).await {
                            Ok(token) => out.send(Event::EngineReady {
                                url: remote.url,
                                token,
                            }),
                            Err(e) => out.send(Event::EngineFailed(e)),
                        }
                    });
                }
            }
        }
    }

    fn start_controller(&mut self, ctx: &egui::Context, url: &str, token: &str) {
        match Client::new(url, token) {
            Ok(mut client) => {
                client.journal = Some(self.journal.clone());
                let (tx, rx) = unbounded_channel();
                self.cmd = Some(tx);
                self.conn = Conn::Connecting;
                let out = Out::new(self.ev_tx.clone(), ctx.clone());
                self.ctrl = Some(self.rt.spawn(sync::run(client, rx, out)));
                self.send_window(0);
            }
            Err(e) => self.conn = Conn::Failed(e.to_string()),
        }
    }

    pub fn stop_engine(&mut self) {
        self.stop_controller();
        let slot = self.engine.clone();
        self.rt.spawn(async move {
            if let Some(e) = slot.lock().await.take() {
                e.stop().await;
            }
        });
        self.conn = Conn::Failed("Engine stopped. Use Start engine to launch it.".into());
    }

    fn send_window(&mut self, offset: usize) {
        self.pending_offset = Some(offset);
        self.send(Command::Window {
            epoch: self.view.epoch,
            spec: self.view.spec.clone(),
            offset,
            limit: PAGE,
        });
    }

    // ---- view changes ---------------------------------------------------

    pub fn set_status_filter(&mut self, key: &str) {
        let mut spec = self.view.spec.clone();
        spec.status = key.to_owned();
        self.apply_spec(spec);
    }

    pub fn toggle_sort(&mut self, key: SortKey) {
        let mut spec = self.view.spec.clone();
        if spec.sort == key {
            spec.descending = !spec.descending;
        } else {
            spec.sort = key;
            spec.descending = key == SortKey::Added;
        }
        self.apply_spec(spec);
    }

    fn apply_spec(&mut self, spec: ViewSpec) {
        if self.view.set_spec(spec) {
            self.send_window(0);
        }
    }

    // ---- selection ------------------------------------------------------

    pub fn click_row(&mut self, idx: usize, mods: egui::Modifiers) {
        let Some(hash) = self.view.row(idx).map(|r| r.t.info_hash.clone()) else {
            return;
        };
        if mods.command {
            if !self.selected.remove(&hash) {
                self.selected.insert(hash);
            }
            self.anchor = Some(idx);
        } else if mods.shift {
            let a = self.anchor.unwrap_or(idx);
            let (lo, hi) = (a.min(idx), a.max(idx));
            self.selected.clear();
            for i in lo..=hi {
                if let Some(r) = self.view.row(i) {
                    self.selected.insert(r.t.info_hash.clone());
                }
            }
        } else {
            self.selected.clear();
            self.selected.insert(hash);
            self.anchor = Some(idx);
        }
        self.selection_changed();
    }

    /// Right-click on a row outside the selection selects it first.
    pub fn context_row(&mut self, idx: usize) {
        if let Some(hash) = self.view.row(idx).map(|r| r.t.info_hash.clone()) {
            if !self.selected.contains(&hash) {
                self.selected.clear();
                self.selected.insert(hash);
                self.anchor = Some(idx);
                self.selection_changed();
            }
        }
    }

    pub fn select_all_loaded(&mut self) {
        self.selected = self
            .view
            .rows
            .iter()
            .map(|r| r.t.info_hash.clone())
            .collect();
        self.selection_changed();
    }

    fn selection_changed(&mut self) {
        self.scoped_files = None;
        self.editor = None;
        self.diagnosis = None;
        self.detail = None;
        if self.selected.len() == 1 {
            let h = self.selected.iter().next().cloned().unwrap_or_default();
            self.send(Command::Detail(h));
        }
    }

    pub fn selected_hashes(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }

    pub fn act(&mut self, action: &'static str) {
        let hashes = self.selected_hashes();
        if !hashes.is_empty() {
            self.send(Command::Action { hashes, action });
        }
    }

    pub fn ask_remove(&mut self) {
        let hashes = self.selected_hashes();
        if !hashes.is_empty() {
            if self.remove.is_some() {
                return;
            }
            self.send(Command::PreviewRemoval(hashes.clone()));
            let visible: std::collections::HashMap<_, _> = self
                .view
                .rows
                .iter()
                .map(|r| (&r.t.info_hash, &r.t.name))
                .collect();
            let names = hashes
                .iter()
                .map(|h| visible.get(h).copied().unwrap_or(h).clone())
                .collect();
            self.remove = Some(RemoveDialog {
                hashes,
                names,
                checking: true,
                impact: None,
                deadline: None,
                delete_files: false,
            });
        }
    }

    // ---- per-frame ------------------------------------------------------

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Event::Connected => {
                    self.conn = Conn::Online;
                    self.send(Command::Alerts(
                        self.cfg.completion_alerts.then_some(self.cfg.language),
                    ));
                }
                Event::History(events) => self.history = Some(events),
                Event::Completed => {
                    if self.cfg.completion_alerts {
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                            egui::UserAttentionType::Informational,
                        ));
                        self.toast(self.cfg.language.text("Selected files are ready."));
                    }
                }
                Event::Offline(m) => self.conn = Conn::Offline(m),
                Event::AuthFailed => self.conn = Conn::AuthFailed,
                Event::CatalogueDenied => self.conn=Conn::Failed(self.cfg.language.text("This device cannot open the library. Use a viewer or operator profile.").into()),
                Event::Page {
                    epoch,
                    offset,
                    total,
                    revision,
                    rows,
                } => {
                    if self.view.apply_page(epoch, offset, total, revision, rows) {
                        self.pending_offset = None;
                        self.visible_dirty = true;
                        // Drop selections for torrents that no longer exist in a small list.
                        if self.view.total <= self.view.rows.len() {
                            let present: std::collections::HashSet<_> = self
                                .view
                                .rows
                                .iter()
                                .map(|r| r.t.info_hash.as_str())
                                .collect();
                            let before=self.selected.len();
                            self.selected.retain(|h| present.contains(h.as_str()));
                            if self.selected.len()!=before {
                                self.selection_changed();
                            }
                        }
                    }
                }
                Event::Patch(p) => {
                    let finished = self
                        .view
                        .rows
                        .iter()
                        .filter(|row| row.t.amount_left > 0 && row.t.state == "downloading")
                        .map(|row| row.t.info_hash.as_str())
                        .collect::<std::collections::HashSet<_>>();
                    let count = p
                        .iter()
                        .filter(|new| {
                            finished.contains(new.info_hash.as_str())
                                && new.state == "seeding"
                                && crate::model::is_complete(new)
                        })
                        .count();
                    if count > 0 && !self.cfg.completion_alerts {
                        self.toast(format!(
                            "Selected files ready in {count} transfer(s). Sharing continues."
                        ));
                    }
                    self.view.apply_patch(&p);
                    if let Some(d) = &mut self.detail {
                        if let Some(u) = p.iter().find(|t| t.info_hash == d.summary.info_hash) {
                            d.summary = u.clone();
                        }
                    }
                }
                Event::Live(l) => self.view.apply_live(&l),
                Event::Transfer(t) => {
                    if !t.access.full() && self.transfer.access.full() {
                        self.rotation = None;
                        self.editor = None;
                        self.add = None;
                        self.review = None;
                        self.history = None;
                        self.rates = None;
                        self.remove = None;
                        self.detail = None;
                        self.activity = false;
                    }
                    self.transfer = t;
                }
                Event::ScopedFiles(hash, files) => {
                    if self.selected.len() == 1 && self.selected.contains(&hash) {
                        self.scoped_files = Some(files);
                    }
                }
                Event::Facets(f) => self.facets = f.status,
                Event::Detail(d) => {
                    if self.selected.len() == 1 && self.selected.contains(&d.summary.info_hash) {
                        self.detail = Some(*d);
                    }
                }
                Event::EditReady(edit) => {
                    if self.selected.len() == 1 && self.selected.contains(&edit.hash) {
                        self.editor = Some(edit);
                    }
                }
                Event::Diagnosis(hash, message) => {
                    if self.selected.len() == 1 && self.selected.contains(&hash) {
                        self.diagnosis = Some(message);
                    }
                }
                Event::RemovalChecked(hashes, impact) => {
                    if let Some(dlg) = self.remove.as_mut().filter(|d| d.hashes == hashes) {
                        dlg.impact = impact;
                        dlg.checking = false;
                    }
                }
                Event::FolderPicked(path) => {
                    if self.is_local() {
                        if let Some(add) = &mut self.add {
                            add.save_path = path;
                        }
                    }
                }
                Event::Rates(rates) => self.rates = Some(rates),
                Event::ReviewStarted(hash, start, ordinal) => {
                    let duplicate = self.review_start.insert(hash.clone(), start).is_some();
                    let status = if duplicate {
                        "already queued"
                    } else {
                        "staged"
                    };
                    self.source_results
                        .push(format!("Source {ordinal} · {status} · {hash}"));
                    if self.review.is_none() {
                        self.open_review(hash);
                    }
                }
                Event::Reviewed(hash) => self.finish_review(&hash),
                Event::JobStatus(id, state) => {
                    self.job_states.insert(id, state);
                }
                Event::ReviewFiles(hash, files) => {
                    if let Some(d) = self
                        .review
                        .as_mut()
                        .filter(|d| d.hash == hash && d.files.is_empty())
                    {
                        d.files = files;
                    }
                }
                Event::Notice(m) => {
                    if m.starts_with("Source ") {
                        self.source_results.push(m.clone());
                    }
                    self.toast(m);
                }
                Event::EngineReady { url, token } => {
                    self.start_controller(ctx, &url, &token);
                }
                Event::EngineFailed(m) => self.conn = Conn::Failed(m),
                Event::FilePicked(f) => {
                    if let Some(add) = &mut self.add {
                        if add
                            .files
                            .iter()
                            .map(|(_, bytes)| bytes.len())
                            .sum::<usize>()
                            + f.1.len()
                            <= crate::open::MAX_BATCH
                        {
                            add.files.push(f);
                        } else {
                            self.toast("Stage up to 64 MiB of torrent files at a time");
                        }
                    }
                }
                Event::OpenInputs(args) => {
                    self.stage_inputs(args);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
        }
    }

    fn debounce_search(&mut self, ctx: &egui::Context) {
        if self.search != self.search_applied {
            let at = *self.search_changed.get_or_insert_with(Instant::now);
            let wait = Duration::from_millis(300);
            if at.elapsed() >= wait {
                self.search_applied = self.search.clone();
                self.search_changed = None;
                let mut spec = self.view.spec.clone();
                spec.filter = self.search.clone();
                self.apply_spec(spec);
            } else {
                ctx.request_repaint_after(wait - at.elapsed());
            }
        } else {
            self.search_changed = None;
        }
    }

    /// Called by the table once it knows which absolute rows are on screen.
    pub fn viewport_rows(&mut self, first: usize, last: usize) {
        if self.pending_offset.is_none() {
            if let Some(off) = self.view.wanted_window(first, last) {
                self.send_window(off);
            }
        }
        let key = (first, last, self.view.offset);
        if self.visible_dirty || self.last_visible != Some(key) {
            self.last_visible = Some(key);
            self.visible_dirty = false;
            let hashes = self.view.visible_hashes(first, last);
            self.send(Command::Visible(hashes));
        }
    }

    pub fn stage_inputs(&mut self, inputs: Vec<String>) {
        if !self.transfer.access.full() {
            return;
        }
        for value in inputs {
            let add = self.add.get_or_insert_with(|| AddDialog {
                start: true,
                ..Default::default()
            });
            if value
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("magnet:?"))
            {
                if !add.text.is_empty() {
                    add.text.push('\n');
                }
                add.text.push_str(&value);
            } else if let Some(path) = crate::open::local_path(&value) {
                match crate::open::read_file(&path) {
                    Ok(file)
                        if add.files.iter().map(|(_, b)| b.len()).sum::<usize>() + file.1.len()
                            <= crate::open::MAX_BATCH =>
                    {
                        add.files.push(file)
                    }
                    Ok(_) => self.toast("Stage up to 64 MiB of torrent files at a time"),
                    Err(error) => self.toast(format!("Cannot open torrent: {error}")),
                }
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let paths = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.as_ref()?.to_str().map(str::to_owned))
                .collect::<Vec<_>>()
        });
        self.stage_inputs(crate::open::inputs(paths));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if ctx.wants_keyboard_input()
            || self.review.is_some()
            || self.add.is_some()
            || self.settings.is_some()
            || self.remove.is_some()
            || self.rotation.is_some()
            || self.rates.is_some()
            || self.confirm_close
        {
            return;
        }
        let (del, new, find, all) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Delete),
                i.consume_key(Modifiers::COMMAND, Key::N),
                i.consume_key(Modifiers::COMMAND, Key::F),
                i.consume_key(Modifiers::COMMAND, Key::A),
            )
        });
        if del && self.transfer.access.full() {
            self.ask_remove();
        }
        if new && self.transfer.access.full() {
            self.add = Some(AddDialog {
                start: true,
                ..Default::default()
            });
        }
        if find {
            self.focus_search = true;
        }
        if all {
            self.select_all_loaded();
        }
    }

    pub fn choose_folder(&self, ctx: &egui::Context) {
        let out = Out::new(self.ev_tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            if let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await {
                match folder.path().to_str() {
                    Some(value) => out.send(Event::FolderPicked(value.to_owned())),
                    None => out.send(Event::Notice("Choose a folder with a Unicode path".into())),
                }
            }
        });
    }

    pub fn open_add_file_picker(&self, ctx: &egui::Context) {
        let out = Out::new(self.ev_tx.clone(), ctx.clone());
        self.rt.spawn(async move {
            let picked = rfd::AsyncFileDialog::new()
                .add_filter("Torrent", &["torrent"])
                .pick_files()
                .await;
            let mut total = 0;
            for handle in picked.unwrap_or_default() {
                match crate::open::read_file(handle.path()) {
                    Ok(file) => {
                        total += file.1.len();
                        if total > crate::open::MAX_BATCH {
                            out.send(Event::Notice(
                                "Stage up to 64 MiB of torrent files at a time".into(),
                            ));
                            break;
                        }
                        out.send(Event::FilePicked(file));
                    }
                    Err(e) => out.send(Event::Notice(format!("Cannot read torrent: {e}"))),
                }
            }
        });
    }

    pub fn open_review(&mut self, hash: String) {
        self.review = Some(Review {
            start: self.review_start.get(&hash).copied().unwrap_or(false),
            hash,
            files: vec![],
            next_poll: Instant::now(),
            filter: String::new(),
            folder: String::new(),
        });
    }
    pub fn finish_review(&mut self, hash: &str) {
        if self.journal.update(|s| s.reviewed(hash)).is_err() {
            self.toast("Could not save review progress.");
        }
        self.review_start.remove(hash);
        if self.review.is_none() {
            if let Some(next) = self.journal.snapshot().reviews.first() {
                self.open_review(next.clone());
            }
        }
    }
    pub fn submit_add(&mut self) {
        let Some(dlg) = self.add.take() else { return };
        let mut n = 0;
        for (name, bytes) in dlg.files {
            self.send(Command::Add {
                source: AddSource::File { name, bytes },
                save_path: dlg.save_path.clone(),
                start: dlg.start,
            });
            n += 1;
        }
        for line in dlg.text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            self.send(Command::Add {
                source: AddSource::Magnet(line.to_owned()),
                save_path: dlg.save_path.clone(),
                start: dlg.start,
            });
            n += 1;
        }
        if n == 0 {
            self.toast("Nothing to add");
        }
    }

    pub fn status_counts_label(&self, key: &str) -> Option<u64> {
        self.facets.get(key).copied()
    }

    pub fn selected_status_summary(&self) -> Option<&'static str> {
        let r = self
            .selected
            .iter()
            .next()
            .and_then(|h| self.view.rows.iter().find(|r| &r.t.info_hash == h))?;
        Some(status(&r.t).label())
    }
}

// egui records one focus direction per pass. Keep later keystrokes behind
// the focus change so a batched Tab + paste cannot enter the previous field.
#[derive(Default)]
pub(crate) struct Navigation {
    pending: Vec<egui::Event>,
    reverse: bool,
}

impl Navigation {
    pub(crate) fn sequence_input(&mut self, input: &mut egui::RawInput) {
        let pending = &mut self.pending;
        use egui::{Event, Key};
        if !input.focused
            || input
                .events
                .iter()
                .any(|e| matches!(e, Event::WindowFocused(false)))
        {
            pending.clear();
            self.reverse = false;
            return;
        }
        // Shift+Tab requests the previous widget for the *next* pass.
        // Let it receive focus before processing any further interaction.
        if std::mem::take(&mut self.reverse) {
            pending.append(&mut input.events);
            return;
        }
        if !pending.is_empty() {
            pending.append(&mut input.events);
            std::mem::swap(pending, &mut input.events);
        }
        let Some(i) = input.events.iter().position(|e| {
            matches!(
                e,
                Event::Key {
                    pressed: true,
                    key: Key::Tab,
                    ..
                }
            )
        }) else {
            return;
        };
        let end = if i > 0
            && input.events[..i].iter().any(|e| {
                matches!(
                    e,
                    Event::Text(_) | Event::Paste(_) | Event::Key { pressed: true, .. }
                )
            }) {
            i
        } else {
            self.reverse = matches!(&input.events[i],Event::Key{modifiers,..} if modifiers.shift);
            i + 1
        };
        if end < input.events.len() {
            *pending = input.events.split_off(end);
        }
    }
}

#[cfg(test)]
#[test]
fn rapid_navigation_preserves_tab_order_and_discards_stale_input() {
    use egui::{Event, Key, Modifiers, RawInput};
    let tab = |shift| Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
    };
    let mut input = RawInput {
        focused: true,
        events: vec![
            tab(true),
            tab(false),
            Event::Paste("test".into()),
            tab(true),
        ],
        ..Default::default()
    };
    let mut pending = Navigation::default();
    for expected in [
        vec![tab(true)],
        vec![],
        vec![tab(false)],
        vec![Event::Paste("test".into())],
    ] {
        pending.sequence_input(&mut input);
        assert_eq!(input.events, expected);
        input.events.clear();
    }
    input.focused = false;
    pending.sequence_input(&mut input);
    assert!(pending.pending.is_empty() && input.events.is_empty());
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.deferred_input.sequence_input(input);
        if self.deferred_input.reverse || !self.deferred_input.pending.is_empty() {
            ctx.request_repaint();
        }
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quit
            && self.is_local()
            && matches!(self.conn, Conn::Online | Conn::Connecting | Conn::Starting)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm_close = true;
        }
        self.drain_events(ctx);
        self.debounce_search(ctx);
        self.handle_drops(ctx);
        self.handle_shortcuts(ctx);

        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        if self.sent_active == minimized {
            self.sent_active = !minimized;
            self.send(Command::Active(!minimized));
        }

        crate::ui::show(self, ctx);
        if self.confirm_close {
            egui::Window::new("Keep transfers running?").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER,[0.0,0.0]).show(ctx,|ui|{
                ui.label("Quitting stops local downloads and seeding. Minimize to keep them running.");
                ui.horizontal(|ui|{
                    if ui.button("Minimize").clicked(){self.confirm_close=false;ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));}
                    if ui.button("Quit and stop transfers").clicked(){self.quit=true;ctx.send_viewport_cmd(egui::ViewportCommand::Close);}
                    if ui.button("Cancel").clicked(){self.confirm_close=false;}
                });
            });
        }

        self.toasts
            .retain(|(_, at)| at.elapsed() < Duration::from_secs(6));
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_controller();
        // The engine is a child of this window: stop it cleanly so fastresume
        // state is flushed before the process exits.
        let slot = self.engine.clone();
        self.rt.block_on(async move {
            if let Some(e) = slot.lock().await.take() {
                e.stop().await;
            }
        });
    }
}
