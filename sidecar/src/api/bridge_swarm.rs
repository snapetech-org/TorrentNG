//! External clients have no park/fence RPC. Keep a durable copy before
//! detaching metadata, and observe absence before installing the other hash.
//! The remote daemon remains responsible for piece checks and disk I/O.
use super::server::AppState;
use crate::backend::{BackendType, TorrentBackend};
use crate::rtorrent::{files::RawFile, torrents::RawTorrent};
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use base64::{prelude::BASE64_STANDARD as B64, Engine as _};
use rt_metainfo::{
    parse_torrent,
    swarm::{public_counterpart, validate_swarm_payload, PublicVariant, MAX_SWARM_METAINFO_BYTES},
    TorrentMeta, TorrentMetaV1,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::sync::RwLock;

pub(super) static SWITCH: RwLock<()> = RwLock::const_new(());
type Result<T> = std::result::Result<T, &'static str>;
const RPC: &str =
    "Client operation failed. Refresh Swarm Switch and retry restoration if a handoff is pending.";
const STORE: &str = "Cannot read or save the Bridge Swarm Switch journal.";
const CONFLICT: &str =
    "Swarm ownership changed. Check both hashes and the save path in the client before retrying.";
const LAYOUT: &str =
    "Use the original file names, directory and normal priority for all files before switching.";

#[derive(Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Request {
    variant: String,
    original_torrent_base64: Option<String>,
    public_torrent_base64: Option<String>,
    expected_public_hash: Option<String>,
    confirm_handoff: bool,
    auto_restore: bool,
    probe_public: bool,
}

struct Pair {
    original: String,
    public: String,
    raw: Vec<u8>,
    counterpart: Vec<u8>,
    dir: String,
    category: String,
    phase: String,
    auto: bool,
}

#[derive(Clone)]
struct Journal {
    path: PathBuf,
    scope: String,
}

impl Journal {
    fn new(s: &AppState) -> Self {
        let c = &s.cfg;
        let kind = s.backend.backend_type();
        let endpoint = match kind {
            BackendType::Rtorrent => {
                format!("{:?}/{:?}", c.rtorrent.scgi_socket, c.rtorrent.scgi_addr)
            }
            BackendType::Qbittorrent => {
                format!("{}:{:?}", c.qbittorrent.url, c.qbittorrent.username)
            }
            BackendType::Transmission => {
                format!("{}:{:?}", c.transmission.url, c.transmission.username)
            }
            BackendType::Deluge => c.deluge.url.clone(),
            BackendType::Torrentng => unreachable!(),
        };
        Self {
            path: c.cache_path().with_file_name("swarm-switch.sqlite"),
            scope: format!(
                "{}-{}",
                kind.as_str(),
                hex::encode(Sha256::digest(endpoint))
            ),
        }
    }

