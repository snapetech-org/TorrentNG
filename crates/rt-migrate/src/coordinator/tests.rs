use super::*;
use std::fs;

fn fixture(data: &[u8]) -> TorrentMeta {
    let mut raw = format!(
        "d4:infod6:lengthi{}e4:name1:x12:piece lengthi16384e6:pieces{}:",
        data.len(),
        data.len().div_ceil(16384) * 20
    )
    .into_bytes();
    for piece in data.chunks(16384) {
        raw.extend(Sha1::digest(piece));
    }
    raw.extend(b"ee");
    parse_torrent(&raw).unwrap()
}

#[test]
fn immutable_preflight_rejects_damage_and_writable_mounts() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x");
    let data = vec![7; 32769];
    let meta = fixture(&data);
    let run = || verify_inner(&meta, tmp.path(), |_| Ok(()));
    assert!(run().is_err());
    assert!(!path.exists());
    fs::write(&path, &data).unwrap();
    assert_eq!(run().unwrap().v1_pieces, 3);
    assert!(verify(&meta, tmp.path())
        .unwrap_err()
        .to_string()
        .contains("writable"));
    for size in [0, 32768, 32769, 32770] {
        let wrong = vec![0; size];
        fs::write(&path, &wrong).unwrap();
        assert!(run().is_err());
        assert_eq!(fs::read(&path).unwrap(), wrong);
    }
    fs::remove_file(&path).unwrap();
    fs::write(tmp.path().join("real"), &data).unwrap();
    std::os::unix::fs::symlink("real", &path).unwrap();
    assert!(run().is_err());
}

#[test]
fn full_v2_and_hybrid_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let data = b"hello";
    let mut raw = b"d4:infod9:file treed1:xd0:d6:lengthi5e11:pieces root32:".to_vec();
    raw.extend(BlockHash::of(data).0);
    raw.extend(b"eee6:lengthi5e12:meta versioni2e4:name1:x12:piece lengthi16384e6:pieces20:");
    raw.extend(Sha1::digest(data));
    raw.extend(b"ee");
    let meta = parse_torrent(&raw).unwrap();
    let TorrentMeta::Hybrid(_, v2) = &meta else {
        panic!()
    };
    fs::write(tmp.path().join("x"), data).unwrap();
    for m in [&meta, &TorrentMeta::V2(v2.clone())] {
        let proof = verify_inner(m, tmp.path(), |_| Ok(())).unwrap();
        assert_eq!(proof.v2_files, 1);
    }
    let mut bad = v2.clone();
    bad.files[0].pieces_root = Some([0; 32]);
    assert!(verify_inner(&TorrentMeta::V2(bad), tmp.path(), |_| Ok(())).is_err());
}

