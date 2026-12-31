#![cfg(target_os = "linux")]
use rt_engine::seed_only::SeedOnly;
use rt_hash::BlockHash;
use rt_migrate::{
    coordinator::{
        journal::{Journal, Observation as O, Owner, Phase},
        verify,
    },
    MigrationSource,
};
use rt_peer_wire::Message;
use sha1::{Digest, Sha1};
use std::{fs, path::Path, time::Duration};

fn metainfo(kind: &str) -> Vec<u8> {
    let mut raw = b"d4:infod".to_vec();
    if kind != "v1" {
        raw.extend(b"9:file treed1:xd0:d6:lengthi8e11:pieces root32:");
        raw.extend(BlockHash::of(b"verified").0);
        raw.extend(b"eee");
    }
    if kind != "v2" {
        raw.extend(b"6:lengthi8e")
    }
    if kind != "v1" {
        raw.extend(b"12:meta versioni2e")
    }
    raw.extend(b"4:name1:x12:piece lengthi16384e");
    if kind != "v2" {
        raw.extend(b"6:pieces20:");
        raw.extend(Sha1::digest(b"verified"));
    }
    raw.extend(b"ee");
    raw
}

#[test]
fn writable_mount_never_mints_seed_authority() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("x"), b"verified").unwrap();
    for kind in ["v1", "hybrid", "v2"] {
        let meta = rt_metainfo::parse_torrent(&metainfo(kind)).unwrap();
        assert!(verify(&meta, dir.path())
            .unwrap_err()
            .to_string()
            .contains("writable"));
    }
}

