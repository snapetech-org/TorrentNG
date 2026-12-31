use anyhow::{anyhow, bail, ensure, Result};
use rt_engine::seed_only::{
    handoff::{FencedClients, Handoff, Outcome, SeedStatus},
    SeedOnly,
};
use rt_migrate::coordinator::{
    journal::{Entry, Journal, Observation, Owner, Phase},
    Identity,
};
use rt_peer_wire::Message;
use serde::Deserialize;
use std::{
    io::{self, BufRead, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    operation: String,
    owners: Vec<Owner>,
    hash: String,
    resume: bool,
    verify_only: bool,
}

fn input() -> Result<String> {
    let mut line = String::new();
    use std::io::Read;
    io::stdin().lock().take(65536).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "controller disconnected");
    Ok(line.trim().to_owned())
}
fn send(s: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{s}")?;
    out.flush()?;
    Ok(())
}
fn command(name: &str) -> Result<()> {
    send(name)?;
    ensure!(input()? == "ok", "unconfirmed {name}");
    Ok(())
}
struct Controller;
impl FencedClients for Controller {
    fn confirm_source_and_target_absence(&mut self, _: &Entry) -> Result<()> {
        command("exclusive")
    }
    fn stop_exact_and_confirm_drained(&mut self, _: &Entry) -> Result<()> {
        command("stop")
    }
    fn confirm_stopped_and_target_absent(&mut self, _: &Entry) -> Result<()> {
        command("absent")
    }
    fn confirm_all_sources_inactive(&mut self, _: &Entry) -> Result<()> {
        command("inactive")
    }
    fn confirm_seeding(&mut self, _: &Entry, actor: &mut SeedOnly) -> Result<SeedStatus> {
        actor.check_payload()?;
        send("announce")?;
        let tracker_accepted = match input()?.as_str() {
            "ok" => true,
            "rejected" => false,
            _ => bail!("ambiguous announce"),
        };
        Ok(SeedStatus {
            downloaded: 0,
            left: 0,
            tracker_accepted,
        })
    }
    fn isolate_and_drain(&mut self, _: &Entry) -> Result<()> {
        command("drain")
    }
    fn confirm_repair_free_restore(&mut self, _: &Entry) -> Result<()> {
        command("restore_safe")
    }
    fn resume_original_and_confirm(&mut self, _: &Entry) -> Result<()> {
        command("restore")
    }
}

pub fn run() -> Result<()> {
    let start: Start = serde_json::from_str(&input()?)?;
    ensure!(
        start.operation.len() == 32 && start.operation.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid operation id"
    );
    let db = Path::new("/journal/ownership.sqlite");
    let root = Path::new("/seed");
    let raw = rt_storage::read_file_no_follow_limited(
        Path::new("/source.torrent"),
        rt_metainfo::MAX_TORRENT_BYTES,
    )?;
    let meta = rt_metainfo::parse_torrent(&raw)?;
    let id = Identity::from_meta(&meta);
    ensure!(id.hashes().any(|h| h == start.hash), "unexpected swarm");
    if start.verify_only {
        rt_migrate::coordinator::verify(&meta, root)?;
        return send("verified");
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(format!("/journal/{}.lock", start.operation))?;
    lock.try_lock()?;
    let mut clients = Controller;
    let mut actor = if start.resume {
        let journal = Journal::open(db).map_err(|e| anyhow!("{e}"))?;
        let entry = journal.load(&start.operation).map_err(|e| anyhow!("{e}"))?;
        ensure!(
            matches!(entry.phase, Phase::Committed | Phase::Frozen)
                && entry.owners == start.owners
                && entry.proof.identity == id
                && entry.proof.metainfo_digest == rt_migrate::coordinator::metainfo_digest(&meta),
            "resume identity mismatch"
        );
        command("inactive")?;
        let reader = SeedOnly::restore_committed(journal, &start.operation)?;
        command("inactive")?;
        command("announce")?;
        command("inactive")?;
        Box::new(reader)
    } else {
        let h = Handoff {
            db,
            operation: start.operation.clone(),
            owners: start.owners,
            metainfo: &raw,
            root,
        };
        match h.execute(&mut clients)? {
            Outcome::Committed(actor) => actor,
            Outcome::Restored => return send("restored"),
        }
    };
    send("ready")?;
    loop {
        let line = input()?;
        match line.as_str() {
            "quit" => return Ok(()),
            "check" => {
                actor.check_payload()?;
                send("ok")?;
            }
            "freeze" => {
                let mut journal = Journal::open(db).map_err(|e| anyhow!("{e}"))?;
                let entry = journal.load(&start.operation).map_err(|e| anyhow!("{e}"))?;
                if entry.phase == Phase::Committed {
                    journal
                        .advance(&entry, Observation::Unknown)
                        .map_err(|e| anyhow!("{e}"))?;
                }
                return send("frozen");
            }
            _ => {
                ensure!(line.len() == 26, "invalid request size");
                let request = || -> Result<Message> { Ok(Message::parse(&hex::decode(line)?)?) };
                match request().and_then(|msg| actor.respond(&msg)) {
                    Ok(response) => send(&hex::encode(response.encode()))?,
                    Err(_) => {
                        actor.check_payload()?;
                        send("invalid")?;
                    }
                }
            }
        }
    }
}
