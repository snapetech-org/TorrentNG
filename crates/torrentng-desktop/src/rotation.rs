//! Interactive private tracker changes. The draft and its review only live in
//! this modal. Every submission gets its own response channel.
use crate::{api::Client, app::App, locale::Language, sync::Command};
use eframe::egui;
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

#[derive(Serialize, Clone)]
pub struct Request {
    hashes: Vec<String>,
    from: String,
    to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm: Option<String>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackerRotation")
            .field("count", &self.hashes.len())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
pub struct Row {
    hash: String,
    trackers: usize,
    tier: usize,
}

#[derive(Deserialize)]
pub struct Preview {
    site: String,
    port: u16,
    selection: Vec<Row>,
    receipt: String,
}

#[derive(Deserialize)]
pub struct Report {
    applied: Vec<String>,
    inspect: Option<String>,
}

pub enum Reply {
    Review(Preview),
    Finished(Report),
}

const INVALID: &str = "Use two different HTTPS announce URLs on the same host and port.";
const UNSAFE: &str = "Connect to the server over HTTPS or loopback.";
const CHECK: &str = "Check access, private status and the exact current URL on every torrent.";
const UNKNOWN: &str = "Result uncertain. Check the tracker on each torrent before retrying.";

fn site(s: &str) -> Option<(String, u16)> {
    if s.len() > 4096 || !s.bytes().all(|b| b.is_ascii_graphic() && b != b'\\') {
        return None;
    }
    let url = Url::parse(s).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path() == "/"
    {
        return None;
    }
    Some((url.host_str()?.to_string(), url.port_or_known_default()?))
}

impl Request {
    pub(crate) fn applying(&self) -> bool {
        self.confirm.is_some()
    }

    fn valid(&self) -> bool {
        let origin = site(&self.from);
        self.from != self.to
            && origin.is_some()
            && origin == site(&self.to)
            && (1..=256).contains(&self.hashes.len())
            && self.hashes.windows(2).all(|v| v[0] < v[1])
            && self
                .hashes
                .iter()
                .all(|h| matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    fn response(&self, status: StatusCode, body: &[u8]) -> Option<Reply> {
        // Validate the identity and order of every row before showing server
        // data. Error text and arbitrary URLs must never reach the screen.
        if !self.applying() && status == StatusCode::OK {
            let review: Preview = serde_json::from_slice(body).ok()?;
            if site(&self.from)? != (review.site.clone(), review.port)
                || review.receipt.len() != 43
                || !review
                    .receipt
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || review.selection.len() != self.hashes.len()
                || !review
                    .selection
                    .iter()
                    .zip(&self.hashes)
                    .all(|(row, h)| row.hash == *h && row.trackers > 0)
            {
                return None;
            }
            return Some(Reply::Review(review));
        }
        if self.applying() {
            let report: Report = serde_json::from_slice(body).ok()?;
            let done = report.applied.len();
            let valid = match status {
                StatusCode::OK => report.inspect.is_none() && report.applied == self.hashes,
                StatusCode::CONFLICT => {
                    done < self.hashes.len()
                        && self.hashes.starts_with(&report.applied)
                        && report.inspect.as_ref() == self.hashes.get(done)
                }
                _ => false,
            };
            return valid.then_some(Reply::Finished(report));
        }
        None
    }

    pub async fn send(&self, client: &Client) -> Result<Reply, &'static str> {
        crate::profiles::check_url(client.base()).map_err(|_| UNSAFE)?;
        if !self.valid() {
            return Err(INVALID);
        }
        let error = if self.applying() { UNKNOWN } else { CHECK };
        let mut resp = client
            .req(Method::POST, "/api/v1/private-trackers/rotate")
            .json(self)
            .send()
            .await
            .map_err(|_| error)?;
        if matches!(
            resp.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            return Err(CHECK);
        }
        let mut body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| error)? {
            if body.len() + chunk.len() > 64 * 1024 {
                return Err(error);
            }
            body.extend_from_slice(&chunk);
        }
        self.response(resp.status(), &body).ok_or(error)
    }
}

pub(crate) struct Dialog {
    draft: Request,
    pending: Option<Receiver<Result<Reply, &'static str>>>,
    result: Option<Result<Reply, &'static str>>,
}

impl Dialog {
    pub fn new(hashes: Vec<String>) -> Self {
        Self {
            draft: Request {
                hashes,
                from: String::new(),
                to: String::new(),
                confirm: None,
            },
            pending: None,
            result: None,
        }
    }

