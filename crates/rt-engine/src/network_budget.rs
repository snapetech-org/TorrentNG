use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, Notify, Semaphore};
// tokio's Instant, not std's: it respects the paused/mockable clock that
// `#[tokio::test(start_paused = true)]` and `tokio::time::advance()` use.
// Using std::time::Instant here would make the refill calculation below see
// real wall-clock time regardless of virtual time advances, which live-locks
// a paused-clock test into an infinite near-zero-wait retry loop.
use rt_metrics::{ResourceGovernor, ResourceGovernorConfig};
use rt_utp::{UtpEndpoint, UtpRuntime};
use tokio::time::Instant;

use crate::transfer::coords::{ConnectionId, TorrentKey};
use crate::transfer::rate::{Grant, RatePeerId, RateTree, UploadPacing, CHANGE_ONLY_WAKE};
use crate::transfer::shared_upload::SharedUploadService;
use crate::transfer::upload_scheduler::{UploadReadLimits, UPLOAD_GROUP_BLOCKS};

/// Base per-peer share of the aggregate request budget.
const SOURCE_REQUESTS_PER_PEER_SLOT: usize = 128;
/// Keep one maximum-size peer window available even with a one-peer config.
const MIN_GLOBAL_SOURCE_REQUESTS: usize = 512;
/// Provides 512 MiB worth of slots at the standard 16 KiB block size; the
/// PeerBuffer governor separately enforces byte admission for actual lengths.
const MAX_GLOBAL_SOURCE_REQUESTS: usize = 32_768;
/// Matches the existing per-torrent adaptive request headroom.
const MAX_TORRENT_SOURCE_REQUESTS: usize = 2_048;
/// A source that stopped retrying cannot leave a stale round-robin turn at the
/// head of either admission queue.
const SOURCE_TURN_IDLE_TTL: Duration = Duration::from_secs(5);

/// Process-wide network admission and traffic budgets.
///
/// The peer semaphore counts live peer/metadata connections. A separate
/// shared request semaphore bounds outstanding peer and webseed payload work
/// at both process and torrent scope. When sources contend, one demand turn is
/// served at a time per source within its torrent and per torrent across the
/// process; an uncontended request stays on the semaphore-only fast path.
/// One shared upload service registers each live peer's BEP 6 obligations and
/// its process-wide read/byte budget as a single lifetime. Rate limiters count
/// payload bytes at the engine boundary; protocol framing and TCP/IP overhead
/// are outside the current accounting contract.
#[derive(Clone)]
pub(crate) struct GlobalNetworkBudget {
    peer_slots: Arc<Semaphore>,
    source_admission: Arc<SourceAdmissionService>,
    upload_service: SharedUploadService,
    download_tree: Arc<HierarchicalRateService>,
    pace_upload_batches: UploadPacing,
    adaptive_seed_slots: bool,
    peer_owner: bool,
    upload_tree: Arc<HierarchicalRateService>,
    compatibility_download: Arc<HierarchicalRateLimiter>,
    compatibility_upload: Arc<HierarchicalRateLimiter>,
    listen_port: Arc<AtomicU16>,
    listener_rebind_tx: mpsc::Sender<PeerListenerRebindRequest>,
    listener_rebind_rx: Arc<Mutex<Option<mpsc::Receiver<PeerListenerRebindRequest>>>>,
    utp_runtime: UtpRuntime,
}

pub(crate) struct PeerListenerRebindRequest {
    pub(crate) port: u16,
    pub(crate) reply: oneshot::Sender<Result<(), String>>,
}

impl GlobalNetworkBudget {
    pub(crate) fn new(
        max_peers: usize,
        download_limit_bytes_per_sec: Option<u64>,
        upload_limit_bytes_per_sec: Option<u64>,
    ) -> Self {
        Self::new_with_resources(
            max_peers,
            download_limit_bytes_per_sec,
            upload_limit_bytes_per_sec,
            ResourceGovernor::new(ResourceGovernorConfig::default()),
        )
    }

    pub(crate) fn new_with_resources(
        max_peers: usize,
        download_limit_bytes_per_sec: Option<u64>,
        upload_limit_bytes_per_sec: Option<u64>,
        resources: ResourceGovernor,
    ) -> Self {
        let (listener_rebind_tx, listener_rebind_rx) = mpsc::channel(4);
        let pace_upload_batches = match std::env::var("TNG_UPLOAD_PACED_BATCH").as_deref() {
            Ok("1") => UploadPacing::Lone,
            Ok("wide") => UploadPacing::Wide,
            Ok("fair") => UploadPacing::Fair,
            Ok("auto") | Err(std::env::VarError::NotPresent) => UploadPacing::Auto,
            _ => UploadPacing::Off,
        };
        let turn_wake = std::env::var("TNG_UPLOAD_TURN_WAKE");
        let upload_origin = Instant::now();
        let global_source_requests = max_peers
            .saturating_mul(SOURCE_REQUESTS_PER_PEER_SLOT)
            .clamp(MIN_GLOBAL_SOURCE_REQUESTS, MAX_GLOBAL_SOURCE_REQUESTS);
        let download_tree = Arc::new(HierarchicalRateService {
            tree: Mutex::new(RateTree::new(download_limit_bytes_per_sec, 0)),
            auto_turns: AtomicBool::new(false),
            origin: upload_origin,
            changed: RateLimitCancellation::default(),
            demand_changes: Mutex::new(HashMap::new()),
            turn_signals: None,
            turn_deadline: None,
            next_torrent: AtomicU64::new(1),
            next_demand: AtomicU64::new(1),
        });
        let upload_tree = Arc::new(HierarchicalRateService {
            tree: Mutex::new(
                RateTree::new(upload_limit_bytes_per_sec, 0).with_single_wide_turn(
                    std::env::var("TNG_UPLOAD_WIDE_GRANTS").as_deref() == Ok("1"),
                ),
            ),
            auto_turns: AtomicBool::new(UploadPacing::auto_candidate(upload_limit_bytes_per_sec)),
            origin: upload_origin,
            changed: RateLimitCancellation::default(),
            demand_changes: Mutex::new(HashMap::new()),
            turn_signals: (pace_upload_batches == UploadPacing::Auto
                && matches!(
                    turn_wake.as_deref(),
                    Ok("next" | "deadline" | "round" | "batch" | "pulse" | "cycle")
                ))
            .then(Mutex::default),
            turn_deadline: match turn_wake.as_deref() {
                Ok("deadline") => Some(TurnTiming::Single),
                Ok("round") => Some(TurnTiming::Round),
                Ok("batch") => Some(TurnTiming::Batch),
                Ok("pulse") => Some(TurnTiming::Pulse),
                Ok("cycle") => Some(TurnTiming::Cycle),
                _ => None,
            },
            next_torrent: AtomicU64::new(1),
            next_demand: AtomicU64::new(1),
        });
        // The reference actors still expose the former process-global rate
        // limiter API. Give each direction one stable synthetic peer in the
        // same rate tree so rollback traffic shares the candidate's global
        // ceiling instead of creating a second, independent token bucket.
        let compatibility_torrent = upload_tree.new_torrent_key();
        download_tree.register_torrent(compatibility_torrent, None);
        upload_tree.register_torrent(compatibility_torrent, None);
        Self {
            peer_slots: Arc::new(Semaphore::new(max_peers.max(1))),
            source_admission: Arc::new(SourceAdmissionService::new(
                global_source_requests,
                global_source_requests.min(MAX_TORRENT_SOURCE_REQUESTS),
            )),
            upload_service: SharedUploadService::new(
                max_peers.max(1),
                UploadReadLimits {
                    max_connections: max_peers.max(1),
                    allow_exclusive_window: pace_upload_batches == UploadPacing::Auto,
                    max_in_flight_per_connection: if pace_upload_batches == UploadPacing::Wide {
                        crate::transfer::upload_scheduler::MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS
                    } else {
                        crate::transfer::upload_scheduler::UPLOAD_GROUP_BLOCKS
                    },
                    ..UploadReadLimits::default()
                },
                resources,
            ),
            download_tree: Arc::clone(&download_tree),
            peer_owner: matches!(std::env::var("TNG_UPLOAD_PEER_OWNER").as_deref(), Ok("1")),
            adaptive_seed_slots: matches!(
                std::env::var("TNG_UPLOAD_SEED_SLOTS").as_deref(),
                Ok("auto")
            ),
            pace_upload_batches,
            upload_tree: Arc::clone(&upload_tree),
            compatibility_download: Arc::new(HierarchicalRateLimiter {
                service: download_tree,
                torrent: compatibility_torrent,
                next_connection: AtomicU64::new(1),
            }),
            compatibility_upload: Arc::new(HierarchicalRateLimiter {
                service: upload_tree,
                torrent: compatibility_torrent,
                next_connection: AtomicU64::new(1),
            }),
            listen_port: Arc::new(AtomicU16::new(0)),
            listener_rebind_tx,
            listener_rebind_rx: Arc::new(Mutex::new(Some(listener_rebind_rx))),
            utp_runtime: UtpRuntime::default(),
        }
    }

    pub(crate) fn listen_port(&self) -> u16 {
        self.listen_port.load(Ordering::Acquire)
    }

    pub(crate) fn set_listen_port(&self, port: u16) {
        self.listen_port.store(port, Ordering::Release);
    }

    pub(crate) fn listen_port_shared(&self) -> Arc<AtomicU16> {
        Arc::clone(&self.listen_port)
    }

    pub(crate) fn take_listener_rebind_receiver(
        &self,
    ) -> Option<mpsc::Receiver<PeerListenerRebindRequest>> {
        self.listener_rebind_rx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub(crate) async fn rebind_peer_listener(&self, port: u16) -> Result<(), String> {
        if port == 0 {
            return Err("listen_port must be between 1 and 65535".to_owned());
        }
        let (reply, response) = oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(5),
            self.listener_rebind_tx
                .send(PeerListenerRebindRequest { port, reply }),
        )
        .await
        .map_err(|_| "peer listener rebind queue timed out".to_owned())?
        .map_err(|_| "peer listener is not running".to_owned())?;
        tokio::time::timeout(Duration::from_secs(10), response)
            .await
            .map_err(|_| "peer listener rebind timed out".to_owned())?
            .map_err(|_| "peer listener dropped rebind reply".to_owned())?
    }

    #[allow(dead_code)]
    pub(crate) fn unlimited() -> Self {
        Self::new(1_000_000, None, None)
    }

