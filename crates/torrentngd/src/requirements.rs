//! Optional startup and runtime checks for externally mounted volumes and
//! isolated network namespaces. The network boundary is enforced by the host.
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::Notify;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Volume {
    marker: PathBuf,
    expected: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Requirements {
    #[serde(default)]
    volumes: Vec<Volume>,
    isolated_interface: Option<String>,
    guarded_api_port: Option<u16>,
}

fn read(path: &Path, limit: u64) -> Result<String> {
    let meta = std::fs::symlink_metadata(path)?;
    ensure!(meta.is_file(), "expected a regular file");
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= limit, "file exceeds size limit");
    Ok(text)
}

impl Requirements {
    pub(crate) fn from_env() -> Result<Option<Self>> {
        let Some(path) = std::env::var_os("TORRENTNG_REQUIREMENTS_FILE") else {
            return Ok(None);
        };
        let config: Self = serde_json::from_str(&read(Path::new(&path), 65536)?)?;
        config.check()?;
        Ok(Some(config))
    }

    /// Check the effective listener and loaded credentials. A host-side
    /// socket relay makes requests appear to come from the daemon's loopback.
    pub(crate) fn check_api(&self, addr: std::net::SocketAddr, tokens: &[String]) -> Result<()> {
        if let Some(port) = self.guarded_api_port {
            ensure!(
                port >= 1024 && addr == std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                "guarded daemon.api_bind must be 127.0.0.1:{port}"
            );
            ensure!(
                !tokens.is_empty() && tokens.iter().all(|t| t.trim().len() >= 16),
                "guarded API requires configured tokens of at least 16 bytes"
            );
        }
        Ok(())
    }

    fn check(&self) -> Result<()> {
        ensure!(
            !self.volumes.is_empty() || self.isolated_interface.is_some(),
            "empty daemon requirements"
        );
        ensure!(self.volumes.len() <= 128, "too many required volumes");
        for (index, volume) in self.volumes.iter().enumerate() {
            ensure!(
                volume.marker.is_absolute() && !volume.expected.trim().is_empty(),
                "invalid volume {index}"
            );
            let value = read(&volume.marker, 4096)
                .with_context(|| format!("required volume {index} unavailable"))?;
            ensure!(
                value.trim() == volume.expected,
                "volume {index} identity changed"
            );
        }
        if let Some(interface) = &self.isolated_interface {
            #[cfg(target_os = "linux")]
            check_interface(Path::new("/sys/class/net"), interface)?;
            #[cfg(not(target_os = "linux"))]
            bail!("isolated_interface is supported only on Linux ({interface})");
        }
        Ok(())
    }

    pub(crate) fn monitor(self, notify: Arc<Notify>, failed: Arc<AtomicBool>) -> Result<()> {
        // Keep potentially blocking network filesystem probes off Tokio.
        std::thread::Builder::new()
            .name("storage-network-check".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if let Err(error) = self.check() {
                    tracing::error!(%error,"required resource lost, shutting down the daemon");
                    failed.store(true, Ordering::Release);
                    notify.notify_one();
                    return;
                }
            })?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn check_interface(root: &Path, expected: &str) -> Result<()> {
    ensure!(
        !expected.is_empty()
            && expected != "lo"
            && expected.len() <= 15
            && expected
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            && !matches!(expected, "." | ".."),
        "invalid isolated interface"
    );
    let mut found = false;
    for item in std::fs::read_dir(root)? {
        let name = item?.file_name();
        if name == "lo" {
            continue;
        }
        if name != expected {
            bail!("unexpected interface in isolated network namespace");
        }
        found = true;
    }
    ensure!(found, "required network interface missing");
    let base = root.join(expected);
    let flags = std::fs::read_to_string(base.join("flags"))?;
    let up = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16)? & 1 != 0;
    let state = std::fs::read_to_string(base.join("operstate"))?;
    ensure!(
        up && matches!(state.trim(), "up" | "unknown"),
        "required interface is down"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_guarded_api_to_match_loopback_and_use_real_credentials() {
        let config: Requirements =
            serde_json::from_str(r#"{"isolated_interface":"wg0","guarded_api_port":8080}"#)
                .unwrap();
        let addr = "127.0.0.1:8080".parse().unwrap();
        let tokens = [uuid::Uuid::new_v4().to_string()];
        assert!(config.check_api(addr, &[]).is_err());
        assert!(config.check_api(addr, &["short".into()]).is_err());
        for endpoint in [
            "127.0.0.1:8081",
            "0.0.0.0:8080",
            "[::]:8080",
            "10.9.0.1:8080",
        ] {
            assert!(config
                .check_api(endpoint.parse().unwrap(), &tokens)
                .is_err());
        }
        config.check_api(addr, &tokens).unwrap();
    }

    #[test]
    fn reject_missing_and_wrong_volume() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("marker");
        let config = Requirements {
            volumes: vec![Volume {
                marker: marker.clone(),
                expected: "my-disk".into(),
            }],
            isolated_interface: None,
            guarded_api_port: None,
        };
        assert!(config.check().is_err());
        std::fs::write(&marker, "wrong").unwrap();
        assert!(config.check().is_err());
        std::fs::write(&marker, "my-disk\n").unwrap();
        config.check().unwrap();
        std::fs::remove_file(marker).unwrap();
        assert!(config.check().is_err());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn require_exactly_one_up_non_loopback_interface() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("lo")).unwrap();
        assert!(check_interface(root, "vpn0").is_err());
        let vpn = root.join("vpn0");
        std::fs::create_dir(&vpn).unwrap();
        std::fs::write(vpn.join("flags"), "0x1").unwrap();
        std::fs::write(vpn.join("operstate"), "unknown").unwrap();
        check_interface(root, "vpn0").unwrap();
        std::fs::write(vpn.join("flags"), "0x0").unwrap();
        assert!(check_interface(root, "vpn0").is_err());
        std::fs::write(vpn.join("flags"), "0x1").unwrap();
        std::fs::create_dir(root.join("eth0")).unwrap();
        assert!(check_interface(root, "vpn0").is_err());
    }
}