    fn submit(&mut self, app: &App, confirm: Option<String>) {
        let (tx, rx) = channel();
        self.draft.confirm = confirm;
        let request = self.draft.clone();
        if self.draft.applying() {
            // Drop the original passkeys before handing off the write.
            self.draft.from = String::new();
            self.draft.to = String::new();
            self.draft.confirm = None;
        }
        self.result = None;
        self.pending = Some(rx);
        app.send(Command::Rotate(Box::new(request), tx));
    }

    fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        self.result = Some(match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(UNKNOWN),
        });
        self.pending = None;
    }

    fn fields(&mut self, ui: &mut egui::Ui, lang: Language) {
        ui.label(lang.text(INVALID));
        for (key, value) in [
            ("Current announce URL", &mut self.draft.from),
            ("Replacement announce URL", &mut self.draft.to),
        ] {
            ui.label(lang.text(key));
            let mut field = egui::TextEdit::singleline(value)
                .id_salt(key)
                .password(true)
                .desired_width(f32::INFINITY)
                .show(ui);
            field.state.clear_undoer();
            crate::ui::named(field.response, lang.text(key));
        }
    }

    pub fn show(&mut self, app: &App, ctx: &egui::Context) -> bool {
        self.poll();
        let lang = app.cfg.language;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("private-tracker-rotation")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.).clamp(140., 560.));
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.8)
                .show(ui, |ui| {
                    ui.heading(lang.text("Private trackers"));
                    ui.label(format!(
                        "{} · {}",
                        self.draft.hashes.len(),
                        lang.text("Selected torrents")
                    ));
                    if self.pending.is_some() {
                        ui.spinner();
                        ui.label(lang.text("Waiting for the server…"));
                        return;
                    }
                    let original = app.selected.iter().eq(self.draft.hashes.iter());
                    let mut confirm = None;
                    match &self.result {
                        Some(Ok(Reply::Review(review))) if original => {
                            ui.strong(format!("{}:{}", review.site, review.port));
                            ui.label(lang.text("Changes are saved separately for each torrent."));
                            egui::ScrollArea::vertical()
                                .id_salt("preview")
                                .max_height(220.)
                                .show(ui, |ui| {
                                    for row in &review.selection {
                                        ui.monospace(&row.hash);
                                        ui.label(format!(
                                            "{} {} · {} {}",
                                            lang.text("Tier"),
                                            row.tier,
                                            row.trackers,
                                            lang.text("Trackers")
                                        ));
                                    }
                                });
                            if ui.button(lang.text("Apply tracker changes")).clicked() {
                                confirm = Some(review.receipt.clone());
                            }
                        }
                        Some(Ok(Reply::Finished(report))) => {
                            ui.strong(format!(
                                "{} · {}",
                                report.applied.len(),
                                lang.text("Confirmed changes")
                            ));
                            if let Some(hash) = &report.inspect {
                                ui.label(lang.text("Stopped. Check this torrent before retrying."));
                                ui.monospace(hash);
                            }
                            for h in &report.applied {
                                ui.monospace(h);
                            }
                        }
                        Some(Err(msg)) => {
                            ui.label(lang.text(msg));
                        }
                        _ if !original => {
                            ui.label(lang.text("Selection changed. Start a new review."));
                        }
                        None => {
                            self.fields(ui, lang);
                            if ui
                                .add_enabled(
                                    self.draft.valid(),
                                    egui::Button::new(lang.text("Review changes")),
                                )
                                .clicked()
                            {
                                self.submit(app, None);
                            }
                        }
                        _ => {}
                    }
                    if let Some(receipt) = confirm {
                        self.submit(app, Some(receipt));
                    }
                    if self.pending.is_none()
                        && ui
                            .button(lang.text(
                                if matches!(self.result, Some(Ok(Reply::Finished(_)) | Err(_))) {
                                    "Close"
                                } else {
                                    "Cancel"
                                },
                            ))
                            .clicked()
                    {
                        close = true;
                    }
                });
        });
        self.pending.is_some() || !(close || modal.should_close())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::AddSource, backend, config::LocalConfig};
    use serde_json::json;

    fn fixture() -> Request {
        Request {
            hashes: vec!["a".repeat(40), "b".repeat(40)],
            from: "https://tracker.invalid/previous-passkey/announce".into(),
            to: "https://tracker.invalid/replacement-passkey/announce".into(),
            confirm: None,
        }
    }

    #[test]
    fn site_selection_and_report_must_match() {
        let mut req = fixture();
        assert!(req.valid());
        assert!(!format!("{req:?}").contains("passkey"));
        for bad in [
            "http://tracker.invalid/new",
            "https://tracker.invalid:444/new",
            "https://tracker.invalid.evil.invalid/new",
            "https://bad@tracker.invalid/new",
            "https://tracker.invalid/new#secret",
            "https://tracker.invalid/a b",
        ] {
            let mut change = req.clone();
            change.to = bad.to_owned();
            assert!(!change.valid());
        }
        let row = |n: usize| json!({"hash":req.hashes[n],"tier":1,"trackers":3});
        let mut review = json!({"site":"tracker.invalid","port":443,"selection":[row(0),row(1)],"receipt":"A".repeat(43)});
        let ok = |v: &serde_json::Value| {
            req.response(StatusCode::OK, v.to_string().as_bytes())
                .is_some()
        };
        assert!(ok(&review));
        review["selection"] = json!([row(1), row(0)]);
        assert!(!ok(&review));
        review["selection"] = json!([row(0), row(1)]);
        review["site"] = json!("tracker.invalid/passkey");
        assert!(!ok(&review));
        req.confirm = Some("A".repeat(43));
        let partial = json!({"applied":[req.hashes[0]],"inspect":req.hashes[1]}).to_string();
        assert!(req
            .response(StatusCode::CONFLICT, partial.as_bytes())
            .is_some());
        assert!(req.response(StatusCode::OK, partial.as_bytes()).is_none());
        assert!(req
            .response(
                StatusCode::CONFLICT,
                br#"{"applied":[],"inspect":"secret"}"#
            )
            .is_none());
        req.hashes.reverse();
        assert!(!req.valid());
        req.hashes[1] = req.hashes[0].clone();
        assert!(!req.valid());
    }

    #[test]
    #[cfg(any(
        feature = "linux-accessibility",
        target_os = "macos",
        target_os = "windows"
    ))]
    fn fields_have_private_accessible_names() {
        for language in Language::ALL {
            let mut dialog = Dialog::new(vec![]);
            dialog.draft = fixture();
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let render = |ctx: &egui::Context, dialog: &mut Dialog| {
                ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| dialog.fields(ui, language));
                })
            };
            render(&ctx, &mut dialog);
            let tree = render(&ctx, &mut dialog)
                .platform_output
                .accesskit_update
                .unwrap();
            assert!(!format!("{tree:?}").contains("passkey"));
            for label in ["Current announce URL", "Replacement announce URL"] {
                let expected = language.text(label);
                assert!(tree.nodes.iter().any(|(_, node)| node.role()
                    == egui::accesskit::Role::PasswordInput
                    && node.label() == Some(expected)
                    && node.supports_action(egui::accesskit::Action::Focus)));
            }
        }
    }

    #[tokio::test]
    async fn rejects_cleartext_nonlocal_before_sending() {
        let client = Client::new("http://example.invalid", "private").unwrap();
        assert!(matches!(fixture().send(&client).await, Err(UNSAFE)));
    }

    #[tokio::test]
    async fn private_batch_roundtrip() {
        let Ok(binary) = std::env::var("TORRENTNGD_BIN") else {
            return;
        };
        let folder = tempfile::tempdir().unwrap();
        // On macOS the temporary directory can be reached through /var,
        // a symlink that the daemon's no-follow storage operations reject.
        #[cfg(target_os = "macos")]
        let root = folder.path().canonicalize().unwrap();
        #[cfg(target_os = "macos")]
        let root = root.as_path();
        #[cfg(not(target_os = "macos"))]
        let root = folder.path();
        let local = LocalConfig {
            binary,
            data_dir: root.join("state").display().to_string(),
            download_dir: root.join("downloads").display().to_string(),
            listen_port: 0,
            ..Default::default()
        };
        let engine = backend::launch(&local, true).await.unwrap();
        let client = Client::new(&engine.url, &engine.token).unwrap();
        let mut req = fixture();
        req.hashes.clear();
        for name in ["one", "two"] {
            let bytes=format!("d8:announce{}:{}4:infod6:lengthi16e4:name3:{name}12:piece lengthi16384e6:pieces20:abcdefghijklmnopqrst7:privatei1eee",req.from.len(),req.from).into_bytes();
            let hash = client
                .stage(
                    AddSource::File {
                        name: format!("{name}.torrent"),
                        bytes,
                    },
                    &local.download_dir,
                    false,
                    false,
                )
                .await
                .unwrap();
            req.hashes.push(hash);
        }
        req.hashes.sort();
        let Reply::Review(review) = req.send(&client).await.unwrap() else {
            panic!("expected review")
        };
        assert_eq!(review.selection.len(), 2);
        req.confirm = Some(review.receipt);
        let Reply::Finished(result) = req.send(&client).await.unwrap() else {
            panic!("expected result")
        };
        assert_eq!(result.applied, req.hashes);
        assert!(req.send(&client).await.is_err());
        std::mem::swap(&mut req.from, &mut req.to);
        req.confirm = None;
        assert!(matches!(req.send(&client).await, Ok(Reply::Review(_))));
        engine.stop().await;
    }
}
