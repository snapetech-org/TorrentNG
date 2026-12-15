//! Local-only tools. No web listener, arbitrary command entry, or implicit transfer
//! of the desktop login. Local access is pinned to the desktop configuration. Remote jobs require explicit credentials.
use eframe::egui;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{sync_channel, Receiver},
    time::{Duration, Instant},
};

struct Tool {
    title: &'static str,
    note: &'static str,
    script: &'static str,
    args: &'static str,
    write: Option<(&'static str, &'static str)>,
}

const fn tool(
    title: &'static str,
    note: &'static str,
    script: &'static str,
    args: &'static str,
    write: Option<(&'static str, &'static str)>,
) -> Tool {
    Tool {
        title,
        note,
        script,
        args,
        write,
    }
}

// $fields are single arguments, even if they include spaces. The read-only
// form and the corresponding confirmed action are specified together.
static TOOLS: &[Tool] = &[
    tool("Try a download","Two temporary libraries exchange 48 KiB on this computer. No public tracker or existing downloads. Both temporary folders are removed when the test ends. The two peer listeners use the engine's normal binding policy.","practice_download","$daemon",None),
    tool("Create a torrent","Choose a file or folder to share. Use a fresh .torrent filename outside that folder. Private torrents require a tracker list. Only share files you intend to make available.","tng_library","create $source $output --format $format ?private ?trackers",Some(("Create torrent",""))),
    tool("Seed existing files","Use the local desktop engine. Choose a .torrent and its exact save folder. Preview verifies the original files. Starting shares them with peers and contacts the configured trackers after a second local check. Keep other writers stopped.","tng_library","seed $torrent $root --desktop-config @desktop",Some(("Verify and start sharing","--confirm @review"))),
    tool("Check a migration","Choose a .torrent file or a directory of them. Find existing data by name and size, then verify pieces. The source remains untouched.","tng_library","rehearse $source $root --scan --verify",None),
    tool("Adopt a partial download","Choose the original torrent, a folder to search and a separate staging folder. Preview verifies candidates. Confirmation makes independent copies, adds a paused transfer to this computer and rechecks it. Review missing data before starting.","tng_library","adopt $torrent $root --staging $staging --desktop-config @desktop ?matches",Some(("Copy, add paused and verify","--confirm @review"))),
    tool("Find existing files","Verify candidates including renamed files. Optionally copy verified files into a fresh directory inside the staging folder. The originals stay in place.","tng_library","recover $torrent $root",Some(("Copy verified files","--copy-to $staging"))),
    tool("Create a backup key","Save the private identity outside the download and session folders. Keep a separate secure copy. The public recipient will fill in automatically.","tng_state","keygen $newkey",Some(("Create private key",""))),
    tool("Back up my library","Inspect the configuration and state first. The encrypted backup includes credentials and resume information. Downloaded files are excluded. Keep the private key separately.","tng_state","inspect $config",Some(("Encrypt backup","=backup $config $newarchive --recipient $recipient"))),
    tool("Verify or restore","Check the archive and database first. Restore creates a new staging folder only. Keep the old session and check paths and payloads before switching.","tng_state","verify $archive --identity $identity",Some(("Restore into new folder","=restore $archive --identity $identity $target"))),
    tool("Import an existing library","Stop the source client. Choose its metadata folder, an approved download root and a new private staging folder. Existing files stay in place. Resume hints are verified.","tng_state","stage $daemon $client $source $root $target ?remap",Some(("Stage paused","--confirm @review"))),
    tool("Switch libraries","Stop the original engine first. Select its configuration and the staged folder. Rechecks each existing payload. Unverified bytes may need downloading. Leave the original folder in place.","tng_state","cutover $config $staging",Some(("Select staged library","--confirm @review"))),
    tool("Roll back library","Stop the engine. Choose the original configuration. The next launch uses the original library. Changes to downloaded files are shared and cannot be undone here.","tng_state","rollback $config",Some(("Select original library","--confirm @review"))),
    tool("Compare servers","Read each named server's capacity and destination from a local profiles file. Tokens stay in their own files.","tng_targets","$profiles list",None),
    tool("Send to a server","Check for duplicates, space and the destination on the named server. The new entry will stay paused.","tng_targets","$profiles send $server $torrent",Some(("Send paused","--apply"))),
    tool("Check Sonarr or Radarr","Read a manager profile and the corresponding TorrentNG server. Check the client address, category, storage, library separation and path visibility without changing either service. The optional alias is the host name used inside the manager.","tng_targets","$profiles manager $server $manager_url $manager_key $client_name ?alias",None),
    tool("Test integration","Compare native and qBittorrent catalogues, paths, labels and identities on one server. This is read only.","tng_targets","$profiles compare $server",None),
    tool("Check WebUI Bridge","Check the Bridge connection to its upstream client, cache health and catalogue access. Use a Bridge token file. Only status and the backend type are displayed.","tng_remote","@remote bridge",None),
    tool("Invite a device","Review paired devices first. Give a new device its own name and a private invitation file. Playback devices only signal media activity. Only inbox devices require a fixed server folder. The invitation expires in five minutes.","tng_remote","@remote devices",Some(("Create invitation","=@remote invite $device $role $newinvite ?destination"))),
    tool("Pair this device","Verify the server address independently. Choose the invitation and a new private token file. Select that token file in Server profiles to connect.","tng_remote","--url $url claim $invite $newtoken",Some(("Use invitation",""))),
    tool("Review or revoke devices","Preview the paired and pending devices. Enter the exact device name to revoke its access. Leave the name blank for a read-only preview.","tng_remote","@remote devices",Some(("Revoke device","=@remote revoke $device"))),
    tool("Download server schedule","Choose a new private file. It may contain feed credentials. Edit only the plan, keeping the server and revision intact.","tng_remote","@remote pull $newplan",Some(("Save private copy",""))),
    tool("Update server schedule","Review the edited file and preview current job status. The server rejects a stale revision. Check status after the next scheduler pass.","tng_remote","@remote status",Some(("Apply schedule","=@remote apply $plan"))),
    tool("Search server inbox","Look up feed and watch-folder entries on the server. Leave the search blank for recent entries.","tng_remote","@remote inbox ?query ?before",None),
    tool("Review or retry server jobs","Preview the run status and review queue. Check for an existing submission before releasing its receipt for the next scan.","tng_remote","@remote status",Some(("Release receipt","=@remote retry -- $receipt"))),
    tool("Rotate private trackers","Use a private JSON file with server, from, to and hashes. For this computer set server to desktop. Verify the site, hashes and tiers. Each transfer is saved independently.","tng_remote","@api rotate $rotation",Some(("Apply reviewed changes","@rotation"))),
    tool("Support report","Review local diagnostic counts and timings. Select the sections to copy. No report is transmitted.","tng_ops","@api doctor",None),
    tool("Watch a folder","Preview stable .torrent files. Each run imports eligible files paused and records receipts for this server. Repeat manually or use a timer.","tng_ops","@api watch $root --ledger $ledger --destination $destination",Some(("Import paused","--apply"))),
    tool("Check a feed","Fetch the URL in a private text file. Preview matching RSS or Atom items against the server's rules before submitting.","tng_ops","@api feed $address --ledger $ledger",Some(("Submit matches","--apply"))),
    tool("Quiet hours","Evaluate a local schedule including its playback override. Enable repetition to follow transitions and restore earlier limits while Desktop runs.","tng_ops","@api schedule $schedule --ledger $ledger",Some(("Apply current period","--apply"))),
    tool("Replay rules","Test proposed changes against retained events. Reports conflicts and missing evidence. No rule is executed.","tng_ops","@api replay $event --days $days ?rules",None),
    tool("Seeding advice","Review upload ratios and connected seed counts. These are local observations. This will never pause or delete anything.","tng_ops","@api seeds --ratio $ratio",None),
    tool("Check tracker rules","Compare policy and credit reports before stopping, removing or comparing a torrent. Copy the hash from the correct server.","tng_ops","@api commitments $policy $hash $action",None),
    tool("Finish this file first","Choose a wanted file by its original index. The daemon restores priority on completion, pause or expiry even if you close Desktop. Set a priority manually to cancel the timer.","tng_finish","@api $hash $index --ledger $ledger --minutes $minutes",Some(("Boost priority","--apply"))),
    tool("Restore priority","Use the same server, ledger, torrent and file index as the interrupted legacy foreground boost. A manual priority change is preserved.","tng_finish","@api $hash $index --ledger $ledger",Some(("Restore priority","--restore"))),
    tool("Publish a media copy","Linux only. Verify the whole transfer, stage a separate copy, recheck it and publish without replacing an existing destination. Use a staging folder on the inbox filesystem.","tng_publish","@api $torrent --source $root --staging $staging --inbox $inbox",Some(("Publish verified copy","--apply"))),
];