    pub(crate) fn try_acquire_peer(
        &self,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, tokio::sync::TryAcquireError> {
        Arc::clone(&self.peer_slots).try_acquire_owned()
    }

    pub(crate) fn download(&self) -> Arc<HierarchicalRateLimiter> {
        Arc::clone(&self.compatibility_download)
    }

    pub(crate) fn upload(&self) -> Arc<HierarchicalRateLimiter> {
        Arc::clone(&self.compatibility_upload)
    }

    pub(crate) fn download_available_credit_bytes_for(&self, peer_id: RatePeerId) -> u64 {
        self.download_tree.available_credit_bytes(peer_id)
    }

    pub(crate) fn utp_runtime(&self) -> UtpRuntime {
        self.utp_runtime.clone()
    }

    /// The default four regular slots plus one optimistic slot remain the
    /// floor. Only a seed with a single funded swarm can opt into more.
    pub(crate) fn regular_upload_slots(&self, key: TorrentKey, seeding: bool) -> usize {
        let base = rt_peer_manager::DEFAULT_MAX_UNCHOKED;
        if !seeding
            || !self.adaptive_seed_slots
            || !matches!(
                self.pace_upload_batches,
                UploadPacing::Auto | UploadPacing::Wide
            )
            || !self.upload_tree.auto_turns.load(Ordering::Relaxed)
        {
            return base;
        }
        self.upload_tree
            .lock_tree()
            .funded_seed_slots(key)
            .map_or(base, |slots| slots.saturating_sub(1).max(base))
    }

    pub(crate) fn upload_service(&self) -> SharedUploadService {
        self.upload_service.clone()
    }

    pub(crate) async fn install_utp_endpoint(
        &self,
        endpoint: UtpEndpoint,
    ) -> Result<(), rt_utp::UtpError> {
        self.utp_runtime.install_endpoint(endpoint).await
    }

    pub(crate) async fn replace_utp_endpoint(
        &self,
        endpoint: UtpEndpoint,
    ) -> Result<(), rt_utp::UtpError> {
        self.utp_runtime.replace_endpoint(endpoint).await
    }

    pub(crate) async fn shutdown_utp(&self) -> Result<(), rt_utp::UtpError> {
        self.utp_runtime.shutdown().await
    }

    pub(crate) fn set_download_limit(&self, limit: Option<u64>) {
        self.download_tree.set_global_limit(limit);
    }

    pub(crate) fn download_limit_changes(&self) -> RateLimitCancellation {
        self.download_tree.limit_changes()
    }

    /// Wake only one torrent when its fairness waiters may have become
    /// eligible after another peer makes progress or retires demand.
    pub(crate) fn download_demand_changes(&self, torrent: TorrentKey) -> RateLimitCancellation {
        self.download_tree.demand_changes_for(torrent)
    }

    pub(crate) fn set_upload_limit(&self, limit: Option<u64>) {
        self.upload_tree.set_global_limit(limit);
    }

    pub(crate) fn new_transfer_torrent_key(&self) -> TorrentKey {
        self.upload_tree.new_torrent_key()
    }

    pub(crate) fn register_upload_torrent(&self, key: TorrentKey, limit: Option<u64>) {
        self.upload_tree.register_torrent(key, limit);
    }

    pub(crate) fn register_download_torrent(&self, key: TorrentKey, limit: Option<u64>) {
        self.download_tree.register_torrent(key, limit);
        self.source_admission.register_torrent(key);
    }

    pub(crate) fn set_upload_torrent_limit(&self, key: TorrentKey, limit: Option<u64>) {
        self.upload_tree.set_torrent_limit(key, limit);
    }

    pub(crate) fn set_download_torrent_limit(&self, key: TorrentKey, limit: Option<u64>) {
        self.download_tree.set_torrent_limit(key, limit);
    }

    pub(crate) fn remove_transfer_torrent(&self, key: TorrentKey) {
        self.source_admission.remove_torrent(key);
        self.upload_tree.remove_torrent(key);
        self.download_tree.remove_torrent(key);
    }

    pub(crate) fn register_transfer_peer(&self, peer_id: RatePeerId) {
        self.upload_tree.register_peer(peer_id);
        self.download_tree.register_peer(peer_id);
    }

    pub(crate) fn remove_transfer_peer(&self, peer_id: RatePeerId) {
        self.source_admission.remove_source(peer_id);
        self.upload_tree.remove_peer(peer_id);
        self.download_tree.remove_peer(peer_id);
    }

    /// Retire a synchronous download refill that no longer has runnable
    /// demand. The peer registration and any grants already attached to
    /// requests remain live.
    pub(crate) fn retire_download_demand(&self, peer_id: RatePeerId) {
        self.download_tree.retire_sync_demand(peer_id);
    }

    /// A socket that goes Pending can otherwise leave a sibling upload
    /// waiting for credit at the head of the fairness queue until timeout.
    /// Notify both other peers and the parked futures. The latter will
    /// request credit again when this peer returns to its select loop.
    pub(crate) async fn drive_upload_write<F: std::future::Future>(
        &self,
        peer: RatePeerId,
        has_siblings: bool,
        write: F,
    ) -> F::Output {
        let mut write = std::pin::pin!(write);
        let mut check = has_siblings;
        std::future::poll_fn(|cx| {
            let result = write.as_mut().poll(cx);
            if check && result.is_pending() {
                check = false;
                let paused = self.upload_tree.lock_tree().pause_upload_demands(peer);
                if paused {
                    self.upload_tree.notify_demand_change(peer.torrent);
                }
            }
            result
        })
        .await
    }

    pub(crate) async fn acquire_upload(
        &self,
        peer_id: RatePeerId,
        bytes: u64,
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        self.upload_tree
            .acquire(peer_id, bytes, cancellation, generation)
            .await
    }

    /// Placement is decided once per connection. All subsequent grants
    /// still consult the live tree, including when the cap changes.
    pub(crate) fn use_peer_owner(&self, key: TorrentKey) -> bool {
        self.peer_owner && self.upload_tree.lock_tree().has_upload_cap(key)
    }

    pub(crate) fn wide_uploads(&self) -> bool {
        self.pace_upload_batches == UploadPacing::Wide
    }

    /// One group of queued work is enough if sending a full batch already
    /// takes at least two milliseconds. Keep parallelism on faster links.
    /// Only a scheduling hint. Admission always rechecks live credit.
    pub(crate) fn paced_upload_group(&self, peer: RatePeerId) -> Option<usize> {
        match self.pace_upload_batches {
            UploadPacing::Off => return None,
            UploadPacing::Auto | UploadPacing::Wide
                if !self.upload_tree.auto_turns.load(Ordering::Relaxed) =>
            {
                return None
            }
            UploadPacing::Auto | UploadPacing::Wide | UploadPacing::Fair => {
                return self
                    .upload_tree
                    .lock_tree()
                    .upload_group_for(peer, self.pace_upload_batches);
            }
            UploadPacing::Lone => {}
        }
        let rate = self.upload_tree.lock_tree().lone_upload_rate(peer)?;
        let block = u64::from(rt_piece_picker::MAX_BLOCK_SIZE);
        let max = crate::transfer::upload_scheduler::UPLOAD_GROUP_BLOCKS;
        if rate > 500 * block * max as u64 {
            return None;
        }
        let blocks = (rate / 64 / block) as usize;
        (blocks >= 2).then_some(blocks.min(max))
    }

    /// Reserve one bounded upload segment before its payload is materialized.
    /// Only adjacent, already funded blocks can extend a limited grant.
    #[cfg(test)]
    async fn acquire_upload_batch(
        &self,
        peer_id: RatePeerId,
        lengths: &[u32],
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        self.acquire_upload_batch_observed(peer_id, lengths, cancellation, generation, None)
            .await
    }

    pub(crate) async fn acquire_upload_batch_observed(
        &self,
        peer_id: RatePeerId,
        lengths: &[u32],
        cancellation: &RateLimitCancellation,
        generation: u64,
        probe: Option<&crate::upload_probe::UploadProbe>,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        if self.pace_upload_batches == UploadPacing::Lone && lengths.len() > 1 {
            // Two simultaneous read slots may race for one refill. Give each
            // a second chance but never restart indefinitely. The timer holds
            // no tree lock, credit, storage job or frame. Any policy or peer
            // change falls straight through to the authoritative scheduler.
            for _ in 0..2 {
                let policy = self.upload_tree.changed.generation();
                let delay = self.upload_tree.lock_tree().upload_refill_delay(
                    peer_id,
                    lengths,
                    self.upload_tree.now(),
                );
                let Some(delay) = delay else { break };
                tokio::select! {
                    _ = cancellation.wait_for_change(generation) => return Ok(None),
                    _ = self.upload_tree.changed.wait_for_change(policy) => break,
                    _ = tokio::time::sleep(Duration::from_nanos(delay)) => {}
                }
            }
        }
        let bytes = lengths.iter().copied().map(u64::from).sum();
        self.upload_tree
            .acquire_sized(
                peer_id,
                bytes,
                lengths,
                cancellation,
                generation,
                self.pace_upload_batches,
                probe,
            )
            .await
    }

    pub(crate) async fn acquire_download(
        &self,
        peer_id: RatePeerId,
        bytes: u64,
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        self.download_tree
            .acquire(peer_id, bytes, cancellation, generation)
            .await
    }

    pub(crate) fn try_acquire_download(
        &self,
        peer_id: RatePeerId,
        bytes: u64,
    ) -> anyhow::Result<RateAdmissionAttempt> {
        self.download_tree.try_acquire(peer_id, bytes)
    }

    /// Admit one outstanding payload request through the same process and
    /// torrent caps regardless of whether its source is a peer or webseed.
    /// The returned permit stays with the request until response, rejection,
    /// expiry, cancellation, or failure.
    pub(crate) fn try_acquire_source_request(
        &self,
        peer_id: RatePeerId,
    ) -> Option<SourceRequestPermit> {
        self.source_admission_for_torrent(peer_id.torrent)?
            .try_acquire(peer_id)
    }

    /// Clone a torrent-scoped admission handle once per request-fill batch.
    /// The hot path avoids the process-wide torrent-map mutex; it uses atomic
    /// semaphore admission when uncontended and short FIFO turn locks only
    /// while sources are competing for capacity.
    pub(crate) fn source_admission_for_torrent(
        &self,
        key: TorrentKey,
    ) -> Option<SourceAdmissionTorrent> {
        self.source_admission.for_torrent(key)
    }
}

/// Compatibility view used by the reversible reference actors. It reserves
/// and settles against the same hierarchical process rate tree as candidate
/// peers; it is not a second global token bucket.
pub(crate) struct HierarchicalRateLimiter {
    service: Arc<HierarchicalRateService>,
    torrent: TorrentKey,
    next_connection: AtomicU64,
}

impl HierarchicalRateLimiter {
    fn register_operation(&self) -> RatePeerId {
        let mut current = self.next_connection.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("compatibility rate connection identity space exhausted");
            match self.next_connection.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    let peer_id = RatePeerId::new(
                        self.torrent,
                        ConnectionId {
                            slot: current as u32,
                            generation: (current >> 32) as u32,
                        },
                    );
                    self.service.register_peer(peer_id);
                    return peer_id;
                }
                Err(observed) => current = observed,
            }
        }
    }

    pub(crate) async fn acquire(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let cancellation = RateLimitCancellation::default();
        let generation = cancellation.generation();
        let _ = self
            .acquire_or_cancelled(bytes, &cancellation, generation)
            .await;
    }

    pub(crate) async fn acquire_or_cancelled(
        &self,
        bytes: u64,
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> bool {
        if bytes == 0 {
            return cancellation.generation() == generation;
        }
        let peer_id = self.register_operation();
        let result = self
            .service
            .acquire(peer_id, bytes, cancellation, generation)
            .await;
        let admitted = match result {
            Ok(Some(grant)) if cancellation.generation() == generation => {
                grant.settle(bytes);
                true
            }
            Ok(Some(grant)) => {
                drop(grant);
                false
            }
            Ok(None) | Err(_) => false,
        };
        self.service.remove_peer(peer_id);
        admitted
    }
}

const LEGACY_RATE_BURST_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
struct LegacyRateState {
    limit_bytes_per_sec: Option<u64>,
    tokens: u64,
    updated_at: Instant,
}

/// Retained only for the rollback actor's per-torrent upload ceiling. Global
/// limits use `HierarchicalRateLimiter` so both actor routes share one process
/// rate tree.
pub(crate) struct SharedRateLimiter {
    state: Mutex<LegacyRateState>,
    limit_changed: RateLimitCancellation,
}

impl SharedRateLimiter {
    pub(crate) fn new(limit_bytes_per_sec: Option<u64>) -> Self {
        let limit = limit_bytes_per_sec.filter(|limit| *limit > 0);
        let tokens = limit
            .map(|limit| limit.max(LEGACY_RATE_BURST_BYTES))
            .unwrap_or(u64::MAX);
        Self {
            state: Mutex::new(LegacyRateState {
                limit_bytes_per_sec: limit,
                tokens,
                updated_at: Instant::now(),
            }),
            limit_changed: RateLimitCancellation::default(),
        }
    }

    pub(crate) fn set_limit(&self, limit_bytes_per_sec: Option<u64>) {
        let limit = limit_bytes_per_sec.filter(|limit| *limit > 0);
        let mut state = self.lock_state();
        if state.limit_bytes_per_sec == limit {
            return;
        }
        Self::refill(&mut state, Instant::now());
        state.tokens = match (state.limit_bytes_per_sec, limit) {
            (None, Some(_)) => 0,
            (_, None) => u64::MAX,
            (Some(_), Some(new_limit)) => state.tokens.min(new_limit.max(LEGACY_RATE_BURST_BYTES)),
        };
        state.limit_bytes_per_sec = limit;
        state.updated_at = Instant::now();
        drop(state);
        self.limit_changed.cancel();
    }

    pub(crate) async fn acquire_or_cancelled(
        &self,
        bytes: u64,
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> bool {
        if bytes == 0 {
            return cancellation.generation() == generation;
        }
        let mut remaining = bytes;
        let mut limit_generation = self.limit_changed.generation();
        loop {
            if cancellation.generation() != generation {
                return false;
            }
            let wait = {
                let mut state = self.lock_state();
                let Some(limit) = state.limit_bytes_per_sec else {
                    return true;
                };
                let now = Instant::now();
                Self::refill(&mut state, now);
                let chunk = remaining.min(limit.max(LEGACY_RATE_BURST_BYTES));
                if state.tokens >= chunk {
                    state.tokens -= chunk;
                    remaining -= chunk;
                    if remaining == 0 {
                        return cancellation.generation() == generation;
                    }
                    Duration::ZERO
                } else {
                    token_refill_delay(chunk - state.tokens, limit)
                }
            };
            if wait.is_zero() {
                tokio::select! {
                    _ = tokio::task::yield_now() => {}
                    _ = cancellation.wait_for_change(generation) => return false,
                    _ = self.limit_changed.wait_for_change(limit_generation) => {
                        limit_generation = self.limit_changed.generation();
                    }
                }
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = cancellation.wait_for_change(generation) => return false,
                    _ = self.limit_changed.wait_for_change(limit_generation) => {
                        limit_generation = self.limit_changed.generation();
                    }
                }
            }
        }
    }

    fn lock_state(&self) -> MutexGuard<'_, LegacyRateState> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                self.state.clear_poison();
                poisoned.into_inner()
            }
        }
    }

    fn refill(state: &mut LegacyRateState, now: Instant) {
        let Some(limit) = state.limit_bytes_per_sec else {
            state.tokens = u64::MAX;
            state.updated_at = now;
            return;
        };
        let elapsed = now.saturating_duration_since(state.updated_at);
        let refill = elapsed.as_nanos().saturating_mul(u128::from(limit)) / 1_000_000_000;
        let refill = refill.min(u128::from(u64::MAX)) as u64;
        state.tokens = state
            .tokens
            .saturating_add(refill)
            .min(limit.max(LEGACY_RATE_BURST_BYTES));
        state.updated_at = now;
    }
}

fn token_refill_delay(missing_bytes: u64, limit_bytes_per_sec: u64) -> Duration {
    if missing_bytes == 0 {
        return Duration::ZERO;
    }
    let rate = u128::from(limit_bytes_per_sec.max(1));
    let wait_nanos = u128::from(missing_bytes)
        .saturating_mul(1_000_000_000)
        .saturating_add(rate.saturating_sub(1))
        / rate;
    let seconds = wait_nanos / 1_000_000_000;
    if seconds > u128::from(u64::MAX) {
        return Duration::MAX;
    }
    Duration::new(seconds as u64, (wait_nanos % 1_000_000_000) as u32)
}

struct SourceAdmissionService {
    process_slots: Arc<Semaphore>,
    process_turns: Arc<Mutex<SourceTurnQueue<TorrentKey>>>,
    process_turn_pending: Arc<AtomicBool>,
    per_torrent_limit: usize,
    torrent_slots: Mutex<HashMap<TorrentKey, Arc<TorrentSourceSlots>>>,
}

struct TorrentSourceSlots {
    key: TorrentKey,
    slots: Arc<Semaphore>,
    active: AtomicBool,
    source_turns: Mutex<SourceTurnQueue<RatePeerId>>,
    source_turn_pending: AtomicBool,
}

struct SourceTurnQueue<T> {
    pending: VecDeque<SourceTurnEntry<T>>,
}

struct SourceTurnEntry<T> {
    key: T,
    requested_at: Instant,
    claimed: bool,
}

impl<T: Copy + Eq> SourceTurnQueue<T> {
    fn new() -> Self {
        Self {
            pending: VecDeque::new(),
        }
    }

    fn request(&mut self, key: T, now: Instant) {
        self.pending.retain(|entry| {
            now.saturating_duration_since(entry.requested_at) <= SOURCE_TURN_IDLE_TTL
        });
        if let Some(entry) = self.pending.iter_mut().find(|entry| entry.key == key) {
            entry.requested_at = now;
        } else {
            self.pending.push_back(SourceTurnEntry {
                key,
                requested_at: now,
                claimed: false,
            });
        }
    }

