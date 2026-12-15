//! Local mode: supervise a bundled `torrentngd` on loopback.
//!
//! The daemon is a normal child process (never in-process), so a crash in the
//! UI cannot corrupt torrent state and the engine's crash-safety guarantees
//! (`docs/CRASH_SAFETY.md`) are unchanged. It listens on `127.0.0.1` only,
//! on an ephemeral port, behind a random per-launch bearer token.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rand::RngCore;
use tokio::process::{Child, Command};

use crate::api::Client;
use crate::config::{self, LocalConfig};

const BIN_NAME: &str = if cfg!(windows) {
    "torrentngd.exe"
} else {
    "torrentngd"
};

/// Record of the running engine (`pid`, `url`, launch token; mode 0600) so a
/// later launch can clean up after a UI that crashed or was killed.
const PID_FILE: &str = "engine.pid";

pub struct LocalEngine {
    _session_lock: std::fs::File,
    child: Child,
    pid_file: PathBuf,
    pub url: String,
    pub token: String,
    pub log_path: PathBuf,
}

/// 256 bits of OS-seeded randomness, hex encoded.
pub fn new_token() -> String {
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// Read only a complete response from our private startup directory.
fn bound_port(text: &str) -> Option<u16> {
    text.strip_suffix('\n')?
        .parse::<u16>()
        .ok()
        .filter(|v| *v > 0)
}

/// Locate `torrentngd`: explicit setting, then beside this executable (the
/// layout of every desktop bundle), then `PATH`.
pub fn find_binary(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        return p.is_file().then_some(p);
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        if let Some(bundled) = bundled_engine(&dir) {
            return Some(bundled);
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(BIN_NAME))
            .find(|p| p.is_file())
    })
}

fn bundled_engine(dir: &Path) -> Option<PathBuf> {
    // A system daemon may also occupy /usr/bin/torrentngd. Prefer the
    // private engine installed with the Debian desktop package.
    #[cfg(target_os = "linux")]
    if dir.ends_with("bin") {
        let private = dir.parent()?.join("lib/torrentng-desktop").join(BIN_NAME);
        if private.is_file() {
            return Some(private);
        }
    }
    let adjacent = dir.join(BIN_NAME);
    adjacent.is_file().then_some(adjacent)
}

/// Render the daemon config for a loopback-only private engine.
pub fn render_config(
    local: &LocalConfig,
    port: u16,
    session_dir: &Path,
    download_dir: &Path,
    token: &str,
) -> String {
    use toml::Value;
    let mut daemon = toml::Table::new();
    daemon.insert(
        "api_bind".into(),
        Value::String(format!("127.0.0.1:{port}")),
    );
    daemon.insert(
        "session_dir".into(),
        Value::String(session_dir.display().to_string()),
    );
    daemon.insert("log_level".into(), Value::String("info".into()));
    let mut network = toml::Table::new();
    network.insert(
        "listen_port".into(),
        Value::Integer(local.listen_port.into()),
    );
    for (key, value) in [
        ("vpn_interface", &local.vpn_interface),
        ("vpn_dns_https", &local.vpn_dns_https),
    ] {
        if !value.trim().is_empty() {
            network.insert(key.into(), Value::String(value.trim().into()));
        }
    }
    let mut storage = toml::Table::new();
    for (key, value) in [
        ("incomplete_dir", &local.incomplete_dir),
        ("playback_marker", &local.playback_marker),
    ] {
        if !value.trim().is_empty() {
            storage.insert(key.into(), Value::String(value.trim().into()));
        }
    }
    if local.playback_audio {
        storage.insert("playback_audio".into(), Value::Boolean(true));
    }
    storage.insert(
        "download_dir".into(),
        Value::String(download_dir.display().to_string()),
    );
    let mut memory = toml::Table::new();
    let total = local.memory_cap_mb.max(64);
    memory.insert("total_cap_mb".into(), Value::Integer(total as i64));
    // The engine's per-torrent metadata cap is fixed and small by default
    // (32 MB: a few hundred torrents with small files). Scale it with the
    // user's budget so raising the memory setting really raises capacity.
    memory.insert(
        "metadata_cap_mb".into(),
        Value::Integer((total / 8).max(32) as i64),
    );
    let mut auth = toml::Table::new();
    auth.insert(
        "api_tokens".into(),
        Value::Array(vec![Value::String(token.to_owned())]),
    );

    let mut root = toml::Table::new();
    root.insert("daemon".into(), Value::Table(daemon));
    root.insert("network".into(), Value::Table(network));
    root.insert("storage".into(), Value::Table(storage));
    root.insert("memory".into(), Value::Table(memory));
    root.insert("auth".into(), Value::Table(auth));
    toml::to_string_pretty(&root).expect("config serializes")
}

