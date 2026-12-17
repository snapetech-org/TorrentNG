//! Hierarchical global / torrent / peer rate scheduler (NET-107).
//!
//! The previous design copied the torrent limit into a token bucket per peer,
//! so N peers could each spend the full torrent allowance; refilling had no
//! wakeup when tokens became available again; and a limit update re-minted a
//! full burst in every connection. This scheduler replaces all of that with
//! one tree:
//!
//! * a grant succeeds **atomically** at every level (global, torrent, peer
//!   fairness) or at none, and a denial reports the next useful retry deadline
//!   from rate credit or fairness progress, so callers do not poll on a tick;
//! * credit is kept in fractional byte-nanoseconds, and a grant may drive a
//!   bucket into debt, so a rate below one block per second still progresses
//!   at exactly its configured long-run rate;
//! * changing a limit never *adds* credit: it can only clamp it, so a limit
//!   update cannot mint a fresh burst anywhere in the tree;
//! * peers under one torrent share its bucket by weighted start-time fair
//!   queueing, so one fast peer cannot starve the others;
//! * time is injected (`Nanos`), never read.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::coords::{TorrentKey, TransferPeerId};
use super::Nanos;

/// Rate-specific name retained for callers that work directly with the
/// hierarchical scheduler. The identity is shared with other transfer-core
/// services that span multiple torrent ledgers.
pub type RatePeerId = TransferPeerId;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadPacing {
    Off,
    Lone,
    Fair,
    Auto,
    Wide,
}

impl UploadPacing {
    // The default needs a shared global bucket that can pay for a full
    // group within 1/64 second. Do not take another tree lock on uncapped
    // links just to size a speculative read.
    pub(crate) fn auto_candidate(limit: Option<u64>) -> bool {
        let full = u64::from(rt_piece_picker::MAX_BLOCK_SIZE)
            * super::upload_scheduler::UPLOAD_GROUP_BLOCKS as u64;
        limit.is_some_and(|rate| (64 * full..=500 * full).contains(&rate))
    }
}

/// A fairness-blocked demand has no clock deadline; it wakes when a peer
/// makes progress, is removed, or retires its pending demand.
pub const CHANGE_ONLY_WAKE: Nanos = Nanos::MAX;

const NANOS_PER_SEC: i128 = 1_000_000_000;
/// Burst a limited bucket may accumulate: this fraction of a second of rate.
const BURST_DIVISOR: u64 = 10;
/// A bucket can always bank at least one protocol block.
const MIN_BURST_BYTES: u64 = 16 * 1024;
/// How far ahead (in bytes at weight 1) a peer may run before waiting for
/// slower peers under the same torrent.
const FAIRNESS_LAG_BYTES: u128 = 2 * 16 * 1024;
/// Virtual-time resolution: bytes scaled by this before dividing by weight.
const VTIME_SCALE: u128 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Granted,
    /// Not before `until` (monotonic nanoseconds).
    Wait {
        until: Nanos,
    },
    /// The peer is not registered.
    Unknown,
}

#[derive(Debug, Clone)]
struct Bucket {
    limit: Option<u64>,
    /// Changes only when the bucket switches between limited and unlimited.
    /// Outstanding grants can then be refunded after a rate adjustment but
    /// not into a later bucket epoch that never debited them.
    epoch: u64,
    /// Credit in bytes scaled by 1e9. May be negative (debt).
    credit: i128,
    last: Nanos,
}

impl Bucket {
    fn new(limit: Option<u64>, now: Nanos) -> Self {
        let limit = limit.filter(|limit| *limit > 0);
        let mut bucket = Self {
            limit,
            epoch: 0,
            credit: 0,
            last: now,
        };
        bucket.credit = bucket.capacity();
        bucket
    }

    fn capacity(&self) -> i128 {
        match self.limit {
            Some(limit) => {
                let burst = (limit / BURST_DIVISOR).max(MIN_BURST_BYTES);
                i128::from(burst) * NANOS_PER_SEC
            }
            None => 0,
        }
    }

    fn refill(&mut self, now: Nanos) {
        let Some(limit) = self.limit else {
            self.last = self.last.max(now);
            return;
        };
        let elapsed = now.saturating_sub(self.last);
        self.last = self.last.max(now);
        let refill = i128::from(limit).saturating_mul(i128::from(elapsed));
        self.credit = self.credit.saturating_add(refill).min(self.capacity());
    }

    /// Set a new limit. Credit is clamped, never raised, so an update cannot
    /// mint a burst; going from unlimited to limited starts from zero.
    fn set_limit(&mut self, limit: Option<u64>, now: Nanos) {
        self.refill(now);
        let limit = limit.filter(|limit| *limit > 0);
        let was_limited = self.limit.is_some();
        if was_limited != limit.is_some() {
            self.epoch = self
                .epoch
                .checked_add(1)
                .expect("rate bucket epoch space exhausted");
        }
        self.limit = limit;
        self.credit = if was_limited {
            self.credit.min(self.capacity())
        } else {
            0
        };
        self.last = self.last.max(now);
    }

    fn ready(&self) -> bool {
        self.limit.is_none() || self.credit >= 0
    }

    /// Instant at which credit returns to zero.
    fn ready_at(&self, now: Nanos) -> Nanos {
        self.funded_at(0, now)
    }

    /// Caller has just refilled at `now`. Include existing debt and keep
    /// fractional credit, rounding only the final nanosecond deadline up.
    fn funded_at(&self, bytes: u64, now: Nanos) -> Nanos {
        let Some(limit) = self.limit else { return now };
        let deficit = (i128::from(bytes) * NANOS_PER_SEC).saturating_sub(self.credit);
        if deficit <= 0 {
            return now;
        }
        let rate = i128::from(limit);
        let nanos = deficit.saturating_add(rate - 1) / rate;
        now.saturating_add(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    fn debit(&mut self, bytes: u64) {
        if self.limit.is_some() {
            let cost = i128::from(bytes).saturating_mul(NANOS_PER_SEC);
            self.credit = self.credit.saturating_sub(cost);
        }
    }

    fn credit_back(&mut self, bytes: u64) {
        if self.limit.is_some() {
            let refund = i128::from(bytes).saturating_mul(NANOS_PER_SEC);
            self.credit = self.credit.saturating_add(refund).min(self.capacity());
        }
    }
}

struct TorrentNode {
    bucket: Bucket,
    // Start tag of the most advanced grant. Idle connections can retain a
    // small scheduling lead, but cannot bank the entire time they sat out.
    service_start: u128,
    /// Active peer progress, ordered so new peers start near the fair floor.
    peers: BTreeSet<(u128, RatePeerId)>,
    /// Waiting peers ordered by progress then retry deadline.
    waiting: BTreeSet<(u128, Nanos, RatePeerId)>,
    /// Number of registered peers with at least one event-only waiter.
    change_waiters: usize,
}

struct PeerNode {
    torrent: TorrentKey,
    weight: u64,
    /// Virtual finish time of the last grant (start-time fair queueing).
    vfinish: u128,
    /// Granted bytes that may still be refunded if the payload is not used.
    refundable_bytes: u64,
    /// Limit levels debited by each unsettled grant, keyed by grant identity.
    outstanding_grants: BTreeMap<u64, OutstandingGrant>,
    /// Aggregate fairness-index state across the legacy, synchronous and
    /// independently-owned asynchronous demand lifetimes below.
    waiting: bool,
    wake_at: Nanos,
    change_waiting: bool,
    /// Pending demand registered through the pure-core compatibility API.
    legacy_wake_at: Option<Nanos>,
    /// One serialized pending demand for synchronous actor refill paths.
    sync_wake_at: Option<Nanos>,
    /// Pending asynchronous admissions, each removed by its own owner.
    demand_wake_at: BTreeMap<u64, Nanos>,
}

#[derive(Clone, Copy)]
enum WaitOwner {
    Legacy,
    Sync,
    Demand(u64),
    /// A one-shot attempt that must not create or retire a persistent waiter.
    Probe,
}

#[derive(Clone, Copy)]
struct OutstandingGrant {
    bytes: u64,
    fairness_cost: u128,
    global_epoch: Option<u64>,
    torrent_epoch: Option<u64>,
}

impl OutstandingGrant {
    fn fairness_cost_for(&self, bytes: u64) -> u128 {
        if bytes >= self.bytes {
            self.fairness_cost
        } else {
            self.fairness_cost.saturating_mul(u128::from(bytes)) / u128::from(self.bytes)
        }
    }
}

pub struct RateTree {
    global: Bucket,
    torrents: HashMap<TorrentKey, TorrentNode>,
    peers: HashMap<RatePeerId, PeerNode>,
    /// Earliest waiting retry is always the first entry.
    wake_queue: BTreeSet<(Nanos, RatePeerId)>,
    next_grant_id: u64,
    single_wide_turn: bool,
}

impl RateTree {
    pub fn new(global_limit: Option<u64>, now: Nanos) -> Self {
        Self {
            global: Bucket::new(global_limit, now),
            torrents: HashMap::new(),
            peers: HashMap::new(),
            wake_queue: BTreeSet::new(),
            next_grant_id: 1,
            single_wide_turn: false,
        }
    }

    /// An optional cap on concurrent expansion in automatic upload pacing.
    /// The grant ledger remains the only owner of scheduling state.
    pub(crate) fn with_single_wide_turn(mut self, enabled: bool) -> Self {
        self.single_wide_turn = enabled;
        self
    }

    /// Update the process-wide limit without minting credit.
    ///
    /// Existing wait deadlines reflect the last grant attempt. The live
    /// adapter must promptly reconsider parked requests after a limit change,
    /// since a higher limit can make them eligible before those deadlines.
    pub fn set_global_limit(&mut self, limit: Option<u64>, now: Nanos) {
        self.global.set_limit(limit, now);
    }

    pub fn add_torrent(&mut self, key: TorrentKey, limit: Option<u64>, now: Nanos) {
        if let Some(node) = self.torrents.get_mut(&key) {
            node.bucket.set_limit(limit, now);
        } else {
            let bucket = Bucket::new(limit, now);
            // Preserve peers registered before the torrent node was created.
            let peers = self
                .peers
                .iter()
                .filter(|(_, peer)| peer.torrent == key)
                .map(|(peer_id, peer)| (peer.vfinish, *peer_id))
                .collect();
            let waiting = self
                .peers
                .iter()
                .filter(|(_, peer)| peer.torrent == key && peer.waiting)
                .map(|(peer_id, peer)| (peer.vfinish, peer.wake_at, *peer_id))
                .collect();
            let change_waiters = self
                .peers
                .values()
                .filter(|peer| peer.torrent == key && peer.change_waiting)
                .count();
            self.torrents.insert(
                key,
                TorrentNode {
                    bucket,
                    service_start: 0,
                    peers,
                    waiting,
                    change_waiters,
                },
            );
        }
    }

    /// Update one torrent limit without minting credit. The live adapter must
    /// promptly reconsider that torrent's parked requests after a limit
    /// change because their previous deadlines may now be late.
    pub fn set_torrent_limit(&mut self, key: TorrentKey, limit: Option<u64>, now: Nanos) {
        if let Some(node) = self.torrents.get_mut(&key) {
            node.bucket.set_limit(limit, now);
        }
    }

    /// Remove a torrent and all its peer registrations after the caller has
    /// settled transferred payload. Any unsettled grants are returned to the
    /// process bucket so task teardown cannot strand global credit.
    pub fn remove_torrent(&mut self, key: TorrentKey) {
        let peer_ids: Vec<RatePeerId> = self
            .torrents
            .remove(&key)
            .map(|torrent| {
                torrent
                    .peers
                    .into_iter()
                    .map(|(_, peer_id)| peer_id)
                    .collect()
            })
            .unwrap_or_else(|| {
                self.peers
                    .iter()
                    .filter(|(_, peer)| peer.torrent == key)
                    .map(|(peer_id, _)| *peer_id)
                    .collect()
            });
        for peer_id in peer_ids {
            if let Some(peer) = self.peers.remove(&peer_id) {
                if peer.waiting {
                    self.wake_queue.remove(&(peer.wake_at, peer_id));
                }
                let refundable_global = peer
                    .outstanding_grants
                    .values()
                    .filter(|grant| {
                        grant.global_epoch == Some(self.global.epoch) && self.global.limit.is_some()
                    })
                    .fold(0u64, |total, grant| total.saturating_add(grant.bytes));
                self.global.credit_back(refundable_global);
            }
        }
    }

    /// Register a peer with a fairness weight (at least 1), or update the
    /// weight of an existing registration without discarding its progress or
    /// unsettled grants. A newcomer starts at the torrent's current virtual
    /// time, not zero, so it neither starves nor is starved by existing peers.
    pub fn add_peer(&mut self, peer_id: RatePeerId, weight: u64) {
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.weight = weight.max(1);
            return;
        }
        let floor = self.virtual_floor(peer_id.torrent).unwrap_or(0);
        self.peers.insert(
            peer_id,
            PeerNode {
                torrent: peer_id.torrent,
                weight: weight.max(1),
                vfinish: floor,
                refundable_bytes: 0,
                outstanding_grants: BTreeMap::new(),
                waiting: false,
                wake_at: 0,
                change_waiting: false,
                legacy_wake_at: None,
                sync_wake_at: None,
                demand_wake_at: BTreeMap::new(),
            },
        );
        if let Some(node) = self.torrents.get_mut(&peer_id.torrent) {
            node.peers.insert((floor, peer_id));
        }
    }

    /// Remove a registration after settling transferred payload. Any
    /// unsettled grants are returned to both applicable buckets.
    pub fn remove_peer(&mut self, peer_id: RatePeerId) {
        let Some(peer) = self.peers.remove(&peer_id) else {
            return;
        };
        let refundable_global = peer
            .outstanding_grants
            .values()
            .filter(|grant| {
                grant.global_epoch == Some(self.global.epoch) && self.global.limit.is_some()
            })
            .fold(0u64, |total, grant| total.saturating_add(grant.bytes));
        let torrent_epoch = self
            .torrents
            .get(&peer.torrent)
            .filter(|torrent| torrent.bucket.limit.is_some())
            .map(|torrent| torrent.bucket.epoch);
        let refundable_torrent = peer
            .outstanding_grants
            .values()
            .filter(|grant| grant.torrent_epoch == torrent_epoch && torrent_epoch.is_some())
            .fold(0u64, |total, grant| total.saturating_add(grant.bytes));
        self.global.credit_back(refundable_global);
        if let Some(torrent) = self.torrents.get_mut(&peer.torrent) {
            torrent.bucket.credit_back(refundable_torrent);
            torrent.peers.remove(&(peer.vfinish, peer_id));
            if peer.waiting {
                if peer.change_waiting {
                    torrent.change_waiters = torrent.change_waiters.saturating_sub(1);
                }
                torrent
                    .waiting
                    .remove(&(peer.vfinish, peer.wake_at, peer_id));
                self.wake_queue.remove(&(peer.wake_at, peer_id));
            }
        }
    }

    /// Smallest virtual finish time among waiting peers of `torrent`.
    fn virtual_floor(&self, torrent: TorrentKey) -> Option<u128> {
        let node = self.torrents.get(&torrent)?;
        node.waiting
            .first()
            .map(|(vfinish, _, _)| *vfinish)
            .or_else(|| node.peers.first().map(|(vfinish, _)| *vfinish))
    }

    fn refresh_waiting_index(&mut self, peer_id: RatePeerId) {
        let Some(peer) = self.peers.get(&peer_id) else {
            return;
        };
        let torrent_key = peer.torrent;
        let vfinish = peer.vfinish;
        let was_waiting = peer.waiting;
        let old_wake_at = peer.wake_at;
        let was_change_waiting = peer.change_waiting;
        let mut next_wake_at = peer.legacy_wake_at;
        for wake_at in peer
            .sync_wake_at
            .into_iter()
            .chain(peer.demand_wake_at.values().copied())
        {
            next_wake_at = Some(next_wake_at.map_or(wake_at, |current| current.min(wake_at)));
        }
        let is_waiting = next_wake_at.is_some();
        let wake_at = next_wake_at.unwrap_or(0);
        let is_change_waiting = peer.legacy_wake_at == Some(CHANGE_ONLY_WAKE)
            || peer.sync_wake_at == Some(CHANGE_ONLY_WAKE)
            || peer
                .demand_wake_at
                .values()
                .any(|wake_at| *wake_at == CHANGE_ONLY_WAKE);

        // Sibling demands can move or retire without changing the
        // earliest wake or the presence of an event-only waiter. These
        // are the only demand fields indexed outside this peer.
        if was_waiting == is_waiting
            && old_wake_at == wake_at
            && was_change_waiting == is_change_waiting
        {
            return;
        }
        if was_waiting {
            if let Some(torrent) = self.torrents.get_mut(&torrent_key) {
                if was_change_waiting {
                    torrent.change_waiters = torrent.change_waiters.saturating_sub(1);
                }
                torrent.waiting.remove(&(vfinish, old_wake_at, peer_id));
            }
            self.wake_queue.remove(&(old_wake_at, peer_id));
        }
        if is_waiting {
            if let Some(torrent) = self.torrents.get_mut(&torrent_key) {
                if is_change_waiting {
                    torrent.change_waiters = torrent.change_waiters.saturating_add(1);
                }
                torrent.waiting.insert((vfinish, wake_at, peer_id));
            }
            self.wake_queue.insert((wake_at, peer_id));
        }
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.waiting = is_waiting;
            peer.wake_at = wake_at;
            peer.change_waiting = is_change_waiting;
        }
    }