    fn is_turn(&self, key: T) -> bool {
        self.pending.front().is_some_and(|entry| entry.key == key)
    }

    fn claim_turn(&mut self, key: T) -> bool {
        let Some(entry) = self.pending.front_mut().filter(|entry| entry.key == key) else {
            return false;
        };
        if entry.claimed {
            return false;
        }
        entry.claimed = true;
        true
    }

    fn release_claim(&mut self, key: T) {
        if let Some(entry) = self.pending.front_mut().filter(|entry| entry.key == key) {
            entry.claimed = false;
        }
    }

    fn complete_turn(&mut self, key: T) {
        if self.is_turn(key) {
            self.pending.pop_front();
        }
    }

    fn remove(&mut self, key: T) {
        self.pending.retain(|entry| entry.key != key);
    }

    fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

fn lock_source_turns<T>(turns: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match turns.lock() {
        Ok(turns) => turns,
        Err(poisoned) => {
            turns.clear_poison();
            poisoned.into_inner()
        }
    }
}

impl SourceAdmissionService {
    fn new(process_limit: usize, per_torrent_limit: usize) -> Self {
        Self {
            process_slots: Arc::new(Semaphore::new(process_limit.max(1))),
            process_turns: Arc::new(Mutex::new(SourceTurnQueue::new())),
            process_turn_pending: Arc::new(AtomicBool::new(false)),
            per_torrent_limit: per_torrent_limit.max(1),
            torrent_slots: Mutex::new(HashMap::new()),
        }
    }

    fn register_torrent(&self, key: TorrentKey) {
        self.lock_torrents().entry(key).or_insert_with(|| {
            Arc::new(TorrentSourceSlots {
                key,
                slots: Arc::new(Semaphore::new(self.per_torrent_limit)),
                active: AtomicBool::new(true),
                source_turns: Mutex::new(SourceTurnQueue::new()),
                source_turn_pending: AtomicBool::new(false),
            })
        });
    }

    fn remove_torrent(&self, key: TorrentKey) {
        let mut torrents = self.lock_torrents();
        if let Some(torrent) = torrents.get(&key) {
            torrent.active.store(false, Ordering::Release);
            lock_source_turns(&torrent.source_turns).pending.clear();
            torrent.source_turn_pending.store(false, Ordering::Release);
        }
        torrents.remove(&key);
        let mut process_turns = lock_source_turns(&self.process_turns);
        process_turns.remove(key);
        self.process_turn_pending
            .store(!process_turns.is_empty(), Ordering::Release);
    }

    fn remove_source(&self, peer_id: RatePeerId) {
        if let Some(torrent) = self.lock_torrents().get(&peer_id.torrent).cloned() {
            let mut source_turns = lock_source_turns(&torrent.source_turns);
            source_turns.remove(peer_id);
            if source_turns.is_empty() {
                torrent.source_turn_pending.store(false, Ordering::Release);
                let mut process_turns = lock_source_turns(&self.process_turns);
                process_turns.remove(peer_id.torrent);
                self.process_turn_pending
                    .store(!process_turns.is_empty(), Ordering::Release);
            } else {
                torrent.source_turn_pending.store(true, Ordering::Release);
            }
        }
    }

    fn for_torrent(&self, key: TorrentKey) -> Option<SourceAdmissionTorrent> {
        let torrent_slots = self.lock_torrents().get(&key).cloned()?;
        Some(SourceAdmissionTorrent {
            process_slots: Arc::clone(&self.process_slots),
            process_turns: Arc::clone(&self.process_turns),
            process_turn_pending: Arc::clone(&self.process_turn_pending),
            torrent_slots,
        })
    }

    fn lock_torrents(&self) -> MutexGuard<'_, HashMap<TorrentKey, Arc<TorrentSourceSlots>>> {
        match self.torrent_slots.lock() {
            Ok(slots) => slots,
            Err(poisoned) => {
                let slots = poisoned.into_inner();
                self.torrent_slots.clear_poison();
                slots
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct SourceAdmissionTorrent {
    process_slots: Arc<Semaphore>,
    process_turns: Arc<Mutex<SourceTurnQueue<TorrentKey>>>,
    process_turn_pending: Arc<AtomicBool>,
    torrent_slots: Arc<TorrentSourceSlots>,
}

impl SourceAdmissionTorrent {
    pub(crate) fn try_acquire(&self, peer_id: RatePeerId) -> Option<SourceRequestPermit> {
        if peer_id.torrent != self.torrent_slots.key {
            return None;
        }
        if !self.torrent_slots.active.load(Ordering::Acquire) {
            return None;
        }
        if !self
            .torrent_slots
            .source_turn_pending
            .load(Ordering::Acquire)
            && !self.process_turn_pending.load(Ordering::Acquire)
        {
            if let Ok(torrent) = self.torrent_slots.slots.clone().try_acquire_owned() {
                if let Ok(process) = self.process_slots.clone().try_acquire_owned() {
                    if self.torrent_slots.active.load(Ordering::Acquire) {
                        return Some(SourceRequestPermit {
                            _process: process,
                            _torrent: torrent,
                        });
                    }
                    return None;
                }
            }
        }
        {
            let mut source_turns = lock_source_turns(&self.torrent_slots.source_turns);
            source_turns.request(peer_id, Instant::now());
            self.torrent_slots
                .source_turn_pending
                .store(!source_turns.is_empty(), Ordering::Release);
            if !source_turns.claim_turn(peer_id) {
                return None;
            }
        }
        let Some(torrent) = self.torrent_slots.slots.clone().try_acquire_owned().ok() else {
            lock_source_turns(&self.torrent_slots.source_turns).release_claim(peer_id);
            return None;
        };
        let process = {
            let mut process_turns = lock_source_turns(&self.process_turns);
            process_turns.request(peer_id.torrent, Instant::now());
            self.process_turn_pending
                .store(!process_turns.is_empty(), Ordering::Release);
            if !process_turns.claim_turn(peer_id.torrent) {
                drop(process_turns);
                lock_source_turns(&self.torrent_slots.source_turns).release_claim(peer_id);
                return None;
            }
            let Some(process) = self.process_slots.clone().try_acquire_owned().ok() else {
                process_turns.release_claim(peer_id.torrent);
                drop(process_turns);
                lock_source_turns(&self.torrent_slots.source_turns).release_claim(peer_id);
                return None;
            };
            if !self.torrent_slots.active.load(Ordering::Acquire) {
                process_turns.release_claim(peer_id.torrent);
                drop(process_turns);
                lock_source_turns(&self.torrent_slots.source_turns).release_claim(peer_id);
                return None;
            }
            process_turns.complete_turn(peer_id.torrent);
            self.process_turn_pending
                .store(!process_turns.is_empty(), Ordering::Release);
            process
        };
        {
            let mut source_turns = lock_source_turns(&self.torrent_slots.source_turns);
            source_turns.complete_turn(peer_id);
            self.torrent_slots
                .source_turn_pending
                .store(!source_turns.is_empty(), Ordering::Release);
        }
        Some(SourceRequestPermit {
            _process: process,
            _torrent: torrent,
        })
    }
}

/// A bounded source request owns one process slot and one torrent slot.
/// Peer and webseed adapters both keep this guard beside the ledger request.
pub(crate) struct SourceRequestPermit {
    _process: tokio::sync::OwnedSemaphorePermit,
    _torrent: tokio::sync::OwnedSemaphorePermit,
}

impl std::fmt::Debug for SourceRequestPermit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SourceRequestPermit")
    }
}

pub(crate) enum RateAdmissionAttempt {
    Granted(RateAdmissionGrant),
    Wait(Duration),
    /// Fairness is blocked on peer progress or demand retirement, with no
    /// useful clock deadline to poll.
    WaitForChange,
}

enum GrantWake {
    None,
    Torrent,
    Next(u64, Option<TurnDeadline>),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TurnTiming {
    Single,
    Round,
    Batch,
    Pulse,
    Cycle,
}

// One owner plus at most two already parked successors per pass.
const TURN_FOLLOWERS: usize = 2;
const REGULAR_GROUP: [u32; UPLOAD_GROUP_BLOCKS] =
    [rt_piece_picker::MAX_BLOCK_SIZE; UPLOAD_GROUP_BLOCKS];
const REGULAR_BYTES: u64 = rt_piece_picker::MAX_BLOCK_SIZE as u64 * UPLOAD_GROUP_BLOCKS as u64;

struct ParkedTurn {
    signal: Arc<TurnSignal>,
    // Only a complete, fixed-size auto request can delegate admission.
    batch_peer: Option<RatePeerId>,
    // A debited reservation belongs to exactly one demand ID. Its guard
    // must either collect the ID or refund it when the future is dropped.
    funded: Option<u64>,
}

struct TurnDeadline {
    policy: u64,
    blocks: usize,
    until: u64,
    // Storage can split a wide rate turn at the regular scatter width.
    // Use the same debited bucket snapshot for both funding times.
    regular_until: u64,
}

#[derive(Default)]
struct TurnSignal {
    ready: Notify,
    deadline: Mutex<Option<TurnDeadline>>,
}

impl TurnSignal {
    fn send(&self, hint: Option<TurnDeadline>) {
        if let Some(hint) = hint {
            *self.deadline.lock().unwrap_or_else(|e| e.into_inner()) = Some(hint);
        }
        self.ready.notify_one();
    }

    fn take_deadline(&self, policy: u64, lengths: &[u32]) -> Option<u64> {
        let hint = self
            .deadline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        if hint.policy != policy {
            return None;
        }
        // A full regular group can run earlier than a wide turn. Short
        // tails and mixed lengths still retry the tree immediately.
        let (blocks, until) =
            if lengths.len() == UPLOAD_GROUP_BLOCKS && hint.blocks > UPLOAD_GROUP_BLOCKS {
                (UPLOAD_GROUP_BLOCKS, hint.regular_until)
            } else {
                (hint.blocks, hint.until)
            };
        lengths
            .get(..blocks)?
            .iter()
            .all(|&len| len == rt_piece_picker::MAX_BLOCK_SIZE)
            .then_some(until)
    }
}

/// Live Tokio adapter for the deterministic transfer `RateTree`. The lock is
/// held only while applying one scheduler event; deadlines, cancellation,
/// and network I/O all happen after it is released.
struct HierarchicalRateService {
    tree: Mutex<RateTree>,
    // Read geometry hint only. Admission checks current policy under lock.
    auto_turns: AtomicBool,
    origin: Instant,
    changed: RateLimitCancellation,
    demand_changes: Mutex<HashMap<TorrentKey, RateLimitCancellation>>,
    turn_signals: Option<Mutex<HashMap<u64, ParkedTurn>>>,
    turn_deadline: Option<TurnTiming>,
    next_torrent: AtomicU64,
    next_demand: AtomicU64,
}

impl HierarchicalRateService {
    fn now(&self) -> u64 {
        self.origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
    }

    fn lock_tree(&self) -> MutexGuard<'_, RateTree> {
        match self.tree.lock() {
            Ok(tree) => tree,
            Err(poisoned) => {
                let tree = poisoned.into_inner();
                self.tree.clear_poison();
                tree
            }
        }
    }

    fn new_torrent_key(&self) -> TorrentKey {
        let mut current = self.next_torrent.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("transfer rate torrent identity space exhausted");
            match self.next_torrent.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return TorrentKey(current),
                Err(observed) => current = observed,
            }
        }
    }