fn label(key: &str) -> &str {
    match key {
        "daemon" => "Engine executable",
        "source" => "File or folder",
        "output" => "New .torrent file",
        "format" => "Torrent format",
        "trackers" => "Tracker list (optional)",
        "private" => "Private torrent",
        "root" => "Data folder",
        "staging" => "Staging folder",
        "matches" => "Optional file choices (TOML)",
        "target" => "New staging folder",
        "client" => "Source client",
        "remap" => "Optional old path=new path",
        "torrent" => "Torrent file",
        "newkey" => "New private key file",
        "identity" => "Private key file",
        "config" => "Daemon configuration",
        "newarchive" => "New encrypted archive",
        "recipient" => "Public recipient (age1…)",
        "archive" => "Encrypted archive",
        "profiles" => "Server profiles",
        "manager_url" => "Sonarr or Radarr URL",
        "manager_key" => "Manager API key file",
        "client_name" => "Download client name",
        "alias" => "Optional internal host name",
        "server" => "Server name",
        "device" => "Device name",
        "role" => "Access",
        "newinvite" => "New private invitation file",
        "invite" => "Invitation file",
        "newtoken" => "New private token file",
        "plan" => "Edited schedule file",
        "newplan" => "New private schedule file",
        "query" => "Search (optional)",
        "before" => "Before cursor (optional)",
        "receipt" => "Receipt to release",
        "rotation" => "Private tracker changes (JSON)",
        "url" => "Server address",
        "token" => "API token file",
        "ledger" => "Job history database",
        "destination" => "Server folder",
        "address" => "Feed URL file",
        "schedule" => "Schedule file",
        "event" => "Event types (comma-separated)",
        "days" => "Days to review",
        "rules" => "Proposed rules (optional)",
        "ratio" => "Target ratio",
        "policy" => "Tracker policy file",
        "hash" => "Torrent hash",
        "index" => "File index",
        "minutes" => "Duration in minutes",
        "action" => "Proposed action",
        "inbox" => "Media inbox",
        _ => key,
    }
}
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split_ascii_whitespace().flat_map(|word| {
        if matches!(word, "@api" | "@remote") {
            vec!["--url", "$url", "--token-file", "$token"]
        } else {
            vec![word]
        }
    })
}
fn fields(tool: &Tool) -> Vec<&'static str> {
    let mut out = Vec::new();
    for token in tokens(tool.args).chain(tokens(tool.write.map_or("", |w| w.1))) {
        if let Some(k) = token.strip_prefix(['$', '?']) {
            if !out.contains(&k) {
                out.push(k)
            }
        }
    }
    out
}