async fn terminate(pid: u32, force: bool) {
    #[cfg(unix)]
    let _ = Command::new("kill")
        .arg(if force { "-KILL" } else { "-TERM" })
        .arg(pid.to_string())
        .status()
        .await;
    #[cfg(windows)]
    {
        let mut c = Command::new("taskkill");
        c.args(["/PID", &pid.to_string()]);
        if force {
            c.arg("/F");
        }
        let _ = c.status().await;
    }
}

/// Stop an engine left over from a previous run (the UI crashed or was
/// killed, so its child was never reaped). The record holds that launch's
/// token and the process is only stopped if it still answers on the recorded
/// URL *with that token*, so an unrelated process that reused the pid, or a
/// user's own `torrentngd`, is never touched.
async fn reap_stale(data: &Path, grace: Duration) {
    let path = data.join(PID_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let _ = std::fs::remove_file(&path);
    let mut lines = text.lines();
    let (Some(pid), Some(url), Some(token)) = (
        lines.next().and_then(|l| l.trim().parse::<u32>().ok()),
        lines.next(),
        lines.next(),
    ) else {
        return;
    };
    let Ok(client) = Client::new(url, token) else {
        return;
    };
    if client.verify().await.is_err() {
        return;
    }
    tracing::warn!(pid, "stopping engine left over from a previous run");
    terminate(pid, false).await;
    let deadline = tokio::time::Instant::now() + grace;
    while client.health().await.is_ok() {
        if tokio::time::Instant::now() >= deadline {
            terminate(pid, true).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn tail(path: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

pub async fn start(local: &LocalConfig) -> Result<LocalEngine, String> {
    launch(local, false).await
}
pub(crate) async fn launch(local: &LocalConfig, practice: bool) -> Result<LocalEngine, String> {
    let bin = find_binary(&local.binary).ok_or_else(|| {
        "torrentngd was not found next to the app or on PATH. Set its location in Settings, \
         or switch to a remote server."
            .to_owned()
    })?;
    let data = if local.data_dir.trim().is_empty() {
        config::data_dir()
    } else {
        PathBuf::from(local.data_dir.trim())
    };
    let download = if local.download_dir.trim().is_empty() {
        config::default_download_dir()
    } else {
        PathBuf::from(local.download_dir.trim())
    };
    if !local.incomplete_dir.trim().is_empty() {
        let stage = Path::new(local.incomplete_dir.trim());
        if !stage.is_absolute()
            || !stage.symlink_metadata().is_ok_and(|info| info.is_dir())
            || download.starts_with(stage)
        {
            return Err("Choose an existing, separate incomplete folder with an absolute path. The download folder must be outside it.".into());
        }
    }
    if local.vpn_interface.trim().is_empty() != local.vpn_dns_https.trim().is_empty() {
        return Err("Set both the VPN adapter and HTTPS DNS address. Check the installed VPN rules before starting.".into());
    }
    let session = data.join("engine");
    for d in [&session, &download] {
        std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
    }
    let session_lock = crate::open::lock_file(&data, "engine.lock")
        .map_err(|e| format!("The local session is already open or cannot be locked: {e}"))?;
    reap_stale(&data, Duration::from_secs(15)).await;
    // Let the child own the socket continuously from allocation through shutdown.
    let startup = tempfile::tempdir_in(&data).map_err(|e| e.to_string())?;
    let ready = startup.path().join("bound-port");
    let port = 0;
    let token = new_token();
    let render = |port| {
        let mut text = render_config(local, port, &session, &download, &token);
        if practice {
            text.push_str("\n[dht]\nenabled=false\nbootstrap_nodes=[]\n[tracker]\nallow_loopback_egress=true\n");
        }
        text
    };
    let cfg_path = data.join("engine-config.toml");
    write_private(&cfg_path, render(port).as_bytes())
        .map_err(|e| format!("cannot write engine config: {e}"))?;

    let log_path = data.join("engine.log");
    let log =
        std::fs::File::create(&log_path).map_err(|e| format!("cannot open engine log: {e}"))?;
    let log2 = log.try_clone().map_err(|e| e.to_string())?;
    let mut command = Command::new(&bin);
    if practice {
        command.env_remove("TORRENTNG_AUTOMATION_FILE");
    } else if local.automation {
        command.env("TORRENTNG_AUTOMATION_FILE", crate::schedule::file(local));
        command.env("TORRENTNG_AUTOMATION_RELOAD", "1");
    }
    let mut child = command
        .env("TORRENTNGD_CONFIG", &cfg_path)
        .env("TORRENTNGD_DESKTOP_READY", &ready)
        .env("TORRENTNGD_DESKTOP_PARENT_PIPE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log2))
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))?;

    let pid_file = data.join(PID_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let url = loop {
        if let Ok(Some(status)) = child.try_wait() {
            let _ = std::fs::remove_file(&pid_file);
            return Err(format!(
                "engine exited early ({status}):\n{}",
                tail(&log_path, 12)
            ));
        }
        if let Some(port) = std::fs::read_to_string(&ready)
            .ok()
            .as_deref()
            .and_then(bound_port)
        {
            let url = format!("http://127.0.0.1:{port}");
            let client = Client::new(&url, &token).map_err(|e| e.to_string())?;
            if client.health().await.is_ok() {
                write_private(&cfg_path, render(port).as_bytes()).map_err(|e| e.to_string())?;
                if let Some(pid) = child.id() {
                    write_private(&pid_file, format!("{pid}\n{url}\n{token}\n").as_bytes())
                        .map_err(|e| e.to_string())?;
                }
                break url;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = std::fs::remove_file(&pid_file);
            return Err(format!(
                "engine did not become ready in 30s:\n{}",
                tail(&log_path, 12)
            ));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    Ok(LocalEngine {
        _session_lock: session_lock,
        child,
        pid_file,
        url,
        token,
        log_path,
    })
}

impl LocalEngine {
    /// Closing the private parent pipe triggers normal daemon shutdown on all platforms.
    pub async fn stop(mut self) {
        drop(self.child.stdin.take());
        if tokio::time::timeout(Duration::from_secs(15), self.child.wait())
            .await
            .is_err()
        {
            tracing::warn!("engine ignored shutdown; killing");
            let _ = self.child.kill().await;
        }
        let _ = std::fs::remove_file(&self.pid_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn packaged_daemon_takes_precedence_over_shared_program() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("usr/bin");
        let shared = bin.join(BIN_NAME);
        let private = tmp.path().join("usr/lib/torrentng-desktop").join(BIN_NAME);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(private.parent().unwrap()).unwrap();
        std::fs::write(&shared, b"standalone").unwrap();
        assert_eq!(bundled_engine(&bin), Some(shared));
        std::fs::write(&private, b"bundled").unwrap();
        assert_eq!(bundled_engine(&bin), Some(private));
    }

    #[test]
    fn tokens_are_long_and_unique() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn rendered_config_is_loopback_only_and_valid_toml() {
        let local = LocalConfig::default();
        let text = render_config(
            &local,
            4242,
            Path::new("/s ession"),
            Path::new("/d\"l"),
            "tok",
        );
        let v: toml::Table = toml::from_str(&text).expect("valid toml even with odd paths");
        assert_eq!(v["daemon"]["api_bind"].as_str(), Some("127.0.0.1:4242"));
        assert_eq!(v["daemon"]["session_dir"].as_str(), Some("/s ession"));
        assert_eq!(v["storage"]["download_dir"].as_str(), Some("/d\"l"));
        assert_eq!(v["auth"]["api_tokens"][0].as_str(), Some("tok"));
        assert_eq!(v["network"]["listen_port"].as_integer(), Some(6881));
        assert!(!text.contains("0.0.0.0"));
    }

    #[test]
    fn desktop_emits_explicit_storage_and_vpn_settings_only() {
        let local = LocalConfig {
            incomplete_dir: "/in progress".into(),
            playback_marker: "/run/play".into(),
            playback_audio: true,
            vpn_interface: "Provider VPN".into(),
            vpn_dns_https: "https://192.0.2.2/dns-query".into(),
            ..Default::default()
        };
        let render = |cfg| render_config(cfg, 1234, Path::new("/s"), Path::new("/d"), "tok");
        let v: toml::Table = toml::from_str(&render(&local)).unwrap();
        assert_eq!(
            v["storage"]["incomplete_dir"].as_str(),
            Some("/in progress")
        );
        assert_eq!(v["storage"]["playback_marker"].as_str(), Some("/run/play"));
        assert_eq!(v["storage"]["playback_audio"].as_bool(), Some(true));
        assert_eq!(v["network"]["vpn_interface"].as_str(), Some("Provider VPN"));
        assert_eq!(
            v["network"]["vpn_dns_https"].as_str(),
            Some("https://192.0.2.2/dns-query")
        );
        let initial = render(&LocalConfig::default());
        for name in ["incomplete_dir", "playback_", "vpn_"] {
            assert!(!initial.contains(name));
        }
    }

    #[test]
    fn memory_cap_has_a_floor() {
        let local = LocalConfig {
            memory_cap_mb: 1,
            ..Default::default()
        };
        let text = render_config(&local, 1, Path::new("/s"), Path::new("/d"), "t");
        let v: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(v["memory"]["total_cap_mb"].as_integer(), Some(64));
        assert_eq!(v["memory"]["metadata_cap_mb"].as_integer(), Some(32));
    }

    #[test]
    fn metadata_cap_scales_with_memory_budget() {
        let local = LocalConfig {
            memory_cap_mb: 4096,
            ..Default::default()
        };
        let text = render_config(&local, 1, Path::new("/s"), Path::new("/d"), "t");
        let v: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(v["memory"]["metadata_cap_mb"].as_integer(), Some(512));
    }

    #[test]
    fn explicit_binary_must_exist() {
        assert!(find_binary("/definitely/not/here/torrentngd").is_none());
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("fake-torrentngd");
        std::fs::write(&p, b"").unwrap();
        assert_eq!(find_binary(p.to_str().unwrap()), Some(p));
    }

    /// Minimal HTTP server standing in for an orphaned engine: it answers
    /// `status` while the process `pid` is alive and drops connections after.
    #[cfg(unix)]
    async fn fake_engine(pid: u32, status: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let alive = std::process::Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                if alive {
                    let body = "{}";
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(reply.as_bytes()).await;
                }
            }
        });
        url
    }

    #[cfg(unix)]
    fn spawn_sleeper() -> std::process::Child {
        std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    fn alive(child: &mut std::process::Child) -> bool {
        child.try_wait().unwrap().is_none()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn orphaned_engine_is_stopped_when_it_proves_it_is_ours() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = spawn_sleeper();
        let url = fake_engine(child.id(), "200 OK").await;
        std::fs::write(
            dir.path().join(PID_FILE),
            format!("{}\n{url}\ntoken\n", child.id()),
        )
        .unwrap();
        reap_stale(dir.path(), Duration::from_secs(5)).await;
        assert!(!alive(&mut child), "orphan must be terminated");
        assert!(!dir.path().join(PID_FILE).exists(), "record is consumed");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn process_that_rejects_the_token_is_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = spawn_sleeper();
        let url = fake_engine(child.id(), "401 Unauthorized").await;
        std::fs::write(
            dir.path().join(PID_FILE),
            format!("{}\n{url}\ntoken\n", child.id()),
        )
        .unwrap();
        reap_stale(dir.path(), Duration::from_secs(1)).await;
        assert!(alive(&mut child), "unrelated process must survive");
        assert!(!dir.path().join(PID_FILE).exists());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unreachable_or_garbled_records_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = spawn_sleeper();
        for record in [
            format!("{}\nhttp://127.0.0.1:9\ntoken\n", child.id()),
            "not-a-pid\nhttp://x\nt\n".to_owned(),
            "12".to_owned(),
        ] {
            std::fs::write(dir.path().join(PID_FILE), record).unwrap();
            reap_stale(dir.path(), Duration::from_secs(1)).await;
            assert!(alive(&mut child));
            assert!(!dir.path().join(PID_FILE).exists());
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn child_must_report_a_complete_nonzero_bound_port() {
        assert_eq!(bound_port("34567\n"), Some(34567));
        for bad in [
            "34",
            "0\n",
            "65536\n",
            "34567\n9876\n",
            "http://example.com\n",
        ] {
            assert_eq!(bound_port(bad), None);
        }
    }

    #[tokio::test]
    async fn live_child_owns_bound_port_and_restarts() {
        let Ok(binary) = std::env::var("TORRENTNGD_BIN") else {
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let local = LocalConfig {
            binary,
            data_dir: d.path().to_string_lossy().into_owned(),
            download_dir: d.path().join("downloads").to_string_lossy().into_owned(),
            listen_port: 0,
            ..Default::default()
        };
        for _ in 0..2 {
            let engine = start(&local).await.unwrap();
            let text = std::fs::read_to_string(d.path().join("engine-config.toml")).unwrap();
            assert!(text.contains(engine.url.trim_start_matches("http://")));
            assert!(!engine.url.ends_with(":0"));
            engine.stop().await;
        }
    }
}
