//! Local calendar, feed inbox and recovery. The daemon validates before publish.
use crate::{
    backend,
    config::{self, LocalConfig},
};
use eframe::egui;
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{channel, Receiver},
};

pub fn data_dir(local: &LocalConfig) -> PathBuf {
    if local.data_dir.trim().is_empty() {
        config::data_dir()
    } else {
        PathBuf::from(local.data_dir.trim())
    }
}
pub fn file(local: &LocalConfig) -> PathBuf {
    data_dir(local).join("automation.json")
}

fn command(local: &LocalConfig) -> Result<Command, String> {
    let engine = backend::find_binary(&local.binary).ok_or("Engine executable unavailable")?;
    let mut c = Command::new(engine);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.arg("automation").env(
        "TORRENTNGD_CONFIG",
        data_dir(local).join("engine-config.toml"),
    );
    Ok(c)
}
fn read(path: &Path) -> Result<Vec<u8>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() <= 262144 => std::fs::read(path).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        _ => Err("Expected a regular local schedule smaller than 256 KiB.".into()),
    }
}
fn save(local: &LocalConfig, bytes: &[u8], old: &[u8]) -> Result<(), String> {
    let dir = data_dir(local);
    let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    let status = command(local)?
        .arg("validate")
        .arg(tmp.path())
        .output()
        .map_err(|e| e.to_string())?;
    if !status.status.success() {
        return Err("Check time zone, day, times, feed URL and conditions. The original schedule is unchanged.".into());
    }
    if read(&file(local))? != old {
        return Err("The file changed. Reopen the editor.".into());
    }
    tmp.persist(file(local)).map_err(|e| e.to_string())?;
    Ok(())
}
enum Outcome {
    Saved(Vec<u8>),
    Rows(Vec<Value>, Option<String>),
    Released,
}
#[derive(Default)]
pub struct Schedule {
    pub open: bool,
    local: LocalConfig,
    original: Vec<u8>,
    plan: Value,
    notice: String,
    query: String,
    searched: Option<String>,
    items: Vec<Value>,
    confirm: Option<String>,
    pending: Option<Receiver<Result<Outcome, String>>>,
    feed: String,
    name: String,
    timer: bool,
    duration: u32,
    down: u32,
    up: u32,
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Schedule {
    pub fn open(&mut self, local: &LocalConfig) {
        if self.pending.is_some() {
            self.open = true;
            return;
        }
        *self = Self {
            open: true,
            local: local.clone(),
            duration: 60,
            down: 4096,
            up: 512,
            ..Default::default()
        };
        match read(&file(local)) {
            Err(e) => self.notice = e,
            Ok(raw) => {
                self.plan = if raw.is_empty() {
                    json!({"jobs":[],"calendar":[]})
                } else {
                    serde_json::from_slice(&raw).unwrap_or(Value::Null)
                };
                self.original = raw;
                if self.plan.is_object() {
                    if self.plan.get("calendar").is_none() {
                        self.plan["calendar"] = json!([])
                    }
                    if self.plan.get("jobs").is_none() {
                        self.plan["jobs"] = json!([])
                    }
                }
                if !self.plan["calendar"].is_array() || !self.plan["jobs"].is_array() {
                    self.plan = Value::Null;
                    self.notice = "Cannot edit this file. Check automation.json.".into()
                }
            }
        }
    }
    fn work(
        &mut self,
        ctx: &egui::Context,
        f: impl FnOnce(&LocalConfig) -> Result<Outcome, String> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let local = self.local.clone();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(f(&local));
            ctx.request_repaint();
        });
    }
    fn older(&self) -> Option<i64> {
        if self.searched.as_ref() != Some(&self.query) {
            return None;
        }
        self.items.last()?["next_before"]
            .as_i64()
            .filter(|n| *n > 0)
    }
    fn query(&mut self, ctx: &egui::Context, args: Vec<String>) {
        self.confirm = None;
        // Keep private search terms off the process command line.
        let search = (args[0] == "inbox-stdin").then(|| self.query.clone());
        self.work(ctx, move |local| {
            let mut cmd = command(local)?;
            cmd.args(&args);
            let o = if let Some(input) = &search {
                if input.len() > 4096 {
                    return Err("Shorten the search to at most 4096 bytes.".into());
                }
                let mut child = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| e.to_string())?;
                let sent = child
                    .stdin
                    .take()
                    .expect("piped input")
                    .write_all(input.as_bytes());
                let output = child.wait_with_output().map_err(|e| e.to_string())?;
                sent.map_err(|_| "Could not send the search to the local engine.")?;
                output
            } else {
                cmd.output().map_err(|e| e.to_string())?
            };
            if !o.status.success() {
                return Err(
                    "Could not read or release that item. Check the local engine and refresh."
                        .into(),
                );
            }
            if args[0] == "retry" {
                return Ok(Outcome::Released);
            }
            let rows = String::from_utf8_lossy(&o.stdout)
                .lines()
                .take(200)
                .map(serde_json::from_str)
                .collect::<Result<Vec<Value>, _>>()
                .map_err(|_| "Unexpected engine response")?;
            Ok(Outcome::Rows(rows, search))
        });
    }
    fn serialize_plan(&self, start: u64) -> Result<Vec<u8>, String> {
        let mut plan = self.plan.clone();
        if self.timer {
            if self.duration == 0 || (self.down == 0 && self.up == 0) {
                return Err("Set a duration and at least one nonzero speed.".into());
            }
            plan["temporary"] = json!({"expires_at":start+u64::from(self.duration)*60,"download_kib":self.down,"upload_kib":self.up});
        }
        serde_json::to_vec_pretty(&plan).map_err(|_| "Could not save the schedule.".into())
    }
    fn edit(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Temporary speed limit");
        if let Some(until) = self.plan["temporary"]["expires_at"].as_u64() {
            let seconds = until.saturating_sub(now());
            ui.horizontal_wrapped(|ui| {
                ui.label(if seconds > 0 {
                    format!(
                        "{} min left · ↓ {} KiB/s · ↑ {} KiB/s",
                        seconds.div_ceil(60),
                        self.plan["temporary"]["download_kib"],
                        self.plan["temporary"]["upload_kib"]
                    )
                } else {
                    "Timer expired".to_owned()
                });
                if ui.button("Remove timer on save").clicked() {
                    if let Some(plan) = self.plan.as_object_mut() {
                        plan.remove("temporary");
                    }
                    self.timer = false;
                }
            });
        }
        ui.checkbox(&mut self.timer, "Start a new timer when I save");
        if self.timer {
            ui.horizontal_wrapped(|ui| {
                for (name, v, min, suffix) in [
                    ("Duration", &mut self.duration, 1, " min"),
                    ("Download", &mut self.down, 0, " KiB/s"),
                    ("Upload", &mut self.up, 0, " KiB/s"),
                ] {
                    let id = ui.label(name).id;
                    ui.add(egui::DragValue::new(v).range(min..=u32::MAX).suffix(suffix))
                        .labelled_by(id);
                }
            });
            ui.weak("Enable local automation to apply the timer. Expiry restores the previous speeds unless you changed them.");
        }
        ui.separator();
        ui.heading("Weekly speed limits");
        ui.label("Windows may cross midnight. The lowest nonzero limit wins in each direction. Zero means unlimited.");
        if self.plan.get("quiet").is_some() {
            ui.label("The original quiet window also applies. It will be preserved.");
        }
        let mut remove = None;
        if let Some(windows) = self.plan["calendar"].as_array_mut() {
            for (i, win) in windows.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let mut days = win["days"].as_array().cloned().unwrap_or_default();
                            for (k, label) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                                .iter()
                                .enumerate()
                            {
                                let day = json!(k + 1);
                                let set = days.contains(&day);
                                if ui.selectable_label(set, *label).clicked() {
                                    if set {
                                        days.retain(|d| *d != day)
                                    } else {
                                        days.push(day.clone())
                                    }
                                }
                            }
                            win["days"] = Value::Array(days);
                            if ui.button("Remove window").clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (field, label, width) in [
                                ("timezone", "Time zone", 150.),
                                ("start", "From", 52.),
                                ("end", "To", 52.),
                            ] {
                                let mut text = win[field].as_str().unwrap_or("").to_owned();
                                let name = ui.label(label);
                                if ui
                                    .add(egui::TextEdit::singleline(&mut text).desired_width(width))
                                    .labelled_by(name.id)
                                    .changed()
                                {
                                    win[field] = json!(text)
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            for (field, label) in
                                [("download_kib", "Download"), ("upload_kib", "Upload")]
                            {
                                let mut n = win[field].as_u64().unwrap_or(0);
                                let name = ui.label(label);
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut n)
                                            .range(0..=u32::MAX as u64)
                                            .suffix(" KiB/s"),
                                    )
                                    .labelled_by(name.id)
                                    .changed()
                                {
                                    win[field] = json!(n)
                                }
                            }
                        });
                        #[cfg(target_os = "linux")]
                        ui.horizontal_wrapped(|ui| {
                            let mut audio = win["audio_playing"].as_bool().unwrap_or(false);
                            if ui.checkbox(&mut audio, "During audio playback").changed() {
                                win["audio_playing"] = json!(audio)
                            }
                            for (label, power) in [
                                ("Any power", Value::Null),
                                ("Battery", json!(true)),
                                ("Charging or full", json!(false)),
                            ] {
                                if ui
                                    .selectable_label(win["on_battery"] == power, label)
                                    .clicked()
                                {
                                    win["on_battery"] = power
                                }
                            }
                            let mut text = win["interface_up"].as_str().unwrap_or("").to_owned();
                            let name = ui.label("Active interface");
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut text)
                                        .desired_width(80.)
                                        .hint_text("Any"),
                                )
                                .labelled_by(name.id)
                                .changed()
                            {
                                win["interface_up"] = if text.is_empty() {
                                    Value::Null
                                } else {
                                    json!(text)
                                }
                            }
                        });
                    });
                });
            }
            if let Some(i) = remove {
                windows.remove(i);
            }
            if windows.len() < 32 && ui.button("Add time window").clicked() {
                windows.push(json!({"timezone":"UTC","days":[1,2,3,4,5,6,7],"start":"18:00","end":"23:00","upload_kib":512,"download_kib":4096}));
            }
        }
        ui.heading("Scheduled sources");
        ui.label("Adding a feed authorizes a request every 15 minutes. Its URL stays in the private plan. Save titles and hashes locally without starting any downloads.");
        let mut drop_job = None;
        if let Some(jobs) = self.plan["jobs"].as_array_mut() {
            for (i, job) in jobs.iter_mut().enumerate() {
                ui.push_id(("job", i), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} · {}",
                            job["id"].as_str().unwrap_or("?"),
                            job["task"]["kind"].as_str().unwrap_or("?")
                        ));
                        if job["task"]["kind"] == "feed" {
                            let mut keep = job["task"]["save_results"].as_bool().unwrap_or(false);
                            if ui
                                .add_enabled(
                                    job["task"]["inbox_only"] != true,
                                    egui::Checkbox::new(&mut keep, "Save results"),
                                )
                                .changed()
                            {
                                job["task"]["save_results"] = json!(keep);
                            }
                            if ui.button("Remove feed").clicked() {
                                drop_job = Some(i);
                            }
                        }
                    })
                });
            }
            if let Some(i) = drop_job {
                jobs.remove(i);
            }
            ui.horizontal_wrapped(|ui|{
                let name=ui.label("Feed ID");
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(100.)).labelled_by(name.id);
                let url=ui.label("HTTPS address");
                ui.add(egui::TextEdit::singleline(&mut self.feed).password(true).desired_width(180.)).labelled_by(url.id);
                if ui.button("Add to inbox").clicked(){
                    jobs.push(json!({"id":self.name.trim(),"every_seconds":900,"task":{"kind":"feed","url":self.feed.trim(),"save_results":true,"inbox_only":true}}));
                    self.name.clear();self.feed.clear();
                }
            });
        }
        if ui.button("Validate and save schedule").clicked() {
            let bytes = match self.serialize_plan(now()) {
                Ok(bytes) => bytes,
                Err(msg) => {
                    self.notice = msg;
                    return;
                }
            };
            let previous = self.original.clone();
            self.work(ctx, move |local| {
                save(local, &bytes, &previous)?;
                Ok(Outcome::Saved(bytes))
            });
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if let Some(channel) = &self.pending {
            match channel.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                status => {
                    self.pending = None;
                    self.notice = match status {
                        Ok(Ok(Outcome::Rows(rows, search))) => {
                            self.searched = search;
                            self.items = rows;
                            format!("{} results on this page", self.items.len())
                        }
                        Ok(Ok(Outcome::Saved(bytes))) => {
                            self.plan = serde_json::from_slice(&bytes).expect("validated schedule");
                            self.original = bytes;
                            self.timer = false;
                            if self.local.automation {
                                "Saved. The local engine checks for changes between runs.".into()
                            } else {
                                "Saved. Enable the local schedule in Settings to run it.".into()
                            }
                        }
                        Ok(Ok(Outcome::Released)) => {
                            self.items.clear();
                            "Released for the next scan.".into()
                        }
                        Ok(Err(e)) => e,
                        _ => "Job stopped. Check the original file.".into(),
                    }
                }
            }
        }
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Local automation").open(&mut open).default_width(590.).vscroll(true).show(ctx,|ui|{
            if self.pending.is_some(){ui.spinner();return}
            if !self.notice.is_empty(){ui.label(&self.notice);}
            if self.plan.is_object(){self.edit(ui,ctx);}
            ui.separator();
            ui.heading("Feed inbox and interrupted jobs");
            ui.horizontal_wrapped(|ui|{
                let name=ui.label("Title contains");
                ui.add(egui::TextEdit::singleline(&mut self.query).desired_width(180.)).labelled_by(name.id);
                if ui.button("Search saved titles").clicked(){self.query(ctx,vec!["inbox-stdin".into()]);}
                if let Some(before)=self.older(){
                    if ui.button("Older results").clicked(){self.query(ctx,vec!["inbox-stdin".into(),before.to_string()]);}
                }
                if ui.button("Review jobs").clicked(){self.query(ctx,vec!["review".into()]);}
            });
            let mut retry=None;
            for row in &self.items{
                let key=row["receipt"].as_str().unwrap_or_default();
                ui.push_id(key,|ui|{
                    ui.separator();
                    ui.label(format!("{} · {} · {}",row["job"].as_str().unwrap_or(""),row["status"].as_str().unwrap_or(""),row["title"].as_str().unwrap_or("")));
                    if let Some(hash)=row["hash"].as_str(){if ui.button("Copy info hash").clicked(){ctx.copy_text(hash.to_owned())}}
                    if ui.button("Copy receipt").clicked(){ctx.copy_text(key.into())}
                    if matches!(row["kind"].as_str(),Some("watch"|"feed")){
                        if self.confirm.as_deref()==Some(key){
                            ui.label("Check the library first. Retrying may repeat a previous submission.");
                            if ui.button("I checked the library. Retry next scan").clicked(){retry=Some(key.to_string())}
                        }else if ui.button("Review retry").clicked(){self.confirm=Some(key.into())}
                    }
                });
            }
            if let Some(key)=retry{self.query(ctx,vec!["retry".into(),key])}
        });
        self.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inbox_continuation_belongs_to_the_last_successful_search() {
        let mut state = Schedule {
            query: "été".into(),
            searched: Some("été".into()),
            items: vec![json!({"next_before":451})],
            ..Default::default()
        };
        assert_eq!(state.older(), Some(451));
        state.query = "other".into();
        assert_eq!(state.older(), None);
        state.query = "été".into();
        state.items = vec![json!({})];
        assert_eq!(state.older(), None);
    }
    #[test]
    fn temporary_timer_is_fixed_at_save_and_not_extended_on_ordinary_edits() {
        let mut draft = Schedule {
            timer: true,
            duration: 5,
            down: 17,
            up: 0,
            plan: json!({}),
            ..Default::default()
        };
        let first: Value = serde_json::from_slice(&draft.serialize_plan(100).unwrap()).unwrap();
        assert_eq!(first["temporary"]["expires_at"], 400);
        draft.timer = false;
        draft.plan = first;
        let saved: Value = serde_json::from_slice(&draft.serialize_plan(175).unwrap()).unwrap();
        assert_eq!(saved["temporary"]["expires_at"], 400);
        draft.timer = true;
        draft.down = 0;
        assert!(draft.serialize_plan(175).is_err());
    }
    #[test]
    fn calendar_rejects_invalid_times_and_stale_writes() {
        let Ok(binary) = std::env::var("TORRENTNGD_BIN") else {
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let local = LocalConfig {
            binary,
            data_dir: d.path().display().to_string(),
            ..Default::default()
        };
        std::fs::write(
            d.path().join("engine-config.toml"),
            format!("[daemon]\nsession_dir='{}'\n", d.path().display()),
        )
        .unwrap();
        assert!(save(&local, br#"{"calendar":[{}]}"#, b"").is_err());
        let plan = br#"{"calendar":[],"jobs":[]}"#;
        save(&local, plan, b"").unwrap();
        assert!(save(&local, br#"{"calendar":[]}"#, b"").is_err());
        assert_eq!(read(&file(&local)).unwrap(), plan);
    }
}
