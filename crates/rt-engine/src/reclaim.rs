//! Count allocated blocks once, only when every name for a regular file
//! participates. The caller has already checked ownership and storage roots.
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Default)]
struct Group {
    blocks: u64,
    expected: u64,
    entries: HashSet<(u64, u64, OsString)>,
    changed: bool,
}

#[derive(Default)]
pub(super) struct Allocation(HashMap<(u64, u64), Group>);

impl Allocation {
    pub(super) fn observe(&mut self, path: &Path, meta: &Metadata) -> bool {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return false;
        };
        let Ok(dir) = parent.metadata() else {
            return false;
        };
        let group = self
            .0
            .entry((meta.dev(), meta.ino()))
            .or_insert_with(|| Group {
                blocks: meta.blocks(),
                expected: meta.nlink(),
                ..Group::default()
            });
        group.changed |= group.expected != meta.nlink() || group.blocks != meta.blocks();
        group
            .entries
            .insert((dir.dev(), dir.ino(), name.to_owned()));
        true
    }
    pub(super) fn finish(self) -> (u64, usize) {
        let mut bytes = 0u64;
        let mut linked = 0;
        for group in self.0.into_values() {
            if !group.changed && group.entries.len() as u64 == group.expected {
                bytes = bytes.saturating_add(group.blocks.saturating_mul(512));
            } else {
                linked += group.entries.len();
            }
        }
        (bytes, linked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn all_names_once_even_with_aliases() {
        let root = std::env::temp_dir().join(format!("tng-link-check-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::write(&a, [1u8; 4096]).unwrap();
        fs::hard_link(&a, &b).unwrap();
        std::os::unix::fs::symlink(&root, root.join("alias")).unwrap();
        let meta = a.metadata().unwrap();
        let mut partial = Allocation::default();
        assert!(partial.observe(&a, &meta));
        assert!(partial.observe(&root.join("alias/a"), &meta));
        assert_eq!(partial.finish(), (0, 1));
        let mut all = Allocation::default();
        assert!(all.observe(&a, &meta));
        assert!(all.observe(&b, &meta));
        assert_eq!(all.finish(), (meta.blocks() * 512, 0));
        fs::remove_dir_all(root).unwrap();
    }
}
