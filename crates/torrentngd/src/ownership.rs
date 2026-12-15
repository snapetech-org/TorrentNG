//! Lifetime locks shared with offline import, rollback and restore.
use anyhow::{ensure, Context, Result};
use rt_config::Config;
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    version: u8,
    session: PathBuf,
    original: PathBuf,
}

pub(super) fn select(config: &mut Config) -> Result<()> {
    let file = config.daemon.session_dir.join(".tng-current.json");
    let bytes = match rt_storage::read_file_no_follow_limited(&file, 16384) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).context("reading selected session"),
    };
    let s: Selection = serde_json::from_slice(&bytes).context("invalid session selection")?;
    ensure!(
        s.version == 1
            && s.session.is_absolute()
            && s.original == config.daemon.session_dir
            && s.session != s.original,
        "invalid or stale session selection"
    );
    let db = s.session.join("state.db");
    ensure!(
        rt_storage::metadata_no_follow(&db)?.is_file(),
        "selected database is missing"
    );
    ensure!(
        !s.session.join(".tng-current.json").try_exists()?,
        "nested session selection is unsupported"
    );
    config.daemon.session_dir = s.session;
    config.db.path = PathBuf::from("state.db");
    Ok(())
}

fn lease(path: &Path) -> Result<File> {
    rt_storage::acquire_lease(path).with_context(|| {
        format!(
            "another process owns this library or its lock is unavailable ({})",
            path.display()
        )
    })
}
pub(super) fn acquire(config: &mut Config) -> Result<Vec<File>> {
    let base = config.daemon.session_dir.clone();
    rt_storage::create_dir_all_no_follow(&base)?;
    let mut held = vec![lease(&base.join(".tng-owner.lock"))?];
    select(config)?;
    if base != config.daemon.session_dir {
        held.push(lease(&config.daemon.session_dir.join(".tng-owner.lock"))?);
    }
    let db = config.db_path();
    if let Some(parent) = db.parent() {
        rt_storage::create_dir_all_no_follow(parent)?;
    }
    let mut name = db.into_os_string();
    name.push(".tng-lock");
    held.push(lease(Path::new(&name))?);
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_and_database_have_one_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.daemon.session_dir = tmp.path().join("a");
        cfg.db.path = tmp.path().join("shared.db");
        let held = acquire(&mut cfg).unwrap();
        assert!(acquire(&mut cfg).is_err());
        cfg.daemon.session_dir = tmp.path().join("b");
        assert!(acquire(&mut cfg).is_err());
        drop(held);
        assert!(acquire(&mut cfg).is_ok());
    }
}