type Values = BTreeMap<&'static str, String>;
fn arguments(tool: &Tool, values: &Values, write: bool) -> Result<Vec<String>, String> {
    let mut words = vec![tool.args];
    if write {
        let (_, extra) = tool.write.ok_or("This tool is read only.")?;
        if let Some(replacement) = extra.strip_prefix('=') {
            words.clear();
            words.push(replacement)
        } else {
            words.push(extra)
        }
    } else if tool.write.is_some_and(|(_, extra)| extra.is_empty()) {
        return Err("Confirmation required.".into());
    }
    let mut args = Vec::new();
    let local = tool.args.contains("@api") && values.get("local").is_some_and(|s| !s.is_empty());
    for token in words.into_iter().flat_map(tokens) {
        if token == "@desktop" {
            let config = values
                .get("desktop_config")
                .filter(|s| !s.trim().is_empty() && !s.starts_with('-') && !s.contains('\0'))
                .ok_or("Start the local desktop engine first.")?;
            args.push(config.clone());
            continue;
        }
        if token == "@rotation" {
            let receipt = values
                .get("rotation_review")
                .filter(|s| valid_receipt(s))
                .ok_or("Preview the tracker selection first.")?;
            args.push(format!("--confirm={receipt}"));
            continue;
        }
        if token == "@review" {
            let digest = values
                .get("seed_review")
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("Verify the files and review the preview first.")?;
            args.push(digest.clone());
            continue;
        }
        if local {
            match token {
                "--url" => {
                    let Some(config) = values
                        .get("desktop_config")
                        .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    else {
                        return Err("Start the local desktop engine first.".into());
                    };
                    args.push("--desktop-config".to_string());
                    args.push(config.clone());
                    continue;
                }
                "$url" | "--token-file" | "$token" => continue,
                _ => {}
            }
        }
        if let Some(key) = token.strip_prefix(['$', '?']) {
            let value = values.get(key).map_or("", String::as_str);
            if token.starts_with('?') {
                if value.is_empty() {
                    continue;
                }
                args.push(format!("--{key}"));
                if key == "private" {
                    continue;
                }
            }
            let encoded_receipt =
                key == "receipt" && valid_receipt(value) && args.last().is_some_and(|s| s == "--");
            if value.trim().is_empty()
                || (value.starts_with('-') && !encoded_receipt)
                || value.contains('\0')
            {
                return Err(format!("Check the {} field.", label(key)));
            }
            args.push(value.to_string());
        } else {
            args.push(token.to_owned())
        }
    }
    Ok(args)
}