    async fn sql<T: Send + 'static>(
        &self,
        op: impl FnOnce(&Connection, &str) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T> {
        let journal = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut file = std::fs::OpenOptions::new();
            file.read(true).write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                file.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            file.open(&journal.path).map_err(|_| STORE)?;
            let conn = Connection::open(&journal.path).map_err(|_| STORE)?;
            conn.execute_batch(
                "PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;
                CREATE TABLE IF NOT EXISTS handoffs(
                    scope TEXT NOT NULL, original TEXT NOT NULL, public TEXT NOT NULL,
                    raw BLOB NOT NULL, counterpart BLOB NOT NULL, dir TEXT NOT NULL,
                    category TEXT NOT NULL, phase TEXT NOT NULL, auto INTEGER NOT NULL,
                    PRIMARY KEY(scope,original), UNIQUE(scope,public)
                );",
            )
            .map_err(|_| STORE)?;
            op(&conn, &journal.scope).map_err(|_| STORE)
        })
        .await
        .map_err(|_| STORE)?
    }

    async fn load(&self, hash: &str) -> Result<Option<Pair>> {
        self.lookup(hash, true).await
    }

    // Progress polls must not allocate the two potentially large torrent blobs.
    async fn lookup(&self, hash: &str, with_files: bool) -> Result<Option<Pair>> {
        let h = hash.to_owned();
        self.sql(move |db, scope| {
            db.query_row(
                "SELECT original, public, CASE WHEN ?3 THEN raw ELSE X'' END,
                 CASE WHEN ?3 THEN counterpart ELSE X'' END, dir, category, phase, auto
                 FROM handoffs WHERE scope=?1 AND (original=?2 OR public=?2)",
                params![scope, h, with_files],
                |r| {
                    Ok(Pair {
                        original: r.get(0)?,
                        public: r.get(1)?,
                        raw: r.get(2)?,
                        counterpart: r.get(3)?,
                        dir: r.get(4)?,
                        category: r.get(5)?,
                        phase: r.get(6)?,
                        auto: r.get(7)?,
                    })
                },
            )
            .optional()
        })
        .await
    }

    async fn insert(&self, p: Pair) -> Result<Pair> {
        self.sql(move |db, scope| {
            db.execute(
                "INSERT INTO handoffs VALUES (?1,?2,?3,?4,?5,?6,?7,'preparing',?8)",
                params![
                    scope,
                    p.original,
                    p.public,
                    p.raw,
                    p.counterpart,
                    p.dir,
                    p.category,
                    p.auto
                ],
            )?;
            Ok(p)
        })
        .await
    }

    async fn phase(&self, p: &Pair, phase: &'static str) -> Result<()> {
        let (a, b) = (p.original.clone(), p.public.clone());
        self.sql(move |db, scope| {
            let rows = if phase == "done" {
                db.execute(
                    "DELETE FROM handoffs WHERE scope=?1 AND original=?2 AND public=?3",
                    params![scope, a, b],
                )?
            } else {
                db.execute(
                    "UPDATE handoffs SET phase=?4 WHERE scope=?1 AND original=?2 AND public=?3",
                    params![scope, a, b, phase],
                )?
            };
            if rows != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(())
        })
        .await
    }

    async fn pending(&self, auto: bool) -> Result<Vec<String>> {
        self.sql(move |db,scope| {
            let mut stmt=db.prepare("SELECT original FROM handoffs WHERE scope=?1 AND ((?2 AND phase='public' AND auto) OR (NOT ?2 AND phase!='public'))")?;
            let rows=stmt.query_map(params![scope,auto], |r|r.get(0))?;
            rows.collect()
        }).await
    }
}

fn decode(raw: Option<&str>) -> Result<Vec<u8>> {
    let s = raw.ok_or("Choose the matching .torrent file first.")?;
    if s.len() > 11_184_812 {
        return Err("Metainfo exceeds 8 MiB.");
    }
    let bytes = B64.decode(s).map_err(|_| "Invalid torrent encoding.")?;
    if bytes.len() > MAX_SWARM_METAINFO_BYTES {
        return Err("Metainfo exceeds 8 MiB.");
    }
    Ok(bytes)
}

fn v1(m: &TorrentMeta) -> Result<&TorrentMetaV1> {
    match m {
        TorrentMeta::V1(v) => Ok(v),
        TorrentMeta::Hybrid(v, _) => Ok(v),
        _ => Err("This client handoff requires a v1 or hybrid torrent with a full SHA-1 infohash."),
    }
}