    fn set_waiting_for(&mut self, peer_id: RatePeerId, owner: WaitOwner, wake_at: Nanos) {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return;
        };
        let old = match owner {
            WaitOwner::Legacy => peer.legacy_wake_at.replace(wake_at),
            WaitOwner::Sync => peer.sync_wake_at.replace(wake_at),
            WaitOwner::Demand(id) => peer.demand_wake_at.insert(id, wake_at),
            WaitOwner::Probe => return,
        };
        // A retry can still be behind the same sender. Preserve both
        // ordered indexes when the owner's deadline has not changed.
        if old != Some(wake_at) {
            self.refresh_waiting_index(peer_id);
        }
    }

    fn clear_waiting_for(&mut self, peer_id: RatePeerId, owner: WaitOwner) -> bool {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return false;
        };
        let removed = match owner {
            WaitOwner::Legacy => peer.legacy_wake_at.take().is_some(),
            WaitOwner::Sync => peer.sync_wake_at.take().is_some(),
            WaitOwner::Demand(demand_id) => peer.demand_wake_at.remove(&demand_id).is_some(),
            WaitOwner::Probe => false,
        };
        if removed {
            self.refresh_waiting_index(peer_id);
        }
        removed
    }

    /// Retire the serialized synchronous refill demand without unregistering
    /// the live peer or touching any outstanding grant.
    pub fn retire_sync_demand(&mut self, peer_id: RatePeerId) -> bool {
        self.clear_waiting_for(peer_id, WaitOwner::Sync)
    }

    /// Convert a blocked probe to an owned wait under the same tree
    /// lock. No balance, peer rank or policy may change in between.
    pub(crate) fn park_demand(&mut self, peer: RatePeerId, id: u64, until: Nanos) {
        self.set_waiting_for(peer, WaitOwner::Demand(id), until);
    }

    /// Retire one asynchronous admission's demand without clearing sibling
    /// waiters owned by concurrent requests from the same peer.
    pub fn retire_demand(&mut self, peer_id: RatePeerId, demand_id: u64) -> bool {
        self.clear_waiting_for(peer_id, WaitOwner::Demand(demand_id))
    }

    /// The upload loop is the sole poller of this connection's read
    /// futures. During a blocked write none of their ungranted demands
    /// can make progress. Keep the peer, virtual time and all grants.
    pub(crate) fn pause_upload_demands(&mut self, peer_id: RatePeerId) -> bool {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return false;
        };
        if peer.demand_wake_at.is_empty() {
            return false;
        }
        peer.demand_wake_at.clear();
        self.refresh_waiting_index(peer_id);
        true
    }

    fn update_peer_vfinish(&mut self, peer_id: RatePeerId, vfinish: u128) {
        let Some(peer) = self.peers.get(&peer_id) else {
            return;
        };
        let (torrent_key, previous, waiting, wake_at) =
            (peer.torrent, peer.vfinish, peer.waiting, peer.wake_at);
        if previous == vfinish {
            return;
        }
        if let Some(torrent) = self.torrents.get_mut(&torrent_key) {
            torrent.peers.remove(&(previous, peer_id));
            torrent.peers.insert((vfinish, peer_id));
            if waiting {
                torrent.waiting.remove(&(previous, wake_at, peer_id));
                torrent.waiting.insert((vfinish, wake_at, peer_id));
            }
        }
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.vfinish = vfinish;
        }
    }

    /// Number of simultaneous seed uploads that can each receive one
    /// 128 KiB group within a 1/16 second rotation, including the optimistic
    /// slot. Sharing the global bucket across torrents invalidates this
    /// estimate. Ordinary byte admission still applies to every transfer.
    pub(crate) fn funded_seed_slots(&self, key: TorrentKey) -> Option<usize> {
        let torrent = self.torrents.get(&key)?;
        if torrent.peers.len() != self.peers.len()
            || !UploadPacing::auto_candidate(self.global.limit)
        {
            return None;
        }
        let global = self.global.limit?;
        let rate = torrent
            .bucket
            .limit
            .map_or(global, |limit| global.min(limit));
        let full = u64::from(rt_piece_picker::MAX_BLOCK_SIZE)
            * super::upload_scheduler::UPLOAD_GROUP_BLOCKS as u64;
        Some((rate / (full * 16)).min(8) as usize)
    }

    /// Keep at most one pending group per connection when a full group
    /// would take at least 2 ms to send. A shared turn costs at most 1/64 s
    /// of the cap and a rotation at most 1/16 s of payload. Count registered
    /// peers conservatively, including any that are idle. Fair ordering is
    /// per torrent, so do not coalesce a global cap across torrents.
    pub(crate) fn upload_turn_size(&self, peer: RatePeerId) -> Option<usize> {
        self.upload_turn_capacity(peer, super::upload_scheduler::UPLOAD_GROUP_BLOCKS)
    }

    fn upload_turn_capacity(&self, peer: RatePeerId, max: usize) -> Option<usize> {
        let torrent = self.torrents.get(&peer.torrent)?;
        let count = torrent.peers.len();
        if !self.peers.contains_key(&peer)
            || (self.global.limit.is_some() && count != self.peers.len())
        {
            return None;
        }
        let rate = self
            .global
            .limit
            .into_iter()
            .chain(torrent.bucket.limit)
            .min()?;
        let block = u64::from(rt_piece_picker::MAX_BLOCK_SIZE);
        if rate > 500 * block * max as u64 {
            return None;
        }
        let divisor = if count == 1 {
            32
        } else {
            64.max((count as u64).saturating_mul(16))
        };
        let blocks = (rate / divisor / block) as usize;
        (blocks >= 2).then_some(blocks.min(max))
    }

    pub(crate) fn upload_group_for(&self, peer: RatePeerId, pacing: UploadPacing) -> Option<usize> {
        match pacing {
            UploadPacing::Fair => self.upload_turn_size(peer),
            UploadPacing::Auto | UploadPacing::Wide
                if self.peers.len() > 1 && UploadPacing::auto_candidate(self.global.limit) =>
            {
                use super::upload_scheduler::{
                    MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS, UPLOAD_GROUP_BLOCKS,
                };
                // A full 16-block turn consumes one quarter of the 64-job
                // pool. Limit automatic expansion to a single small swarm.
                let cap = if pacing == UploadPacing::Wide || self.peers.len() <= 4 {
                    MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS
                } else {
                    UPLOAD_GROUP_BLOCKS
                };
                // Keep full eight-block groups when the link cannot pay for
                // sixteen within the same fairness and rotation deadlines.
                let capacity = self.upload_turn_capacity(peer, cap)?;
                // Re-evaluate at grant time as well as during planning. A
                // parked request owns no credit and cannot block expansion.
                // The capacity check limits this ordered index to one swarm
                // of at most four peers here, even after large peer churn.
                if self.single_wide_turn
                    && pacing == UploadPacing::Auto
                    && capacity >= MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS
                    && self.torrents[&peer.torrent].peers.iter().any(|(_, id)| {
                        self.peers[id].refundable_bytes
                            > UPLOAD_GROUP_BLOCKS as u64
                                * u64::from(rt_piece_picker::MAX_BLOCK_SIZE)
                    })
                {
                    return Some(UPLOAD_GROUP_BLOCKS);
                }
                (capacity >= UPLOAD_GROUP_BLOCKS)
                    .then_some(capacity / UPLOAD_GROUP_BLOCKS * UPLOAD_GROUP_BLOCKS)
            }
            _ => None,
        }
    }

    fn resume_upload(&mut self, peer: RatePeerId) {
        // A parked request already participates in the virtual queue.
        // Preserve its rank and all live reservations. A previously idle
        // sender only gets the normal bounded lead on re-entry.
        let Some(node) = self.peers.get(&peer) else {
            return;
        };
        if node.waiting || node.refundable_bytes != 0 {
            return;
        }
        let Some(torrent) = self.torrents.get(&peer.torrent) else {
            return;
        };
        let lead = FAIRNESS_LAG_BYTES * VTIME_SCALE / u128::from(node.weight);
        let floor = torrent.service_start.saturating_sub(lead);
        if node.vfinish < floor {
            self.update_peer_vfinish(peer, floor);
        }
    }

    /// Probe and retry use the same locked decision. A sleeping turn owns
    /// only a normal, revocable demand. It has neither credit nor buffers.
    pub(crate) fn try_payload_grant(
        &mut self,
        peer: RatePeerId,
        demand: Option<u64>,
        requested: u64,
        lengths: &[u32],
        now: Nanos,
        pacing: UploadPacing,
    ) -> (Grant, Option<u64>, u64) {
        let owner = demand.map_or(WaitOwner::Probe, WaitOwner::Demand);
        if lengths.is_empty() {
            let (grant, id) = self.try_grant_for(peer, requested, now, owner);
            return (grant, id, requested);
        }
        if self.peers.len() > 1 {
            self.resume_upload(peer);
        }
        let turn = self.upload_group_for(peer, pacing);
        let Some(group) = turn else {
            let bytes = self.upload_batch_bytes(peer, requested, lengths, now);
            let (grant, id) = self.try_grant_for(peer, bytes, now, owner);
            return (grant, id, bytes);
        };
        let torrent = self.torrents.get_mut(&peer.torrent).expect("checked turn");
        let finish = self.peers[&peer].vfinish;
        // Only the least-served runnable peer needs a refill timer. Break
        // ties consistently so two event-only waiters cannot wait on each
        // other. Grant, retirement and membership changes wake the next peer.
        if torrent
            .waiting
            .iter()
            .find(|(_, _, p)| *p != peer)
            .is_some_and(|&(v, _, p)| (v, p) < (finish, peer))
        {
            self.set_waiting_for(peer, owner, CHANGE_ONLY_WAKE);
            return (
                Grant::Wait {
                    until: CHANGE_ONLY_WAKE,
                },
                None,
                0,
            );
        }
        let lengths = &lengths[..group.min(lengths.len())];
        let bytes: u64 = lengths.iter().copied().map(u64::from).sum();
        // A single block retains the ordinary debt rule. Only wait for
        // whole batches known to fit the bucket, even for unusual requests.
        let bytes = if bytes > group as u64 * u64::from(rt_piece_picker::MAX_BLOCK_SIZE) {
            u64::from(lengths[0])
        } else {
            bytes
        };
        if bytes > u64::from(lengths[0]) {
            self.global.refill(now);
            torrent.bucket.refill(now);
            let until = self
                .global
                .funded_at(bytes, now)
                .max(torrent.bucket.funded_at(bytes, now));
            if until > now {
                self.set_waiting_for(peer, owner, until);
                return (Grant::Wait { until }, None, 0);
            }
        }
        let (grant, id) = self.try_grant_for(peer, bytes, now, owner);
        (grant, id, bytes)
    }

    pub(crate) fn has_upload_cap(&self, key: TorrentKey) -> bool {
        self.torrents
            .get(&key)
            .is_some_and(|torrent| self.global.limit.is_some() || torrent.bucket.limit.is_some())
    }

    pub(crate) fn lone_upload_rate(&self, peer: RatePeerId) -> Option<u64> {
        if self.peers.len() != 1 || !self.wake_queue.is_empty() || !self.peers.contains_key(&peer) {
            return None;
        }
        let local = self.torrents.get(&peer.torrent)?.bucket.limit;
        self.global.limit.into_iter().chain(local).min()
    }

    /// Optional, advisory wait for a single connection. No reservation is
    /// made here. The caller must sample the tree again before it spends.
    pub(crate) fn upload_refill_delay(
        &mut self,
        peer: RatePeerId,
        lengths: &[u32],
        now: Nanos,
    ) -> Option<Nanos> {
        if lengths.len() < 2 {
            return None;
        }
        let rate = self.lone_upload_rate(peer)?;
        // At most 1/64 s of payload. Slow caps keep single-block progress.
        let mut target = 0u64;
        for &length in lengths {
            let next = target.checked_add(u64::from(length))?;
            if next > rate / 64 {
                break;
            }
            target = next;
        }
        if target <= u64::from(lengths[0]) {
            return None;
        }
        let missing = target.saturating_sub(self.available_credit_bytes(peer, now));
        if missing == 0 {
            return None;
        }
        let delay = (u128::from(missing) * 1_000_000_000).div_ceil(u128::from(rate));
        u64::try_from(delay).ok()
    }

    /// Reserve a whole prefix under the same lock and timestamp as the debit.
    /// Only the first block may borrow from a bucket. A larger grant must be
    /// fully paid at both levels and bounded in time for late arrivals.
    pub(crate) fn upload_batch_bytes(
        &mut self,
        peer_id: RatePeerId,
        requested: u64,
        lengths: &[u32],
        now: Nanos,
    ) -> u64 {
        let Some(&first) = lengths.first() else {
            return requested;
        };
        let first = u64::from(first);
        if lengths.len() == 1 {
            return first;
        }
        let Some(torrent) = self.torrents.get(&peer_id.torrent) else {
            return first;
        };
        let global = self.global.limit;
        let local = torrent.bucket.limit;
        if global.is_none() && local.is_none() {
            return if torrent
                .waiting
                .iter()
                .any(|(_, _, other)| *other != peer_id)
            {
                first
            } else {
                requested
            };
        }
        // An existing waiter on a shared bucket takes precedence over batching.
        // An unrelated torrent cannot contend for a local-only limiter.
        if (global.is_some() && !self.wake_queue.is_empty()) || !torrent.waiting.is_empty() {
            return first;
        }
        // At most half the 100 ms burst for one peer, or 1/64 s per
        // competing grant. A newcomer never waits for speculative refill.
        let quantum = |limit: Option<u64>, shared: bool| {
            limit.map_or(u64::MAX, |rate| rate / if shared { 64 } else { 20 })
        };
        let max_bytes =
            quantum(global, self.peers.len() > 1).min(quantum(local, torrent.peers.len() > 1));
        if max_bytes <= first {
            return first;
        }
        let funded = max_bytes.min(self.available_credit_bytes(peer_id, now));
        if requested <= funded {
            return requested;
        }
        let mut bytes = first;
        for &len in &lengths[1..] {
            let next = bytes + u64::from(len);
            if next > funded {
                break;
            }
            bytes = next;
        }
        bytes
    }

    /// Try to spend `bytes` for `peer_id` at every level at once.
    pub fn try_grant(&mut self, peer_id: RatePeerId, bytes: u64, now: Nanos) -> Grant {
        self.try_grant_tracked(peer_id, bytes, now).0
    }

    /// Try to spend `bytes` and return an identity for any refundable grant.
    /// The identity preserves which buckets were debited if limits change
    /// before the caller settles or refunds the payload.
    pub fn try_grant_tracked(
        &mut self,
        peer_id: RatePeerId,
        bytes: u64,
        now: Nanos,
    ) -> (Grant, Option<u64>) {
        self.try_grant_for(peer_id, bytes, now, WaitOwner::Legacy)
    }

    /// Runtime refill attempt with one persistent, serialized demand lifetime
    /// per peer. The owner retires it when the peer is choked or has no useful
    /// request to admit.
    pub fn try_grant_sync_tracked(
        &mut self,
        peer_id: RatePeerId,
        bytes: u64,
        now: Nanos,
    ) -> (Grant, Option<u64>) {
        self.try_grant_for(peer_id, bytes, now, WaitOwner::Sync)
    }

    /// Runtime asynchronous attempt with an independently-owned demand ID.
    pub fn try_grant_demand_tracked(
        &mut self,
        peer_id: RatePeerId,
        demand_id: u64,
        bytes: u64,
        now: Nanos,
    ) -> (Grant, Option<u64>) {
        self.try_grant_for(peer_id, bytes, now, WaitOwner::Demand(demand_id))
    }

    /// One-shot runtime attempt that leaves any pre-existing waiter state
    /// untouched. Callers that receive `Wait` must register a persistent owner
    /// and retry before sleeping.
    pub(crate) fn try_grant_probe_tracked(
        &mut self,
        peer_id: RatePeerId,
        bytes: u64,
        now: Nanos,
    ) -> (Grant, Option<u64>) {
        self.try_grant_for(peer_id, bytes, now, WaitOwner::Probe)
    }

    fn try_grant_for(
        &mut self,
        peer_id: RatePeerId,
        bytes: u64,
        now: Nanos,
        wait_owner: WaitOwner,
    ) -> (Grant, Option<u64>) {
        let Some(peer) = self.peers.get(&peer_id) else {
            return (Grant::Unknown, None);
        };
        let torrent_key = peer_id.torrent;
        let (weight, vfinish) = (peer.weight, peer.vfinish);
        if !self.torrents.contains_key(&torrent_key) {
            return (Grant::Unknown, None);
        }
        if bytes == 0 {
            return (Grant::Granted, None);
        }

        self.global.refill(now);
        let torrent = self.torrents.get_mut(&torrent_key).expect("checked above");
        torrent.bucket.refill(now);

        // Rate eligibility at every level; the wake time is the latest of the
        // levels that are not ready, because the grant needs all of them.
        let mut wake = now;
        let mut ready = true;
        if !self.global.ready() {
            ready = false;
            wake = wake.max(self.global.ready_at(now));
        }
        if !torrent.bucket.ready() {
            ready = false;
            wake = wake.max(torrent.bucket.ready_at(now));
        }

        // Fairness: do not run far ahead of peers still waiting on this
        // torrent's bucket. The ordered index avoids scanning every live peer
        // for each grant attempt.
        if ready {
            let laggard = self.torrents.get(&torrent_key).and_then(|torrent| {
                torrent
                    .waiting
                    .iter()
                    .find(|(_, _, other)| *other != peer_id)
                    .copied()
            });
            if let Some((floor, laggard_wake, _)) = laggard {
                let lag = FAIRNESS_LAG_BYTES * VTIME_SCALE / u128::from(weight);
                if vfinish > floor.saturating_add(lag) {
                    ready = false;
                    // A live laggard with a future refill deadline gives us a
                    // real timer. Once that deadline is due, wait for demand
                    // progress or retirement instead of re-arming at now+1ns.
                    wake = if laggard_wake > now && laggard_wake != CHANGE_ONLY_WAKE {
                        wake.max(laggard_wake)
                    } else {
                        CHANGE_ONLY_WAKE
                    };
                }
            }
        }

        if !ready {
            self.set_waiting_for(peer_id, wait_owner, wake);
            return (Grant::Wait { until: wake }, None);
        }

        let global_epoch = self.global.limit.map(|_| self.global.epoch);
        let torrent_epoch = self
            .torrents
            .get(&torrent_key)
            .and_then(|torrent| torrent.bucket.limit.map(|_| torrent.bucket.epoch));
        self.clear_waiting_for(peer_id, wait_owner);
        self.global.debit(bytes);
        let torrent = self.torrents.get_mut(&torrent_key).expect("checked above");
        torrent.bucket.debit(bytes);
        torrent.service_start = torrent.service_start.max(vfinish);
        let peer = self.peers.get(&peer_id).expect("peer checked above");
        let fairness_cost = u128::from(bytes) * VTIME_SCALE / u128::from(peer.weight);
        let next_vfinish = peer.vfinish.saturating_add(fairness_cost);
        self.update_peer_vfinish(peer_id, next_vfinish);
        let grant_id = self.next_grant_id;
        self.next_grant_id = self
            .next_grant_id
            .checked_add(1)
            .expect("rate grant identity space exhausted");
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.refundable_bytes = peer.refundable_bytes.saturating_add(bytes);
            peer.outstanding_grants.insert(
                grant_id,
                OutstandingGrant {
                    bytes,
                    fairness_cost,
                    global_epoch,
                    torrent_epoch,
                },
            );
            return (Grant::Granted, Some(grant_id));
        }
        (Grant::Unknown, None)
    }

    /// Return reserved bytes that will not be used (request cancelled or
    /// rejected), up to the grants not already settled or refunded. Never
    /// raises credit past the bucket capacity. A refund can make parked
    /// requests eligible before their recorded deadlines; the live adapter
    /// must promptly reconsider them.
    pub fn refund(&mut self, peer_id: RatePeerId, bytes: u64, now: Nanos) -> u64 {
        let Some(peer) = self.peers.get(&peer_id) else {
            return 0;
        };
        let grant_ids = peer.outstanding_grants.keys().copied().collect::<Vec<_>>();
        let mut remaining = bytes;
        for grant_id in grant_ids {
            if remaining == 0 {
                break;
            }
            remaining -= self.refund_grant(peer_id, grant_id, remaining, now);
        }
        bytes - remaining
    }

    /// Refund bytes from one specific grant without restoring credit to a
    /// level that was unlimited when that grant was issued.
    pub fn refund_grant(
        &mut self,
        peer_id: RatePeerId,
        grant_id: u64,
        bytes: u64,
        now: Nanos,
    ) -> u64 {
        let Some(peer) = self.peers.get(&peer_id) else {
            return 0;
        };
        let Some(grant) = peer.outstanding_grants.get(&grant_id).copied() else {
            return 0;
        };
        let refunded = bytes.min(grant.bytes);
        if refunded == 0 {
            return 0;
        }
        let torrent_key = peer.torrent;
        let fairness_cost = grant.fairness_cost_for(refunded);
        let next_vfinish = peer.vfinish.saturating_sub(fairness_cost);
        if let Some(peer) = self.peers.get_mut(&peer_id) {
            peer.refundable_bytes -= refunded;
            if refunded == grant.bytes {
                peer.outstanding_grants.remove(&grant_id);
            } else if let Some(grant) = peer.outstanding_grants.get_mut(&grant_id) {
                grant.bytes -= refunded;
                grant.fairness_cost = grant.fairness_cost.saturating_sub(fairness_cost);
            }
        }
        self.global.refill(now);
        if grant.global_epoch == Some(self.global.epoch) {
            self.global.credit_back(refunded);
        }
        if let Some(torrent) = self.torrents.get_mut(&torrent_key) {
            torrent.bucket.refill(now);
            if grant.torrent_epoch == Some(torrent.bucket.epoch) {
                torrent.bucket.credit_back(refunded);
            }
        }
        self.update_peer_vfinish(peer_id, next_vfinish);
        refunded
    }

    /// Mark bytes from one grant as payload sent. The grant identity keeps
    /// settlement paired with its own future refund.
    pub fn settle_grant(&mut self, peer_id: RatePeerId, grant_id: u64, bytes: u64) -> u64 {
        let Some(peer) = self.peers.get_mut(&peer_id) else {
            return 0;
        };
        let Some(grant) = peer.outstanding_grants.get(&grant_id).copied() else {
            return 0;
        };
        let settled = bytes.min(grant.bytes);
        let fairness_cost = grant.fairness_cost_for(settled);
        peer.refundable_bytes -= settled;
        if settled == grant.bytes {
            peer.outstanding_grants.remove(&grant_id);
        } else if let Some(grant) = peer.outstanding_grants.get_mut(&grant_id) {
            grant.bytes -= settled;
            grant.fairness_cost = grant.fairness_cost.saturating_sub(fairness_cost);
        }
        settled
    }

    /// Mark granted bytes as actually used so a later cancellation cannot
    /// refund service already spent on transferred payload.
    pub fn settle(&mut self, peer_id: RatePeerId, bytes: u64) -> u64 {
        let Some(peer) = self.peers.get(&peer_id) else {
            return 0;
        };
        let grant_ids = peer.outstanding_grants.keys().copied().collect::<Vec<_>>();
        let mut remaining = bytes;
        for grant_id in grant_ids {
            if remaining == 0 {
                break;
            }
            remaining -= self.settle_grant(peer_id, grant_id, remaining);
        }
        bytes - remaining
    }

    /// Whole-byte credit at the process and peer's torrent levels. This is an
    /// advisory value for request-window sizing; payload admission still
    /// reserves both levels atomically.
    pub fn available_credit_bytes(&mut self, peer_id: RatePeerId, now: Nanos) -> u64 {
        let Some(torrent_key) = self.peers.get(&peer_id).map(|peer| peer.torrent) else {
            return 0;
        };
        self.global.refill(now);
        let global_credit = bucket_available_bytes(&self.global);
        let Some(torrent) = self.torrents.get_mut(&torrent_key) else {
            return 0;
        };
        torrent.bucket.refill(now);
        global_credit.min(bucket_available_bytes(&torrent.bucket))
    }

    /// Earliest retry deadline among waiting peers, for a single timer;
    /// `None` when nobody is waiting.
    pub fn next_wake(&self) -> Option<Nanos> {
        self.wake_queue
            .iter()
            .find_map(|(wake_at, _)| (*wake_at != CHANGE_ONLY_WAKE).then_some(*wake_at))
    }

    /// Removal refunds outstanding admissions, including turns that have
    /// been scheduled but whose peer task has not resumed yet.
    pub(crate) fn has_grant(&self, peer: RatePeerId, grant_id: u64) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|p| p.outstanding_grants.contains_key(&grant_id))
    }

    /// Only one peer can lead an automatic turn. When all remaining
    /// requests are parked on that ordering, the first entry is also the
    /// winner of the (virtual finish, peer ID) comparison in admission.
    /// Retain the ordinary broadcast for timers and mixed ownership.
    pub(crate) fn next_parked_turn(&self, peer: RatePeerId) -> Option<(u64, usize)> {
        if self.peers.len() > 4 {
            return None;
        }
        let group = self.upload_group_for(peer, UploadPacing::Auto)?;
        let node = self.torrents.get(&peer.torrent)?;
        if node.change_waiters != node.waiting.len() {
            return None;
        }
        let mut first = None;
        for &(_, wake_at, id) in &node.waiting {
            let entry = self.peers.get(&id)?;
            if wake_at != CHANGE_ONLY_WAKE
                || entry.demand_wake_at.len() != 1
                || entry.sync_wake_at.is_some()
                || entry.legacy_wake_at.is_some()
            {
                return None;
            }
            if first.is_none() {
                first = entry.demand_wake_at.keys().next().copied();
            }
        }
        first.map(|id| (id, group))
    }

    /// Earliest funding time for another complete automatic turn. Both
    /// buckets were just refilled and debited by the preceding grant. The
    /// deadline is only a hint. It never reserves bytes or changes rank.
    pub(crate) fn next_turn_funded_at(&self, torrent: TorrentKey, group: usize) -> Nanos {
        let local = &self.torrents[&torrent].bucket;
        let bytes = group as u64 * u64::from(rt_piece_picker::MAX_BLOCK_SIZE);
        self.global
            .funded_at(bytes, self.global.last)
            .max(local.funded_at(bytes, local.last))
    }

    /// Called only for an unambiguous automatic handoff. If the next
    /// group needs a timer anyway, up to three parked peers can share the
    /// refill. Keep immediately funded work immediate. No credit, ordering
    /// or per-peer group size changes, even when a peer leaves early.
    pub(crate) fn next_round_funded_at(&self, torrent: TorrentKey, group: usize) -> Nanos {
        let node = &self.torrents[&torrent];
        let single = self.next_turn_funded_at(torrent, group);
        let turns = node.change_waiters.min(3);
        if turns < 2 || single <= self.global.last.max(node.bucket.last) {
            return single;
        }
        // Each automatic turn fits in 1/64 second of both rates, within
        // the buckets' 100 ms capacity. Bound added delay independently.
        self.next_turn_funded_at(torrent, group * turns)
            .min(single.saturating_add(31_250_000))
    }

    /// If several peers are parked behind an unfunded turn, let the more
    /// restrictive bucket accumulate up to 1/16 s of payload before waking
    /// one successor. Leave headroom inside the 100 ms burst ceiling for
    /// timer jitter. Only a hint: the next owner still competes for and
    /// pays for its own prefix. No periodic timer and no advance grants.
    pub(crate) fn next_pulse_funded_at(&self, torrent: TorrentKey, group: usize) -> Nanos {
        if self.torrents[&torrent].change_waiters < 2 {
            return self.next_turn_funded_at(torrent, group);
        }
        self.next_cycle_funded_at(torrent, group)
    }

    /// Share the same refill horizon with the peer that runs out of credit
    /// directly, even when it is the first one to register a timed demand.
    pub(crate) fn next_cycle_funded_at(&self, torrent: TorrentKey, group: usize) -> Nanos {
        let node = &self.torrents[&torrent];
        let single = self.next_turn_funded_at(torrent, group);
        if single <= self.global.last.max(node.bucket.last) {
            return single;
        }
        let Some(rate) = self.global.limit.into_iter().chain(node.bucket.limit).min() else {
            return single;
        };
        let target = rate / 16;
        self.global
            .funded_at(target, self.global.last)
            .max(node.bucket.funded_at(target, node.bucket.last))
            .clamp(single, single.saturating_add(62_500_000))
    }

    /// Only change the time of an existing wait. A full group still
    /// competes for a fresh admission after its sleep or an interruption.
    pub(crate) fn cycle_wait(
        &mut self,
        peer: RatePeerId,
        owner: Option<u64>,
        lengths: &[u32],
        grant: Grant,
    ) -> Grant {
        use super::upload_scheduler::{MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS, UPLOAD_GROUP_BLOCKS};
        let Grant::Wait { until } = grant else {
            return grant;
        };
        if until == CHANGE_ONLY_WAKE
            || !(2..=4).contains(&self.peers.len())
            || !matches!(
                lengths.len(),
                UPLOAD_GROUP_BLOCKS | MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS
            )
            || !lengths
                .iter()
                .all(|&len| len == rt_piece_picker::MAX_BLOCK_SIZE)
            || self
                .upload_group_for(peer, UploadPacing::Auto)
                .is_none_or(|n| n < lengths.len())
        {
            return grant;
        }
        let deadline = self.next_cycle_funded_at(peer.torrent, lengths.len());
        if deadline <= until {
            return grant;
        }
        if let Some(id) = owner {
            self.park_demand(peer, id, deadline);
        }
        Grant::Wait { until: deadline }
    }

    /// Whether progress in `torrent` should notify parked fairness waiters.
    pub fn has_change_waiters(&self, torrent: TorrentKey) -> bool {
        self.torrents
            .get(&torrent)
            .is_some_and(|node| node.change_waiters > 0)
    }

    /// Return at most `limit` peers whose deadlines are due. The entries stay
    /// indexed until `try_grant` updates their wait state, so a caller can
    /// safely batch wake notifications without losing a peer if delivery is
    /// delayed.
    pub fn due_peers(&self, now: Nanos, limit: usize) -> Vec<RatePeerId> {
        self.wake_queue
            .iter()
            .take_while(|(wake_at, _)| *wake_at <= now)
            .take(limit)
            .map(|(_, peer_id)| *peer_id)
            .collect()
    }

    /// Return a bounded batch of all parked peers, ordered by retry deadline.
    /// A live adapter uses this after a limit change or refund, which can make
    /// a peer eligible before its old deadline. Entries remain indexed until
    /// `try_grant` reconciles each wait.
    pub fn waiting_peers(&self, limit: usize) -> Vec<RatePeerId> {
        self.wake_queue
            .iter()
            .take(limit)
            .map(|(_, peer_id)| *peer_id)
            .collect()
    }
}