fn valid_receipt(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn directory() -> Option<PathBuf> {
    let base = std::env::current_exe().ok()?.parent()?.to_owned();
    let mut dirs = vec![
        base.join("tools"),
        base.join("../lib/torrentng-desktop/tools"),
        base.join("../Resources/tools"),
    ];
    if cfg!(debug_assertions) {
        dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts"))
    }
    dirs.into_iter()
        .find(|dir| dir.join("practice_download.py").is_file())
}
enum Message {
    Pick(&'static str, Option<PathBuf>),
    Line(String),
    Finish(bool, String),
}

fn run(tool: &Tool, args: Vec<String>, mut output: impl FnMut(String)) -> Result<bool, String> {
    if tool.script == "practice_download" {
        return crate::practice::run(args.first().ok_or("Engine executable unavailable")?, output);
    }
    let dir = directory().ok_or("Install the tools folder from the matching desktop bundle.")?;
    let path = dir.join(format!("{}.py", tool.script));
    if !path.is_file() {
        return Err("The matching helper is missing. Reinstall the desktop bundle.".into());
    }
    let python = std::env::var_os("TORRENTNG_PYTHON")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "python.exe".into()
            } else {
                "python3".into()
            }
        });
    let mut cmd = Command::new(python);
    // Disallow imports from the calling directory or PYTHONPATH. Trust only
    // installed packages and the matching desktop bundle's helpers.
    cmd.args(["-E","-P","-B","-u","-c","import sys,runpy,os;sys.argv=sys.argv[1:];sys.path.insert(0,os.path.dirname(sys.argv[0]));runpy.run_path(sys.argv[0],run_name='__main__')"])
       .arg(path).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd.spawn().map_err(|_| {
        "Install Python 3.11 or newer or set TORRENTNG_PYTHON to the interpreter path."
    })?;
    let stream = child.stdout.take().ok_or("No output stream")?;
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        output(line);
    }
    let status = child
        .wait()
        .map_err(|_| "Could not confirm the final result.")?;
    Ok(status.success())
}

struct Recurring {
    task: usize,
    args: Vec<String>,
    period: Duration,
    next: Instant,
    pending: Option<Receiver<Result<String, String>>>,
    latest: String,
    stopped: bool,
}
impl Recurring {
    fn tick(&mut self, ctx: &egui::Context) {
        if let Some(receive) = &self.pending {
            use std::sync::mpsc::TryRecvError;
            match receive.try_recv() {
                Ok(Ok(report)) => self.latest = report,
                Ok(Err(reason)) => {
                    self.latest = reason;
                    self.stopped = true;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_secs(1));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.stopped = true;
                    self.latest = "Worker stopped. Check the ledger.".into();
                }
            }
            self.pending = None;
            self.next = Instant::now() + self.period;
        }
        if self.stopped {
            return;
        }
        if self.next > Instant::now() {
            ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
            return;
        }
        let args = self.args.clone();
        let tool = &TOOLS[self.task];
        let (tx, rx) = sync_channel(1);
        self.pending = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut summary = String::new();
            let result = run(tool, args, |line| {
                if summary.len() < 8192 {
                    summary.push_str(&line);
                    summary.push('\n')
                }
            });
            let status = match result {
                Ok(true)
                    if !summary.contains("manual change detected")
                        && !summary.contains("\"unconfirmed\"") =>
                {
                    Ok(summary)
                }
                Ok(_) => Err(format!(
                    "Stopped for review. Check the server and ledger.\n{summary}"
                )),
                Err(reason) => Err(reason),
            };
            let _ = tx.send(status);
            ctx.request_repaint();
        });
    }
}