fn prepare(raw: &[u8], hash: &str, r: &Request) -> Result<(TorrentMeta, TorrentMeta)> {
    if raw.len() > MAX_SWARM_METAINFO_BYTES {
        return Err("Metainfo exceeds 8 MiB.");
    }
    let original = parse_torrent(raw).map_err(|_| "Invalid original metainfo.")?;
    if !original.is_private() || hex::encode(v1(&original)?.info_hash) != hash {
        return Err("The original must be the private .torrent matching this exact client hash.");
    }
    let variant = match r.variant.as_str() {
        "" | "remove_private" => Some(PublicVariant::RemovePrivate),
        "private_zero" => Some(PublicVariant::PrivateZero),
        "remove_private_and_source" => Some(PublicVariant::RemovePrivateAndSource),
        "private_zero_without_source" => Some(PublicVariant::PrivateZeroWithoutSource),
        "supplied" => None,
        _ => return Err("Unknown variant."),
    };
    let supplied;
    let input = if variant.is_none() {
        supplied = decode(r.public_torrent_base64.as_deref())?;
        supplied.as_slice()
    } else {
        if r.public_torrent_base64.is_some() {
            return Err("Choose only one candidate.");
        }
        raw
    };
    let candidate = public_counterpart(input, variant)
        .map_err(|_| "Cannot create a public counterpart from this metainfo.")?;
    validate_swarm_payload(&original, &candidate)
        .map_err(|_| "Torrent versions, file layout or content proofs differ.")?;
    if original.name() != candidate.name() || v1(&original)?.info_hash == v1(&candidate)?.info_hash
    {
        return Err(CONFLICT);
    }
    Ok((original, candidate))
}

fn validate_files(meta: &TorrentMetaV1, files: &[RawFile], rt: bool) -> Result<()> {
    if files.len() != meta.files.len() || files.is_empty() {
        return Err(LAYOUT);
    }
    for (file, expected) in files.iter().zip(&meta.files) {
        let path = expected.path.as_display();
        let relative = if rt {
            path.split_once('/').map_or(&*path, |(_, rest)| rest)
        } else {
            &path
        };
        if file.priority != 1
            || file.size_bytes < 0
            || file.size_bytes as u64 != expected.length
            || file.path != relative
        {
            return Err(LAYOUT);
        }
    }
    Ok(())
}

fn directory(t: &RawTorrent, meta: &TorrentMetaV1, rt: bool) -> Result<String> {
    let mut dir = t.directory.trim_end_matches('/').to_owned();
    if rt {
        if meta
            .files
            .first()
            .is_some_and(|f| f.path.components().len() > 1)
        {
            dir = dir
                .strip_suffix(&format!("/{}", meta.name))
                .ok_or(LAYOUT)?
                .to_owned();
        }
        if [&dir, &t.category]
            .iter()
            .any(|s| s.contains([';', ',', '$', '"', '\\', '\n', '\r']))
        {
            return Err(LAYOUT);
        }
    }
    let windows = dir.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && matches!(dir.as_bytes().get(1..3), Some(b":\\" | b":/"));
    if dir.is_empty() || (!std::path::Path::new(&dir).is_absolute() && !windows) {
        return Err(LAYOUT);
    }
    Ok(dir)
}

async fn rows(b: &dyn TorrentBackend) -> Result<Vec<RawTorrent>> {
    b.list_torrents().await.map_err(|_| RPC)
}
fn find<'a>(list: &'a [RawTorrent], h: &str) -> Option<&'a RawTorrent> {
    list.iter().find(|t| t.hash.eq_ignore_ascii_case(h))
}

