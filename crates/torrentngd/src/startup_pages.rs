//! Optional release of the main executable's clean, immutable text
//! after bootstrap. This drops this process's page table entries. It
//! neither purges the file cache nor changes the mapping's protections.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::Duration;

use rt_session::SessionRegistry;
use tokio::sync::RwLock;

pub(super) async fn configure(registry: &Arc<RwLock<SessionRegistry>>) {
    let mode = std::env::var("TNG_DAEMON_TEXT_RECLAIM");
    if !matches!(mode.as_deref(), Ok("1" | "seed")) {
        return;
    }
    let released = release().unwrap_or(false);
    tracing::info!(component = "startup", released, "executable text reclaim");
    if mode.as_deref() != Ok("seed") || registry.read().await.stats().torrents_seeding != 0 {
        return;
    }

    // A newly created session may import and verify its files only after
    // the API starts listening. Once at most, drop the clean code pages
    // used by that bootstrap. Do no filesystem work on the Tokio worker.
    let registry = Arc::clone(registry);
    tokio::spawn(async move {
        if matches!(
            tokio::time::timeout(Duration::from_secs(30), first_seed(&registry)).await,
            Ok(true)
        ) {
            let released = tokio::task::spawn_blocking(release)
                .await
                .is_ok_and(|result| result.unwrap_or(false));
            tracing::info!(
                component = "startup",
                released,
                "seed bootstrap text reclaim"
            );
        }
    });
}

async fn first_seed(registry: &RwLock<SessionRegistry>) -> bool {
    let changes = registry.read().await.change_notifier();
    // Bound work on a busy registry as well as elapsed time. No polling,
    // per-torrent state or repeated passes on subsequent uploads.
    for _ in 0..64 {
        // Capture notify_waiters before checking state to cover a change
        // between the snapshot and the first poll of the notification.
        let changed = changes.notified();
        let stats = registry.read().await.stats();
        // An unpaused import is initially marked Downloading even when all
        // payload files are already present. Wait for the first verified seed.
        if stats.torrents_seeding != 0 && stats.torrents_checking == 0 {
            return stats.torrents_downloading == 0 && stats.torrents_metadata_pending == 0;
        }
        changed.await;
    }
    false
}

fn text_range(
    maps: impl BufRead,
    anchor: usize,
    entry: usize,
    device: (u32, u32),
    inode: u64,
) -> Option<Range<usize>> {
    let mut lines = maps.lines();
    let range = loop {
        let line = lines.next()?.ok()?;
        let mut fields = line.split_ascii_whitespace();
        let Some((start, end)) = fields.next()?.split_once('-') else {
            continue;
        };
        if fields.next() != Some("r-xp") {
            continue;
        }
        let range = usize::from_str_radix(start, 16).ok()?..usize::from_str_radix(end, 16).ok()?;
        if !range.contains(&anchor) || !range.contains(&entry) {
            continue;
        }
        fields.next()?; // file offset
        let (major, minor) = fields.next()?.split_once(':')?;
        if (
            u32::from_str_radix(major, 16).ok()?,
            u32::from_str_radix(minor, 16).ok()?,
        ) != device
            || inode == 0
            || fields.next()?.parse::<u64>().ok()? != inode
        {
            return None;
        }
        break range;
    };
    // Require all four fields on this mapping. Fail closed on older
    // kernels, partial reads, private patches, swapping or memory locks.
    let mut clean = 0;
    for line in lines {
        let line = line.ok()?;
        let mut fields = line.split_ascii_whitespace();
        let bit = match fields.next()? {
            "Anonymous:" => 1,
            "Private_Dirty:" => 2,
            "Locked:" => 4,
            "Swap:" => 8,
            "VmFlags:" => return (clean == 15).then_some(range),
            key if key.contains('-') => return None,
            _ => continue,
        };
        if clean & bit != 0 || fields.next()? != "0" || fields.next()? != "kB" {
            return None;
        }
        clean |= bit;
    }
    None
}