    fn new_demand_id(&self) -> u64 {
        let mut current = self.next_demand.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("transfer rate demand identity space exhausted");
            match self.next_demand.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return current,
                Err(observed) => current = observed,
            }
        }
    }

    fn demand_changes_for(&self, torrent: TorrentKey) -> RateLimitCancellation {
        let mut changes = self
            .demand_changes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        changes.entry(torrent).or_default().clone()
    }

    fn notify_demand_change(&self, torrent: TorrentKey) {
        let changes = self
            .demand_changes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&torrent)
            .cloned();
        if let Some(changes) = changes {
            changes.cancel();
        }
    }

    /// Continue one successful admission while both rate buckets are hot.
    /// The rate tree is locked before the registration map. Never notify,
    /// allocate storage or poll the recipient while either lock is held.
    fn fund_followers(
        &self,
        tree: &mut RateTree,
        peer: RatePeerId,
        now: u64,
    ) -> [u64; TURN_FOLLOWERS] {
        let mut ready = [0; TURN_FOLLOWERS];
        if !tree.has_change_waiters(peer.torrent)
            || tree.next_turn_funded_at(peer.torrent, UPLOAD_GROUP_BLOCKS) > now
        {
            return ready;
        }
        let Some(signals) = &self.turn_signals else {
            return ready;
        };
        let mut turns = signals.lock().unwrap_or_else(|e| e.into_inner());
        for slot in &mut ready {
            let Some((id, _)) = tree.next_parked_turn(peer) else {
                break;
            };
            let Some(turn) = turns.get_mut(&id) else {
                break;
            };
            let Some(next) = turn.batch_peer else { break };
            if turn.funded.is_some()
                || tree.next_turn_funded_at(peer.torrent, UPLOAD_GROUP_BLOCKS) > now
            {
                break;
            }
            // Re-run fairness and debit both levels at the same instant.
            // A mixed group, another owner or a timer ends the pass.
            let (Grant::Granted, Some(grant), REGULAR_BYTES) = tree.try_payload_grant(
                next,
                Some(id),
                REGULAR_BYTES,
                &REGULAR_GROUP,
                now,
                UploadPacing::Auto,
            ) else {
                break;
            };
            turn.funded = Some(grant);
            *slot = id;
        }
        ready
    }

    fn after_grant(
        &self,
        tree: &RateTree,
        grant: Grant,
        peer: RatePeerId,
        pacing: UploadPacing,
    ) -> GrantWake {
        if grant != Grant::Granted || !tree.has_change_waiters(peer.torrent) {
            return GrantWake::None;
        }
        if self.turn_signals.is_some() && pacing == UploadPacing::Auto {
            if let Some((demand, blocks)) = tree.next_parked_turn(peer) {
                let hint = self.turn_deadline.map(|timing| {
                    let funded_at = |blocks| match timing {
                        TurnTiming::Single => tree.next_turn_funded_at(peer.torrent, blocks),
                        TurnTiming::Pulse => tree.next_pulse_funded_at(peer.torrent, blocks),
                        TurnTiming::Cycle => tree.next_cycle_funded_at(peer.torrent, blocks),
                        TurnTiming::Round | TurnTiming::Batch => {
                            tree.next_round_funded_at(peer.torrent, blocks)
                        }
                    };
                    let until = funded_at(blocks);
                    TurnDeadline {
                        policy: self.changed.generation(),
                        blocks,
                        until,
                        regular_until: if blocks > UPLOAD_GROUP_BLOCKS {
                            funded_at(UPLOAD_GROUP_BLOCKS)
                        } else {
                            until
                        },
                    }
                });
                return GrantWake::Next(demand, hint);
            }
        }
        GrantWake::Torrent
    }

    fn wake_after_grant(&self, torrent: TorrentKey, wake: GrantWake) {
        match wake {
            GrantWake::None => return,
            GrantWake::Next(id, hint) => {
                let signal = self.turn_signals.as_ref().and_then(|signals| {
                    signals
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&id)
                        .map(|turn| Arc::clone(&turn.signal))
                });
                if let Some(signal) = signal {
                    // A single-use demand owns this Notify. The permit
                    // survives a grant between registration and polling.
                    signal.send(hint);
                    return;
                }
            }
            GrantWake::Torrent => {}
        }
        // A peer may still be registering, or already retiring. Its
        // generation snapshot precedes the tree unlock, so broadcasting
        // is safe even when the listener has yet to be polled.
        self.notify_demand_change(torrent);
    }

    fn remove_demand_changes(&self, torrent: TorrentKey) {
        let changes = self
            .demand_changes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&torrent);
        if let Some(changes) = changes {
            changes.cancel();
        }
    }

    fn retire_sync_demand(&self, peer_id: RatePeerId) {
        if self.lock_tree().retire_sync_demand(peer_id) {
            self.notify_demand_change(peer_id.torrent);
        }
    }

    fn retire_demand(&self, peer_id: RatePeerId, demand_id: u64) {
        if self.lock_tree().retire_demand(peer_id, demand_id) {
            self.notify_demand_change(peer_id.torrent);
        }
    }

    fn set_global_limit(&self, limit: Option<u64>) {
        {
            let mut tree = self.lock_tree();
            tree.set_global_limit(limit, self.now());
            self.auto_turns
                .store(UploadPacing::auto_candidate(limit), Ordering::Relaxed);
        }
        self.changed.cancel();
    }

    fn limit_changes(&self) -> RateLimitCancellation {
        self.changed.clone()
    }

    fn available_credit_bytes(&self, peer_id: RatePeerId) -> u64 {
        self.lock_tree().available_credit_bytes(peer_id, self.now())
    }

    fn register_torrent(&self, key: TorrentKey, limit: Option<u64>) {
        self.demand_changes_for(key);
        self.lock_tree().add_torrent(key, limit, self.now());
        self.changed.cancel();
    }

    fn set_torrent_limit(&self, key: TorrentKey, limit: Option<u64>) {
        self.lock_tree().set_torrent_limit(key, limit, self.now());
        self.changed.cancel();
    }

    fn remove_torrent(&self, key: TorrentKey) {
        self.lock_tree().remove_torrent(key);
        self.remove_demand_changes(key);
        self.changed.cancel();
    }

    fn register_peer(&self, peer_id: RatePeerId) {
        self.lock_tree().add_peer(peer_id, 1);
        self.notify_demand_change(peer_id.torrent);
        self.changed.cancel();
    }

    fn remove_peer(&self, peer_id: RatePeerId) {
        self.lock_tree().remove_peer(peer_id);
        self.notify_demand_change(peer_id.torrent);
        self.changed.cancel();
    }

    fn settle_and_refund_unused(
        &self,
        peer_id: RatePeerId,
        grant_id: u64,
        transferred: u64,
        unused: u64,
    ) {
        let refunded = {
            let mut tree = self.lock_tree();
            tree.settle_grant(peer_id, grant_id, transferred);
            if unused == 0 {
                0
            } else {
                tree.refund_grant(peer_id, grant_id, unused, self.now())
            }
        };
        if refunded > 0 {
            self.changed.cancel();
        }
    }

    fn try_acquire(
        self: &Arc<Self>,
        peer_id: RatePeerId,
        bytes: u64,
    ) -> anyhow::Result<RateAdmissionAttempt> {
        if bytes == 0 {
            anyhow::bail!("zero-byte payload cannot consume rate admission");
        }
        let now = self.now();
        let (grant, grant_id, wake_fairness_waiters) = {
            let mut tree = self.lock_tree();
            let (grant, grant_id) = tree.try_grant_sync_tracked(peer_id, bytes, now);
            let wake_fairness_waiters =
                grant == Grant::Granted && tree.has_change_waiters(peer_id.torrent);
            (grant, grant_id, wake_fairness_waiters)
        };
        if wake_fairness_waiters {
            self.notify_demand_change(peer_id.torrent);
        }
        match grant {
            Grant::Granted => Ok(RateAdmissionAttempt::Granted(RateAdmissionGrant {
                scheduler: Arc::clone(self),
                peer_id,
                grant_id: grant_id.expect("granted payload has a reservation identity"),
                bytes,
                transferred: 0,
                active: true,
            })),
            Grant::Wait { until } if until == CHANGE_ONLY_WAKE => {
                Ok(RateAdmissionAttempt::WaitForChange)
            }
            Grant::Wait { until } => Ok(RateAdmissionAttempt::Wait(Duration::from_nanos(
                until.saturating_sub(self.now()),
            ))),
            Grant::Unknown => anyhow::bail!(
                "rate peer is not registered: torrent={} connection={}.{}",
                peer_id.torrent.0,
                peer_id.connection.slot,
                peer_id.connection.generation
            ),
        }
    }

    async fn acquire(
        self: &Arc<Self>,
        peer_id: RatePeerId,
        bytes: u64,
        cancellation: &RateLimitCancellation,
        generation: u64,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        self.acquire_sized(
            peer_id,
            bytes,
            &[],
            cancellation,
            generation,
            UploadPacing::Off,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn acquire_sized(
        self: &Arc<Self>,
        peer_id: RatePeerId,
        bytes: u64,
        lengths: &[u32],
        cancellation: &RateLimitCancellation,
        generation: u64,
        pacing: UploadPacing,
        probe: Option<&crate::upload_probe::UploadProbe>,
    ) -> anyhow::Result<Option<RateAdmissionGrant>> {
        if bytes == 0 {
            anyhow::bail!("zero-byte payload cannot consume rate admission");
        }
        if cancellation.generation() != generation {
            return Ok(None);
        }

        if let Some(p) = probe {
            p.grants.fetch_add(1, Ordering::Relaxed);
        }
        // Most uncapped requests need no waiter at all. For a blocked
        // probe, register its exact deadline before releasing the tree.
        // Retrying immediately used to repeat the whole fairness decision.
        let mut waiting: Option<(RateDemandGuard<'_>, RateLimitCancellation)> = None;
        loop {
            if cancellation.generation() != generation {
                return Ok(None);
            }
            if waiting.is_some() {
                if let Some(p) = probe {
                    p.retries.fetch_add(1, Ordering::Relaxed);
                }
            }
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            let decision = probe.map(|p| {
                if waiting.is_some() {
                    p.work.grant_retry.start()
                } else {
                    p.work.grant_first.start()
                }
            });
            let now = self.now();
            let (grant, grant_id, wake, granted_bytes, generations, followers) = {
                let mut tree = self.lock_tree();
                let owner = waiting.as_ref().map(|(guard, _)| guard.demand_id);
                let batch =
                    self.turn_deadline == Some(TurnTiming::Batch) && pacing == UploadPacing::Auto;
                let funded = if batch {
                    waiting.as_ref().and_then(|(guard, _)| guard.take_funded())
                } else {
                    None
                };
                let (grant, grant_id, bytes) = match funded {
                    Some(id) if tree.has_grant(peer_id, id) => {
                        (Grant::Granted, Some(id), REGULAR_BYTES)
                    }
                    // Peer removal has already returned any unused credit.
                    Some(_) => (Grant::Unknown, None, 0),
                    None => tree.try_payload_grant(peer_id, owner, bytes, lengths, now, pacing),
                };
                let grant = if self.turn_deadline == Some(TurnTiming::Cycle)
                    && pacing == UploadPacing::Auto
                {
                    tree.cycle_wait(peer_id, owner, lengths, grant)
                } else {
                    grant
                };
                let generations = match grant {
                    Grant::Wait { until } => {
                        let (_, changes) = waiting.get_or_insert_with(|| {
                            if let Some(p) = probe {
                                p.waiting.fetch_add(1, Ordering::Relaxed);
                            }
                            // Lock order is rate tree then change map. Map
                            // operations never enter the tree or wake tasks
                            // while holding the map lock.
                            let changes = self.demand_changes_for(peer_id.torrent);
                            let demand_id = self.new_demand_id();
                            tree.park_demand(peer_id, demand_id, until);
                            (
                                RateDemandGuard {
                                    signal: None,
                                    scheduler: self,
                                    peer_id,
                                    demand_id,
                                    registered: true,
                                },
                                changes,
                            )
                        });
                        // All changes to rate eligibility take the tree lock.
                        // Snapshot before unlocking, even on the first wait.
                        (self.changed.generation(), changes.generation())
                    }
                    Grant::Granted => {
                        if let Some((guard, _)) = &mut waiting {
                            // try_grant_for retired this exact owner already.
                            guard.registered = false;
                        }
                        (0, 0)
                    }
                    Grant::Unknown => (0, 0),
                };
                let mut followers = [0; TURN_FOLLOWERS];
                let wake = if funded.is_some() {
                    // The scheduler already selected and signalled the successor.
                    GrantWake::None
                } else {
                    if batch && grant == Grant::Granted && lengths == REGULAR_GROUP {
                        followers = self.fund_followers(&mut tree, peer_id, now);
                    }
                    self.after_grant(&tree, grant, peer_id, pacing)
                };
                (grant, grant_id, wake, bytes, generations, followers)
            };
            for id in followers {
                if id != 0 {
                    if let Some(p) = probe {
                        p.followers.fetch_add(1, Ordering::Relaxed);
                    }
                    self.wake_after_grant(peer_id.torrent, GrantWake::Next(id, None));
                }
            }
            self.wake_after_grant(peer_id.torrent, wake);
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            drop(decision);
            match grant {
                Grant::Granted => {
                    let grant = RateAdmissionGrant {
                        scheduler: Arc::clone(self),
                        peer_id,
                        grant_id: grant_id.expect("granted payload has a reservation identity"),
                        bytes: granted_bytes,
                        transferred: 0,
                        active: true,
                    };
                    if cancellation.generation() != generation {
                        drop(grant);
                        return Ok(None);
                    }
                    return Ok(Some(grant));
                }
                Grant::Unknown => anyhow::bail!(
                    "rate peer is not registered: torrent={} connection={}.{}",
                    peer_id.torrent.0,
                    peer_id.connection.slot,
                    peer_id.connection.generation
                ),
                Grant::Wait { until } => {
                    let (demand, demand_changes) =
                        waiting.as_mut().expect("registered under tree lock");
                    let (changed_generation, demand_generation) = generations;
                    let timer = if until == CHANGE_ONLY_WAKE {
                        tokio::select! {
                            elapsed = demand.wait_for_turn(changed_generation, lengths, pacing) => elapsed,
                            _ = self.changed.wait_for_change(changed_generation) => false,
                            _ = demand_changes.wait_for_change(demand_generation) => false,
                            _ = cancellation.wait_for_change(generation) => return Ok(None),
                        }
                    } else {
                        let delay = Duration::from_nanos(until.saturating_sub(self.now()));
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => true,
                            _ = self.changed.wait_for_change(changed_generation) => false,
                            _ = demand_changes.wait_for_change(demand_generation) => false,
                            _ = cancellation.wait_for_change(generation) => return Ok(None),
                        }
                    };
                    if let Some(p) = probe {
                        if timer { &p.deadlines } else { &p.signals }
                            .fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    }
}

/// A pending rate demand is owned by one asynchronous request. Dropping or
/// cancelling that request clears only its own waiter, so another request
/// from the same connection remains represented in the fairness queue.
struct RateDemandGuard<'a> {
    signal: Option<Arc<TurnSignal>>,
    scheduler: &'a HierarchicalRateService,
    registered: bool,
    peer_id: RatePeerId,
    demand_id: u64,
}

impl RateDemandGuard<'_> {
    fn take_funded(&self) -> Option<u64> {
        self.signal.as_ref()?;
        self.scheduler
            .turn_signals
            .as_ref()?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.demand_id)?
            .funded
            .take()
    }

    async fn wait_for_turn(&mut self, policy: u64, lengths: &[u32], pacing: UploadPacing) -> bool {
        let Some(signals) = &self.scheduler.turn_signals else {
            return std::future::pending().await;
        };
        let signal = self.signal.get_or_insert_with(|| {
            let signal = Arc::new(TurnSignal::default());
            signals.lock().unwrap_or_else(|e| e.into_inner()).insert(
                self.demand_id,
                ParkedTurn {
                    signal: Arc::clone(&signal),
                    batch_peer: (self.scheduler.turn_deadline == Some(TurnTiming::Batch)
                        && pacing == UploadPacing::Auto
                        && lengths == REGULAR_GROUP)
                        .then_some(self.peer_id),
                    funded: None,
                },
            );
            signal
        });
        signal.ready.notified().await;
        // Keep the original cancellation, policy and demand listeners
        // armed in the enclosing select. A signal never grants access.
        // After the timer or any interruption the owner retries the tree.
        if self.scheduler.turn_deadline.is_some() {
            if let Some(until) = signal.take_deadline(policy, lengths) {
                let delay = until.saturating_sub(self.scheduler.now());
                if delay != 0 {
                    let timer = tokio::time::sleep(Duration::from_nanos(delay));
                    if self.scheduler.turn_deadline == Some(TurnTiming::Batch) {
                        // Notify coalesces permits. The actual reservation
                        // may already be present alongside an older hint.
                        // A grant deposited after this check leaves a new
                        // permit for the select below. Only the tree can
                        // validate the grant when the owner resumes.
                        if signals
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&self.demand_id)
                            .is_some_and(|turn| turn.funded.is_some())
                        {
                            return false;
                        }
                        tokio::select! {
                            _ = timer => return true,
                            _ = signal.ready.notified() => return false,
                        }
                    }
                    timer.await;
                    return true;
                }
            }
        }
        false
    }
}

impl Drop for RateDemandGuard<'_> {
    fn drop(&mut self) {
        if self.signal.is_some() {
            if let Some(signals) = &self.scheduler.turn_signals {
                // Unregister first. A concurrent pass sees no owner or has
                // deposited the grant before we take the map lock. Release
                // that lock before entering the tree to settle the refund.
                let removed = signals
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&self.demand_id);
                if let Some(id) = removed.and_then(|turn| turn.funded) {
                    self.scheduler
                        .settle_and_refund_unused(self.peer_id, id, 0, REGULAR_BYTES);
                    return;
                }
            }
        }
        if self.registered {
            self.scheduler.retire_demand(self.peer_id, self.demand_id);
        }
    }
}

