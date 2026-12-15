//! Per-backend checkpoint. Never serialize a source, path, URL, token or response body.
use crate::config::{self, BackendMode, Config};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Checkpoint {
    pub reviews: Vec<String>,
    pub jobs: Vec<String>,
    pub cursor: Option<i64>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
impl Checkpoint {
    fn sanitize(&mut self) {
        self.reviews
            .retain(|h| matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit()));
        self.jobs.retain(|s| valid_id(s));
        self.cursor = self.cursor.filter(|x| *x >= 0);
    }
    pub fn reviewed(&mut self, hash: &str) {
        self.reviews.retain(|h| h != hash);
    }
    pub fn stage(&mut self, hash: &str) {
        if !self.reviews.iter().any(|s| s == hash) {
            self.reviews.push(hash.into());
        }
    }
    pub fn job(&mut self, id: &str) {
        self.jobs.retain(|s| s != id);
        self.jobs.insert(0, id.into());
        self.jobs.truncate(100);
    }
}
#[derive(Clone)]
pub struct Journal {
    path: PathBuf,
    state: Arc<Mutex<Checkpoint>>,
}
impl Journal {
    pub fn open(dir: &Path, cfg: &Config) -> Self {
        let mut scope = DefaultHasher::new();
        match cfg.mode {
            BackendMode::Remote => {
                ("remote", crate::api::normalize_base(&cfg.remote.url)).hash(&mut scope)
            }
            BackendMode::Local => {
                let path = if cfg.local.data_dir.trim().is_empty() {
                    config::data_dir()
                } else {
                    PathBuf::from(cfg.local.data_dir.trim())
                };
                let selection =
                    std::fs::read(path.join("engine/.tng-current.json")).unwrap_or_default();
                ("local", path, selection).hash(&mut scope)
            }
        }
        let path = dir.join(format!("activity-{:016x}.json", scope.finish()));
        let mut data: Checkpoint = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        data.sanitize();
        Self {
            path,
            state: Arc::new(Mutex::new(data)),
        }
    }
    pub fn snapshot(&self) -> Checkpoint {
        self.state.lock().expect("activity lock").clone()
    }
    pub fn update(&self, f: impl FnOnce(&mut Checkpoint)) -> io::Result<()> {
        let mut state = self.state.lock().expect("activity lock");
        let mut next = state.clone();
        f(&mut next);
        next.sanitize();
        if next == *state {
            return Ok(());
        }
        // Keep recovery available in memory even on a full disk.
        *state = next;
        let dir = self.path.parent().expect("activity directory");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec(&*state)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

pub fn matches(path: &str, folder: &str, filter: &str) -> bool {
    let path = path.replace('\\', "/");
    path.starts_with(folder) && (filter.is_empty() || path.to_lowercase().contains(filter))
}
pub fn folders(
    files: &[crate::model::FileInfo],
    folder: &str,
    filter: &str,
) -> std::collections::BTreeMap<String, usize> {
    let mut result = std::collections::BTreeMap::new();
    for file in files {
        if !matches(&file.path, folder, filter) {
            continue;
        }
        let path = file.path.replace('\\', "/");
        if let Some((child, _)) = path[folder.len()..].split_once('/') {
            *result.entry(format!("{folder}{child}/")).or_default() += 1;
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_matching_is_component_aware() {
        assert!(matches(r"show\season 1\ep.mkv", "show/season 1/", "ep"));
        assert!(!matches("show/season 10/ep.mkv", "show/season 1/", "ep"));
        assert!(!matches("show/season 1/trailer", "show/season 1/", "ep"));
    }
    #[test]
    fn recovery_is_scoped_and_rejects_unsafe_ids() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = Config::new();
        cfg.mode = BackendMode::Remote;
        cfg.remote.token = "secret".into();
        let j = Journal::open(d.path(), &cfg);
        let h = "f".repeat(40);
        j.update(|s| {
            s.stage(&h);
            s.stage(&h);
            s.stage("magnet:?secret");
            s.job("job_1");
            s.job("../../secret");
            s.cursor = Some(234);
        })
        .unwrap();
        assert!(!std::fs::read_to_string(&j.path).unwrap().contains("secret"));
        cfg.remote.token = "rotated".into();
        assert_eq!(
            Journal::open(d.path(), &cfg).snapshot(),
            Checkpoint {
                reviews: vec![h.clone()],
                jobs: vec!["job_1".into()],
                cursor: Some(234)
            }
        );
        j.update(|s| s.reviewed(&h)).unwrap();
        assert!(Journal::open(d.path(), &cfg).snapshot().reviews.is_empty());
        cfg.remote.url = "other-host".into();
        assert_eq!(
            Journal::open(d.path(), &cfg).snapshot(),
            Checkpoint::default()
        );
    }
}