pub struct Toolbox {
    open: bool,
    selected: usize,
    repeating: Vec<Recurring>,
    values: Values,
    ready: bool,
    confirm: bool,
    running: Option<Receiver<Message>>,
    output: String,
    status: String,
    report: BTreeMap<String, (bool, serde_json::Value)>,
}
impl Default for Toolbox {
    fn default() -> Self {
        Self {
            open: false,
            selected: 0,
            repeating: Vec::new(),
            values: [
                ("format", "hybrid"),
                ("role", "viewer"),
                ("client", "qbittorrent"),
                ("event", "torrent_added"),
                ("days", "7"),
                ("minutes", "30"),
                ("index", "0"),
                ("ratio", "1.5"),
                ("action", "stop"),
                ("url", "http://127.0.0.1:8080"),
            ]
            .into_iter()
            .map(|(k, v)| (k, v.into()))
            .collect(),
            ready: false,
            confirm: false,
            running: None,
            output: String::new(),
            status: String::new(),
            report: BTreeMap::new(),
        }
    }
}
impl Toolbox {
    pub fn practice(&mut self, config: &crate::config::Config, ctx: &egui::Context) {
        self.open(config, None);
        if self.running.is_none() {
            self.selected = 0;
            self.launch(false, ctx);
        }
    }
    pub fn open(&mut self, config: &crate::config::Config, selected: Option<&String>) {
        self.open = true;
        if self.running.is_some() {
            return;
        }
        if let Some(path) = crate::backend::find_binary(&config.local.binary) {
            self.values
                .entry("daemon")
                .or_insert_with(|| path.display().to_string());
        }
        let base = if config.local.data_dir.trim().is_empty() {
            crate::config::data_dir()
        } else {
            PathBuf::from(&config.local.data_dir)
        };
        self.values.insert(
            "desktop_config",
            base.join("engine-config.toml").display().to_string(),
        );
        self.values.insert(
            "local",
            if config.mode == crate::config::BackendMode::Local {
                "yes".into()
            } else {
                String::new()
            },
        );
        self.values
            .entry("profiles")
            .or_insert_with(|| crate::profiles::path().display().to_string());
        if config.mode == crate::config::BackendMode::Remote && !config.remote.profile.is_empty() {
            self.values.insert("server", config.remote.profile.clone());
        }
        self.values
            .entry("ledger")
            .or_insert_with(|| base.join("library-jobs.db").display().to_string());
        self.values
            .entry("config")
            .or_insert_with(|| base.join("engine-config.toml").display().to_string());
        if let Some(hash) = selected {
            self.values.insert("hash", hash.clone());
        }
        self.ready = false;
        self.confirm = false;
    }
    fn reset(&mut self) {
        self.values.remove("seed_review");
        self.values.remove("rotation_review");
        self.ready = false;
        self.confirm = false;
        self.output.clear();
        self.report.clear();
        self.status.clear();
    }
    fn launch(&mut self, write: bool, ctx: &egui::Context) {
        let tool = &TOOLS[self.selected];
        let args = match arguments(tool, &self.values, write) {
            Ok(args) => args,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        self.reset();
        self.status = "Working…".into();
        let (tx, rx) = sync_channel(32);
        self.running = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = run(tool, args, |line| {
                let _ = tx.send(Message::Line(line));
                ctx.request_repaint();
            });
            let ok = matches!(result, Ok(true));
            let message = match result {
                Ok(true) => "Finished".into(),
                Ok(false) => {
                    "Needs review. Check the results, required packages, permissions and inputs."
                        .into()
                }
                Err(e) => e,
            };
            let _ = tx.send(Message::Finish(ok && !write, message));
            ctx.request_repaint();
        });
    }
    fn pick(&mut self, key: &'static str, folder: bool, save: bool, ctx: &egui::Context) {
        let (tx, rx) = sync_channel(1);
        self.running = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let dialog = rfd::FileDialog::new().set_title(label(key));
            let path = if folder {
                dialog.pick_folder()
            } else if save {
                dialog.save_file()
            } else {
                dialog.pick_file()
            };
            let _ = tx.send(Message::Pick(key, path));
            ctx.request_repaint();
        });
    }
    fn poll(&mut self) {
        while let Some(msg) = self.running.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match msg {
                Message::Pick(key, path) => {
                    self.running = None;
                    if let Some(path) = path {
                        self.values.insert(key, path.display().to_string());
                        self.reset();
                    }
                }
                Message::Line(line) => {
                    if self.output.len().saturating_add(line.len()) > 65536 {
                        self.output.clear();
                        self.output.push_str("Showing the most recent output…\n");
                    }
                    self.output.extend(line.chars().take(65536));
                    self.output.push('\n');
                }
                Message::Finish(ready, message) => {
                    self.running = None;
                    self.ready = ready;
                    self.status = message;
                    let tool = &TOOLS[self.selected];
                    if tool.script == "tng_state" && tool.args.starts_with("keygen") {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&self.output) {
                            if let Some(s) = v["recipient"].as_str() {
                                self.values.insert("recipient", s.to_owned());
                            }
                        }
                    }
                    if tool.write.is_some_and(|(_, args)| args.contains("@review")) && ready {
                        let preview = serde_json::from_str::<serde_json::Value>(&self.output).ok();
                        match preview
                            .as_ref()
                            .and_then(|v| v["review"].as_str())
                            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        {
                            Some(digest) => {
                                self.values.insert("seed_review", digest.to_owned());
                                if let Some(mut review) = preview {
                                    if let Some(values) = review.as_object_mut() {
                                        values.remove("review");
                                    }
                                    self.output =
                                        serde_json::to_string_pretty(&review).unwrap_or_default();
                                }
                            }
                            None => {
                                self.ready = false;
                                self.status =
                                    "Could not verify the preview. Check the files and try again."
                                        .into();
                            }
                        }
                    }
                    if tool.write.is_some_and(|(_, args)| args == "@rotation") && ready {
                        let mut preview = serde_json::from_str::<serde_json::Value>(&self.output)
                            .unwrap_or_default();
                        let receipt = preview
                            .as_object_mut()
                            .and_then(|obj| obj.remove("receipt"));
                        if let Some(digest) = receipt
                            .as_ref()
                            .and_then(|v| v.as_str())
                            .filter(|s| valid_receipt(s))
                        {
                            self.values.insert("rotation_review", digest.to_owned());
                            self.output =
                                serde_json::to_string_pretty(&preview).unwrap_or_default();
                        } else {
                            self.ready = false;
                            self.status="The tracker review is missing or incomplete. Preview a smaller selection.".into();
                        }
                    }
                    if tool.args == "@api doctor" {
                        if let Ok(sections) = serde_json::from_str::<
                            BTreeMap<String, serde_json::Value>,
                        >(&self.output)
                        {
                            self.report =
                                sections.into_iter().map(|(k, v)| (k, (true, v))).collect();
                        }
                    }
                }
            }
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll();
        for job in &mut self.repeating {
            job.tick(ctx);
        }
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Library tools")
            .open(&mut open)
            .default_width(610.0)
            .resizable(true)
            .vscroll(true)
            .show(ctx, |ui| {
                self.contents(ui, ctx);
            });
        self.open = open;
    }

    fn contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.repeating.is_empty() {
            ui.strong("Repeating while Desktop runs");
            self.repeating.retain_mut(|job| {
                let mut keep = true;
                ui.horizontal(|ui| {
                    ui.label(TOOLS[job.task].title);
                    if job.pending.is_some() {
                        ui.spinner();
                    } else if job.stopped {
                        ui.label("Stopped");
                    } else {
                        ui.label(format!(
                            "Next in {} s",
                            job.next.saturating_duration_since(Instant::now()).as_secs()
                        ));
                    }
                    if ui
                        .button(if job.stopped {
                            "Dismiss"
                        } else {
                            "Stop repeating"
                        })
                        .clicked()
                    {
                        job.stopped = true;
                        keep = job.pending.is_some();
                    }
                });
                if !job.latest.is_empty() {
                    ui.push_id(job.task, |ui| {
                        ui.collapsing("Last result", |ui| ui.monospace(&job.latest))
                    });
                }
                keep
            });
            ui.separator();
        }
        let busy = self.running.is_some();
        ui.add_enabled_ui(!busy,|ui|{
                let old=self.selected;
                egui::ComboBox::from_label("Task").selected_text(TOOLS[self.selected].title).show_ui(ui,|ui|{
                    for (idx,tool) in TOOLS.iter().enumerate(){ui.selectable_value(&mut self.selected,idx,tool.title);}
                });
                if self.selected!=old {self.reset();}
                let tool=&TOOLS[self.selected];
                ui.add_space(6.0);
                ui.label(tool.note);
                ui.add_space(8.0);
                let before=self.values.clone();
                let mut local=tool.args.contains("@api") && self.values.get("local").is_some_and(|s|!s.is_empty());
                if tool.args.contains("@api") && ui.checkbox(&mut local,"Use this computer’s local desktop engine").changed(){
                    self.values.insert("local",if local{"yes".into()}else{String::new()});
                }
                egui::Grid::new("tool fields").num_columns(2).spacing([12.0,8.0]).show(ui,|ui|{
                    for key in fields(tool){
                        if local && matches!(key,"url"|"token"){continue}
                        if key=="destination" && tool.script=="tng_remote" && !self.values.get("role").is_some_and(|s|s=="inbox"){
                            self.values.remove("destination");
                            continue
                        }
                        let title=ui.label(label(key));
                        ui.horizontal_wrapped(|ui|{
                            let val=self.values.entry(key).or_default();
                            if key=="private" {
                                let mut active=!val.is_empty();
                                if ui.checkbox(&mut active,"Only use the specified trackers").changed(){*val=if active{"yes".into()}else{String::new()};}
                            }else if key=="client"{
                                egui::ComboBox::from_id_salt(key).selected_text(val.as_str()).show_ui(ui,|ui|{
                                    for option in ["qbittorrent","transmission","rtorrent","deluge","utorrent","biglybt","tixati","generic"] {ui.selectable_value(val,option.into(),option);}
                                });
                            }else if key=="role"{
                                egui::ComboBox::from_id_salt(key).selected_text(val.as_str()).show_ui(ui,|ui|{
                                    for option in ["viewer","operator","inbox","playback"] {ui.selectable_value(val,option.into(),option);}
                                }).response.labelled_by(title.id);
                            }else if matches!(key,"format"|"action"){
                                let choices=if key=="format"{["v1","hybrid","v2"]}else{["stop","remove","compare"]};
                                egui::ComboBox::from_id_salt(key).selected_text(val.as_str()).show_ui(ui,|ui|{
                                    for option in choices {ui.selectable_value(val,option.into(),option);}
                                });
                            }else{
                                ui.add(egui::TextEdit::singleline(val).desired_width(250.0)).labelled_by(title.id);
                                let folder=matches!(key,"root"|"staging"|"inbox");
                                let save=matches!(key,"newinvite"|"newtoken"|"newplan"|"newkey"|"newarchive"|"output"|"target"|"ledger");
                                let text=matches!(key,"device"|"query"|"before"|"receipt"|"manager_url"|"client_name"|"alias"|"remap"|"url"|"recipient"|"server"|"hash"|"index"|"minutes"|"ratio"|"days"|"event"|"destination");
                                if !text && ui.button(if folder{"Folder…"}else if save{"Choose…"}else{"File…"}).clicked(){self.pick(key,folder,save,ctx)}
                                if key=="source" && ui.button("Folder…").clicked(){self.pick(key,true,false,ctx)}
                            }
                        });
                        ui.end_row();
                    }
                });
                if self.values!=before {self.reset();}
                ui.separator();
                let direct=tool.write.is_some_and(|w|w.1.is_empty());
                if !direct && ui.button(if tool.write.is_some(){"Preview"}else{"Run"}).clicked(){ self.launch(false,ctx); }
                if let Some((action,_))=tool.write {
                    if direct || self.ready {
                        ui.checkbox(&mut self.confirm,"I reviewed these inputs and want to proceed");
                        let active=self.repeating.iter().any(|job|job.task==self.selected && (!job.stopped || job.pending.is_some()));
                        if ui.add_enabled(self.confirm && !active,egui::Button::new(action)).clicked(){self.launch(true,ctx);}
                        if let Some(minutes)=match tool.title{"Quiet hours"|"Watch a folder"=>Some(1),"Check a feed"=>Some(15),_=>None}{
                            ui.label("Recurring runs start now and stop when you quit. Stopping a schedule leaves the current limits in effect. Run it again outside the active period to restore them.");
                            if ui.add_enabled(self.confirm && !active,egui::Button::new(format!("Repeat every {minutes} min"))).clicked(){
                                match arguments(tool,&self.values,true){
                                    Ok(args)=>{
                                        self.repeating.retain(|job|job.task!=self.selected);
                                        self.repeating.push(Recurring{task:self.selected,args,period:Duration::from_secs(minutes*60),next:Instant::now(),pending:None,latest:String::new(),stopped:false});
                                        self.reset();ctx.request_repaint();
                                    }
                                    Err(e)=>self.status=e,
                                }
                            }
                        }
                    }
                }
            });
        ui.horizontal(|ui| {
            if busy {
                ui.spinner();
            }
            ui.strong(&self.status);
        });
        if !self.report.is_empty() {
            ui.label("Include in support report");
            for (name, (enabled, _)) in &mut self.report {
                ui.checkbox(enabled, name.replace('_', " "));
            }
            let selected = self
                .report
                .iter()
                .filter_map(|(k, (on, v))| on.then_some((k, v)))
                .collect::<BTreeMap<_, _>>();
            let preview = serde_json::to_string_pretty(&selected).unwrap_or_default();
            if ui.button("Copy selected sections").clicked() {
                ctx.copy_text(preview.clone())
            }
            ui.monospace(preview);
        } else if !self.output.is_empty() {
            ui.monospace(&self.output);
        }
        ui.separator();
        if TOOLS[self.selected].script == "practice_download" {
            ui.weak("Runs entirely in Desktop and the matching local engine.");
            return;
        }
        ui.weak("Requires Python 3.11+. Creation, recovery and seeding existing files use libtorrent. Encrypted backups use pyrage. Feeds use defusedxml. Closing this window leaves the job running.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_workflows_have_complete_fields_and_do_not_mix_authorities() {
        for tool in TOOLS {
            let mut values = Values::new();
            for field in fields(tool) {
                assert_ne!(label(field), field);
                values.insert(field, "example with spaces".into());
            }
            if tool.args.contains("@desktop") {
                assert!(arguments(tool, &values, false).is_err());
                values.insert("desktop_config", "/private/my settings".into());
                assert!(arguments(tool, &values, true).is_err());
                values.insert("seed_review", "a".repeat(64));
            }
            if tool.write.is_some_and(|(_, args)| args.contains("@review")) {
                values.insert("seed_review", "a".repeat(64));
            }
            if tool.write.is_some_and(|(_, args)| args == "@rotation") {
                values.insert("rotation_review", "a".repeat(43));
            }
            let write_only = tool.write.is_some_and(|(_, arg)| arg.is_empty());
            if write_only {
                assert!(arguments(tool, &values, false).is_err());
            } else {
                let preview = arguments(tool, &values, false).unwrap();
                assert!(!preview.iter().any(|v| matches!(
                    v.as_str(),
                    "--apply" | "--restore" | "--copy-to" | "restore" | "backup"
                )));
            }
            if tool.write.is_some() {
                let args = arguments(tool, &values, true).unwrap();
                assert!(args.iter().any(|v| v == "example with spaces"));
            } else {
                assert!(arguments(tool, &values, true).is_err());
            }
            if tool.args.contains("@api") {
                values.insert("local", "yes".into());
                assert!(arguments(tool, &values, write_only).is_err());
                values.insert("desktop_config", "/private/my settings".into());
                let args = arguments(tool, &values, write_only).unwrap();
                assert!(args
                    .windows(2)
                    .any(|w| w == ["--desktop-config", "/private/my settings"]));
                assert!(!args
                    .iter()
                    .any(|v| matches!(v.as_str(), "--url" | "--token-file")));
            }
        }
    }

    #[test]
    fn pairing_requires_explicit_server_even_in_local_mode() {
        let mut values = Values::new();
        values.insert("local", "yes".into());
        values.insert("desktop_config", "/secret/config".into());
        let tool = TOOLS.iter().find(|t| t.args.contains(" claim ")).unwrap();
        assert!(arguments(tool, &values, true).is_err());
        values.insert("url", "https://nas.example".into());
        values.insert("invite", "tablet.invite".into());
        values.insert("newtoken", "tablet.token".into());
        assert_eq!(
            arguments(tool, &values, true).unwrap(),
            [
                "--url",
                "https://nas.example",
                "claim",
                "tablet.invite",
                "tablet.token"
            ]
        );
    }

    #[test]
    fn retry_passes_leading_hyphen_receipts_after_option_boundary() {
        let tool = TOOLS
            .iter()
            .find(|t| t.write.is_some_and(|(_, w)| w.contains(" retry ")))
            .unwrap();
        let mut values = Values::new();
        values.insert("url", "https://nas.example".into());
        values.insert("token", "admin.token".into());
        let key = format!("-{}", "x".repeat(42));
        values.insert("receipt", key.clone());
        let args = arguments(tool, &values, true).unwrap();
        assert_eq!(&args[args.len() - 3..], &["retry", "--", &key]);
        values.insert("receipt", "--help".into());
        assert!(arguments(tool, &values, true).is_err());
    }

    #[test]
    fn tracker_write_uses_only_a_current_receipt() {
        let mut tools = Toolbox {
            selected: TOOLS
                .iter()
                .position(|t| t.args.contains(" rotate "))
                .unwrap(),
            ..Default::default()
        };
        let tool = &TOOLS[tools.selected];
        tools.values.insert("token", "test.token".into());
        tools.values.insert("rotation", "private.json".into());
        assert!(arguments(tool, &tools.values, true).is_err());
        let (tx, rx) = sync_channel(2);
        tools.running = Some(rx);
        let receipt = format!("-{}", "_".repeat(42));
        tx.send(Message::Line(
            serde_json::json!({"site":"example.org","receipt":receipt}).to_string(),
        ))
        .unwrap();
        tx.send(Message::Finish(true, "OK".into())).unwrap();
        tools.poll();
        assert!(tools.ready && !tools.output.contains(&receipt));
        assert_eq!(
            arguments(tool, &tools.values, true)
                .unwrap()
                .last()
                .unwrap(),
            &format!("--confirm={receipt}")
        );
        tools.reset();
        assert!(arguments(tool, &tools.values, true).is_err());
    }

    #[test]
    fn seed_confirmation_pins_the_preview_and_always_uses_local_auth() {
        let tool = TOOLS.iter().find(|t| t.args.starts_with("seed ")).unwrap();
        let mut tools = Toolbox::default();
        tools.values.insert("torrent", "file.torrent".into());
        tools.values.insert("root", "folder".into());
        tools.values.insert("desktop_config", "private.toml".into());
        tools.values.insert("url", "https://remote.example".into());
        tools.values.insert("seed_review", "a".repeat(64));
        let commit = arguments(tool, &tools.values, true).unwrap();
        assert_eq!(
            commit,
            vec![
                "seed",
                "file.torrent",
                "folder",
                "--desktop-config",
                "private.toml",
                "--confirm",
                &"a".repeat(64)
            ]
        );
        tools.reset();
        assert!(arguments(tool, &tools.values, true).is_err());
        assert!(!arguments(tool, &tools.values, false)
            .unwrap()
            .contains(&"--confirm".to_owned()));
    }

    #[test]
    fn flags_cannot_be_supplied_as_values_and_previews_are_discarded_on_edits() {
        let mut tools = Toolbox::default();
        let tool = TOOLS.iter().find(|t| t.args.contains("watch")).unwrap();
        for field in fields(tool) {
            tools.values.insert(field, "ok".into());
        }
        tools.values.insert("root", "--apply".into());
        assert!(arguments(tool, &tools.values, false).is_err());
        tools.ready = true;
        tools.confirm = true;
        tools.reset();
        assert!(!tools.ready && !tools.confirm);
    }

    #[test]
    fn render_every_panel_in_a_small_native_viewport() {
        let ctx = egui::Context::default();
        let mut tools = Toolbox {
            open: true,
            ..Default::default()
        };
        for i in 0..TOOLS.len() {
            tools.selected = i;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640., 480.),
                )),
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| tools.show(ctx));
            assert!(!out.shapes.is_empty());
        }
    }
}