/// Shared upload/download rate credit. Settlement records the bytes that
/// crossed the transfer boundary; dropping an unfinished grant refunds its
/// reserved credit.
pub(crate) struct RateAdmissionGrant {
    scheduler: Arc<HierarchicalRateService>,
    peer_id: RatePeerId,
    grant_id: u64,
    bytes: u64,
    active: bool,
    transferred: u64,
}

impl std::fmt::Debug for RateAdmissionGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RateAdmissionGrant")
            .field("peer_id", &self.peer_id)
            .field("grant_id", &self.grant_id)
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl RateAdmissionGrant {
    #[cfg(test)]
    pub(crate) fn transferred_for_test(&self) -> u64 {
        self.transferred
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn record_transferred(&mut self, bytes: u64) {
        self.transferred = self.transferred.saturating_add(bytes).min(self.bytes);
    }

    /// Fast path for two completely drained grants. Preserve each identity
    /// and original epoch. Partial writes retain their individual refunds.
    pub(crate) fn settle_completed_pair(&mut self, next: &mut Self) {
        if !self.active
            || !next.active
            || self.transferred != self.bytes
            || next.transferred != next.bytes
            || self.peer_id != next.peer_id
            || !Arc::ptr_eq(&self.scheduler, &next.scheduler)
        {
            return;
        }
        let mut tree = self.scheduler.lock_tree();
        tree.settle_grant(self.peer_id, self.grant_id, self.bytes);
        self.active = false;
        tree.settle_grant(next.peer_id, next.grant_id, next.bytes);
        next.active = false;
    }

    pub(crate) fn settle(mut self, transferred: u64) {
        let transferred = transferred.min(self.bytes);
        self.scheduler.settle_and_refund_unused(
            self.peer_id,
            self.grant_id,
            transferred,
            self.bytes - transferred,
        );
        self.active = false;
    }
}

impl Drop for RateAdmissionGrant {
    fn drop(&mut self) {
        if self.active {
            self.scheduler.settle_and_refund_unused(
                self.peer_id,
                self.grant_id,
                self.transferred,
                self.bytes - self.transferred,
            );
        }
    }
}

/// Out-of-band wakeup shared by a peer owner and its peer loop. Control
/// messages use a bounded mailbox, so a peer stuck in a rate wait must have a
/// separate cancellation path for choke, limit, and shutdown transitions.
#[derive(Clone, Debug, Default)]
pub(crate) struct RateLimitCancellation {
    generation: Arc<AtomicU64>,
    notify: Arc<Notify>,
}

impl RateLimitCancellation {
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.notify.notify_waiters();
    }

    /// Wait until the supplied generation is no longer current. Enabling the
    /// notification before the second generation check closes the race where
    /// a cancellation happens between checking the atomic and awaiting.
    pub(crate) async fn wait_for_change(&self, generation: u64) {
        if self.generation() != generation {
            return;
        }
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.generation() == generation {
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn peer_owner_requires_opt_in_and_a_live_cap() {
        let mut budget = GlobalNetworkBudget::new(32, None, Some(16 << 20));
        let a = budget.new_transfer_torrent_key();
        let b = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(a, None);
        budget.register_upload_torrent(b, None);
        budget.peer_owner = false;
        assert!(!budget.use_peer_owner(a));
        budget.peer_owner = true;
        assert!(budget.use_peer_owner(a));
        budget.set_upload_limit(None);
        assert!(!budget.use_peer_owner(a));
        budget.set_upload_torrent_limit(a, Some(1 << 20));
        assert!(budget.use_peer_owner(a));
        assert!(!budget.use_peer_owner(b));
        budget.set_upload_torrent_limit(a, None);
        assert!(!budget.use_peer_owner(a));
    }

    #[tokio::test(start_paused = true)]
    async fn adaptive_seed_slots_respond_to_capacity_and_sharing() {
        let mut budget = GlobalNetworkBudget::new(32, None, Some(16 << 20));
        budget.pace_upload_batches = UploadPacing::Auto;
        budget.adaptive_seed_slots = false;
        let a = budget.new_transfer_torrent_key();
        let b = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(a, None);
        budget.register_upload_torrent(b, None);
        budget.register_transfer_peer(rate_peer(a, 0));
        assert_eq!(budget.regular_upload_slots(a, true), 4);
        budget.adaptive_seed_slots = true;
        assert_eq!(budget.regular_upload_slots(a, false), 4);
        assert_eq!(budget.regular_upload_slots(a, true), 7);
        budget.set_upload_torrent_limit(a, Some(12 << 20));
        assert_eq!(budget.regular_upload_slots(a, true), 5);
        budget.set_upload_limit(Some(8 << 20));
        assert_eq!(budget.regular_upload_slots(a, true), 4);
        budget.set_upload_limit(None);
        assert_eq!(budget.regular_upload_slots(a, true), 4);
        budget.set_upload_limit(Some(32 << 20));
        budget.set_upload_torrent_limit(a, None);
        assert_eq!(budget.regular_upload_slots(a, true), 7);
        budget.register_transfer_peer(rate_peer(b, 1));
        assert_eq!(budget.regular_upload_slots(a, true), 4);
        assert_eq!(budget.regular_upload_slots(b, true), 4);
        budget.remove_transfer_torrent(b);
        assert_eq!(budget.regular_upload_slots(a, true), 7);
        budget.pace_upload_batches = UploadPacing::Off;
        assert_eq!(budget.regular_upload_slots(a, true), 4);
    }

    fn batch_swarm() -> (GlobalNetworkBudget, [RatePeerId; 4]) {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Auto;
        budget.upload_tree = Arc::new(HierarchicalRateService {
            tree: Mutex::new(RateTree::new(None, 0)),
            auto_turns: AtomicBool::new(false),
            origin: Instant::now(),
            changed: RateLimitCancellation::default(),
            demand_changes: Mutex::default(),
            turn_signals: Some(Mutex::default()),
            turn_deadline: Some(TurnTiming::Batch),
            next_torrent: AtomicU64::new(1),
            next_demand: AtomicU64::new(1),
        });
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peers = [0, 1, 2, 3].map(|n| rate_peer(torrent, n));
        for p in peers {
            budget.register_transfer_peer(p);
        }
        budget.set_upload_limit(Some(16 << 20));
        (budget, peers)
    }

    #[tokio::test(start_paused = true)]
    async fn funded_turn_ignores_a_coalesced_or_late_deadline() {
        for hint_first in [true, false] {
            let (budget, [a, _, _, _]) = batch_swarm();
            let scheduler = &budget.upload_tree;
            tokio::time::advance(Duration::from_millis(10)).await;
            let initial = scheduler.available_credit_bytes(a);
            let (Grant::Granted, Some(grant), REGULAR_BYTES) =
                scheduler.lock_tree().try_payload_grant(
                    a,
                    None,
                    REGULAR_BYTES,
                    &REGULAR_GROUP,
                    scheduler.now(),
                    UploadPacing::Auto,
                )
            else {
                panic!("expected a funded group")
            };
            let policy = scheduler.changed.generation();
            let id = scheduler.new_demand_id();
            let signal = Arc::new(TurnSignal::default());
            scheduler
                .turn_signals
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .insert(
                    id,
                    ParkedTurn {
                        signal: signal.clone(),
                        batch_peer: Some(a),
                        funded: Some(grant),
                    },
                );
            let mut owner = RateDemandGuard {
                signal: Some(signal.clone()),
                scheduler,
                registered: true,
                peer_id: a,
                demand_id: id,
            };
            // Tree unlock precedes notification. An earlier grant's hint
            // and the real reservation can arrive in either order before
            // the owner polls Notify, which retains just one permit.
            let until = scheduler.now() + 20_000_000;
            let hint = Some(TurnDeadline {
                policy,
                blocks: UPLOAD_GROUP_BLOCKS,
                until,
                regular_until: until,
            });
            if hint_first {
                signal.send(hint);
                signal.send(None);
            } else {
                signal.send(None);
                signal.send(hint);
            }
            let now = Instant::now();
            assert!(
                !owner
                    .wait_for_turn(policy, &REGULAR_GROUP, UploadPacing::Auto)
                    .await
            );
            assert_eq!(now.elapsed(), Duration::ZERO);
            drop(owner);
            assert_eq!(scheduler.available_credit_bytes(a), initial);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn batch_funds_two_followers_once_and_leaves_the_next_peer_runnable() {
        let (budget, [a, b, c, d]) = batch_swarm();
        let cancel = RateLimitCancellation::default();
        let probe = crate::upload_probe::UploadProbe::default();
        let mut requests = [a, b, c, d].map(|peer| {
            Box::pin(budget.acquire_upload_batch_observed(
                peer,
                &REGULAR_GROUP,
                &cancel,
                0,
                Some(&probe),
            ))
        });
        for request in &mut requests {
            assert!(futures::poll!(request).is_pending());
        }
        // Four funded turns. Even with the fourth waiting, only two can
        // be charged by the leader. Poll the two recipients in reverse.
        tokio::time::advance(Duration::from_nanos(31_250_000)).await;
        let [first, second, third, last] = requests;
        let leader = first.await.unwrap().unwrap();
        assert_eq!(probe.followers.load(Ordering::Relaxed), 2);
        assert_eq!(budget.upload_tree.available_credit_bytes(a), REGULAR_BYTES);
        assert_eq!(budget.upload_tree.lock_tree().waiting_peers(8).len(), 1);
        let r3 = third.await.unwrap().unwrap();
        let r2 = second.await.unwrap().unwrap();
        assert_eq!(budget.upload_tree.available_credit_bytes(a), REGULAR_BYTES);
        let end = last.await.unwrap().unwrap();
        assert_eq!(budget.upload_tree.available_credit_bytes(a), 0);
        assert!(
            leader.grant_id < r2.grant_id
                && r2.grant_id < r3.grant_id
                && r3.grant_id < end.grant_id
        );
        for r in [leader, r2, r3, end] {
            assert_eq!(r.bytes(), REGULAR_BYTES);
            r.settle(REGULAR_BYTES);
        }
        assert!(budget.upload_tree.lock_tree().waiting_peers(8).is_empty());
        assert!(budget
            .upload_tree
            .turn_signals
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn batch_returns_uncollected_credit_once_on_abort_cancel_or_removal() {
        for event in ["drop", "cancel", "remove", "epoch", "partial"] {
            let (budget, [a, b, _, _]) = batch_swarm();
            let stop = RateLimitCancellation::default();
            let cancel = RateLimitCancellation::default();
            let mut first = Box::pin(budget.acquire_upload_batch(a, &REGULAR_GROUP, &stop, 0));
            let mut second = Box::pin(budget.acquire_upload_batch(b, &REGULAR_GROUP, &cancel, 0));
            assert!(futures::poll!(&mut first).is_pending());
            assert!(futures::poll!(&mut second).is_pending());
            tokio::time::advance(Duration::from_nanos(15_625_000)).await;
            first.await.unwrap().unwrap().settle(REGULAR_BYTES);
            assert_eq!(budget.upload_tree.available_credit_bytes(a), 0);
            let mut expected = REGULAR_BYTES;
            match event {
                "cancel" => {
                    cancel.cancel();
                    assert!(second.await.unwrap().is_none());
                }
                "remove" => {
                    budget.upload_tree.remove_peer(b);
                    // Reuse of a connection cannot revive the old grant.
                    budget.upload_tree.register_peer(b);
                    assert!(second.await.is_err());
                }
                "epoch" => {
                    budget.set_upload_limit(None);
                    budget.set_upload_limit(Some(16 << 20));
                    drop(second);
                    expected = 0;
                }
                "partial" => {
                    let mut grant = second.await.unwrap().unwrap();
                    grant.record_transferred(173);
                    drop(grant);
                    expected -= 173;
                }
                _ => drop(second),
            }
            assert_eq!(
                budget.upload_tree.available_credit_bytes(a),
                expected,
                "{event}"
            );
            assert!(budget.upload_tree.lock_tree().waiting_peers(8).is_empty());
            assert!(budget
                .upload_tree
                .turn_signals
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn batch_stops_at_a_short_or_mixed_request_or_insufficient_torrent_credit() {
        for event in ["short", "mixed", "local", "global"] {
            let (budget, [a, b, c, _]) = batch_swarm();
            if event == "local" {
                budget.set_upload_torrent_limit(a.torrent, Some(8 << 20));
            }
            let mut lengths = REGULAR_GROUP;
            if event == "mixed" {
                lengths[3] /= 2;
            }
            let group = if event == "short" {
                &lengths[..7]
            } else {
                &lengths[..]
            };
            let cancel = RateLimitCancellation::default();
            let probe = crate::upload_probe::UploadProbe::default();
            let mut first = Box::pin(budget.acquire_upload_batch_observed(
                a,
                &REGULAR_GROUP,
                &cancel,
                0,
                Some(&probe),
            ));
            let mut second = Box::pin(budget.acquire_upload_batch(b, group, &cancel, 0));
            let mut third = Box::pin(budget.acquire_upload_batch(c, &REGULAR_GROUP, &cancel, 0));
            assert!(futures::poll!(&mut first).is_pending());
            assert!(futures::poll!(&mut second).is_pending());
            assert!(futures::poll!(&mut third).is_pending());
            let elapsed = if event == "global" { 9 } else { 24 };
            tokio::time::advance(Duration::from_millis(elapsed)).await;
            first.await.unwrap().unwrap().settle(REGULAR_BYTES);
            assert_eq!(probe.followers.load(Ordering::Relaxed), 0, "{event}");
            assert_eq!(budget.upload_tree.lock_tree().waiting_peers(8).len(), 2);
            let r2 = second.await.unwrap().unwrap();
            assert_eq!(r2.bytes(), group.iter().map(|&x| u64::from(x)).sum::<u64>());
            r2.settle(REGULAR_BYTES);
            third.await.unwrap().unwrap().settle(REGULAR_BYTES);
        }
    }

    #[test]
    fn a_turn_hint_is_single_use_and_requires_the_original_policy_and_full_prefix() {
        let signal = TurnSignal::default();
        let hint = || {
            Some(TurnDeadline {
                policy: 3,
                blocks: 8,
                until: 42,
                regular_until: 42,
            })
        };
        signal.send(hint());
        assert_eq!(signal.take_deadline(3, &[16384; 16]), Some(42));
        assert_eq!(signal.take_deadline(3, &[16384; 16]), None);
        signal.send(hint());
        assert_eq!(signal.take_deadline(4, &[16384; 8]), None);
        signal.send(hint());
        assert_eq!(signal.take_deadline(3, &[16384; 7]), None);
        let mut partial = [16384; 8];
        partial[7] = 8192;
        signal.send(hint());
        assert_eq!(signal.take_deadline(3, &partial), None);
    }

    #[test]
    fn wide_hint_accepts_only_complete_regular_or_wide_turns() {
        let signal = TurnSignal::default();
        let read = |lengths: &[u32], policy| {
            signal.send(Some(TurnDeadline {
                blocks: 16,
                policy: 3,
                until: 41,
                regular_until: 17,
            }));
            let first = signal.take_deadline(policy, lengths);
            assert_eq!(signal.take_deadline(3, &[16384; 8]), None);
            first
        };
        assert_eq!(read(&[16384; 16], 3), Some(41));
        assert_eq!(read(&[16384; 8], 3), Some(17));
        assert_eq!(read(&[16384; 8], 4), None);
        for count in [0, 1, 7, 9, 15] {
            assert_eq!(read(&[16384; 16][..count], 3), None);
        }
        let mut mixed = [16384; 8];
        mixed[3] = 8192;
        assert_eq!(read(&mixed, 3), None);
    }

    #[tokio::test(start_paused = true)]
    async fn funding_handoff_skips_one_retry_but_never_grants_or_delays_interrupts() {
        for width in [UPLOAD_GROUP_BLOCKS, 2 * UPLOAD_GROUP_BLOCKS] {
            check_funding_handoff(width).await;
        }
    }

    async fn check_funding_handoff(width: usize) {
        use crate::upload_probe::UploadProbe;
        let batch = &([16384; 16])[..width];
        for timing in [TurnTiming::Single, TurnTiming::Round, TurnTiming::Pulse] {
            let shared = timing != TurnTiming::Single;
            for event in ["deadline", "cancel", "unlimit", "refund", "remove"] {
                let mut budget = GlobalNetworkBudget::new(4, None, None);
                budget.pace_upload_batches = UploadPacing::Auto;
                budget.upload_tree = Arc::new(HierarchicalRateService {
                    tree: Mutex::new(RateTree::new(None, 0)),
                    auto_turns: AtomicBool::new(false),
                    origin: Instant::now(),
                    changed: RateLimitCancellation::default(),
                    demand_changes: Mutex::default(),
                    turn_signals: Some(Mutex::default()),
                    turn_deadline: Some(timing),
                    next_torrent: AtomicU64::new(1),
                    next_demand: AtomicU64::new(1),
                });
                let torrent = budget.new_transfer_torrent_key();
                budget.register_upload_torrent(torrent, None);
                let a = rate_peer(torrent, 0);
                let b = rate_peer(torrent, 1);
                budget.register_transfer_peer(a);
                budget.register_transfer_peer(b);
                let c = rate_peer(torrent, 2);
                if shared {
                    budget.register_transfer_peer(c);
                }
                budget.set_upload_limit(Some(16 << 20));
                let cancel = RateLimitCancellation::default();
                let probe = UploadProbe::default();
                let mut first = Box::pin(budget.acquire_upload_batch(a, &[16384; 16], &cancel, 0));
                let mut next = Box::pin(budget.acquire_upload_batch_observed(
                    b,
                    batch,
                    &cancel,
                    0,
                    Some(&probe),
                ));
                assert!(futures::poll!(&mut first).is_pending());
                assert!(futures::poll!(&mut next).is_pending());
                let mut last = Box::pin(budget.acquire_upload_batch(c, batch, &cancel, 0));
                if shared {
                    assert!(futures::poll!(&mut last).is_pending());
                }
                let mut grant = first.await.unwrap().unwrap();
                let now = Instant::now();
                assert!(futures::poll!(&mut next).is_pending());
                assert_eq!(probe.retries.load(Ordering::Relaxed), 0);
                if event != "refund" {
                    grant.record_transferred(grant.bytes());
                }
                drop(grant);
                match event {
                    "cancel" => cancel.cancel(),
                    "unlimit" => budget.set_upload_limit(None),
                    "remove" => budget.upload_tree.remove_peer(b),
                    "deadline" => {
                        // Check just before one turn's worth of credit accrues.
                        tokio::time::advance(Duration::from_millis(width as u64 * 3 / 4)).await;
                        assert!(futures::poll!(&mut next).is_pending());
                    }
                    _ => {}
                }
                let result = next.await;
                if event == "remove" {
                    assert!(result.is_err());
                } else if event == "cancel" {
                    assert!(result.unwrap().is_none());
                } else {
                    // Removing the cap restores ordinary batching. With a
                    // third waiter, fairness admits exactly one block.
                    let expected = if event == "unlimit" && shared {
                        16384
                    } else {
                        width as u64 * 16384
                    };
                    assert_eq!(result.unwrap().unwrap().bytes(), expected, "{event}");
                    assert_eq!(probe.retries.load(Ordering::Relaxed), 1);
                }
                if event == "deadline" {
                    let turns = if shared { 2 } else { 1 };
                    let due = if timing == TurnTiming::Pulse {
                        Duration::from_micros(62_500)
                    } else {
                        Duration::from_nanos(width as u64 * turns * 1_000_000_000 / 1024)
                    };
                    // The first timer and this timer each round to Tokio ticks.
                    assert!(
                        now.elapsed().abs_diff(due) < Duration::from_millis(3),
                        "width {width} waited {:?}, expected {due:?}",
                        now.elapsed()
                    );
                    assert_eq!(probe.deadlines.load(Ordering::Relaxed), 1);
                } else {
                    assert_eq!(now.elapsed(), Duration::ZERO, "{event}");
                }
                drop(last);
                assert!(budget.upload_tree.lock_tree().waiting_peers(8).is_empty());
                assert!(budget
                    .upload_tree
                    .turn_signals
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .is_empty());
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn direct_cycle_wait_is_interruptible_and_spends_only_granted_credit() {
        for event in [
            "deadline",
            "cancel",
            "remove",
            "unlimit",
            "departure",
            "abort",
        ] {
            let (mut budget, [p, q, r, s]) = batch_swarm();
            budget.remove_transfer_peer(r);
            budget.remove_transfer_peer(s);
            Arc::get_mut(&mut budget.upload_tree).unwrap().turn_deadline = Some(TurnTiming::Cycle);
            let cancel = RateLimitCancellation::default();
            let start = Instant::now();
            let mut upload = Box::pin(budget.acquire_upload_batch(p, &REGULAR_GROUP, &cancel, 0));
            assert!(futures::poll!(&mut upload).is_pending());
            assert_eq!(budget.upload_tree.lock_tree().next_wake(), Some(62_500_000));
            tokio::time::advance(Duration::from_millis(12)).await;
            assert!(futures::poll!(&mut upload).is_pending());
            let before = Instant::now();
            match event {
                "abort" => drop(upload),
                "cancel" => {
                    cancel.cancel();
                    assert!(upload.await.unwrap().is_none());
                }
                "remove" => {
                    budget.remove_transfer_peer(p);
                    assert!(upload.await.is_err());
                }
                _ => {
                    if event == "unlimit" {
                        budget.set_upload_limit(None);
                    } else if event == "departure" {
                        budget.remove_transfer_peer(q);
                    }
                    let grant = upload.await.unwrap().unwrap();
                    // With one remaining peer, the ordinary capped path grants
                    // only the head block to a previously queued waiter.
                    let expected = if event == "departure" {
                        u64::from(REGULAR_GROUP[0])
                    } else {
                        REGULAR_BYTES
                    };
                    assert_eq!(grant.bytes(), expected, "{event}");
                    grant.settle(expected);
                    if event == "deadline" {
                        assert!((62_500..65_000).contains(&start.elapsed().as_micros()));
                    }
                }
            }
            if event != "deadline" {
                assert_eq!(before.elapsed(), Duration::ZERO, "{event}");
            }
            assert!(budget.upload_tree.lock_tree().waiting_peers(8).is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn next_turn_wakes_only_the_successor_and_cancellation_releases_the_queue() {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Auto;
        budget.upload_tree = Arc::new(HierarchicalRateService {
            tree: Mutex::new(RateTree::new(None, 0)),
            auto_turns: AtomicBool::new(false),
            origin: Instant::now(),
            changed: RateLimitCancellation::default(),
            demand_changes: Mutex::default(),
            turn_signals: Some(Mutex::default()),
            turn_deadline: None,
            next_torrent: AtomicU64::new(1),
            next_demand: AtomicU64::new(1),
        });
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        for n in 0..4 {
            budget.register_transfer_peer(rate_peer(torrent, n));
        }
        budget.set_upload_limit(Some(16 << 20));
        let service = &budget.upload_tree;
        let pending = || service.turn_signals.as_ref().unwrap().lock().unwrap().len();
        let changed = service.demand_changes_for(torrent);
        let cancel = RateLimitCancellation::default();
        let send = |n| {
            Box::pin(budget.acquire_upload_batch(rate_peer(torrent, n), &[16384; 16], &cancel, 0))
        };
        let mut first = send(0);
        let mut second = send(1);
        let mut third = send(2);
        let mut last = send(3);
        assert!(futures::poll!(&mut first).is_pending());
        use std::future::Future;
        use std::task::{Context, Wake, Waker};
        #[derive(Default)]
        struct Observer(AtomicBool);
        impl Wake for Observer {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let listeners: [Arc<Observer>; 3] = Default::default();
        // Poll in reverse service order. Observe each registered future's
        // own waker rather than creating a fresh listener after the grant.
        for (future, observer) in [&mut last, &mut third, &mut second]
            .into_iter()
            .zip(&listeners)
        {
            let waker = Waker::from(Arc::clone(observer));
            assert!(future
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
        }
        assert_eq!(pending(), 3);
        let start = changed.generation();
        let mut grant = first.await.unwrap().unwrap();
        grant.record_transferred(256 * 1024);
        drop(grant);
        assert_eq!(changed.generation(), start);
        assert_eq!(
            listeners.map(|w| w.0.load(Ordering::Relaxed)),
            [false, false, true]
        );
        drop(second);
        assert_ne!(changed.generation(), start);
        assert_eq!(pending(), 2);
        let mut grant = tokio::time::timeout(Duration::from_millis(50), third)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        grant.record_transferred(grant.bytes());
        drop(grant);
        assert_eq!(pending(), 1);
        budget.set_upload_limit(None);
        assert_eq!(last.await.unwrap().unwrap().bytes(), 256 * 1024);
        assert_eq!(pending(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn absent_turn_listener_falls_back_to_the_torrent_generation() {
        let budget = GlobalNetworkBudget::new(2, None, None);
        let tree = &budget.upload_tree;
        let torrent = budget.new_transfer_torrent_key();
        let changed = tree.demand_changes_for(torrent);
        let before = changed.generation();
        tree.wake_after_grant(torrent, GrantWake::Next(99, None));
        assert_ne!(changed.generation(), before);
    }

    #[tokio::test(start_paused = true)]
    async fn observed_credit_distinguishes_notifications_and_funded_deadlines() {
        use crate::upload_probe::UploadProbe;
        for interrupt in [false, true] {
            let mut budget = GlobalNetworkBudget::new(16, None, None);
            budget.pace_upload_batches = UploadPacing::Auto;
            let torrent = budget.new_transfer_torrent_key();
            budget.register_upload_torrent(torrent, None);
            let peer = rate_peer(torrent, 0);
            budget.register_transfer_peer(peer);
            budget.register_transfer_peer(rate_peer(torrent, 1));
            budget.set_upload_limit(Some(8 << 20));
            let control = RateLimitCancellation::default();
            let probe = UploadProbe::default();
            let request =
                budget.acquire_upload_batch_observed(peer, &[16384; 8], &control, 0, Some(&probe));
            tokio::pin!(request);
            assert!(futures::poll!(&mut request).is_pending());
            assert_eq!(probe.retries.load(Ordering::Relaxed), 0);
            if interrupt {
                budget.set_upload_limit(None);
            }
            let grant = request.await.unwrap().unwrap();
            assert!(grant.bytes() >= 16384);
            assert_eq!(probe.grants.load(Ordering::Relaxed), 1);
            assert_eq!(probe.waiting.load(Ordering::Relaxed), 1);
            let signals = probe.signals.load(Ordering::Relaxed);
            let deadlines = probe.deadlines.load(Ordering::Relaxed);
            assert_eq!(signals > 0, interrupt);
            assert_eq!(deadlines > 0, !interrupt);
            assert_eq!(probe.retries.load(Ordering::Relaxed), deadlines + signals);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn automatic_turns_require_a_full_shared_group_and_recheck_live_policy() {
        let mut budget = GlobalNetworkBudget::new(16, None, None);
        budget.pace_upload_batches = UploadPacing::Auto;
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let p = rate_peer(torrent, 0);
        budget.register_transfer_peer(p);
        budget.set_upload_limit(Some(8 << 20));
        assert_eq!(budget.paced_upload_group(p), None);
        budget.register_transfer_peer(rate_peer(torrent, 1));
        assert_eq!(budget.paced_upload_group(p), Some(8));
        budget.set_upload_torrent_limit(torrent, Some(4 << 20));
        assert_eq!(budget.paced_upload_group(p), None);
        budget.set_upload_torrent_limit(torrent, None);
        let control = RateLimitCancellation::default();
        let read = budget.acquire_upload_batch(p, &[16384; 8], &control, 0);
        tokio::pin!(read);
        assert!(futures::poll!(&mut read).is_pending());
        let other = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(other, None);
        let other_peer = rate_peer(other, 3);
        budget.register_transfer_peer(other_peer);
        assert_eq!(budget.paced_upload_group(p), None);
        let before = Instant::now();
        let grant = read.await.unwrap().unwrap();
        assert_eq!(before.elapsed(), Duration::ZERO);
        assert_eq!(grant.bytes(), 16384);
        drop(grant);
        budget.remove_transfer_peer(other_peer);
        assert_eq!(budget.paced_upload_group(p), Some(8));
        budget.set_upload_limit(Some(128 << 20));
        assert_eq!(budget.paced_upload_group(p), None);
        budget.set_upload_limit(None);
        assert_eq!(budget.paced_upload_group(p), None);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_turn_unparks_its_successor_and_limit_changes_recalculate_funding() {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Fair;
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let p = rate_peer(torrent, 0);
        let q = rate_peer(torrent, 1);
        budget.register_transfer_peer(p);
        budget.register_transfer_peer(q);
        budget.set_upload_limit(Some(4 << 20));
        let a = RateLimitCancellation::default();
        let b = RateLimitCancellation::default();
        let first = budget.acquire_upload_batch(p, &[16 * 1024; 8], &a, 0);
        let next = budget.acquire_upload_batch(q, &[16 * 1024; 8], &b, 0);
        tokio::pin!(first, next);
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut next).is_pending());
        assert!(budget.upload_tree.lock_tree().has_change_waiters(torrent));
        a.cancel();
        assert!(first.await.unwrap().is_none());
        assert_eq!(budget.upload_tree.available_credit_bytes(q), 0);
        let mut grant = tokio::time::timeout(Duration::from_millis(18), next)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(grant.bytes(), 64 * 1024);
        grant.record_transferred(64 * 1024);
        drop(grant);
        let again = budget.acquire_upload_batch(q, &[16 * 1024; 8], &b, 0);
        tokio::pin!(again);
        assert!(futures::poll!(&mut again).is_pending());
        let before = Instant::now();
        budget.set_upload_limit(None);
        assert_eq!(again.await.unwrap().unwrap().bytes(), 128 * 1024);
        assert_eq!(before.elapsed(), Duration::ZERO);
        assert_eq!(budget.upload_tree.lock_tree().next_wake(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn shared_turns_progress_under_live_contention_and_retire_all_demand() {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Fair;
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        for slot in 0..4 {
            budget.register_transfer_peer(rate_peer(torrent, slot));
        }
        budget.set_upload_torrent_limit(torrent, Some(4 << 20));
        let one = |slot| {
            let budget = budget.clone();
            async move {
                let peer = rate_peer(torrent, slot);
                let cancel = RateLimitCancellation::default();
                for _ in 0..16 {
                    let mut grant = budget
                        .acquire_upload_batch(peer, &[16384; 8], &cancel, 0)
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(grant.bytes(), 65536);
                    grant.record_transferred(65536);
                }
            }
        };
        let start = Instant::now();
        tokio::time::timeout(
            Duration::from_millis(1100),
            futures::future::join_all((0..4).map(one)),
        )
        .await
        .unwrap();
        assert!(start.elapsed() >= Duration::from_secs(1));
        let tree = budget.upload_tree.lock_tree();
        assert_eq!(tree.next_wake(), None);
        assert!(!tree.has_change_waiters(torrent));
    }

    #[tokio::test(start_paused = true)]
    async fn one_group_for_lone_paced_senders_only_with_sufficient_credit_per_interval() {
        let mut budget = GlobalNetworkBudget::new(4, None, Some(4 << 20));
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);
        budget.pace_upload_batches = UploadPacing::Off;
        assert_eq!(budget.paced_upload_group(peer), None);
        budget.pace_upload_batches = UploadPacing::Lone;
        assert_eq!(budget.paced_upload_group(peer), Some(4));
        budget.set_upload_limit(Some(1 << 20));
        assert_eq!(budget.paced_upload_group(peer), None);
        budget.set_upload_limit(Some(128 << 20));
        assert_eq!(budget.paced_upload_group(peer), None);
        budget.set_upload_torrent_limit(torrent, Some(16 << 20));
        assert_eq!(budget.paced_upload_group(peer), Some(8));
        budget.register_transfer_peer(rate_peer(torrent, 1));
        assert_eq!(budget.paced_upload_group(peer), None);
    }

    #[tokio::test(start_paused = true)]
    async fn paced_batch_wakes_on_cancellation_and_peer_arrival_without_debit() {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Lone;
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);
        budget.set_upload_limit(Some(4 << 20));
        let cancel = RateLimitCancellation::default();
        let first = budget.acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0);
        tokio::pin!(first);
        assert!(futures::poll!(&mut first).is_pending());
        cancel.cancel();
        assert!(first.await.unwrap().is_none());
        assert_eq!(budget.upload_tree.available_credit_bytes(peer), 0);
        let next = budget.acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, cancel.generation());
        tokio::pin!(next);
        assert!(futures::poll!(&mut next).is_pending());
        let before = Instant::now();
        budget.register_transfer_peer(rate_peer(torrent, 1));
        let grant = next.await.unwrap().unwrap();
        assert_eq!(before.elapsed(), Duration::ZERO);
        assert_eq!(grant.bytes(), 16 * 1024);
    }

    #[tokio::test(start_paused = true)]
    async fn paced_batch_collects_funded_blocks_and_observes_limit_changes() {
        let mut budget = GlobalNetworkBudget::new(4, None, None);
        budget.pace_upload_batches = UploadPacing::Lone;
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);
        budget.set_upload_torrent_limit(torrent, Some(4 << 20));
        let cancel = RateLimitCancellation::default();
        let before = Instant::now();
        let mut grant = budget
            .acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grant.bytes(), 64 * 1024);
        assert!(before.elapsed() <= Duration::from_millis(17));
        grant.record_transferred(64 * 1024);
        drop(grant);
        let next = budget.acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0);
        tokio::pin!(next);
        assert!(futures::poll!(&mut next).is_pending());
        let before = Instant::now();
        budget.set_upload_torrent_limit(torrent, None);
        assert_eq!(next.await.unwrap().unwrap().bytes(), 128 * 1024);
        assert_eq!(before.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn upload_batch_credit_clamps_on_live_limits_and_refunds_unsent_prefix() {
        let budget = GlobalNetworkBudget::new(4, None, None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);
        let cancel = RateLimitCancellation::default();
        let mut grant = budget
            .acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grant.bytes(), 128 * 1024);
        grant.record_transferred(16 * 1024);
        // Epoch change must not refund old unlimited credit into this bucket.
        budget.set_upload_limit(Some(1));
        drop(grant);
        let grant = budget
            .acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grant.bytes(), 16 * 1024);
        drop(grant);
        let grant = budget
            .acquire_upload_batch(peer, &[16 * 1024; 8], &cancel, 0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            grant.bytes(),
            16 * 1024,
            "unsent limited credit is refundable"
        );
        grant.settle(16 * 1024);
        assert!(matches!(
            budget.upload_tree.try_acquire(peer, 1).unwrap(),
            RateAdmissionAttempt::Wait(_)
        ));
    }

    fn rate_peer(torrent: TorrentKey, slot: u32) -> RatePeerId {
        RatePeerId::new(
            torrent,
            ConnectionId {
                slot,
                generation: 1,
            },
        )
    }

    #[test]
    fn peer_slots_are_shared_across_clones() {
        let budget = GlobalNetworkBudget::new(1, None, None);
        let clone = budget.clone();
        let permit = budget.try_acquire_peer().unwrap();
        assert!(clone.try_acquire_peer().is_err());
        drop(permit);
        assert!(clone.try_acquire_peer().is_ok());
    }

    #[test]
    fn peer_and_webseed_requests_share_torrent_and_process_admission() {
        let admission = Arc::new(SourceAdmissionService::new(3, 2));
        let first_torrent = TorrentKey(1);
        let second_torrent = TorrentKey(2);
        admission.register_torrent(first_torrent);
        admission.register_torrent(second_torrent);

        // These handles model a peer request and the actor's synthetic
        // webseed connection. Both enter through the same admission method.
        let first = admission.for_torrent(first_torrent).unwrap();
        let second = admission.for_torrent(second_torrent).unwrap();
        let peer = rate_peer(first_torrent, 0);
        let webseed = rate_peer(first_torrent, 1);
        let second_peer = rate_peer(second_torrent, 0);
        let peer_request = first.try_acquire(peer).unwrap();
        let webseed_request = first.try_acquire(webseed).unwrap();
        assert!(first.try_acquire(peer).is_none());

        let other_torrent_request = second.try_acquire(second_peer).unwrap();
        assert!(second.try_acquire(second_peer).is_none());

        drop(webseed_request);
        let reopened = second
            .try_acquire(second_peer)
            .expect("the torrent already waiting at the process turn gets the freed slot");
        assert!(first.try_acquire(peer).is_none());
        drop(reopened);
        drop(peer_request);
        drop(other_torrent_request);
    }

    #[test]
    fn removing_a_torrent_revokes_cached_source_admission_handles() {
        let budget = GlobalNetworkBudget::new(2, None, None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(torrent, None);
        let cached = budget
            .source_admission_for_torrent(torrent)
            .expect("registered torrent has a source-admission handle");

        budget.remove_transfer_torrent(torrent);

        assert!(cached.try_acquire(rate_peer(torrent, 0)).is_none());
        budget.register_download_torrent(torrent, None);
        assert!(budget
            .source_admission_for_torrent(torrent)
            .expect("re-registered torrent gets a fresh handle")
            .try_acquire(rate_peer(torrent, 0))
            .is_some());
    }

    #[test]
    fn global_network_budget_registers_and_releases_source_request_slots() {
        let budget = GlobalNetworkBudget::new(1, None, None);
        let first_torrent = budget.new_transfer_torrent_key();
        let second_torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(first_torrent, None);
        budget.register_download_torrent(second_torrent, None);

        let mut first_torrent_requests = (0..MIN_GLOBAL_SOURCE_REQUESTS)
            .map(|_| {
                budget
                    .try_acquire_source_request(rate_peer(first_torrent, 0))
                    .expect("registered source request should fit")
            })
            .collect::<Vec<_>>();
        assert!(budget
            .try_acquire_source_request(rate_peer(second_torrent, 0))
            .is_none());
        assert!(budget
            .try_acquire_source_request(rate_peer(first_torrent, 0))
            .is_none());

        drop(first_torrent_requests.pop());
        let other_torrent_request = budget
            .try_acquire_source_request(rate_peer(second_torrent, 0))
            .expect("queued torrent receives the next released process slot");
        drop(other_torrent_request);
        assert!(budget
            .try_acquire_source_request(rate_peer(first_torrent, 0))
            .is_some());
    }

    #[test]
    fn source_turn_queue_rotates_demand_and_expires_idle_sources() {
        let now = Instant::now();
        let torrent = TorrentKey(7);
        let a = rate_peer(torrent, 1);
        let b = rate_peer(torrent, 2);
        let mut turns = SourceTurnQueue::new();

        turns.request(a, now);
        turns.request(b, now);
        assert!(turns.is_turn(a));
        assert!(turns.claim_turn(a));
        assert!(!turns.claim_turn(a));
        turns.release_claim(a);
        turns.complete_turn(a);
        assert!(turns.is_turn(b));
        turns.request(a, now + Duration::from_millis(1));
        turns.complete_turn(b);
        assert!(turns.is_turn(a));

        turns.request(b, now + SOURCE_TURN_IDLE_TTL + Duration::from_secs(1));
        assert!(turns.is_turn(b));
        assert!(!turns.pending.iter().any(|entry| entry.key == a));
    }

    #[test]
    fn global_download_limit_change_signal_tracks_runtime_updates() {
        let budget = GlobalNetworkBudget::new(1, Some(1), None);
        let changes = budget.download_limit_changes();
        let generation = changes.generation();

        budget.set_download_limit(Some(2));

        assert_ne!(changes.generation(), generation);
    }

    #[tokio::test(start_paused = true)]
    async fn hierarchical_download_tree_shares_global_credit_and_wakes_on_update() {
        let budget = GlobalNetworkBudget::new(4, Some(1), None);
        let first_torrent = budget.new_transfer_torrent_key();
        let second_torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(first_torrent, None);
        budget.register_download_torrent(second_torrent, None);
        let first_peer = rate_peer(first_torrent, 0);
        let second_peer = rate_peer(second_torrent, 0);
        budget.register_transfer_peer(first_peer);
        budget.register_transfer_peer(second_peer);

        let control = RateLimitCancellation::default();
        let first_grant = budget
            .acquire_download(first_peer, 32 * 1024, &control, control.generation())
            .await
            .unwrap()
            .unwrap();
        first_grant.settle(32 * 1024);

        let waiting_budget = budget.clone();
        let waiting_control = control.clone();
        let generation = control.generation();
        let waiter = tokio::spawn(async move {
            waiting_budget
                .acquire_download(second_peer, 1, &waiting_control, generation)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        budget.set_download_limit(None);
        waiter.await.unwrap().unwrap().unwrap().settle(1);
    }

    #[tokio::test(start_paused = true)]
    async fn reference_rate_compatibility_spends_the_candidate_global_bucket() {
        let budget = GlobalNetworkBudget::new(2, Some(1), None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        budget.register_download_torrent(torrent, None);
        let peer = rate_peer(torrent, 7);
        budget.register_transfer_peer(peer);

        let compatibility = budget.download();
        let cancellation = RateLimitCancellation::default();
        assert!(
            compatibility
                .acquire_or_cancelled(32 * 1024, &cancellation, cancellation.generation(),)
                .await
        );

        let waiting_budget = budget.clone();
        let waiter = tokio::spawn(async move {
            let cancellation = RateLimitCancellation::default();
            waiting_budget
                .acquire_download(peer, 1, &cancellation, cancellation.generation())
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        budget.set_download_limit(None);
        waiter.await.unwrap().unwrap().unwrap().settle(1);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_reference_rate_wait_removes_its_temporary_peer() {
        let budget = GlobalNetworkBudget::new(1, Some(1), None);
        let compatibility = budget.download();
        let cancellation = RateLimitCancellation::default();
        let generation = cancellation.generation();
        assert!(
            compatibility
                .acquire_or_cancelled(32 * 1024, &cancellation, generation)
                .await
        );

        let waiting_limiter = Arc::clone(&compatibility);
        let waiting_cancellation = cancellation.clone();
        let waiter = tokio::spawn(async move {
            waiting_limiter
                .acquire_or_cancelled(1, &waiting_cancellation, generation)
                .await
        });
        tokio::task::yield_now().await;
        assert_eq!(compatibility.service.lock_tree().waiting_peers(8).len(), 1);

        cancellation.cancel();
        assert!(!waiter.await.unwrap());
        assert!(compatibility
            .service
            .lock_tree()
            .waiting_peers(8)
            .is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn immediate_rate_grants_skip_demand_registration_and_still_refund() {
        const BLOCK: u64 = 16 * 1024;
        let budget = GlobalNetworkBudget::new(1, None, Some(1));
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let demand_change_count = budget.upload_tree.demand_changes.lock().unwrap().len();
        let peer = rate_peer(torrent, 1);
        budget.register_transfer_peer(peer);
        let cancellation = RateLimitCancellation::default();
        let generation = cancellation.generation();

        let grant = budget
            .acquire_upload(peer, BLOCK, &cancellation, generation)
            .await
            .unwrap()
            .expect("uncontended registered peer should receive an immediate grant");
        assert_eq!(budget.upload_tree.next_demand.load(Ordering::Relaxed), 1);
        assert_eq!(
            budget.upload_tree.demand_changes.lock().unwrap().len(),
            demand_change_count
        );
        assert_eq!(budget.upload_tree.available_credit_bytes(peer), 0);
        drop(grant);
        assert_eq!(budget.upload_tree.available_credit_bytes(peer), BLOCK);

        budget
            .acquire_upload(peer, BLOCK, &cancellation, generation)
            .await
            .unwrap()
            .expect("dropping the grant must refund its reservation")
            .settle(BLOCK);
        assert_eq!(budget.upload_tree.available_credit_bytes(peer), 0);

        cancellation.cancel();
        let credit_before_cancelled_attempt = {
            let now = budget.upload_tree.now();
            budget
                .upload_tree
                .lock_tree()
                .available_credit_bytes(peer, now)
        };
        assert!(budget
            .acquire_upload(peer, 1, &cancellation, generation)
            .await
            .unwrap()
            .is_none());
        assert_eq!(budget.upload_tree.next_demand.load(Ordering::Relaxed), 1);
        assert_eq!(
            budget.upload_tree.demand_changes.lock().unwrap().len(),
            demand_change_count
        );
        let credit_after_cancelled_attempt = {
            let now = budget.upload_tree.now();
            budget
                .upload_tree
                .lock_tree()
                .available_credit_bytes(peer, now)
        };
        assert_eq!(
            credit_after_cancelled_attempt,
            credit_before_cancelled_attempt
        );
    }

    #[tokio::test(start_paused = true)]
    async fn blocked_upload_write_releases_only_unfunded_siblings_until_they_resume() {
        let budget = GlobalNetworkBudget::unlimited();
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, Some(1));
        budget.register_download_torrent(torrent, None);
        let active = rate_peer(torrent, 0);
        let stalled = rate_peer(torrent, 1);
        budget.register_transfer_peer(active);
        budget.register_transfer_peer(stalled);
        let control = RateLimitCancellation::default();
        let grant =
            |peer, bytes| budget.acquire_upload(peer, bytes, &control, control.generation());
        let held = grant(stalled, 1).await.unwrap().unwrap();
        let spent = 128 * 1024;
        grant(active, spent).await.unwrap().unwrap().settle(spent);
        let mut first = std::pin::pin!(grant(stalled, 1));
        let mut second = std::pin::pin!(grant(stalled, 1));
        assert!(futures::poll!(&mut first).is_pending());
        assert!(futures::poll!(&mut second).is_pending());
        budget.set_upload_torrent_limit(torrent, None);
        // An unpolled demand now blocks an otherwise eligible peer.
        let mut healthy = std::pin::pin!(grant(active, 1));
        assert!(futures::poll!(&mut healthy).is_pending());
        let wake = budget.upload_tree.demand_changes_for(torrent);
        let generation = wake.generation();
        budget
            .drive_upload_write(stalled, true, std::future::ready(()))
            .await;
        assert_eq!(generation, wake.generation());
        assert!(futures::poll!(&mut healthy).is_pending());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut write = std::pin::pin!(budget.drive_upload_write(stalled, true, rx));
        assert!(futures::poll!(&mut write).is_pending());
        assert_ne!(generation, wake.generation());
        let next = wake.generation();
        assert!(futures::poll!(&mut write).is_pending());
        assert_eq!(next, wake.generation());
        assert_eq!(
            budget.upload_tree.lock_tree().waiting_peers(4),
            vec![active]
        );
        let std::task::Poll::Ready(Ok(Some(granted))) = futures::poll!(&mut healthy) else {
            panic!("a healthy peer must progress before the stalled socket recovers");
        };
        granted.settle(1);
        tx.send(()).unwrap();
        write.await.unwrap();
        held.settle(1);
        first.await.unwrap().unwrap().settle(1);
        second.await.unwrap().unwrap().settle(1);
        assert!(budget.upload_tree.lock_tree().waiting_peers(4).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn retiring_sync_download_demand_unblocks_live_peer_without_removal() {
        const BLOCK: u64 = 16 * 1024;
        let budget = GlobalNetworkBudget::new(2, Some(32 * 1024 * 1024), None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(torrent, Some(32 * 1024 * 1024));
        let active = rate_peer(torrent, 0);
        let parked = rate_peer(torrent, 1);
        budget.register_transfer_peer(active);
        budget.register_transfer_peer(parked);

        while let RateAdmissionAttempt::Granted(grant) =
            budget.try_acquire_download(active, BLOCK).unwrap()
        {
            grant.settle(BLOCK);
        }
        assert!(matches!(
            budget.try_acquire_download(parked, BLOCK).unwrap(),
            RateAdmissionAttempt::Wait(_) | RateAdmissionAttempt::WaitForChange
        ));

        let demand_changes = budget.download_demand_changes(torrent);
        let demand_generation = demand_changes.generation();
        budget.set_download_limit(None);
        budget.set_download_torrent_limit(torrent, None);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(
            matches!(
                budget.try_acquire_download(active, BLOCK).unwrap(),
                RateAdmissionAttempt::WaitForChange
            ),
            "a stale live demand should be present until its owner retires it"
        );

        budget.retire_download_demand(parked);
        assert_ne!(demand_changes.generation(), demand_generation);
        let RateAdmissionAttempt::Granted(grant) =
            budget.try_acquire_download(active, BLOCK).unwrap()
        else {
            panic!("retiring parked demand should restore work-conserving service");
        };
        grant.settle(BLOCK);
        let RateAdmissionAttempt::Granted(grant) = budget.try_acquire_download(parked, 1).unwrap()
        else {
            panic!("retiring pending demand must keep the peer registration live");
        };
        grant.settle(1);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_one_async_rate_demand_keeps_its_sibling_waiter() {
        let budget = GlobalNetworkBudget::new(3, Some(1), None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(torrent, None);
        let spender = rate_peer(torrent, 0);
        let waiting = rate_peer(torrent, 1);
        budget.register_transfer_peer(spender);
        budget.register_transfer_peer(waiting);

        let spender_control = RateLimitCancellation::default();
        budget
            .acquire_download(
                spender,
                32 * 1024,
                &spender_control,
                spender_control.generation(),
            )
            .await
            .unwrap()
            .unwrap()
            .settle(32 * 1024);

        let first_control = RateLimitCancellation::default();
        let first_task_control = first_control.clone();
        let first_generation = first_control.generation();
        let first_budget = budget.clone();
        let first_waiter = tokio::spawn(async move {
            first_budget
                .acquire_download(waiting, 1, &first_task_control, first_generation)
                .await
        });
        let second_control = RateLimitCancellation::default();
        let second_generation = second_control.generation();
        let second_budget = budget.clone();
        let second_waiter = tokio::spawn(async move {
            second_budget
                .acquire_download(waiting, 1, &second_control, second_generation)
                .await
        });
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert_eq!(
            budget.download_tree.lock_tree().waiting_peers(8),
            vec![waiting]
        );

        first_control.cancel();
        assert!(first_waiter.await.unwrap().unwrap().is_none());
        assert_eq!(
            budget.download_tree.lock_tree().waiting_peers(8),
            vec![waiting],
            "one cancelled request must not erase its sibling's demand"
        );

        budget.set_download_limit(None);
        let grant = second_waiter.await.unwrap().unwrap().unwrap();
        grant.settle(1);
        assert!(budget.download_tree.lock_tree().waiting_peers(8).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn hierarchical_download_tree_shares_torrent_credit_and_reports_advisory() {
        let budget = GlobalNetworkBudget::new(4, None, None);
        let torrent = budget.new_transfer_torrent_key();
        budget.register_download_torrent(torrent, Some(1));
        let first_peer = rate_peer(torrent, 0);
        let second_peer = rate_peer(torrent, 1);
        budget.register_transfer_peer(first_peer);
        budget.register_transfer_peer(second_peer);
        assert_eq!(
            budget.download_available_credit_bytes_for(first_peer),
            16 * 1024
        );

        let control = RateLimitCancellation::default();
        budget
            .acquire_download(first_peer, 32 * 1024, &control, control.generation())
            .await
            .unwrap()
            .unwrap()
            .settle(32 * 1024);
        assert_eq!(budget.download_available_credit_bytes_for(first_peer), 0);
        assert_eq!(budget.download_available_credit_bytes_for(second_peer), 0);

        let waiting_budget = budget.clone();
        let waiting_control = control.clone();
        let generation = control.generation();
        let waiter = tokio::spawn(async move {
            waiting_budget
                .acquire_download(second_peer, 1, &waiting_control, generation)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        budget.set_download_torrent_limit(torrent, None);
        waiter.await.unwrap().unwrap().unwrap().settle(1);
    }

    #[tokio::test(start_paused = true)]
    async fn hierarchical_upload_tree_shares_global_credit_and_wakes_on_limit_change() {
        let budget = GlobalNetworkBudget::new(4, None, Some(1));
        let first_torrent = budget.new_transfer_torrent_key();
        let second_torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(first_torrent, None);
        budget.register_upload_torrent(second_torrent, None);
        let first_peer = rate_peer(first_torrent, 0);
        let second_peer = rate_peer(second_torrent, 0);
        budget.register_transfer_peer(first_peer);
        budget.register_transfer_peer(second_peer);

        // Spend beyond the initial burst so the process bucket goes into
        // debt. A peer on another torrent must still wait on the same global
        // allowance.
        let control = RateLimitCancellation::default();
        let first_grant = budget
            .acquire_upload(first_peer, 32 * 1024, &control, control.generation())
            .await
            .unwrap()
            .unwrap();
        first_grant.settle(32 * 1024);

        let waiting_budget = budget.clone();
        let waiting_control = control.clone();
        let generation = control.generation();
        let waiter = tokio::spawn(async move {
            waiting_budget
                .acquire_upload(second_peer, 1, &waiting_control, generation)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        budget.set_upload_limit(None);
        waiter.await.unwrap().unwrap().unwrap().settle(1);
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_upload_rate_grant_refunds_unused_bytes() {
        let budget = GlobalNetworkBudget::new(4, None, Some(1));
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);
        let control = RateLimitCancellation::default();

        let unused = budget
            .acquire_upload(peer, 32 * 1024, &control, control.generation())
            .await
            .unwrap()
            .unwrap();
        drop(unused);

        // The unused admission restores enough credit to issue the same
        // request immediately instead of waiting at one byte per second.
        budget
            .acquire_upload(peer, 32 * 1024, &control, control.generation())
            .await
            .unwrap()
            .unwrap()
            .settle(32 * 1024);
    }

    #[test]
    fn partial_upload_rate_settlement_refunds_only_the_unsent_bytes() {
        const BLOCK: u64 = 32 * 1024;
        let budget = GlobalNetworkBudget::new(4, None, Some(1));
        let torrent = budget.new_transfer_torrent_key();
        budget.register_upload_torrent(torrent, None);
        let peer = rate_peer(torrent, 0);
        budget.register_transfer_peer(peer);

        let RateAdmissionAttempt::Granted(grant) =
            budget.upload_tree.try_acquire(peer, BLOCK).unwrap()
        else {
            panic!("initial burst should grant a full block");
        };
        grant.settle(BLOCK / 2);

        // A one-byte-per-second bucket begins with 64 KiB of burst credit.
        // Half the 32 KiB grant was sent; the other half must be refundable.
        let RateAdmissionAttempt::Granted(grant) =
            budget.upload_tree.try_acquire(peer, 48 * 1024).unwrap()
        else {
            panic!("partial settlement should return its unsent half");
        };
        grant.settle(48 * 1024);

        assert!(
            matches!(
                budget.upload_tree.try_acquire(peer, 1).unwrap(),
                RateAdmissionAttempt::Wait(_) | RateAdmissionAttempt::WaitForChange
            ),
            "the sent half stays charged; only the unsent half is refunded"
        );
    }
}