pub(super) fn release() -> io::Result<bool> {
    if !fs::read_to_string("/proc/self/status")?.lines().any(|s| {
        s.strip_prefix("TracerPid:")
            .is_some_and(|pid| pid.trim() == "0")
    }) {
        return Ok(false);
    }
    let exe = fs::metadata("/proc/self/exe")?;
    let dev = exe.dev();
    // SAFETY: AT_ENTRY reads the loader-provided entry point, with no
    // pointer argument. A missing value cannot match our mapping.
    let entry = unsafe { libc::getauxval(libc::AT_ENTRY) } as usize;
    let Some(text) = text_range(
        BufReader::new(File::open("/proc/self/smaps")?),
        release as *const () as usize,
        entry,
        (libc::major(dev), libc::minor(dev)),
        exe.ino(),
    ) else {
        return Ok(false);
    };
    // SAFETY: the range is the private, non-writable file mapping of
    // this function and the program entry point, checked by device and
    // inode. The process never remaps or writes its own ELF text. No
    // private data can be lost. Linux keeps the mapping and refaults
    // the same executable bytes, even when a thread is executing here.
    let rc = unsafe {
        libc::madvise(
            text.start as *mut libc::c_void,
            text.len(),
            libc::MADV_DONTNEED,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rt_session::{TorrentEntry, TorrentState};

    fn entry(name: &str, state: TorrentState) -> TorrentEntry {
        let mut row = TorrentEntry::new(name.into(), name.into(), "/data".into());
        row.state = state;
        row
    }

    #[tokio::test]
    async fn waits_for_initial_seed_verification_without_blocking_registry_writers() {
        let registry = RwLock::new(SessionRegistry::new());
        let wait = first_seed(&registry);
        tokio::pin!(wait);
        let pending = async {
            tokio::task::yield_now().await;
            registry
                .write()
                .await
                .add(entry("new", TorrentState::Downloading))
                .unwrap();
            tokio::task::yield_now().await;
            let mut rows = registry.write().await;
            rows.add(entry("ready", TorrentState::Seeding)).unwrap();
            rows.get_mut("new").unwrap().state = TorrentState::Checking;
            drop(rows);
            tokio::task::yield_now().await;
        };
        tokio::select! {
            biased;
            _ = &mut wait => panic!("empty or checking registry"),
            _ = pending => {}
        }
        registry.write().await.get_mut("new").unwrap().state = TorrentState::Seeding;
        assert!(tokio::time::timeout(Duration::from_secs(1), wait)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn skips_followup_when_other_downloads_are_active() {
        for state in [TorrentState::Downloading, TorrentState::MetadataPending] {
            let mut rows = SessionRegistry::new();
            rows.add(entry("other", state)).unwrap();
            rows.add(entry("ready", TorrentState::Seeding)).unwrap();
            assert!(!first_seed(&RwLock::new(rows)).await);
        }
    }
    const HEADER: &str = "1000-4000 r-xp 00000000 fd:03 42 /build/my daemon\n";
    const FIELDS: &str = "Rss: 8 kB\nAnonymous: 0 kB\nPrivate_Dirty: 0 kB\nLocked: 0 kB\nSwap: 0 kB\nVmFlags: rd ex\n";

    fn parse(input: &str) -> Option<Range<usize>> {
        text_range(input.as_bytes(), 0x1111, 0x3030, (253, 3), 42)
    }

    #[test]
    fn matches_only_clean_main_text_covering_both_addresses() {
        let maps = format!("{HEADER}{FIELDS}");
        assert_eq!(
            parse(&format!("0-1000 r--p 0 fd:03 42 /app\n{FIELDS}{maps}")),
            Some(0x1000..0x4000)
        );
        for (old, replacement) in [
            ("r-xp", "rwxp"),
            ("r-xp", "r-xs"),
            ("fd:03", "fd:04"),
            ("42", "43"),
            ("1000-", "2000-"),
            ("-4000", "-3030"),
        ] {
            assert!(parse(&maps.replace(old, replacement)).is_none());
        }
    }

    #[test]
    fn rejects_modified_or_incomplete_maps_without_borrowing_next_fields() {
        let maps = format!("{HEADER}{FIELDS}");
        for key in ["Anonymous", "Private_Dirty", "Locked", "Swap"] {
            let field = format!("{key}: 0 kB\n");
            assert!(parse(&maps.replace(&field, &format!("{key}: 4 kB\n"))).is_none());
            assert!(parse(&maps.replace(&field, "")).is_none());
        }
        assert!(parse(&format!(
            "{HEADER}Anonymous: 0 kB\n5000-6000 r--p 0 fd:03 42 /app\n{FIELDS}"
        ))
        .is_none());
        assert!(parse(&maps.replace("VmFlags: rd ex\n", "")).is_none());
    }
}
