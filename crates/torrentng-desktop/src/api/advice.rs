//! Match the WebUI transfer advice order. Re-evaluate local evidence on every
//! repaint, leaving unavailable optional probes unknown rather than zero.
use super::{ApiError, Client, Method, Rates, TorrentDetail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Root {
    path: String,
    ok: bool,
    readonly: bool,
    available_bytes: u64,
}
#[derive(Debug, Deserialize, Default)]
struct Report {
    state: String,
    is_private: bool,
    bytes_left: u64,
    tracker_errors: usize,
    active_jobs: usize,
    reasons: Vec<String>,
}
#[derive(Debug, Default)]
pub struct Advice {
    report: Report,
    roots: Vec<Root>,
    cap: Option<i64>,
}

fn normalized(path: &str) -> String {
    if path.starts_with(r"\\") || path.as_bytes().get(1) == Some(&b':') {
        path.replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    } else {
        path.trim_end_matches('/').to_owned()
    }
}

fn limit(local: Option<i64>, global: Option<Rates>) -> Option<i64> {
    local
        .into_iter()
        .chain(
            global
                .filter(|g| g.speed_limits_mode)
                .map(|g| g.download_limit),
        )
        .filter(|v| *v > 0)
        .min()
}

impl Client {
    pub async fn diagnosis(&self, hash: &str) -> Result<Advice, ApiError> {
        #[derive(Deserialize)]
        struct Storage {
            roots: Vec<Root>,
        }
        #[derive(Deserialize)]
        struct Limits {
            download_limit: Option<i64>,
        }
        let get =
            |suffix: &str| self.req(Method::GET, &format!("/api/v1/torrents/{hash}/{suffix}"));
        let (report, storage, local, global) = tokio::join!(
            Self::json::<Report>(get("diagnostics")),
            Self::json::<Storage>(self.req(Method::GET, "/api/v1/storage")),
            Self::json::<Limits>(get("limits")),
            self.rates()
        );
        Ok(Advice {
            report: report?,
            roots: storage.map(|s| s.roots).unwrap_or_default(),
            cap: limit(local.ok().and_then(|l| l.download_limit), global.ok()),
        })
    }
}
impl Advice {
    fn root(&self, path: &str) -> Option<&Root> {
        let path = normalized(path);
        self.roots
            .iter()
            .filter(|r| {
                let root = normalized(&r.path);
                !r.path.is_empty()
                    && (root == path
                        || path
                            .strip_prefix(&root)
                            .is_some_and(|rest| rest.starts_with('/')))
            })
            .max_by_key(|r| normalized(&r.path).len())
    }
    pub fn explain(&self, item: &TorrentDetail, rate: i64) -> String {
        let t = &item.summary;
        if t.finalizing {
            return "Waiting for disk confirmation. Leave the download folder connected.".into();
        }
        if self.report.state != t.state
            || self.report.is_private != item.is_private
            || (self.report.bytes_left == 0) != (t.amount_left == 0)
        {
            return "The transfer changed. Check again for updated guidance.".into();
        }
        let first = self.reason(
            &t.save_path,
            rate,
            t.num_peers,
            item.trackers.len(),
            crate::model::is_complete(t),
        );
        std::iter::once(first)
            .chain(self.report.reasons.iter().take(3).map(String::as_str))
            .collect::<Vec<_>>()
            .join(" · ")
    }
    fn reason(
        &self,
        path: &str,
        rate: i64,
        peers: u32,
        trackers: usize,
        complete: bool,
    ) -> &'static str {
        let d = &self.report;
        if d.state == "checking" {
            return "Checking existing files. Wait for verification to finish before moving or restarting.";
        }
        if d.state == "seeding" && d.bytes_left == 0 {
            return "The selected files are complete. Uploads depend on requests from other peers.";
        }
        if let Some(r) = self.root(path) {
            if !r.ok {
                return "The download folder is unavailable. Reconnect the original drive before resuming.";
            }
            if d.bytes_left > 0 && r.readonly {
                return "This download needs a writable folder. Check the mount and permissions before resuming.";
            }
            if d.bytes_left > 0 && r.available_bytes == 0 {
                return "The destination reports no free space. Check storage before resuming.";
            }
        }
        match d.state.as_str() {
            _ if d.active_jobs > 0 => {
                "A job is working on this torrent. Check its progress before repeating an operation."
            }
            "paused" | "stopped" => {
                "This transfer is paused. Check the file selection and use Start when ready."
            }
            "queued" => {
                "Waiting for a download slot. Check queue order and the active download limit."
            }
            "error" => {
                "The engine reported an error. Check storage and tracker messages before retrying."
            }
            _ if rate > 0 && self.cap.is_some_and(|cap|i128::from(rate) * 10 >= i128::from(cap) * 9) => {
                "Speed is near a configured limit. Check speed settings if you expected a faster download."
            }
            _ if rate > 0 => {
                "Data is arriving. No current download stall is evident."
            }
            _ if d.is_private && trackers == 0 => {
                "This private torrent has no tracker. Restore the tracker supplied by its site."
            }
            _ if d.tracker_errors > 0 && peers == 0 => {
                "A tracker reported an error and no peers are connected. Check the tracker response before reannouncing."
            }
            "metadata_pending" => {
                "Waiting for a peer with the file list. You can also use the original torrent file."
            }
            _ if !complete && peers == 0 => {
                "No peers are connected. Check tracker availability and incoming connections. The swarm may be quiet."
            }
            _ => "The available data does not explain the wait. Check again after the next tracker update."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disk(path: &str, ok: bool) -> Root {
        Root {
            path: path.into(),
            ok,
            readonly: false,
            available_bytes: 1024,
        }
    }
    #[test]
    fn evidence_uses_the_server_path_not_the_viewers_os() {
        let a = Advice {
            roots: vec![
                disk("/downloads", false),
                disk("/downloads/tv", true),
                disk(r"C:\Downloads", true),
            ],
            ..Default::default()
        };
        assert!(a.root("/downloads/tv/show").unwrap().ok);
        assert!(!a.root("/downloads/tvmovies").unwrap().ok);
        assert!(a.root("/downloads-old").is_none());
        assert!(a.root("c:/DOWNLOADS/Show").unwrap().ok);
        assert!(a.root("/Downloads").is_none());
    }
    #[test]
    fn active_verification_precedes_storage_and_speed_precedes_tracker_errors() {
        let global = Rates {
            download_limit: 200,
            ..Default::default()
        };
        assert_eq!(limit(Some(500), Some(global)), Some(500));
        assert_eq!(limit(Some(-1), Some(global)), None);
        let mut a = Advice {
            report: Report {
                state: "checking".into(),
                bytes_left: 10,
                tracker_errors: 1,
                active_jobs: 1,
                ..Default::default()
            },
            roots: vec![disk("/media", false)],
            cap: limit(
                Some(500),
                Some(Rates {
                    speed_limits_mode: true,
                    ..global
                }),
            ),
        };
        assert!(a.reason("/media", 180, 0, 1, false).contains("Checking"));
        a.report.state = "paused".into();
        assert!(a.reason("/media", 180, 0, 1, false).contains("unavailable"));
        a.roots[0].ok = true;
        assert!(a.reason("/media", 180, 0, 1, false).contains("job"));
        a.report.active_jobs = 0;
        assert!(a.reason("/media", 180, 0, 1, false).contains("paused"));
        a.report.state = "downloading".into();
        assert!(a.reason("/media", 180, 0, 1, false).contains("limit"));
        assert!(a.reason("/media", 179, 0, 1, false).contains("arriving"));
        assert!(a.reason("/media", 0, 0, 1, false).contains("tracker"));
    }
}