fn bucket_available_bytes(bucket: &Bucket) -> u64 {
    match bucket.limit {
        None => u64::MAX,
        Some(_) => u64::try_from(bucket.credit.max(0) / NANOS_PER_SEC).unwrap_or(u64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: Nanos = 1_000_000_000;
    const BLOCK: u64 = 16 * 1024;

    fn conn(slot: u32) -> super::super::coords::ConnectionId {
        super::super::coords::ConnectionId {
            slot,
            generation: 1,
        }
    }

    fn peer(torrent: u64, slot: u32) -> RatePeerId {
        RatePeerId::new(TorrentKey(torrent), conn(slot))
    }

    #[test]
    fn a_preconnected_idle_peer_cannot_bank_a_long_catch_up_turn() {
        let active = peer(1, 0);
        let idle = peer(1, 1);
        let lens = [BLOCK as u32; 8];
        for policy in [UploadPacing::Auto, UploadPacing::Fair, UploadPacing::Off] {
            let mut tree = RateTree::new(None, 0);
            tree.add_torrent(active.torrent, None, 0);
            tree.add_peer(active, 1);
            tree.add_peer(idle, 1);
            tree.set_global_limit(Some(8 << 20), 0);
            let mut sent = [0_u64; 2];
            // Only one connection asks for data for a full second. Then
            // both stay backlogged and receive the same refill each tick.
            let ticks = if policy == UploadPacing::Off { 512 } else { 64 };
            for step in 1..=ticks * 2 {
                let now = step * SEC / ticks;
                for p in [active, idle] {
                    if p == idle && step <= ticks {
                        continue;
                    }
                    let (grant, id, bytes) = tree.try_payload_grant(
                        p,
                        Some(u64::from(p.connection.slot)),
                        BLOCK * 8,
                        &lens,
                        now,
                        policy,
                    );
                    if grant == Grant::Granted {
                        tree.settle_grant(p, id.unwrap(), bytes);
                        if step > ticks {
                            sent[p.connection.slot as usize] += bytes;
                        }
                    }
                }
                if step == ticks + ticks / 8 {
                    assert!(sent.iter().all(|&n| n > 0));
                }
            }
            assert!(sent[0].abs_diff(sent[1]) <= 3 * 8 * BLOCK);
        }
    }

    #[test]
    fn reentry_never_retags_a_parked_demand_or_an_unsettled_grant() {
        let mut tree = RateTree::new(None, 0);
        let p = peer(1, 1);
        let q = peer(1, 2);
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        tree.add_peer(q, 1);
        let (_, id) = tree.try_grant_tracked(p, BLOCK, 0);
        let tag = tree.peers[&p].vfinish;
        for _ in 0..32 {
            assert_eq!(tree.try_grant(q, BLOCK, 0), Grant::Granted);
        }
        tree.resume_upload(p);
        assert_eq!(tree.peers[&p].vfinish, tag);
        tree.refund_grant(p, id.unwrap(), BLOCK, 0);
        assert_eq!(tree.peers[&p].vfinish, 0);
        tree.set_waiting_for(p, WaitOwner::Demand(4), 12);
        tree.resume_upload(p);
        assert_eq!(tree.peers[&p].vfinish, 0);
        tree.retire_demand(p, 4);
        tree.resume_upload(p);
        assert_eq!(tree.peers[&p].vfinish, 29 * u128::from(BLOCK) * VTIME_SCALE);
    }

    #[test]
    fn retry_and_sibling_changes_preserve_indexes_until_the_last_owner_leaves() {
        let mut tree = RateTree::new(Some(16 << 20), 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        for _ in 0..3 {
            tree.set_waiting_for(p, WaitOwner::Demand(1), 42);
            tree.set_waiting_for(p, WaitOwner::Demand(2), 42);
            tree.set_waiting_for(p, WaitOwner::Demand(3), CHANGE_ONLY_WAKE);
            tree.set_waiting_for(p, WaitOwner::Sync, CHANGE_ONLY_WAKE);
            assert_eq!(tree.due_peers(42, 4), vec![p]);
            assert_eq!(tree.torrents[&p.torrent].change_waiters, 1);
        }
        assert!(tree.retire_demand(p, 1));
        assert!(tree.retire_sync_demand(p));
        assert_eq!(tree.due_peers(42, 4), vec![p]);
        assert!(tree.has_change_waiters(p.torrent));
        assert!(tree.retire_demand(p, 2));
        assert!(tree.due_peers(42, 4).is_empty());
        assert_eq!(tree.waiting_peers(4), vec![p]);
        assert!(tree.retire_demand(p, 3));
        assert!(tree.waiting_peers(4).is_empty());
        assert!(!tree.has_change_waiters(p.torrent));
    }

    #[test]
    fn single_wide_turn_rechecks_planned_groups_without_serializing_small_reads() {
        let peers = [peer(1, 0), peer(1, 1), peer(1, 2), peer(1, 3)];
        let lengths = [BLOCK as u32; 16];
        for enabled in [false, true] {
            let mut tree = RateTree::new(Some(16 << 20), 0).with_single_wide_turn(enabled);
            tree.add_torrent(peers[0].torrent, Some(16 << 20), 0);
            for p in peers {
                tree.add_peer(p, 1);
            }
            // All four plans see room before anyone has been funded.
            for p in peers {
                assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(16));
            }
            let mut grants = Vec::new();
            for (slot, p) in peers.into_iter().enumerate() {
                let (grant, id, bytes) =
                    tree.try_payload_grant(p, None, 16 * BLOCK, &lengths, SEC, UploadPacing::Auto);
                assert_eq!(grant, Grant::Granted);
                assert_eq!(
                    bytes,
                    if enabled && slot > 0 {
                        8 * BLOCK
                    } else {
                        16 * BLOCK
                    }
                );
                grants.push((p, id.unwrap(), bytes));
            }
            let total = grants.iter().map(|g| g.2).sum::<u64>();
            assert_eq!(total, if enabled { 40 * BLOCK } else { 64 * BLOCK });
            assert_eq!(
                tree.upload_group_for(peers[0], UploadPacing::Wide),
                Some(16)
            );
            for (p, id, bytes) in grants {
                assert_eq!(tree.settle_grant(p, id, bytes), bytes);
            }
            assert_eq!(
                tree.upload_group_for(peers[3], UploadPacing::Auto),
                Some(16)
            );
        }
    }

    #[test]
    fn single_wide_turn_follows_live_credit_through_refund_disconnect_and_rate_change() {
        let mut tree = RateTree::new(None, 0).with_single_wide_turn(true);
        tree.set_global_limit(Some(16 << 20), 0);
        let (a, b, c) = (peer(1, 0), peer(1, 1), peer(1, 2));
        tree.add_torrent(a.torrent, None, 0);
        for p in [a, b, c] {
            tree.add_peer(p, 1);
        }
        let lengths = [BLOCK as u32; 16];
        let (grant, _, _) =
            tree.try_payload_grant(a, None, 16 * BLOCK, &lengths, 0, UploadPacing::Auto);
        assert!(matches!(grant, Grant::Wait { .. }));
        assert_eq!(tree.upload_group_for(b, UploadPacing::Auto), Some(16));
        let (grant, id, bytes) =
            tree.try_payload_grant(a, None, 16 * BLOCK, &lengths, SEC, UploadPacing::Auto);
        assert_eq!(grant, Grant::Granted);
        assert_eq!(tree.upload_group_for(b, UploadPacing::Auto), Some(8));
        let id = id.unwrap();
        assert_eq!(tree.settle_grant(a, id, 4 * BLOCK), 4 * BLOCK);
        assert_eq!(tree.upload_group_for(b, UploadPacing::Auto), Some(8));
        assert_eq!(tree.refund_grant(a, id, bytes, SEC), 12 * BLOCK);
        assert_eq!(tree.upload_group_for(b, UploadPacing::Auto), Some(16));
        let (grant, _, _) =
            tree.try_payload_grant(b, None, 16 * BLOCK, &lengths, SEC, UploadPacing::Auto);
        assert_eq!(grant, Grant::Granted);
        assert_eq!(tree.upload_group_for(c, UploadPacing::Auto), Some(8));
        tree.remove_peer(b);
        assert_eq!(tree.upload_group_for(c, UploadPacing::Auto), Some(16));
        tree.set_global_limit(Some(8 << 20), SEC);
        assert_eq!(tree.upload_group_for(c, UploadPacing::Auto), Some(8));
        tree.set_global_limit(None, SEC);
        assert_eq!(tree.upload_group_for(c, UploadPacing::Auto), None);
    }

    #[test]
    fn next_turn_hint_uses_both_debited_buckets_and_never_grants_credit() {
        for (global, local) in [(16, 32), (32, 16)] {
            let mut tree = RateTree::new(None, 0);
            let p = peer(1, 0);
            tree.add_torrent(p.torrent, None, 0);
            tree.add_peer(p, 1);
            tree.add_peer(peer(1, 1), 1);
            tree.set_global_limit(Some(global << 20), 0);
            tree.set_torrent_limit(p.torrent, Some(local << 20), 0);
            let group = [16384; 16];
            let (grant, _, _) =
                tree.try_payload_grant(p, None, 1 << 18, &group, 15_625_000, UploadPacing::Auto);
            assert_eq!(grant, Grant::Granted);
            let before = (tree.global.credit, tree.torrents[&p.torrent].bucket.credit);
            assert_eq!(tree.next_turn_funded_at(p.torrent, 16), 31_250_000);
            assert_eq!(tree.next_turn_funded_at(p.torrent, 8), 23_437_500);
            assert_eq!(
                before,
                (tree.global.credit, tree.torrents[&p.torrent].bucket.credit)
            );
            assert!(tree.next_wake().is_none());
        }
    }

    #[test]
    fn round_hint_only_delays_unfunded_work_and_stays_inside_both_buckets() {
        for (global, local) in [(16, 32), (32, 16)] {
            let mut tree = RateTree::new(None, 0);
            let p = peer(1, 0);
            tree.add_torrent(p.torrent, None, 0);
            tree.set_global_limit(Some(global << 20), 0);
            tree.set_torrent_limit(p.torrent, Some(local << 20), 0);
            tree.add_peer(p, 1);
            for n in 1..=3 {
                let q = peer(1, n as u32);
                tree.add_peer(q, 1);
                tree.set_waiting_for(q, WaitOwner::Demand(n), CHANGE_ONLY_WAKE);
                assert_eq!(tree.next_round_funded_at(p.torrent, 16), n * 15_625_000);
            }
            assert_eq!(tree.global.credit, 0);
            assert_eq!(tree.torrents[&p.torrent].bucket.credit, 0);
            tree.global.refill(15_625_000);
            tree.torrents
                .get_mut(&p.torrent)
                .unwrap()
                .bucket
                .refill(15_625_000);
            assert_eq!(tree.next_round_funded_at(p.torrent, 16), 15_625_000);
        }
    }

    #[test]
    fn cycle_keeps_exact_demand_deadlines_and_never_delays_short_or_ready_work() {
        let blocks = [16384; 16];
        let p = peer(1, 0);
        let q = peer(1, 1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(p.torrent, None, 0);
        tree.set_global_limit(Some(32 << 20), 0);
        tree.set_torrent_limit(p.torrent, Some(16 << 20), 0);
        tree.add_peer(p, 1);
        let narrow = Grant::Wait { until: 7_812_500 };
        assert_eq!(tree.cycle_wait(p, None, &blocks[..8], narrow), narrow);
        tree.add_peer(q, 1);
        let cycle = Grant::Wait { until: 62_500_000 };
        let change = Grant::Wait {
            until: CHANGE_ONLY_WAKE,
        };
        assert_eq!(tree.cycle_wait(p, None, &blocks, change), change);
        assert_eq!(tree.cycle_wait(p, None, &blocks[..7], narrow), narrow);
        assert_eq!(tree.cycle_wait(p, None, &blocks[..9], narrow), narrow);
        let mut short = blocks;
        short[4] -= 1;
        assert_eq!(tree.cycle_wait(p, None, &short, narrow), narrow);
        assert_eq!(tree.cycle_wait(p, None, &blocks[..8], narrow), cycle);
        assert_eq!(tree.next_wake(), None);
        tree.park_demand(p, 9, 1);
        let (wait, grant, _) =
            tree.try_payload_grant(p, Some(9), 262144, &blocks, 5_000_000, UploadPacing::Auto);
        assert_eq!(wait, Grant::Wait { until: 15_625_000 });
        assert!(grant.is_none());
        assert_eq!(tree.cycle_wait(p, Some(9), &blocks, wait), cycle);
        assert_eq!(tree.next_wake(), Some(62_500_000));
        assert!(tree.due_peers(62_499_999, 1).is_empty());
        assert_eq!(tree.due_peers(62_500_000, 1), vec![p]);
        // A policy wake after the narrow group becomes funded must
        // immediately re-evaluate admission, even before the timer.
        let (ready, id, bytes) = tree.try_payload_grant(
            p,
            Some(9),
            131072,
            &blocks[..8],
            8_000_000,
            UploadPacing::Auto,
        );
        assert_eq!(
            tree.cycle_wait(p, Some(9), &blocks[..8], ready),
            Grant::Granted
        );
        assert!(id.is_some());
        assert_eq!(bytes, 131072);
        assert_eq!(tree.next_wake(), None);
        assert!(tree.waiting_peers(4).is_empty());
    }

    #[test]
    fn pulse_uses_actual_credit_and_only_coalesces_competing_unfunded_turns() {
        for (global, local) in [(16, 32), (32, 16), (16, 0)] {
            let mut tree = RateTree::new(None, 0);
            let p = peer(1, 0);
            tree.add_torrent(p.torrent, None, 0);
            tree.set_global_limit(Some(global << 20), 0);
            tree.set_torrent_limit(p.torrent, Some(local << 20), 0);
            tree.add_peer(p, 1);
            for n in 1..=2 {
                let q = peer(1, n as u32);
                tree.add_peer(q, 1);
                tree.set_waiting_for(q, WaitOwner::Demand(n), CHANGE_ONLY_WAKE);
                let due = if n == 1 { 7_812_500 } else { 62_500_000 };
                assert_eq!(tree.next_pulse_funded_at(p.torrent, 8), due);
            }
            assert_eq!(tree.global.credit, 0);
            assert_eq!(tree.torrents[&p.torrent].bucket.credit, 0);
            // Partial funding moves the absolute deadline by zero. A full
            // narrow turn stays immediate even if a wide one would wait.
            for now in [5_000_000, 7_812_500] {
                tree.global.refill(now);
                tree.torrents
                    .get_mut(&p.torrent)
                    .unwrap()
                    .bucket
                    .refill(now);
                assert_eq!(tree.next_pulse_funded_at(p.torrent, 16), 62_500_000);
            }
            assert_eq!(tree.next_pulse_funded_at(p.torrent, 8), 7_812_500);
            assert_eq!(tree.next_wake(), None);
        }
    }

    #[test]
    fn single_wake_requires_an_unambiguous_parked_turn() {
        let mut tree = RateTree::new(Some(16 << 20), 0);
        let p = peer(1, 0);
        let q = peer(1, 1);
        let r = peer(1, 2);
        tree.add_torrent(p.torrent, None, 0);
        for id in [p, q, r] {
            tree.add_peer(id, 1);
        }
        tree.set_waiting_for(r, WaitOwner::Demand(3), CHANGE_ONLY_WAKE);
        tree.set_waiting_for(q, WaitOwner::Demand(4), CHANGE_ONLY_WAKE);
        assert_eq!(tree.next_parked_turn(p), Some((4, 16)));
        tree.set_waiting_for(q, WaitOwner::Demand(5), CHANGE_ONLY_WAKE);
        assert_eq!(tree.next_parked_turn(p), None);
        tree.retire_demand(q, 5);
        tree.set_waiting_for(r, WaitOwner::Sync, CHANGE_ONLY_WAKE);
        assert_eq!(tree.next_parked_turn(p), None);
        tree.retire_sync_demand(r);
        tree.set_waiting_for(q, WaitOwner::Demand(4), 111);
        assert_eq!(tree.next_parked_turn(p), None);
        tree.retire_demand(q, 4);
        assert_eq!(tree.next_parked_turn(p), Some((3, 16)));
        tree.set_global_limit(None, 0);
        assert_eq!(tree.next_parked_turn(p), None);
    }

    #[test]
    fn auto_uses_wide_turns_only_for_a_funded_small_swarm() {
        let mut tree = RateTree::new(Some(32 << 20), 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), None);
        for slot in 1..4 {
            tree.add_peer(peer(1, slot), 1);
            assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(16));
        }
        tree.add_peer(peer(1, 4), 1);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(8));
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), Some(16));
        tree.remove_peer(peer(1, 4));
        tree.set_global_limit(Some((16 << 20) - 1), 0);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(8));
        tree.set_global_limit(Some(16 << 20), 0);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(16));
        tree.set_torrent_limit(p.torrent, Some(15 << 20), 0);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(8));
        tree.set_torrent_limit(p.torrent, None, 0);
        tree.set_global_limit(None, 0);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), None);
    }

    #[test]
    fn wide_turns_check_credit_limits_and_rotation_on_every_grant() {
        let mut tree = RateTree::new(Some(16 << 20), 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), None);
        for slot in 1..4 {
            tree.add_peer(peer(1, slot), 1);
        }
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), Some(16));
        assert_eq!(tree.upload_group_for(p, UploadPacing::Auto), Some(16));
        tree.add_peer(peer(1, 4), 1);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), Some(8));
        tree.remove_peer(peer(1, 4));
        let lengths = [BLOCK as u32; 16];
        let (grant, id, bytes) =
            tree.try_payload_grant(p, None, 16 * BLOCK, &lengths, SEC, UploadPacing::Wide);
        assert_eq!((grant, bytes), (Grant::Granted, 16 * BLOCK));
        tree.settle_grant(p, id.unwrap(), bytes);
        tree.set_torrent_limit(p.torrent, Some(8 << 20), SEC);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), Some(8));
        let (grant, id, bytes) =
            tree.try_payload_grant(p, None, 16 * BLOCK, &lengths, 2 * SEC, UploadPacing::Wide);
        assert_eq!((grant, bytes), (Grant::Granted, 8 * BLOCK));
        tree.settle_grant(p, id.unwrap(), bytes);
        tree.set_torrent_limit(p.torrent, Some(4 << 20), 2 * SEC);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), None);
        tree.set_torrent_limit(p.torrent, None, 2 * SEC);
        tree.add_torrent(TorrentKey(2), None, 2 * SEC);
        tree.add_peer(peer(2, 0), 1);
        assert_eq!(tree.upload_group_for(p, UploadPacing::Wide), None);
    }

    #[test]
    fn turn_capacity_is_bounded_by_both_limits_and_shared_scope() {
        let mut tree = RateTree::new(Some(8 << 20), 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, Some(4 << 20), 0);
        tree.add_peer(p, 1);
        assert_eq!(tree.upload_turn_size(p), Some(8));
        for slot in 1..4 {
            tree.add_peer(peer(1, slot), 1);
            assert_eq!(tree.upload_turn_size(p), Some(4));
        }
        for slot in 4..8 {
            tree.add_peer(peer(1, slot), 1);
        }
        assert_eq!(tree.upload_turn_size(p), Some(2));
        tree.add_peer(peer(1, 8), 1);
        assert_eq!(tree.upload_turn_size(p), None);
        tree.remove_peer(peer(1, 8));
        let other = peer(2, 1);
        tree.add_torrent(other.torrent, None, 0);
        tree.add_peer(other, 1);
        assert_eq!(tree.upload_turn_size(p), None);
        tree.set_global_limit(None, 0);
        assert_eq!(tree.upload_turn_size(p), Some(2));
        assert_eq!(tree.upload_turn_size(other), None);
        tree.set_torrent_limit(p.torrent, Some(128 << 20), 0);
        assert_eq!(tree.upload_turn_size(p), None);
        tree.set_torrent_limit(p.torrent, Some(100), 0);
        assert_eq!(tree.upload_turn_size(p), None);
    }

    #[test]
    fn a_turn_repays_existing_debt_and_charges_only_the_exact_wire_prefix() {
        let mut tree = RateTree::new(None, 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        tree.set_global_limit(Some(8 << 20), 0);
        tree.set_torrent_limit(p.torrent, Some(4 << 20), 0);
        assert_eq!(tree.try_grant(p, BLOCK, 0), Grant::Granted);
        let lens = [BLOCK as u32, BLOCK as u32, 31];
        let bytes = 2 * BLOCK + 31;
        let until = ((bytes + BLOCK) * SEC).div_ceil(4 << 20);
        let wait = (Grant::Wait { until }, None, 0);
        assert_eq!(
            tree.try_payload_grant(p, None, bytes, &lens, 0, UploadPacing::Fair),
            wait
        );
        assert_eq!(tree.next_wake(), None);
        assert_eq!(
            tree.try_payload_grant(p, Some(1), bytes, &lens, until - 1, UploadPacing::Fair),
            wait
        );
        assert_eq!(tree.next_wake(), Some(until));
        let (grant, id, amount) =
            tree.try_payload_grant(p, Some(1), bytes, &lens, until, UploadPacing::Fair);
        assert_eq!((grant, amount), (Grant::Granted, bytes));
        assert_eq!(tree.available_credit_bytes(p, until), 0);
        assert_eq!(tree.next_wake(), None);
        assert_eq!(tree.refund_grant(p, id.unwrap(), 31, until), 31);
        assert_eq!(tree.available_credit_bytes(p, until), 31);
    }

    #[test]
    fn shared_turns_cover_full_rotations_without_overdraft_or_starvation() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.set_global_limit(Some(4 << 20), 0);
        for slot in 0..4 {
            tree.add_peer(peer(1, slot), 1);
        }
        let lens = [BLOCK as u32; 8];
        let mut delivered = [0u64; 4];
        for step in 0..=256 {
            let now = step * (SEC / 64);
            // Reverse poll order to put the best-served connection first
            // in some rounds. The fairness ledger selects the next turn.
            for slot in (0..4).rev() {
                let p = peer(1, slot);
                let (grant, id, bytes) = tree.try_payload_grant(
                    p,
                    Some(slot as u64),
                    8 * BLOCK,
                    &lens,
                    now,
                    UploadPacing::Fair,
                );
                if grant == Grant::Granted {
                    assert_eq!(bytes, 4 * BLOCK);
                    delivered[slot as usize] += bytes;
                    tree.settle_grant(p, id.unwrap(), bytes);
                }
            }
            assert_eq!(delivered.iter().sum::<u64>(), step * 4 * BLOCK);
            assert!(delivered.iter().max().unwrap() - delivered.iter().min().unwrap() <= 4 * BLOCK);
        }
        assert_eq!(delivered, [4 << 20; 4]);
    }

    #[test]
    fn optional_refill_wait_is_bounded_and_never_reserves_speculative_bytes() {
        let mut tree = RateTree::new(None, 0);
        let p = peer(1, 0);
        let lens = [BLOCK as u32; 8];
        tree.add_torrent(p.torrent, None, 0);
        tree.add_peer(p, 1);
        assert_eq!(tree.upload_refill_delay(p, &lens, 0), None);
        tree.set_global_limit(Some(8 << 20), 0);
        tree.set_torrent_limit(p.torrent, Some(4 << 20), 0);
        assert_eq!(tree.upload_refill_delay(p, &lens[..1], 0), None);
        assert_eq!(tree.upload_refill_delay(p, &lens, 0), Some(SEC / 64));
        assert_eq!(tree.available_credit_bytes(p, 0), 0);
        assert_eq!(tree.upload_refill_delay(p, &lens, SEC / 64), None);
        assert_eq!(tree.available_credit_bytes(p, SEC / 64), BLOCK * 4);
        assert_eq!(tree.try_grant(p, BLOCK * 4, SEC / 64), Grant::Granted);
        let q = peer(1, 1);
        tree.add_peer(q, 1);
        assert_eq!(tree.upload_refill_delay(p, &lens, SEC / 64), None);
        tree.remove_peer(q);
        assert_eq!(tree.upload_refill_delay(p, &lens, SEC / 64), Some(SEC / 64));
        tree.set_global_limit(Some(1024), SEC / 64);
        assert_eq!(tree.upload_refill_delay(p, &lens, SEC / 64), None);
    }

    #[test]
    fn batch_uses_whole_wire_prefix_and_only_one_block_can_borrow() {
        let mut tree = RateTree::new(Some(16 * 1024 * 1024), 0);
        let p = peer(1, 0);
        tree.add_torrent(p.torrent, Some(800_000), 0);
        tree.add_peer(p, 1);
        let lens = [16_384, 8_192, 12_000, 9_000];
        let request = 45_576;
        assert_eq!(tree.upload_batch_bytes(p, request, &lens, 0), 36_576);
        assert_eq!(tree.try_grant(p, 60_000, 0), Grant::Granted);
        assert_eq!(tree.upload_batch_bytes(p, request, &lens, 0), BLOCK);
        assert_eq!(
            tree.upload_batch_bytes(p, request, &lens, 10_000_000),
            24_576
        );
        assert_eq!(tree.upload_batch_bytes(p, request, &lens, SEC), 36_576);
        tree.set_global_limit(Some(1), SEC);
        assert_eq!(tree.upload_batch_bytes(p, request, &lens, SEC), BLOCK);
    }

    #[test]
    fn batch_respects_cross_torrent_waiters_and_does_not_consume_refills_twice() {
        let mut tree = RateTree::new(Some(64 * 1024 * 1024), 0);
        let a = peer(1, 0);
        let b = peer(2, 0);
        for id in [a, b] {
            tree.add_torrent(id.torrent, None, 0);
            tree.add_peer(id, 1);
        }
        let lens = [BLOCK as u32; 8];
        assert_eq!(tree.upload_batch_bytes(a, 8 * BLOCK, &lens, 0), 8 * BLOCK);
        assert_eq!(tree.try_grant(a, 7 * 1024 * 1024, 0), Grant::Granted);
        assert!(matches!(tree.try_grant(b, BLOCK, 0), Grant::Wait { .. }));
        assert_eq!(tree.upload_batch_bytes(a, 8 * BLOCK, &lens, SEC), BLOCK);
        assert_eq!(tree.try_grant(b, BLOCK, SEC), Grant::Granted);
        assert_eq!(tree.upload_batch_bytes(a, 8 * BLOCK, &lens, SEC), 8 * BLOCK);
        let before = tree.available_credit_bytes(a, SEC);
        let (g, id) = tree.try_grant_tracked(a, 8 * BLOCK, SEC);
        assert_eq!(g, Grant::Granted);
        assert_eq!(tree.available_credit_bytes(a, SEC), before - 8 * BLOCK);
        let id = id.unwrap();
        assert_eq!(tree.settle_grant(a, id, BLOCK), BLOCK);
        assert_eq!(tree.refund_grant(a, id, 8 * BLOCK, SEC), 7 * BLOCK);
        assert_eq!(tree.refund_grant(a, id, 8 * BLOCK, SEC), 0);
        assert_eq!(tree.available_credit_bytes(a, SEC), before - BLOCK);
    }

    #[test]
    fn funded_batch_honors_rate_envelope_over_ten_seconds() {
        for rate in [1, 1024, 100_000, 1_048_576, 4_194_304, 32_000_000] {
            let mut tree = RateTree::new(Some(rate), 0);
            let p = peer(1, 0);
            tree.add_torrent(p.torrent, None, 0);
            tree.add_peer(p, 1);
            let mut sent = 0;
            for step in 0..10_000 {
                let now = step * SEC / 1000;
                loop {
                    let n = tree.upload_batch_bytes(p, 8 * BLOCK, &[BLOCK as u32; 8], now);
                    if n > BLOCK {
                        assert!(n <= tree.available_credit_bytes(p, now));
                    }
                    match tree.try_grant(p, n, now) {
                        Grant::Granted => sent += n,
                        Grant::Wait { .. } => break,
                        Grant::Unknown => panic!("missing peer"),
                    }
                }
                assert!(sent <= step * rate / 1000 + (rate / 10).max(BLOCK) + BLOCK);
            }
            assert!(sent + BLOCK + rate / 1000 >= 10 * rate);
        }
    }

    /// Drive one peer for `seconds`, waiting exactly as told; return bytes granted.
    fn drain(tree: &mut RateTree, peer_id: RatePeerId, start: Nanos, seconds: u64) -> u64 {
        let end = start + seconds * SEC;
        let mut now = start;
        let mut granted = 0;
        while now < end {
            match tree.try_grant(peer_id, BLOCK, now) {
                Grant::Granted => granted += BLOCK,
                Grant::Wait { until } => {
                    assert!(until > now, "a wait must move time forward");
                    now = until;
                }
                Grant::Unknown => panic!("unknown peer"),
            }
        }
        granted
    }

    #[test]
    fn long_run_rate_matches_the_limit_exactly() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        let granted = drain(&mut tree, peer(1, 1), 0, 20);
        let expected = 20_000_000u64;
        // The initial burst (100 ms of rate, at least one block) plus one
        // block of debt are the only deviations.
        assert!(
            granted.abs_diff(expected) <= 2 * 100_000 + 2 * BLOCK,
            "granted {granted} vs {expected}"
        );
    }

    #[test]
    fn a_rate_below_one_block_per_second_still_progresses() {
        // F11: 1 KiB/s with 16 KiB blocks. The old bucket could not hold a
        // block and waited forever for tokens that could never accumulate.
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1024), 0);
        tree.add_peer(peer(1, 1), 1);
        let granted = drain(&mut tree, peer(1, 1), 0, 120);
        // About 120 KiB over two minutes: within a couple of blocks.
        assert!(
            (100 * 1024..=150 * 1024).contains(&granted),
            "granted {granted}"
        );
    }

    #[test]
    fn a_denial_names_the_exact_instant_to_retry() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(BLOCK), 0);
        tree.add_peer(peer(1, 1), 1);
        // Spend the burst, then the next grant is owed exactly after the debt.
        let now = 0;
        loop {
            match tree.try_grant(peer(1, 1), BLOCK, now) {
                Grant::Granted => {}
                Grant::Wait { until } => {
                    // Retrying one nanosecond early must still be denied.
                    assert!(matches!(
                        tree.try_grant(peer(1, 1), BLOCK, until - 1),
                        Grant::Wait { .. }
                    ));
                    assert!(tree.due_peers(until - 1, 8).is_empty());
                    assert_eq!(tree.due_peers(until, 8), vec![peer(1, 1)]);
                    assert_eq!(tree.try_grant(peer(1, 1), BLOCK, until), Grant::Granted);
                    assert!(tree.due_peers(until, 8).is_empty());
                    break;
                }
                Grant::Unknown => panic!(),
            }
        }
        assert_eq!(
            tree.next_wake(),
            None,
            "a satisfied waiter clears the timer"
        );
    }

    #[test]
    fn due_peer_batches_respect_the_bound_and_keep_unprocessed_waiters() {
        let first_waiter = peer(1, 3);
        let second_waiter = peer(2, 4);
        let mut tree = RateTree::new(Some(1024), 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_torrent(TorrentKey(2), None, 0);
        for peer_id in [peer(1, 1), peer(1, 2), first_waiter, second_waiter] {
            tree.add_peer(peer_id, 1);
        }

        assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        assert_eq!(tree.try_grant(peer(1, 2), BLOCK, 0), Grant::Granted);
        let deadline = match tree.try_grant(first_waiter, BLOCK, 0) {
            Grant::Wait { until } => until,
            other => panic!("expected first waiter to be rate limited, got {other:?}"),
        };
        assert_eq!(
            tree.try_grant(second_waiter, BLOCK, 0),
            Grant::Wait { until: deadline }
        );

        assert!(tree.due_peers(deadline, 0).is_empty());
        assert_eq!(tree.due_peers(deadline, 1), vec![first_waiter]);
        assert_eq!(
            tree.due_peers(deadline, 2),
            vec![first_waiter, second_waiter]
        );

        assert_eq!(
            tree.try_grant(first_waiter, BLOCK, deadline),
            Grant::Granted
        );
        assert_eq!(tree.due_peers(deadline, 1), vec![second_waiter]);
    }

    #[test]
    fn parked_peers_can_be_reconsidered_in_bounded_batches_after_limit_change() {
        let first_waiter = peer(1, 1);
        let second_waiter = peer(2, 1);
        let mut tree = RateTree::new(Some(1024), 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_torrent(TorrentKey(2), None, 0);
        tree.add_peer(first_waiter, 1);
        tree.add_peer(second_waiter, 1);

        assert_eq!(tree.try_grant(first_waiter, BLOCK, 0), Grant::Granted);
        assert_eq!(tree.try_grant(second_waiter, BLOCK, 0), Grant::Granted);
        assert!(matches!(
            tree.try_grant(first_waiter, BLOCK, 0),
            Grant::Wait { .. }
        ));
        assert!(matches!(
            tree.try_grant(second_waiter, BLOCK, 0),
            Grant::Wait { .. }
        ));

        tree.set_global_limit(None, 0);
        assert!(tree.due_peers(0, 2).is_empty(), "old deadlines are stale");
        assert!(tree.waiting_peers(0).is_empty());
        assert_eq!(tree.waiting_peers(1), vec![first_waiter]);
        assert_eq!(tree.waiting_peers(2), vec![first_waiter, second_waiter]);

        assert_eq!(tree.try_grant(first_waiter, BLOCK, 0), Grant::Granted);
        assert_eq!(tree.waiting_peers(1), vec![second_waiter]);
        assert_eq!(tree.try_grant(second_waiter, BLOCK, 0), Grant::Granted);
        assert!(tree.waiting_peers(2).is_empty());
    }

    #[test]
    fn peers_share_one_torrent_allowance_instead_of_each_getting_it() {
        // F09: N peers must together stay at the torrent limit.
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        for slot in 1..=4 {
            tree.add_peer(peer(1, slot), 1);
        }
        let mut now = 0;
        let mut total = 0u64;
        while now < 10 * SEC {
            let mut next = now + SEC / 100;
            for slot in 1..=4 {
                match tree.try_grant(peer(1, slot), BLOCK, now) {
                    Grant::Granted => total += BLOCK,
                    Grant::Wait { until } => next = next.min(until.max(now + 1)),
                    Grant::Unknown => panic!(),
                }
            }
            now = next;
        }
        assert!(
            total <= 10 * 1_000_000 + 4 * BLOCK + 100_000,
            "4 peers moved {total} bytes against a 1 MB/s torrent limit"
        );
        assert!(total >= 8_000_000, "and still used most of it: {total}");
    }

    #[test]
    fn reused_ledger_connections_are_isolated_between_torrents() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_torrent(TorrentKey(2), None, 0);
        let first_torrent_peer = peer(1, 1);
        let second_torrent_peer = peer(2, 1);
        assert_eq!(
            first_torrent_peer.connection, second_torrent_peer.connection,
            "each torrent's local ledger may use the same slot and generation"
        );
        tree.add_peer(first_torrent_peer, 1);
        tree.add_peer(second_torrent_peer, 1);

        assert_eq!(tree.peers.len(), 2);
        assert_eq!(tree.try_grant(first_torrent_peer, BLOCK, 0), Grant::Granted);
        assert_eq!(
            tree.try_grant(second_torrent_peer, BLOCK, 0),
            Grant::Granted
        );

        tree.remove_torrent(TorrentKey(1));
        assert_eq!(tree.try_grant(first_torrent_peer, 1, 0), Grant::Unknown);
        assert_eq!(tree.try_grant(second_torrent_peer, 1, 0), Grant::Granted);
    }

    #[test]
    fn a_grant_is_all_or_nothing_across_levels() {
        let mut tree = RateTree::new(Some(10 * BLOCK), 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_torrent(TorrentKey(2), None, 0);
        tree.add_peer(peer(1, 1), 1);
        tree.add_peer(peer(2, 2), 1);
        // Exhaust the global bucket through the unlimited torrent.
        let mut now = 0;
        while matches!(tree.try_grant(peer(2, 2), BLOCK, now), Grant::Granted) {
            now += 1;
        }
        // Torrent 1 has plenty of its own credit, but the global level denies,
        // and the denial must not have debited torrent 1's bucket.
        let before = tree.torrents[&TorrentKey(1)].bucket.credit;
        assert!(matches!(
            tree.try_grant(peer(1, 1), BLOCK, now),
            Grant::Wait { .. }
        ));
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, before);
    }

    #[test]
    fn a_limit_update_never_mints_a_burst() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        // Drain the bucket into debt.
        let now = 0;
        while matches!(tree.try_grant(peer(1, 1), BLOCK, now), Grant::Granted) {}
        let before = tree.torrents[&TorrentKey(1)].bucket.credit;
        assert!(before < 0);
        // Raising the limit must not forgive the debt or add credit.
        tree.set_torrent_limit(TorrentKey(1), Some(50_000_000), now);
        assert!(tree.torrents[&TorrentKey(1)].bucket.credit <= 0);
        // Removing the limit and re-imposing it starts from zero, not full.
        tree.set_torrent_limit(TorrentKey(1), None, now);
        tree.set_torrent_limit(TorrentKey(1), Some(1_000_000), now);
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, 0);
    }

    #[test]
    fn an_unlimited_grant_cannot_refund_into_a_new_limited_epoch() {
        let peer_id = peer(1, 1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_peer(peer_id, 1);
        let (grant, grant_id) = tree.try_grant_tracked(peer_id, BLOCK, 0);
        assert_eq!(grant, Grant::Granted);

        tree.set_global_limit(Some(BLOCK), 0);
        tree.set_torrent_limit(TorrentKey(1), Some(BLOCK), 0);
        let global_credit = tree.global.credit;
        let torrent_credit = tree.torrents[&TorrentKey(1)].bucket.credit;

        assert_eq!(
            tree.refund_grant(peer_id, grant_id.unwrap(), BLOCK, 0),
            BLOCK
        );
        assert_eq!(tree.global.credit, global_credit);
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, torrent_credit);
        assert!(matches!(tree.try_grant(peer_id, BLOCK, 0), Grant::Granted));
        assert!(matches!(tree.try_grant(peer_id, 1, 0), Grant::Wait { .. }));
    }

    #[test]
    fn removing_peer_does_not_refund_old_grants_into_a_new_limit_epoch() {
        let peer_id = peer(1, 1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_peer(peer_id, 1);
        assert_eq!(tree.try_grant(peer_id, BLOCK, 0), Grant::Granted);

        tree.set_global_limit(Some(BLOCK), 0);
        tree.set_torrent_limit(TorrentKey(1), Some(BLOCK), 0);
        tree.remove_peer(peer_id);

        assert_eq!(tree.global.credit, 0);
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, 0);
    }

    #[test]
    fn readding_a_torrent_limit_does_not_reset_existing_debt() {
        let torrent = TorrentKey(1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(torrent, Some(BLOCK), 0);
        tree.add_peer(peer(1, 1), 1);
        assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        let debt = tree.torrents[&torrent].bucket.credit;
        assert!(debt < 0);

        tree.add_torrent(torrent, Some(50 * BLOCK), 0);

        assert_eq!(tree.torrents[&torrent].bucket.credit, debt);
    }

    #[test]
    fn updating_a_peer_weight_preserves_unsettled_grants_and_progress() {
        let peer_id = peer(1, 1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer_id, 1);
        assert_eq!(tree.try_grant(peer_id, BLOCK, 0), Grant::Granted);
        let vfinish = tree.peers[&peer_id].vfinish;

        tree.add_peer(peer_id, 3);

        assert_eq!(tree.peers[&peer_id].weight, 3);
        assert_eq!(tree.peers[&peer_id].vfinish, vfinish);
        assert_eq!(tree.peers[&peer_id].refundable_bytes, BLOCK);
        tree.refund(peer_id, BLOCK, 0);
        assert_eq!(tree.peers[&peer_id].refundable_bytes, 0);
        assert_eq!(tree.peers[&peer_id].vfinish, 0);
    }

    #[test]
    fn weighted_peers_split_a_saturated_bucket_by_weight() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(2_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        tree.add_peer(peer(1, 2), 3);
        let mut now = 0u64;
        let mut totals = [0u64; 2];
        while now < 30 * SEC {
            let mut next = now + 1_000_000;
            for (index, slot) in [1u32, 2].iter().enumerate() {
                if tree.try_grant(peer(1, *slot), BLOCK, now) == Grant::Granted {
                    totals[index] += BLOCK;
                }
            }
            if let Some(wake) = tree.next_wake() {
                next = next.min(wake.max(now + 1));
            }
            now = next.max(now + 1);
        }
        let ratio = totals[1] as f64 / totals[0] as f64;
        assert!(
            (2.4..=3.6).contains(&ratio),
            "weights 1:3 gave {totals:?} (ratio {ratio})"
        );
    }

    #[test]
    fn a_new_peer_does_not_get_a_head_start_or_penalty() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        let mut now = 0;
        // The veteran runs for a while and builds up virtual time.
        while now < 5 * SEC {
            if let Grant::Wait { until } = tree.try_grant(peer(1, 1), BLOCK, now) {
                now = until;
            }
        }
        tree.add_peer(peer(1, 2), 1);
        let veteran = tree.peers[&peer(1, 1)].vfinish;
        let newcomer = tree.peers[&peer(1, 2)].vfinish;
        assert!(
            newcomer + FAIRNESS_LAG_BYTES * VTIME_SCALE >= veteran,
            "newcomer starts near the floor"
        );
    }

    #[test]
    fn refund_returns_credit_without_exceeding_capacity() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        let spent = tree.torrents[&TorrentKey(1)].bucket.credit;
        tree.refund(peer(1, 1), BLOCK, 0);
        assert!(tree.torrents[&TorrentKey(1)].bucket.credit > spent);
        let capacity = tree.torrents[&TorrentKey(1)].bucket.capacity();
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, capacity);
        tree.refund(peer(1, 1), 100 * BLOCK, 0);
        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, capacity);
        let vfinish = tree.peers[&peer(1, 1)].vfinish;
        assert!(tree.torrents[&TorrentKey(1)]
            .peers
            .contains(&(vfinish, peer(1, 1))));
    }

    #[test]
    fn settled_payload_bytes_cannot_be_refunded() {
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(TorrentKey(1), Some(1_000_000), 0);
        tree.add_peer(peer(1, 1), 1);
        assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        assert_eq!(tree.settle(peer(1, 1), BLOCK), BLOCK);
        let spent = tree.torrents[&TorrentKey(1)].bucket.credit;

        tree.refund(peer(1, 1), 100 * BLOCK, 0);

        assert_eq!(tree.torrents[&TorrentKey(1)].bucket.credit, spent);
        assert_eq!(tree.peers[&peer(1, 1)].refundable_bytes, 0);
    }

    #[test]
    fn fairness_wait_uses_the_laggards_deadline_and_indexes_cleanup() {
        let torrent = TorrentKey(1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(torrent, Some(1_000_000), 0);
        tree.add_peer(peer(torrent.0, 1), 1);
        tree.add_peer(peer(torrent.0, 2), 1);

        // Let the first peer run more than the two-block fairness allowance.
        for _ in 0..7 {
            assert_eq!(tree.try_grant(peer(1, 1), BLOCK, 0), Grant::Granted);
        }
        let laggard_wake = match tree.try_grant(peer(1, 2), BLOCK, 0) {
            Grant::Wait { until } => until,
            other => panic!("expected a rate wait, got {other:?}"),
        };
        assert_eq!(tree.next_wake(), Some(laggard_wake));

        assert_eq!(
            tree.try_grant(peer(1, 1), BLOCK, laggard_wake),
            Grant::Wait {
                until: CHANGE_ONLY_WAKE
            },
            "fairness waits for peer progress instead of polling on a timer"
        );
        assert_eq!(tree.next_wake(), Some(laggard_wake));
        assert!(tree.has_change_waiters(torrent));
        assert_eq!(
            tree.try_grant(peer(1, 2), BLOCK, laggard_wake),
            Grant::Granted
        );
        assert!(matches!(
            tree.try_grant(peer(1, 1), BLOCK, laggard_wake),
            Grant::Wait { .. }
        ));

        tree.remove_peer(peer(1, 1));
        assert_eq!(tree.next_wake(), None);
        let vfinish = tree.peers[&peer(1, 2)].vfinish;
        assert!(tree.torrents[&torrent]
            .peers
            .contains(&(vfinish, peer(1, 2))));
    }

    #[test]
    fn retiring_a_live_sync_demand_unblocks_funded_peers_without_disconnect() {
        let torrent = TorrentKey(1);
        let active = peer(1, 1);
        let parked = peer(1, 2);
        let mut tree = RateTree::new(Some(32 * 1024 * 1024), 0);
        tree.add_torrent(torrent, Some(32 * 1024 * 1024), 0);
        tree.add_peer(active, 1);
        tree.add_peer(parked, 1);

        while let (Grant::Granted, Some(grant_id)) = tree.try_grant_sync_tracked(active, BLOCK, 0) {
            assert_eq!(tree.settle_grant(active, grant_id, BLOCK), BLOCK);
        }
        assert!(matches!(
            tree.try_grant_sync_tracked(parked, BLOCK, 0).0,
            Grant::Wait { .. }
        ));
        assert!(tree.waiting_peers(8).contains(&parked));

        // Make rate credit available while both peers remain registered. The
        // parked peer must stop participating once its owner retires demand.
        tree.set_global_limit(None, 1_000_000_000);
        tree.set_torrent_limit(torrent, None, 1_000_000_000);
        assert!(matches!(
            tree.try_grant_sync_tracked(active, BLOCK, 1_000_000_000).0,
            Grant::Wait { .. }
        ));
        assert!(tree.retire_sync_demand(parked));
        for _ in 0..1_000 {
            let (grant, grant_id) = tree.try_grant_sync_tracked(active, BLOCK, 1_000_000_000);
            assert_eq!(grant, Grant::Granted);
            assert_eq!(tree.settle_grant(active, grant_id.unwrap(), BLOCK), BLOCK);
        }
        assert!(tree.peers.contains_key(&parked));
        assert!(!tree.waiting_peers(8).contains(&parked));
    }

    #[test]
    fn retiring_one_demand_keeps_another_demand_for_the_same_peer() {
        let torrent = TorrentKey(1);
        let peer_id = peer(1, 1);
        let mut tree = RateTree::new(Some(1), 0);
        tree.add_torrent(torrent, Some(1), 0);
        tree.add_peer(peer_id, 1);
        assert_eq!(tree.try_grant(peer_id, BLOCK + 1, 0), Grant::Granted);

        assert!(matches!(
            tree.try_grant_demand_tracked(peer_id, 10, 1, 0).0,
            Grant::Wait { .. }
        ));
        assert!(matches!(
            tree.try_grant_demand_tracked(peer_id, 11, 1, 0).0,
            Grant::Wait { .. }
        ));
        assert!(tree.retire_demand(peer_id, 10));
        assert_eq!(tree.waiting_peers(8), vec![peer_id]);
        assert!(tree.retire_demand(peer_id, 11));
        assert!(tree.waiting_peers(8).is_empty());
    }

    #[test]
    fn one_shot_probe_preserves_waiter_owners_on_wait_and_grant() {
        let torrent = TorrentKey(1);
        let spender = peer(1, 1);
        let waiting = peer(1, 2);
        let mut tree = RateTree::new(Some(1), 0);
        tree.add_torrent(torrent, Some(1), 0);
        tree.add_peer(spender, 1);
        tree.add_peer(waiting, 1);
        assert_eq!(tree.try_grant(spender, BLOCK + 1, 0), Grant::Granted);

        for demand_id in [10, 11] {
            assert!(matches!(
                tree.try_grant_demand_tracked(waiting, demand_id, 1, 0).0,
                Grant::Wait { .. }
            ));
        }
        let pending = tree.peers[&waiting].demand_wake_at.clone();
        let waiting_peers = tree.waiting_peers(8);
        assert_eq!(pending.len(), 2);

        assert!(matches!(
            tree.try_grant_probe_tracked(waiting, 1, 0).0,
            Grant::Wait { .. }
        ));
        assert_eq!(tree.peers[&waiting].demand_wake_at, pending);
        assert_eq!(tree.waiting_peers(8), waiting_peers);

        tree.set_global_limit(None, 1);
        tree.set_torrent_limit(torrent, None, 1);
        let (grant, grant_id) = tree.try_grant_probe_tracked(waiting, 1, 1);
        assert_eq!(grant, Grant::Granted);
        assert_eq!(tree.settle_grant(waiting, grant_id.unwrap(), 1), 1);
        assert_eq!(tree.peers[&waiting].demand_wake_at, pending);
        assert_eq!(tree.waiting_peers(8), waiting_peers);

        assert!(tree.retire_demand(waiting, 10));
        assert!(tree.retire_demand(waiting, 11));
        assert!(tree.waiting_peers(8).is_empty());
    }

    #[test]
    fn a_timer_wait_does_not_hide_a_sibling_event_only_demand() {
        let torrent = TorrentKey(1);
        let peer_id = peer(1, 1);
        let mut tree = RateTree::new(None, 0);
        tree.add_torrent(torrent, None, 0);
        tree.add_peer(peer_id, 1);

        tree.set_waiting_for(peer_id, WaitOwner::Demand(10), CHANGE_ONLY_WAKE);
        tree.set_waiting_for(peer_id, WaitOwner::Demand(11), 100);

        assert!(tree.has_change_waiters(torrent));
        assert_eq!(tree.next_wake(), Some(100));
        assert!(tree.retire_demand(peer_id, 10));
        assert!(!tree.has_change_waiters(torrent));
        assert_eq!(tree.next_wake(), Some(100));
        assert_eq!(tree.waiting_peers(1), vec![peer_id]);
    }

    #[test]
    fn unknown_and_removed_peers_are_reported() {
        let mut tree = RateTree::new(None, 0);
        assert_eq!(tree.try_grant(peer(1, 9), 1, 0), Grant::Unknown);
        tree.add_torrent(TorrentKey(1), None, 0);
        tree.add_peer(peer(1, 1), 1);
        tree.remove_peer(peer(1, 1));
        assert_eq!(tree.try_grant(peer(1, 1), 1, 0), Grant::Unknown);
        tree.add_peer(peer(1, 2), 1);
        tree.remove_torrent(TorrentKey(1));
        assert_eq!(tree.try_grant(peer(1, 2), 1, 0), Grant::Unknown);
    }
}