#[test]
fn interrupted_handoff_keeps_reservations_and_rolls_back_only_owned_metadata() {
    use journal::{Journal, Observation as O, Owner, Phase, Receipt};
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("migration.db");
    fs::write(tmp.path().join("x"), b"hello").unwrap();
    let proof = verify_inner(&fixture(b"hello"), tmp.path(), |_| Ok(())).unwrap();
    let owner = Owner {
        client: crate::MigrationSource::QBittorrent,
        id: "source".into(),
        was_active: true,
        forced: false,
        automatic: false,
    };
    let mut journal = Journal::open(&db).unwrap();
    let mut e = journal
        .reserve("op".into(), proof.clone(), vec![owner.clone()], true)
        .unwrap();
    assert!(journal
        .reserve("another".into(), proof.clone(), vec![owner.clone()], true)
        .is_err());
    let mut shared = proof.clone();
    shared.identity.v1 = Some("b".repeat(40));
    assert!(journal
        .reserve("cross".into(), shared, vec![owner.clone()], true)
        .is_err());
    drop(journal);
    for command in [O::ExclusiveSource, O::AllStoppedAndDrained, O::TargetAbsent] {
        let mut j = Journal::open(&db).unwrap();
        e = j.advance(&e, command).unwrap();
    }
    let TorrentMeta::V1(meta) = fixture(b"hello") else {
        panic!()
    };
    let mut j = Journal::open(&db).unwrap();
    assert!(j.create_paused(&e, b"invalid", tmp.path()).is_err());
    e = j.create_paused(&e, &meta.raw, tmp.path()).unwrap();
    assert!(j.remove_owned_metadata(&e).is_err());
    let receipt = e.receipt.clone().unwrap();
    let stale = Receipt {
        generation: receipt.generation + 1,
        ..receipt.clone()
    };
    drop(j);
    for command in [
        O::RecheckRequested(&receipt),
        O::Checked(&receipt, &proof),
        O::Ready(&receipt),
        O::Seeding {
            receipt: &receipt,
            downloaded: 0,
            left: 0,
            tracker_accepted: false,
        },
        O::IsolatedAndDrained(&receipt),
        O::RemoveOwned(&receipt),
        O::ConfirmedAbsent,
        O::SafeToRestore(&proof),
        O::OriginalRestored,
    ] {
        let mut j = Journal::open(&db).unwrap();
        assert_eq!(j.load("op").unwrap(), e);
        assert_eq!(
            j.reconciliation_queue().unwrap(),
            vec![("op".into(), e.phase)]
        );
        if e.phase == Phase::Inactive {
            assert!(j.advance(&e, O::RemoveOwned(&stale)).is_err());
        }
        if e.phase == Phase::Absent {
            let mut corrupt = proof.clone();
            corrupt.files[0].inode += 1;
            assert!(j.advance(&e, O::SafeToRestore(&corrupt)).is_err());
        }
        let old = e.clone();
        if e.phase == Phase::RemoveMetadata {
            j.registration(&e).unwrap();
            e = j.remove_owned_metadata(&e).unwrap();
            assert!(j.registration(&e).is_err());
            assert_eq!(fs::read(tmp.path().join("x")).unwrap(), b"hello");
        } else {
            e = j.advance(&e, command).unwrap();
        }
        assert!(j.advance(&old, O::Unknown).is_err());
    }
    assert_eq!(e.phase, Phase::Restored);
    let mut j = Journal::open(&db).unwrap();
    let e = j
        .reserve("second".into(), proof.clone(), vec![owner.clone()], true)
        .unwrap();
    let frozen = j.advance(&e, O::Unknown).unwrap();
    assert_eq!(frozen.phase, Phase::Frozen);
    assert!(j.advance(&frozen, O::Reconciled(&proof)).is_err());
    assert!(j.reserve("third".into(), proof, vec![owner], true).is_err());
}

#[test]
fn qbit_resume_restores_private_tracker_tiers() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("sample.fastresume");
    fs::write(&p, b"d8:trackersll3:oneel3:twoeee").unwrap();
    let config = inventory::tracker_config(
        fixture(b"hello"),
        crate::MigrationSource::QBittorrent,
        Some(&p),
    )
    .unwrap();
    assert_eq!(config.0.as_deref(), Some("one"));
    assert_eq!(config.1, vec![vec!["one"], vec!["two"]]);
}

#[test]
fn pieces_span_real_files_and_virtual_padding_but_empty_files_are_required() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("set");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), b"abc").unwrap();
    fs::write(root.join("b"), b"def").unwrap();
    let mut raw=b"d4:infod5:filesld6:lengthi3e4:pathl1:aeed4:attr1:p6:lengthi2e4:pathl1:peed6:lengthi0e4:pathl1:zeed6:lengthi3e4:pathl1:beee4:name3:set12:piece lengthi16384e6:pieces20:".to_vec();
    raw.extend(Sha1::digest(b"abc\0\0def"));
    raw.extend(b"ee");
    let meta = parse_torrent(&raw).unwrap();
    assert!(verify_inner(&meta, dir.path(), |_| Ok(())).is_err());
    assert!(!root.join("z").exists());
    fs::write(root.join("z"), []).unwrap();
    let proof = verify_inner(&meta, dir.path(), |_| Ok(())).unwrap();
    assert_eq!(proof.files.len(), 3);
    assert_eq!(proof.bytes, 6);
    assert_eq!(proof.v1_pieces, 1);
    assert!(!root.join("p").exists());
}

#[test]
fn stopped_import_requires_exact_unique_sources() {
    use journal::{Journal, Owner};
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("x"), b"hello").unwrap();
    let proof = verify_inner(&fixture(b"hello"), tmp.path(), |_| Ok(())).unwrap();
    let mut j = Journal::open(&tmp.path().join("db")).unwrap();
    let owner = Owner {
        client: crate::MigrationSource::RTorrent,
        id: proof.identity.v1.clone().unwrap(),
        was_active: false,
        forced: false,
        automatic: false,
    };
    for bad in [
        vec![],
        vec![owner.clone(), owner.clone()],
        vec![Owner {
            id: "wrong".into(),
            ..owner.clone()
        }],
        vec![Owner {
            automatic: true,
            ..owner.clone()
        }],
    ] {
        assert!(j.reserve("bad".into(), proof.clone(), bad, true).is_err());
    }
    j.reserve("stopped".into(), proof, vec![owner], true)
        .unwrap();
}
