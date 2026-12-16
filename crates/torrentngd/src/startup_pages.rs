//! One optional release of the main executable's clean, immutable text
//! after bootstrap. This drops this process's page table entries. It
//! neither purges the file cache nor changes the mapping's protections.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;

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