// All transitions are serialized by SWITCH. Do not infer success from an
// add/remove RPC alone. Some clients enqueue changes asynchronously.
async fn wait_for(
    b: &dyn TorrentBackend,
    hash: &str,
    other: &str,
    present: bool,
) -> Result<Option<RawTorrent>> {
    for _ in 0..12 {
        let mut list = rows(b).await?;
        if find(&list, other).is_some() {
            return Err(CONFLICT);
        }
        let entry = list
            .iter()
            .position(|t| t.hash.eq_ignore_ascii_case(hash))
            .map(|i| list.swap_remove(i));
        if entry.is_some() == present {
            return Ok(entry);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(RPC)
}

async fn handoff(b: &dyn TorrentBackend, j: &Journal, p: &Pair, restore: bool) -> Result<()> {
    let (from, to, data) = if restore {
        (&p.public, &p.original, &p.raw)
    } else {
        (&p.original, &p.public, &p.counterpart)
    };
    let orig = parse_torrent(&p.raw).map_err(|_| STORE)?;
    let public = parse_torrent(&p.counterpart).map_err(|_| STORE)?;
    validate_swarm_payload(&orig, &public).map_err(|_| STORE)?;
    let meta = v1(&orig)?;
    if hex::encode(meta.info_hash) != p.original || hex::encode(v1(&public)?.info_hash) != p.public
    {
        return Err(STORE);
    }
    let rt = b.backend_type() == BackendType::Rtorrent;
    let list = rows(b).await?;
    let source = find(&list, from);
    let target = find(&list, to);
    if restore && p.phase == "public" && source.is_none() && target.is_some() {
        return Err(CONFLICT);
    }
    if target.is_some() && (!restore || source.is_some()) {
        return Err(CONFLICT);
    }
    if !restore && source.is_none() {
        return Err(CONFLICT);
    }
    if let Some(t) = source {
        if directory(t, meta, rt)? != p.dir {
            return Err(CONFLICT);
        }
        validate_files(meta, &b.list_files(&t.hash).await.map_err(|_| RPC)?, rt)?;
    }
    if restore {
        j.phase(p, "restoring").await?;
    }
    if let Some(t) = source {
        b.stop(&t.hash).await.map_err(|_| RPC)?;
        // A pause RPC can be queued. Never remove an active source.
        let mut stopped = false;
        for _ in 0..12 {
            let snapshot = rows(b).await?;
            let row = find(&snapshot, from).ok_or(CONFLICT)?;
            if find(&snapshot, to).is_some() || directory(row, meta, rt)? != p.dir {
                return Err(CONFLICT);
            }
            if !row.is_active && row.down_rate == 0 && row.up_rate == 0 {
                stopped = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if !stopped {
            return Err("The client did not stop in time. Restore the private torrent and retry.");
        }
        if b.remove(&t.hash, false).await.map_err(|_| RPC)?
            != crate::backend::RemoveOutcome::Removed
        {
            return Err(CONFLICT);
        }
        wait_for(b, from, to, false).await?;
    }
    if target.is_none() {
        b.add_torrent(data, &p.dir, &p.category, false)
            .await
            .map_err(|_| RPC)?;
    }
    let installed = wait_for(b, to, from, true).await?.ok_or(RPC)?;
    if directory(&installed, meta, rt)? != p.dir {
        return Err(CONFLICT);
    }
    validate_files(
        meta,
        &b.list_files(&installed.hash).await.map_err(|_| RPC)?,
        rt,
    )?;
    b.recheck(&installed.hash).await.map_err(|_| RPC)?;
    b.start(&installed.hash).await.map_err(|_| RPC)?;
    j.phase(p, if restore { "done" } else { "public" }).await
}

fn probe_enabled() -> bool {
    std::env::var("TNG_BRIDGE_SWARM_DHT").as_deref() == Ok("1")
}

// Only called with the derived public identity. Never announce from the
// Bridge, and never assume it shares the remote client's VPN route.
async fn observe(hash: [u8; 20], requested: bool) -> Value {
    use rt_dht::{DhtQuery, KrpcMessage, NodeId};
    use std::collections::{HashSet, VecDeque};
    use tokio::net::{lookup_host, UdpSocket};
    let mut peers = HashSet::new();
    let mut replies = 0;
    if probe_enabled() || (requested && std::env::var_os("TNG_BRIDGE_SWARM_DHT").is_none()) {
        let lookup = async {
            let mut queue = VecDeque::new();
            let mut seen = HashSet::new();
            let id = NodeId::random();
            for host in [
                "router.bittorrent.com:6881",
                "router.utorrent.com:6881",
                "dht.transmissionbt.com:6881",
            ] {
                if let Ok(Ok(addrs)) =
                    tokio::time::timeout(Duration::from_millis(650), lookup_host(host)).await
                {
                    queue.extend(addrs.filter(|a| a.is_ipv4()).take(3));
                }
            }
            while seen.len() < 48 && !queue.is_empty() && peers.len() < 256 {
                let mut batch = tokio::task::JoinSet::new();
                while batch.len() < 3 && seen.len() < 48 {
                    let Some(addr) = queue.pop_front() else { break };
                    if addr.port() == 0
                        || !crate::backend::is_public_unicast(addr.ip())
                        || !seen.insert(addr)
                    {
                        continue;
                    }
                    batch.spawn(async move {
                        let socket = UdpSocket::bind("0.0.0.0:0").await.ok()?;
                        socket.connect(addr).await.ok()?;
                        let tx = NodeId::random().as_bytes()[..8].to_vec();
                        let msg = KrpcMessage::Query {
                            transaction_id: tx.clone(),
                            query: DhtQuery::GetPeers {
                                id,
                                info_hash: hash,
                            },
                        };
                        socket.send(&msg.encode()).await.ok()?;
                        let mut buf = [0; 2049];
                        let n =
                            tokio::time::timeout(Duration::from_millis(900), socket.recv(&mut buf))
                                .await
                                .ok()?
                                .ok()?;
                        if n > 2048 {
                            return None;
                        }
                        match KrpcMessage::parse(&buf[..n]).ok()? {
                            KrpcMessage::Response {
                                transaction_id,
                                response,
                            } if transaction_id == tx => Some(response),
                            _ => None,
                        }
                    });
                }
                while let Some(result) = batch.join_next().await {
                    if let Ok(Some(reply)) = result {
                        replies += 1;
                        queue.extend(
                            reply
                                .nodes
                                .into_iter()
                                .take(12)
                                .map(|n| std::net::SocketAddr::V4(n.addr)),
                        );
                        peers.extend(
                            reply
                                .values
                                .into_iter()
                                .filter(|p| {
                                    p.port() != 0 && crate::backend::is_public_unicast(p.ip())
                                })
                                .take(256 - peers.len()),
                        );
                    }
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(7), lookup).await;
    }
    json!({"status":if replies>0 {"observed"} else {"unavailable"},"observed_at":chrono::Utc::now().timestamp(),"responding_nodes":replies,"discovered_peers":(replies>0).then_some(peers.len()),"seed_estimate":null,"peer_estimate":null,"sampled_peers":0,"reachable_peers":0,"observed_seeds":0,"bounded":true})
}

async fn status(s: &AppState, hash: &str, p: Option<&Pair>) -> Result<Value> {
    let key = p.map_or(hash, |pair| &pair.public).to_owned();
    let row =
        s.db.run_blocking("swarm_progress", move |db| db.get(&key))
            .await
            .map_err(|_| STORE)?;
    Ok(json!({
        "bridge_handoff":true,"bridge_probe":probe_enabled(),"probe_optional":std::env::var_os("TNG_BRIDGE_SWARM_DHT").is_none(),"requires_original":!s.backend.capabilities().supports_torrent_export,
        "original_hash":p.map_or(hash,|pair|&pair.original),"public_hash":p.map(|pair|&pair.public),
        "phase":p.map_or("private",|pair|pair.phase.as_str()), "can_switch":p.is_none(),"can_restore":p.is_some(),
        "dht_enabled":null,"active_state":row.as_ref().map_or("unknown",|r|if r.complete {"complete"} else if r.is_active {"downloading"} else {"paused"}),
        "verified_bytes":row.as_ref().map_or(0,|r|r.bytes_done),"total_bytes":row.as_ref().map_or(0,|r|r.size_bytes),
        "auto_restore":p.is_some_and(|pair|pair.auto)
    }))
}

async fn run(s: &AppState, hash: &str, action: &str, r: Request) -> Result<Value> {
    let b = s.backend.as_ref();
    let j = Journal::new(s);
    if action == "status" {
        if !j.path.exists() {
            return status(s, hash, None).await;
        }
        return status(s, hash, j.lookup(hash, false).await?.as_ref()).await;
    }
    // Preview is read-only and never issues a client mutation.
    let _lock = if action == "preview" {
        None
    } else {
        Some(SWITCH.write().await)
    };
    let existing = j.lookup(hash, action == "restore").await?;
    if action == "restore" {
        let pair = existing.ok_or("No retained private torrent for this hash.")?;
        handoff(b, &j, &pair, true).await?;
        return status(s, &pair.original, None).await;
    }
    if existing.is_some() {
        return Err("Restore the private torrent before choosing another counterpart.");
    }
    let list = rows(b).await?;
    let current = find(&list, hash).ok_or("Torrent not found in the selected client.")?;
    let raw = if r.original_torrent_base64.is_some() {
        decode(r.original_torrent_base64.as_deref())?
    } else {
        b.torrent_blob(&current.hash)
            .await
            .map_err(|_| "Export unavailable. Choose the original private .torrent file.")?
    };
    let hash_owned = hash.to_owned();
    let (raw, r, original, candidate) = tokio::task::spawn_blocking(move || {
        let (a, c) = prepare(&raw, &hash_owned, &r)?;
        Result::Ok((raw, r, a, c))
    })
    .await
    .map_err(|_| STORE)??;
    let meta = v1(&original)?;
    let public = v1(&candidate)?;
    let public_hash = hex::encode(public.info_hash);
    let rt = b.backend_type() == BackendType::Rtorrent;
    let dir = directory(current, meta, rt)?;
    validate_files(
        meta,
        &b.list_files(&current.hash).await.map_err(|_| RPC)?,
        rt,
    )?;
    if action == "preview" {
        let seen = observe(public.info_hash, r.probe_public).await;
        return Ok(
            json!({"candidate":{"original_hash":hash,"public_hash":public_hash,
            "public_v2_hash":candidate.v2_info_hash().map(hex::encode),"piece_length":public.piece_length,
            "piece_count":public.pieces.len(),"files":public.files.len(),"total_bytes":public.total_length(),"variant":r.variant},
            "public":seen,"private":[]}),
        );
    }
    if action != "public"
        || !r.confirm_handoff
        || r.expected_public_hash.as_deref() != Some(&public_hash)
    {
        return Err("Compare the exact public hash and confirm the client handoff first.");
    }
    if find(&list, &public_hash).is_some() || j.lookup(&public_hash, false).await?.is_some() {
        return Err(CONFLICT);
    }
    let trackers = b.list_trackers(&current.hash).await.map_err(|_| RPC)?;
    if r.original_torrent_base64.is_some() && !meta.webseeds.is_empty() {
        return Err("A supplied private torrent cannot introduce web seeds on restore.");
    }
    let urls = meta.all_trackers();
    if urls.is_empty()
        || urls.iter().any(|u| !trackers.iter().any(|t| t.url == *u))
        || trackers
            .iter()
            .any(|t| t.url.contains("://") && !urls.contains(&t.url))
    {
        return Err("The private tracker list differs from the original. Restore the original tracker list first.");
    }
    let pair = j
        .insert(Pair {
            original: hash.into(),
            public: public_hash,
            raw,
            counterpart: public.raw.clone(),
            dir,
            category: current.category.clone(),
            phase: "preparing".into(),
            auto: r.auto_restore,
        })
        .await?;
    handoff(b, &j, &pair, false).await?;
    status(s, hash, j.lookup(hash, false).await?.as_ref()).await
}

pub(super) async fn handle(s: &AppState, hash: &str, action: &str, request: Request) -> Response {
    match run(s, hash, action, request).await {
        Ok(v) => Json(v).into_response(),
        Err(message) => (
            StatusCode::CONFLICT,
            Json(json!({"error":{"message":message}})),
        )
            .into_response(),
    }
}

pub(super) async fn pending(State(s): State<AppState>) -> Response {
    if s.backend.backend_type() == BackendType::Torrentng {
        return Json(Vec::<String>::new()).into_response();
    }
    let journal = Journal::new(&s);
    if !journal.path.exists() {
        return Json(Vec::<String>::new()).into_response();
    }
    match journal.pending(false).await {
        Ok(hashes) => Json(hashes).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub fn start_worker(s: AppState) {
    if s.backend.backend_type() == BackendType::Torrentng {
        return;
    }
    tokio::spawn(async move {
        let j = Journal::new(&s);
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if !j.path.exists() {
                continue;
            }
            let Ok(hashes) = j.pending(true).await else {
                continue;
            };
            if hashes.is_empty() {
                continue;
            }
            let b = s.backend.as_ref();
            let Ok(list) = rows(b).await else {
                continue;
            };
            for h in hashes {
                let _guard = SWITCH.write().await;
                let Ok(Some(p)) = j.load(&h).await else {
                    continue;
                };
                if p.phase != "public" || !p.auto {
                    continue;
                }
                if find(&list, &p.public).is_some_and(|t| {
                    t.state == 1
                        && t.is_active
                        && t.complete
                        && t.bytes_done == t.size_bytes
                        && t.size_bytes > 0
                }) && handoff(b, &j, &p, true).await.is_err()
                {
                    tracing::warn!(
                        "Automatic swarm restoration failed. Check the Bridge recovery list."
                    );
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backend::{BackendCapabilities, BackendStatus, RemoveOutcome},
        rtorrent::{trackers::RawTracker, TransferRates},
    };
    use std::sync::Mutex as Lock;

    #[test]
    fn request_schema_rejects_unknown_fields_and_wrong_types() {
        assert!(serde_json::from_str::<Request>(r#"{"unexpected":[]}"#).is_err());
        assert!(serde_json::from_str::<Request>(r#"{"confirm_handoff":"yes"}"#).is_err());
    }

    fn fixture() -> Pair {
        let raw=b"d8:announce17:https://t.invalid4:infod6:lengthi4e4:name4:file12:piece lengthi16384e6:pieces20:012345678901234567897:privatei1eee".to_vec();
        let original = hex::encode(parse_torrent(&raw).unwrap().v1_info_hash().unwrap());
        let (_, candidate) = prepare(&raw, &original, &Request::default()).unwrap();
        let public = v1(&candidate).unwrap();
        Pair {
            original,
            public: hex::encode(public.info_hash),
            raw,
            counterpart: public.raw.clone(),
            dir: "/data".into(),
            category: "books".into(),
            phase: "preparing".into(),
            auto: true,
        }
    }

    #[test]
    fn private_hash_and_piece_proofs_are_required() {
        let pair = fixture();
        assert!(prepare(&pair.raw, &pair.public, &Request::default()).is_err());
        assert!(!pair.counterpart.windows(8).any(|s| s == b"announce"));
        let mut public = pair.counterpart;
        let index = public.len() - 3;
        public[index] ^= 1;
        let request = Request {
            variant: "supplied".into(),
            public_torrent_base64: Some(B64.encode(public)),
            ..Default::default()
        };
        assert!(prepare(&pair.raw, &pair.original, &request).is_err());
    }

    struct Client {
        kind: BackendType,
        hash: Lock<Option<String>>,
        steps: Lock<Vec<&'static str>>,
        fail_add: std::sync::atomic::AtomicBool,
    }

    #[async_trait::async_trait]
    impl TorrentBackend for Client {
        fn backend_type(&self) -> BackendType {
            self.kind
        }
        fn capabilities(&self) -> BackendCapabilities {
            unreachable!()
        }
        async fn health(&self) -> BackendStatus {
            unreachable!()
        }
        async fn transfer_rates(&self) -> anyhow::Result<TransferRates> {
            unreachable!()
        }
        async fn list_torrents(&self) -> anyhow::Result<Vec<RawTorrent>> {
            Ok(self
                .hash
                .lock()
                .unwrap()
                .clone()
                .into_iter()
                .map(|hash| RawTorrent {
                    hash,
                    name: "file".into(),
                    size_bytes: 4,
                    bytes_done: 2,
                    down_rate: 0,
                    up_rate: 0,
                    up_total: 0,
                    down_total: 0,
                    ratio: 0,
                    is_active: false,
                    is_open: false,
                    complete: false,
                    state: 0,
                    priority: 1,
                    category: "books".into(),
                    base_path: "/data/file".into(),
                    directory: "/data".into(),
                    creation_date: 0,
                    timestamp_finished: 0,
                    tracker_focus: 0,
                    peers_connected: 0,
                    peers_complete: 0,
                    message: String::new(),
                    tracker_url: String::new(),
                    tags: String::new(),
                })
                .collect())
        }
        async fn add_magnet(&self, _: &str, _: &str, _: &str, _: bool) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn add_torrent(
            &self,
            data: &[u8],
            dir: &str,
            category: &str,
            start: bool,
        ) -> anyhow::Result<()> {
            assert_eq!((dir, category, start), ("/data", "books", false));
            let mut h = self.hash.lock().unwrap();
            assert!(h.is_none());
            if self
                .fail_add
                .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                anyhow::bail!("injected failure")
            }
            *h = Some(hex::encode(parse_torrent(data)?.v1_info_hash().unwrap()));
            self.steps.lock().unwrap().push("add");
            Ok(())
        }
        async fn remove(&self, h: &str, delete: bool) -> anyhow::Result<RemoveOutcome> {
            assert!(!delete);
            assert_eq!(self.hash.lock().unwrap().take().as_deref(), Some(h));
            self.steps.lock().unwrap().push("remove");
            Ok(RemoveOutcome::Removed)
        }
        async fn start(&self, _: &str) -> anyhow::Result<()> {
            self.steps.lock().unwrap().push("start");
            Ok(())
        }
        async fn stop(&self, _: &str) -> anyhow::Result<()> {
            self.steps.lock().unwrap().push("stop");
            Ok(())
        }
        async fn recheck(&self, _: &str) -> anyhow::Result<()> {
            self.steps.lock().unwrap().push("check");
            Ok(())
        }
        async fn reannounce(&self, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn list_trackers(&self, _: &str) -> anyhow::Result<Vec<RawTracker>> {
            unreachable!()
        }
        async fn add_tracker(&self, _: &str, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn edit_tracker(&self, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn remove_tracker(&self, _: &str, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn list_files(&self, _: &str) -> anyhow::Result<Vec<RawFile>> {
            Ok(vec![RawFile {
                index: 0,
                path: "file".into(),
                size_bytes: 4,
                size_chunks: 1,
                completed_chunks: 0,
                priority: 1,
                is_created: true,
                is_open: false,
            }])
        }
        async fn set_file_priority(&self, _: &str, _: usize, _: i64) -> anyhow::Result<()> {
            unreachable!()
        }
        async fn set_category(&self, _: &str, _: &str) -> anyhow::Result<()> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn handoff_and_recovery_use_only_one_entry_and_never_delete_data() {
        let temp = tempfile::tempdir().unwrap();
        for kind in [
            BackendType::Qbittorrent,
            BackendType::Transmission,
            BackendType::Deluge,
            BackendType::Rtorrent,
        ] {
            let j = Journal {
                path: temp.path().join("sessions.sqlite"),
                scope: kind.as_str().into(),
            };
            let pair = j.insert(fixture()).await.unwrap();
            let client = Client {
                kind,
                hash: Lock::new(Some(pair.original.clone())),
                steps: Lock::new(vec![]),
                fail_add: false.into(),
            };
            handoff(&client, &j, &pair, false).await.unwrap();
            assert_eq!(
                j.pending(true).await.unwrap(),
                std::slice::from_ref(&pair.original)
            );
            let saved = j.load(&pair.public).await.unwrap().unwrap();
            assert_eq!(saved.raw, pair.raw);
            handoff(&client, &j, &saved, true).await.unwrap();
            assert_eq!(client.hash.lock().unwrap().as_ref(), Some(&pair.original));
            assert!(j.load(&pair.public).await.unwrap().is_none());
            assert_eq!(
                *client.steps.lock().unwrap(),
                ["stop", "remove", "add", "check", "start"].repeat(2)
            );
            client
                .fail_add
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let pair = j.insert(fixture()).await.unwrap();
            assert!(handoff(&client, &j, &pair, false).await.is_err());
            assert!(client.hash.lock().unwrap().is_none());
            assert_eq!(
                j.pending(false).await.unwrap(),
                std::slice::from_ref(&pair.original)
            );
            handoff(
                &client,
                &j,
                &j.load(&pair.original).await.unwrap().unwrap(),
                true,
            )
            .await
            .unwrap();
            assert_eq!(client.hash.lock().unwrap().as_ref(), Some(&pair.original));
        }
    }
}
