//! Completion history uses durable state transitions, independent of the visible page.
use crate::{app::App, fmt, locale::Language, sync::Command};
use eframe::egui;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Transition {
    pub id: i64,
    pub timestamp: i64,
    pub torrent: Option<String>,
    pub payload: serde_json::Value,
}

impl Transition {
    pub fn completed(&self) -> bool {
        self.id > 0
            && self.torrent.as_ref().is_some_and(|hash| {
                matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit())
            })
            && self.payload["from"] == "downloading"
            && self.payload["to"] == "seeding"
            && self.payload["amount_left"].as_u64() == Some(0)
    }
}

/// A first read, including after re-enabling alerts, establishes a baseline.
/// Moving from a recheck or restored session into seeding is not a download.
pub fn advance(cursor: &mut Option<i64>, events: &[Transition]) -> usize {
    let next = events.iter().map(|e| e.id).max().unwrap_or(0);
    let count = cursor.map_or(0, |last| {
        events
            .iter()
            .filter(|e| e.id > last && e.completed())
            .count()
    });
    *cursor = Some(next);
    count
}

pub fn gap(cursor: Option<i64>, events: &[Transition]) -> bool {
    cursor.is_some_and(|id| id > 0 && events.iter().all(|e| e.id > id))
}
pub fn notify(language: Language) {
    // Do not include names, paths, tracker URLs, or any server strings.
    #[cfg(target_os = "linux")]
    let child = tokio::process::Command::new("/usr/bin/notify-send")
        .args([
            "--app-name=TorrentNG",
            "TorrentNG",
            language.text("Selected files are ready."),
        ])
        .spawn();
    #[cfg(target_os = "macos")]
    let child = tokio::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            r#"display notification "Selected files are ready." with title "TorrentNG""#,
        ])
        .spawn();
    #[cfg(target_os="windows")]
    let child=tokio::process::Command::new(
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(||r"C:\Windows".into()))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .creation_flags(0x08000000)
        .args(["-NoLogo","-NoProfile","-NonInteractive","-Command",r#"
        Add-Type -AssemblyName System.Windows.Forms
        Add-Type -AssemblyName System.Drawing
        $n = New-Object System.Windows.Forms.NotifyIcon
        try {
            $n.Icon = [System.Drawing.SystemIcons]::Information
            $n.Visible = $true
            $n.ShowBalloonTip(4000,'TorrentNG','Selected files are ready.',[System.Windows.Forms.ToolTipIcon]::Info)
            Start-Sleep -Seconds 5
        } finally { $n.Dispose() }
        "#]).spawn();
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    if let Ok(mut process) = child {
        tokio::spawn(async move {
            if tokio::time::timeout(std::time::Duration::from_secs(10), process.wait())
                .await
                .is_err()
            {
                let _ = process.kill().await;
            }
        });
    }
    let _ = language;
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(events) = app.history.take() else {
        return;
    };
    let mut open = true;
    let lang = app.cfg.language;
    let mut search = None;
    egui::Window::new(lang.text("Recent completions"))
        .open(&mut open)
        .default_width(460.)
        .vscroll(true)
        .show(ctx, |ui| {
            ui.label(
                lang.text(
                    "Downloads completed in the last 200 stored state changes. Times are UTC.",
                ),
            );
            if ui.button(lang.text("Refresh")).clicked() {
                app.send(Command::History);
            }
            if events.is_empty() {
                ui.label(lang.text("No recent completions were recorded."));
            }
            for event in &events {
                let Some(hash) = event.torrent.as_deref() else {
                    continue;
                };
                let time = event.timestamp.rem_euclid(86400);
                let name = app
                    .view
                    .rows
                    .iter()
                    .find(|r| r.t.info_hash == hash)
                    .map(|r| r.t.name.as_str())
                    .unwrap_or(hash);
                ui.separator();
                ui.strong(name);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{} {:02}:{:02}",
                        fmt::date(event.timestamp),
                        time / 3600,
                        time / 60 % 60
                    ));
                    if ui.button(lang.text("Find in library")).clicked() {
                        search = Some(hash.to_owned());
                    }
                    if ui.button(lang.text("Copy info hash")).clicked() {
                        ctx.copy_text(hash.to_owned());
                    }
                });
            }
        });
    if let Some(hash) = search {
        app.set_status_filter("");
        app.search = hash;
    } else if open {
        app.history = Some(events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(id: i64, from: &str, left: u64) -> Transition {
        Transition {
            id,
            timestamp: 1,
            torrent: Some("a".repeat(40)),
            payload: serde_json::json!({"from":from,"to":"seeding","amount_left":left}),
        }
    }
    #[test]
    fn only_fresh_verified_downloads_notify_once() {
        let mut cursor = None;
        assert_eq!(advance(&mut cursor, &[event(2, "downloading", 0)]), 0);
        let events = [
            event(5, "checking", 0),
            event(4, "downloading", 1),
            event(3, "downloading", 0),
            event(2, "downloading", 0),
        ];
        assert_eq!(advance(&mut cursor, &events), 1);
        assert_eq!(advance(&mut cursor, &events), 0);
        assert_eq!(cursor, Some(5));
        assert!(!gap(cursor, &events));
        assert!(gap(Some(1), &events));
        assert!(!gap(None, &events));
        let mut invalid = event(6, "downloading", 0);
        invalid.torrent = Some("unknown".into());
        assert_eq!(advance(&mut cursor, &[invalid]), 0);
    }
}