#[test]
#[ignore = "requires the isolated read-only fixture from scripts/test_seed_only.sh"]
fn immutable_upload_and_late_corruption() {
    let root = Path::new("/seed");
    exercise_handoff(root);
    let dir = tempfile::tempdir().unwrap();
    let mut active = vec![];
    let request = Message::Request {
        piece: 0,
        begin: 0,
        length: 8,
    };
    for kind in ["v1", "hybrid", "v2"] {
        let db = dir.path().join(kind);
        let raw = metainfo(kind);
        let meta = rt_metainfo::parse_torrent(&raw).unwrap();
        let proof = verify(&meta, root).unwrap();
        let mut j = Journal::open(&db).unwrap();
        let owners = vec![Owner {
            client: MigrationSource::RTorrent,
            id: "fixture".into(),
            was_active: true,
            automatic: false,
            forced: false,
        }];
        let mut e = j.reserve(kind.to_owned(), proof, owners, true).unwrap();
        for observation in [O::ExclusiveSource, O::AllStoppedAndDrained, O::TargetAbsent] {
            e = j.advance(&e, observation).unwrap();
        }
        e = j.create_paused(&e, &raw, root).unwrap();
        let receipt = e.receipt.clone().unwrap();
        assert!(SeedOnly::recheck(Journal::open(&db).unwrap(), kind).is_err());
        j.advance(&e, O::RecheckRequested(&receipt)).unwrap();
        let mut actor = SeedOnly::recheck(Journal::open(&db).unwrap(), kind).unwrap();
        assert!(actor.respond(&request).is_err());
        let checked = j.load(kind).unwrap();
        let started = j.advance(&checked, O::Ready(&receipt)).unwrap();
        let result = actor.respond(&request).unwrap();
        assert_eq!(
            result,
            Message::Piece {
                piece: 0,
                begin: 0,
                data: bytes::Bytes::from_static(b"verified")
            }
        );
        assert!(actor.respond(&result).is_err());
        assert!(actor
            .respond(&Message::Request {
                piece: 0,
                begin: 1,
                length: 8
            })
            .is_err());
        let complete = j
            .advance(
                &started,
                O::Seeding {
                    receipt: &receipt,
                    downloaded: 0,
                    left: 0,
                    tracker_accepted: true,
                },
            )
            .unwrap();
        assert_eq!(complete.phase, Phase::Committed);
        assert!(SeedOnly::recheck(Journal::open(&db).unwrap(), kind).is_err());
        let frozen = j.advance(&complete, O::Unknown).unwrap();
        assert_eq!(frozen.phase, Phase::Frozen);
        assert!(actor.respond(&request).is_err());
        drop(actor);
        let mut recovered = SeedOnly::restore_committed(Journal::open(&db).unwrap(), kind).unwrap();
        assert_eq!(j.load(kind).unwrap().phase, Phase::Committed);
        assert!(recovered.respond(&request).is_ok());
        active.push((kind, j, recovered));
    }
    fs::write("/control/ready", b"ready").unwrap();
    for _ in 0..300 {
        if fs::read("/seed/x").unwrap() == b"damaged!" {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(fs::read("/seed/x").unwrap(), b"damaged!");
    for (kind, j, mut actor) in active {
        assert!(actor.respond(&request).is_err());
        assert_eq!(j.load(kind).unwrap().phase, Phase::Isolate);
        assert!(actor.respond(&request).is_err());
    }
}

use rt_engine::seed_only::handoff::{FencedClients, Handoff, Outcome, SeedStatus};
use rt_migrate::coordinator::journal::Entry;

#[derive(Default)]
struct Fixture {
    stopped: bool,
    timed_out: bool,
    isolated: bool,
    restored: bool,
    accepted: bool,
}
impl FencedClients for Fixture {
    fn confirm_source_and_target_absence(&mut self, _: &Entry) -> anyhow::Result<()> {
        assert!(!self.stopped);
        Ok(())
    }
    fn stop_exact_and_confirm_drained(&mut self, e: &Entry) -> anyhow::Result<()> {
        assert_eq!(e.phase, Phase::Stop);
        self.stopped = true;
        anyhow::ensure!(!self.timed_out, "lost stop reply");
        Ok(())
    }
    fn confirm_stopped_and_target_absent(&mut self, _: &Entry) -> anyhow::Result<()> {
        assert!(self.stopped);
        Ok(())
    }
    fn confirm_all_sources_inactive(&mut self, _: &Entry) -> anyhow::Result<()> {
        assert!(self.stopped);
        Ok(())
    }
    fn confirm_seeding(&mut self, e: &Entry, actor: &mut SeedOnly) -> anyhow::Result<SeedStatus> {
        assert_eq!(e.phase, Phase::Activate);
        let msg = actor.respond(&Message::Request {
            piece: 0,
            begin: 1,
            length: 3,
        })?;
        assert_eq!(
            msg,
            Message::Piece {
                piece: 0,
                begin: 1,
                data: bytes::Bytes::from_static(b"eri")
            }
        );
        Ok(SeedStatus {
            downloaded: 0,
            left: 0,
            tracker_accepted: self.accepted,
        })
    }
    fn isolate_and_drain(&mut self, e: &Entry) -> anyhow::Result<()> {
        assert_eq!(e.phase, Phase::Isolate);
        self.isolated = true;
        Ok(())
    }
    fn confirm_repair_free_restore(&mut self, e: &Entry) -> anyhow::Result<()> {
        assert!(self.isolated);
        assert_eq!(e.phase, Phase::Absent);
        Ok(())
    }
    fn resume_original_and_confirm(&mut self, e: &Entry) -> anyhow::Result<()> {
        assert_eq!(e.phase, Phase::Restore);
        self.restored = true;
        self.stopped = false;
        Ok(())
    }
}

fn exercise_handoff(root: &Path) {
    let mut raw = b"d8:announce16:http://localhost".to_vec();
    raw.extend(&metainfo("v1")[1..]);
    for scenario in ["accepted", "rejected", "timeout"] {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("journal.sqlite");
        let mut clients = Fixture {
            accepted: scenario == "accepted",
            timed_out: scenario == "timeout",
            ..Fixture::default()
        };
        let make = || Handoff {
            db: &db,
            operation: "test".into(),
            owners: vec![Owner {
                client: MigrationSource::QBittorrent,
                id: "qb-test".into(),
                was_active: true,
                automatic: false,
                forced: false,
            }],
            metainfo: &raw,
            root,
        };
        let result = make().execute(&mut clients);
        let j = Journal::open(&db).unwrap();
        let e = j.load("test").unwrap();
        match scenario {
            "accepted" => {
                assert!(matches!(result, Ok(Outcome::Committed(_))));
                assert_eq!(e.phase, Phase::Committed);
                assert!(clients.stopped);
            }
            "rejected" => {
                assert!(matches!(result, Ok(Outcome::Restored)));
                assert_eq!(e.phase, Phase::Restored);
                assert!(clients.restored);
                assert!(j.registration(&e).is_err());
            }
            _ => {
                assert!(result.is_err());
                assert_eq!(e.phase, Phase::Frozen);
                assert!(clients.stopped && !clients.restored);
            }
        }
        assert!(make().execute(&mut clients).is_err());
        assert_eq!(fs::read(root.join("x")).unwrap(), b"verified");
    }
}
