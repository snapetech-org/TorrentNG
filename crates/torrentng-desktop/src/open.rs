//! Second launches only stage inputs for review. They must never run stale
//! engine cleanup while another window is still supervising the session.
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_MESSAGE: u64 = 256 * 1024;
pub const MAX_FILE: usize = 16 * 1024 * 1024;
pub const MAX_BATCH: usize = 64 * 1024 * 1024;

pub fn local_path(input: &str) -> Option<PathBuf> {
    let path = if input.starts_with("file:") {
        let url = reqwest::Url::parse(input).ok()?;
        if url.host_str().is_some_and(|s| s != "localhost") {
            return None;
        }
        url.to_file_path().ok()?
    } else {
        if input.contains("://") {
            return None;
        }
        PathBuf::from(input)
    };
    if !path.extension()?.eq_ignore_ascii_case("torrent") {
        return None;
    }
    std::path::absolute(path).ok()
}

pub fn inputs(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .take(256)
        .filter_map(|arg| {
            if arg.len() > 8192 || arg.chars().any(char::is_control) {
                return None;
            }
            if arg
                .get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case("magnet:?"))
            {
                return Some(arg);
            }
            local_path(&arg)?.into_os_string().into_string().ok()
        })
        .collect()
}

pub fn read_file(path: &Path) -> io::Result<(String, Vec<u8>)> {
    if !path.is_file() {
        return Err(io::Error::other("Choose a regular .torrent file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE {
        return Err(io::Error::other("Torrent file exceeds 16 MiB"));
    }
    Ok((
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        bytes,
    ))
}

pub fn lock_file(dir: &Path, name: &str) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(name))?;
    file.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => io::Error::from(io::ErrorKind::WouldBlock),
        TryLockError::Error(e) => e,
    })?;
    Ok(file)
}

pub fn claim(dir: &Path, args: &[String]) -> io::Result<Option<File>> {
    match lock_file(dir, "desktop.lock") {
        Ok(guard) => Ok(Some(guard)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            let message = serde_json::to_vec(args)?;
            if message.len() as u64 > MAX_MESSAGE {
                return Err(io::Error::other("Too many torrent inputs"));
            }
            let dir = dir.join("open");
            fs::create_dir_all(&dir)?;
            let pending = dir.join(format!("{}.pending", crate::backend::new_token()));
            let mut options = OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&pending)?.write_all(&message)?;
            fs::rename(&pending, pending.with_extension("ready"))?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub fn take_requests(dir: &Path) -> Vec<Vec<String>> {
    let Ok(files) = fs::read_dir(dir.join("open")) else {
        return vec![];
    };
    let mut requests = Vec::new();
    for entry in files.flatten().take(64) {
        let file = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || !file.extension().is_some_and(|ext| ext == "ready")
        {
            continue;
        }
        let Ok(reader) = File::open(&file) else {
            continue;
        };
        let parsed = serde_json::from_reader::<_, Vec<String>>(reader.take(MAX_MESSAGE + 1));
        if fs::remove_file(&file).is_ok() {
            if let Ok(args) = parsed {
                requests.push(inputs(args));
            }
        }
    }
    requests
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn second_window_forwards_links_to_first_without_taking_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let first = claim(dir.path(), &[]).unwrap().unwrap();
        let args = inputs([
            "magnet:?xt=urn:btih:123".into(),
            "movie.torrent".into(),
            "not-a-torrent".into(),
        ]);
        assert_eq!(args.len(), 2);
        assert!(claim(dir.path(), &args).unwrap().is_none());
        assert_eq!(take_requests(dir.path()), vec![args]);
        assert!(take_requests(dir.path()).is_empty());
        drop(first);
        assert!(claim(dir.path(), &[]).unwrap().is_some());
    }
    #[test]
    fn reject_nonlocal_file_urls_and_injected_lines() {
        assert!(local_path("file://example.com/a.torrent").is_none());
        assert!(inputs([
            "magnet:?abc\nmagnet:?xyz".into(),
            "https://example.com/a.torrent".into()
        ])
        .is_empty());
    }
}
