//! Peer protocol events, block scheduling, piece assembly, and transfer accounting.
//! Torrent state and storage completion remain ordered by the task actor.

use crate::transfer::window::rate_credit_blocks;

use super::*;

type PeerShutdownHandle = (
    mpsc::Sender<PeerCommand>,
    Option<PeerTask>,
    RateLimitCancellation,
    RateLimitCancellation,
    ConnectionId,
    Arc<UploadAccountingState>,
);

/// Borrow the peer bitmap while excluding pieces owned by another hybrid
/// connection. Ordinary v1 downloads may still share a piece across peers.
/// Keep packed-bit iteration and avoid allocating a filtered bitmap per block.
struct PeerRequestPieces<'a> {
    available: &'a PieceBitmap,
    ledger: &'a TransferLedger<Arc<PieceMap>>,
    conn: ConnectionId,
}

impl PieceAvailability for PeerRequestPieces<'_> {
    fn has_piece(&self, piece: usize) -> bool {
        self.available.has_piece(piece)
            && self.ledger.can_request_peer_piece(self.conn, piece as u32)
    }

    fn for_each_set_piece(&self, piece_count: usize, visitor: &mut dyn FnMut(usize)) {
        self.for_each_set_piece_while(piece_count, &mut |piece| {
            visitor(piece);
            true
        });
    }

    fn for_each_set_piece_while(&self, piece_count: usize, visitor: &mut dyn FnMut(usize) -> bool) {
        self.available
            .for_each_set_piece_while(piece_count, &mut |piece| {
                !self.ledger.can_request_peer_piece(self.conn, piece as u32) || visitor(piece)
            });
    }
}

impl TorrentTask {
    pub(super) fn discard_registered_peer(&mut self, peer: SocketAddr) {
        let Some(handle) = self.active_peers.remove(&peer) else {
            return;
        };
        remove_peer_availability(&mut self.picker.availability, &handle.peer_has);
        for request in handle.requested {
            self.picker
                .cancel_request(request.piece as usize, request.begin);
        }
        self.network_budget
            .remove_transfer_peer(TransferPeerId::new(
                self.transfer_rate_torrent,
                handle.transfer_conn,
            ));
        self.transfer_ledger.disconnect_peer(handle.transfer_conn);
    }

    pub(super) fn ensure_transfer_piece_memory(
        ledger: &TransferLedger<Arc<PieceMap>>,
        leases: &mut HashMap<u32, MemoryLease>,
        resources: &ResourceGovernor,
        piece: u32,
    ) -> bool {
        if ledger.piece_progress(piece).is_some() {
            return true;
        }
        let Some(bytes) = ledger.estimated_piece_state_bytes(piece) else {
            return false;
        };
        let Ok(bytes) = u64::try_from(bytes) else {
            return false;
        };
        if leases.try_reserve(1).is_err() {
            return false;
        }
        let Some(lease) = resources.try_acquire(MemoryClass::PeerBuffer, bytes) else {
            return false;
        };
        leases.insert(piece, lease);
        true
    }

    pub(super) fn restore_partial_transfer_state(
        &mut self,
        piece: u32,
        received_blocks: &[u32],
    ) -> bool {
        if self.restored_partial_pieces.contains(&piece) {
            return true;
        }
        let piece_index = piece as usize;
        self.picker
            .restore_partial_piece(piece_index, received_blocks);
        if !self.picker.is_piece_in_progress(piece_index) {
            return false;
        }

        let Some(bytes) = self.transfer_ledger.estimated_piece_state_bytes(piece) else {
            self.picker.reject_piece(piece_index);
            return false;
        };
        let Ok(bytes) = u64::try_from(bytes) else {
            self.picker.reject_piece(piece_index);
            return false;
        };
        if self.transfer_piece_memory_leases.try_reserve(1).is_err()
            || self.restored_partial_pieces.try_reserve(1).is_err()
        {
            self.picker.reject_piece(piece_index);
            return false;
        }
        let Some(lease) = self.resources.try_acquire(MemoryClass::PeerBuffer, bytes) else {
            self.picker.reject_piece(piece_index);
            return false;
        };
        match self
            .transfer_ledger
            .restore_partial_blocks(piece, received_blocks)
        {
            Ok(true) => {
                self.transfer_piece_memory_leases.insert(piece, lease);
                self.restored_partial_pieces.insert(piece);
                true
            }
            Ok(false) => {
                self.picker.reject_piece(piece_index);
                false
            }
            Err(error) => {
                debug!(
                    component = "transfer",
                    operation = "restore_partial_piece",
                    torrent = %self.info_hash_hex,
                    piece,
                    result = "discarded",
                    reason = ?error,
                    "fastresume partial piece could not enter the shared ledger; its blocks will be re-requested"
                );
                self.picker.reject_piece(piece_index);
                false
            }
        }
    }

    fn release_transfer_piece_memory(&mut self, piece: u32) {
        self.transfer_piece_memory_leases.remove(&piece);
    }

    pub(super) fn apply_transfer_actions(&mut self, actions: Vec<TransferAction>) {
        let mut queue_full = 0u64;
        for action in actions {
            let TransferAction::Cancel { conn, block } = action;
            if self.webseed_transfer_conn == Some(conn) {
                // Mark-have and epoch changes can revoke a webseed block just
                // like a peer request. Abort its bounded HTTP owner and drop
                // the ledger generation so a late body cannot reach storage.
                self.close_webseed_transfer_connection();
                self.picker
                    .cancel_request(block.piece as usize, block.begin);
                continue;
            }
            let Some(handle) = self
                .active_peers
                .values()
                .find(|handle| handle.transfer_conn == conn)
            else {
                continue;
            };
            let request = BlockRequest {
                piece: block.piece,
                begin: block.begin,
                length: block.length,
            };
            if handle
                .cmd_tx
                .try_send(PeerCommand::Cancel { request })
                .is_err()
            {
                queue_full = queue_full.saturating_add(1);
            }
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    fn transfer_now(&self) -> u64 {
        self.transfer_started_at
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64
    }

    fn ensure_webseed_transfer_connection(&mut self) -> Option<ConnectionId> {
        if let Some(conn) = self.webseed_transfer_conn {
            return Some(conn);
        }
        let bytes = u64::try_from(self.transfer_ledger.connection_state_bytes()).ok()?;
        let memory_lease = self.resources.try_acquire(MemoryClass::PeerBuffer, bytes)?;
        let conn = self.transfer_ledger.try_connect(1)?;
        self.webseed_transfer_conn = Some(conn);
        self._webseed_transfer_connection_memory_lease = Some(memory_lease);
        self.network_budget
            .register_transfer_peer(TransferPeerId::new(self.transfer_rate_torrent, conn));
        Some(conn)
    }

    pub(super) fn reserve_webseed_block(&mut self, request: BlockRequest) -> Option<ConnectionId> {
        let Some(conn) = self.ensure_webseed_transfer_connection() else {
            self.picker
                .cancel_request(request.piece as usize, request.begin);
            return None;
        };
        if !Self::ensure_transfer_piece_memory(
            &self.transfer_ledger,
            &mut self.transfer_piece_memory_leases,
            &self.resources,
            request.piece,
        ) {
            self.picker
                .cancel_request(request.piece as usize, request.begin);
            self.close_webseed_transfer_connection();
            return None;
        }
        let block = BlockExtent::new(request.piece, request.begin, request.length);
        if let Err(error) = self
            .transfer_ledger
            .reserve(conn, block, &ReserveMode::Exclusive)
        {
            self.transfer_ledger.discard_empty_piece(request.piece);
            if self.transfer_ledger.piece_progress(request.piece).is_none() {
                self.transfer_piece_memory_leases.remove(&request.piece);
            }
            self.picker
                .cancel_request(request.piece as usize, request.begin);
            self.close_webseed_transfer_connection();
            debug!(
                component = "transfer",
                operation = "reserve_webseed_block",
                torrent = %self.info_hash_hex,
                piece = request.piece,
                begin = request.begin,
                result = "deferred",
                reason = ?error,
                "shared transfer ledger refused a webseed block"
            );
            return None;
        }
        Some(conn)
    }

    pub(super) fn commit_webseed_block(
        &mut self,
        conn: ConnectionId,
        request: BlockRequest,
    ) -> bool {
        let block = BlockExtent::new(request.piece, request.begin, request.length);
        let now = self.transfer_now();
        let (outcome, actions) = self.transfer_ledger.commit(conn, block, now);
        self.apply_transfer_actions(actions);
        outcome == CommitOutcome::OnWire
    }

    pub(super) fn release_webseed_block(&mut self, conn: ConnectionId, request: BlockRequest) {
        let block = BlockExtent::new(request.piece, request.begin, request.length);
        self.transfer_ledger.on_reject(conn, block);
        self.picker
            .cancel_request(request.piece as usize, request.begin);
        self.transfer_ledger.discard_empty_piece(request.piece);
        if self.transfer_ledger.piece_progress(request.piece).is_none() {
            self.transfer_piece_memory_leases.remove(&request.piece);
        }
    }

    pub(super) fn close_webseed_transfer_connection(&mut self) {
        if let Some(fetch) = self.webseed_fetch.take() {
            fetch.task.abort();
            self.picker
                .cancel_request(fetch.request.piece as usize, fetch.request.begin);
        }
        let Some(conn) = self.webseed_transfer_conn.take() else {
            self._webseed_transfer_connection_memory_lease = None;
            return;
        };
        self.network_budget
            .remove_transfer_peer(TransferPeerId::new(self.transfer_rate_torrent, conn));
        for block in self.transfer_ledger.disconnect(conn) {
            self.picker
                .cancel_request(block.piece as usize, block.begin);
            self.transfer_ledger.discard_empty_piece(block.piece);
            if self.transfer_ledger.piece_progress(block.piece).is_none() {
                self.transfer_piece_memory_leases.remove(&block.piece);
            }
        }
        self._webseed_transfer_connection_memory_lease = None;
    }

    pub(super) async fn handle_webseed_block(&mut self, event: LeasedBlockEvent) {
        if let Some(conn) = self.webseed_transfer_conn {
            self.handle_block_with_owner(event, Some(conn), None).await;
        } else {
            self.handle_block(event).await;
        }
        self.close_webseed_transfer_connection();
    }

    pub(super) async fn handle_peer_event(&mut self, event: PeerEvent) {
        let (peer, id) = event.identity();
        if !self
            .active_peers
            .get(&peer)
            .is_some_and(|handle| handle.id == id)
        {
            debug!(
                component = "peer",
                operation = "handle_event",
                torrent = %self.info_hash_hex,
                peer = %peer,
                peer_id = ?id,
                result = "ignored",
                reason = "stale_connection",
                "dropping an event from a replaced peer connection"
            );
            return;
        }
        match event {
            PeerEvent::PlaneSelected { peer, plane, .. } => {
                let Some(transfer_conn) = self
                    .active_peers
                    .get(&peer)
                    .map(|handle| handle.transfer_conn)
                else {
                    return;
                };
                if !self
                    .transfer_ledger
                    .set_connection_plane(transfer_conn, plane)
                {
                    warn!(
                        component = "transfer",
                        operation = "select_peer_plane",
                        torrent = %self.info_hash_hex,
                        peer = %peer,
                        plane = ?plane,
                        result = "rejected",
                        reason = "ledger_connection_not_idle_or_hybrid",
                        "closing peer whose negotiated plane cannot be bound to its ledger"
                    );
                    if let Some(peer_task) = self
                        .active_peers
                        .get(&peer)
                        .and_then(|handle| handle.peer_task.as_ref())
                    {
                        peer_task.abort();
                    }
                    return;
                }
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.plane = plane;
                }
            }
            PeerEvent::Bitfield {
                peer,
                mut pieces,
                _memory_lease,
                ..
            } => {
                let plane = self.active_peers.get(&peer).map(|handle| handle.plane);
                if let Some(plane) = plane {
                    if plane == Plane::V2 {
                        for piece in 0..pieces.len() {
                            if !self.plane_piece_has_content(plane, piece as u32) {
                                pieces.set(piece, false);
                            }
                        }
                    }
                }
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    reconcile_peer_availability(
                        &mut self.picker.availability,
                        &handle.peer_has,
                        &pieces,
                    );
                    handle.replace_peer_have(pieces);
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::Have { peer, piece, .. } => {
                let plane = self.active_peers.get(&peer).map(|handle| handle.plane);
                if plane.is_some_and(|plane| !self.plane_piece_has_content(plane, piece)) {
                    return;
                }
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    if handle.add_peer_have(piece as usize) {
                        self.picker.availability.add_have(piece as usize);
                    }
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::Unchoked {
                peer,
                download_generation,
                ..
            } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.download_generation = download_generation;
                    handle.choked = false;
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::Choked {
                peer,
                download_generation,
                fast_negotiated,
                outstanding,
                ..
            } => {
                let mut not_sent = Vec::new();
                let transfer_conn = self
                    .active_peers
                    .get(&peer)
                    .map(|handle| handle.transfer_conn);
                if let Some(transfer_conn) = transfer_conn {
                    self.network_budget
                        .retire_download_demand(TransferPeerId::new(
                            self.transfer_rate_torrent,
                            transfer_conn,
                        ));
                }
                let outstanding = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.download_generation = download_generation;
                    handle.choked = true;
                    let requested = std::mem::take(&mut handle.requested);
                    if fast_negotiated {
                        let (on_wire, unsent) =
                            Self::reconcile_fast_choke_requests(requested, outstanding);
                        handle.outstanding = on_wire.len();
                        handle.requested = on_wire;
                        not_sent.extend(unsent.iter().copied());
                        unsent
                    } else {
                        handle.outstanding = 0;
                        Self::merge_unique_block_requests(requested, outstanding)
                    }
                } else {
                    outstanding
                };
                if let Some(transfer_conn) = transfer_conn {
                    if fast_negotiated {
                        for request in not_sent {
                            self.transfer_ledger.on_reject_peer(
                                transfer_conn,
                                BlockExtent::new(request.piece, request.begin, request.length),
                            );
                        }
                    } else {
                        self.transfer_ledger.on_choke_peer(transfer_conn, false);
                    }
                }
                for req in outstanding {
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
            }
            PeerEvent::Interested { peer, .. } => {
                let became_interested = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    let changed = !handle.interested;
                    handle.interested = true;
                    changed
                } else {
                    false
                };
                let available = self
                    .network_budget
                    .regular_upload_slots(self.transfer_rate_torrent, self.picker.is_complete())
                    + 1;
                if became_interested
                    && self
                        .active_peers
                        .values()
                        .filter(|handle| !handle.upload_choked)
                        .take(available)
                        .count()
                        < available
                {
                    // Fill an available regular or optimistic slot as soon as
                    // a peer asks for data. The periodic round still handles
                    // ranking once all slots are occupied.
                    self.run_choker().await;
                }
            }
            PeerEvent::NotInterested { peer, .. } => {
                let released_slot = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    let released_slot = handle.interested && !handle.upload_choked;
                    handle.interested = false;
                    released_slot
                } else {
                    false
                };
                if released_slot {
                    // A newly free slot should go to another waiting peer
                    // without waiting for the next periodic choke round.
                    self.run_choker().await;
                }
            }
            PeerEvent::RequestSent { peer, request, .. } => {
                let Some(transfer_conn) = self
                    .active_peers
                    .get(&peer)
                    .map(|handle| handle.transfer_conn)
                else {
                    return;
                };
                let now = self.transfer_now();
                let (outcome, actions) = self.transfer_ledger.commit_peer(
                    transfer_conn,
                    BlockExtent::new(request.piece, request.begin, request.length),
                    now,
                );
                if outcome == CommitOutcome::Orphaned {
                    self.apply_transfer_actions(actions);
                }
            }
            PeerEvent::Piece { peer, block, .. } => {
                // A peer task can race shutdown and leave one final block in
                // the bounded event channel. Once its handle is gone, that
                // block is stale and must not be written after a recheck or a
                // storage move has switched the torrent's filesystem state.
                let Some(transfer_conn) = self
                    .active_peers
                    .get(&peer)
                    .map(|handle| handle.transfer_conn)
                else {
                    return;
                };
                let Some(handle) = self.active_peers.get_mut(&peer) else {
                    return;
                };
                handle.outstanding = handle.outstanding.saturating_sub(1);
                remove_requested_block(
                    &mut handle.requested,
                    block.block.piece,
                    block.block.offset,
                );
                record_peer_transfer(
                    handle,
                    false,
                    block.network_bytes.unwrap_or_else(|| block.len() as u64),
                );
                self.handle_block_with_owner(block, Some(transfer_conn), Some(peer))
                    .await;
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::RequestRejected { peer, rejected, .. } => {
                if let Some(transfer_conn) = self
                    .active_peers
                    .get(&peer)
                    .map(|handle| handle.transfer_conn)
                {
                    self.transfer_ledger.on_reject_peer(
                        transfer_conn,
                        BlockExtent::new(rejected.piece, rejected.begin, rejected.length),
                    );
                }
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.outstanding = handle.outstanding.saturating_sub(1);
                    remove_requested_block(&mut handle.requested, rejected.piece, rejected.begin);
                }
                self.picker
                    .cancel_request(rejected.piece as usize, rejected.begin);
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::Uploaded { peer, .. } => {
                let bytes = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    let bytes = handle
                        .upload_accounting
                        .pending_uploaded_bytes
                        .swap(0, Ordering::Relaxed);
                    if bytes != 0 {
                        record_peer_transfer(handle, true, bytes);
                    }
                    bytes
                } else {
                    0
                };
                if bytes != 0 {
                    self.record_upload(bytes).await;
                }
            }
            PeerEvent::Disconnected {
                peer, outstanding, ..
            } => {
                self.rate_waiting_peers.remove(&peer);
                // The peer loop's view can omit commands still queued in its
                // mailbox. Union it with the engine's view so a disconnect
                // cannot strand picker reservations, while deduplicating the
                // same coordinate reported by both sides.
                let (outstanding, freed_upload_slot, pending_upload) =
                    if let Some(mut handle) = self.active_peers.remove(&peer) {
                        let pending_upload = handle
                            .upload_accounting
                            .pending_uploaded_bytes
                            .swap(0, Ordering::Relaxed);
                        if pending_upload != 0 {
                            record_peer_transfer(&mut handle, true, pending_upload);
                        }
                        let requested = std::mem::take(&mut handle.requested);
                        let outstanding = Self::merge_unique_block_requests(requested, outstanding);
                        let freed_upload_slot = !handle.upload_choked;
                        remove_peer_availability(&mut self.picker.availability, &handle.peer_has);
                        self.network_budget
                            .remove_transfer_peer(TransferPeerId::new(
                                self.transfer_rate_torrent,
                                handle.transfer_conn,
                            ));
                        self.transfer_ledger.disconnect_peer(handle.transfer_conn);
                        (outstanding, freed_upload_slot, pending_upload)
                    } else {
                        (outstanding, false, 0)
                    };
                if self.active_peers.is_empty() {
                    self.peer_owner = None;
                }
                if pending_upload != 0 {
                    self.record_upload(pending_upload).await;
                }
                for req in outstanding {
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
                if freed_upload_slot {
                    // A disconnected unchoked peer leaves an upload slot
                    // available. Refill it now instead of waiting for the
                    // periodic choke round.
                    self.run_choker().await;
                }
            }
            PeerEvent::RequestTimedOut {
                peer, timed_out, ..
            } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.outstanding = handle.outstanding.saturating_sub(timed_out.len());
                    for req in &timed_out {
                        remove_requested_block(&mut handle.requested, req.piece, req.begin);
                    }
                }
                for req in timed_out {
                    if let Some(transfer_conn) = self
                        .active_peers
                        .get(&peer)
                        .map(|handle| handle.transfer_conn)
                    {
                        self.transfer_ledger.on_reject_peer(
                            transfer_conn,
                            BlockExtent::new(req.piece, req.begin, req.length),
                        );
                    }
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::ExtendedHandshake {
                peer,
                ut_metadata_id,
                ut_pex_id,
                metadata_size,
                reqq,
                ..
            } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.ut_metadata_id = ut_metadata_id;
                    handle.ut_pex_id = ut_pex_id;
                    handle.metadata_size = metadata_size;
                    handle.request_window.set_remote_reqq(reqq);
                    self.transfer_ledger.set_remote_reqq(
                        handle.transfer_conn,
                        reqq.unwrap_or(PEER_REQUEST_PIPELINE_ADAPTIVE_MAX)
                            .min(PEER_PROVEN_PIPELINE_MAX),
                    );
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::PeerExchange {
                peer,
                peers,
                dropped,
                ..
            } => {
                if self.meta.private {
                    return;
                }
                let peer_count = peers.len();
                self.remember_tracker_peers(&peers);
                // PEX's dropped list is advisory: remove stale retry
                // candidates, but do not forcibly tear down a connection that
                // may still be valid from our side.
                for dropped_peer in dropped {
                    self.known_tracker_peers.remove(&dropped_peer);
                }
                self.connect_peers(peers, PeerSource::PeerExchange).await;
                debug!(
                    torrent = %self.info_hash_hex,
                    peer = %peer,
                    peers = peer_count,
                    "peer exchange discovered peers"
                );
            }
        }
    }

    pub(super) async fn run_choker(&mut self) {
        let snapshots: Vec<PeerSnapshot> = self
            .active_peers
            .values()
            .map(|peer| PeerSnapshot {
                id: peer.id,
                interested: peer.interested,
                // An idle peer's last sample must not keep earning a slot:
                // the same staleness decay as the displayed rate applies.
                upload_rate: peer_rate(peer.upload_rate, peer.upload_rate_window_started) as f64,
                download_rate: peer_rate(peer.download_rate, peer.download_rate_window_started)
                    as f64,
                current_choke: if peer.upload_choked {
                    ChokeState::Choked
                } else {
                    ChokeState::Unchoked
                },
            })
            .collect();

        // Reciprocate while downloading; serve the fastest peers once
        // complete.
        let mode = if self.picker.is_complete() {
            ChokeMode::Seeding
        } else {
            ChokeMode::Downloading
        };
        self.choker.set_regular_slots(
            self.network_budget
                .regular_upload_slots(self.transfer_rate_torrent, mode == ChokeMode::Seeding),
        );
        let decisions = self.choker.run_with_mode(&snapshots, mode);
        let peers: Vec<SocketAddr> = self.active_peers.keys().copied().collect();
        let mut queue_full = 0u64;
        for addr in peers {
            let Some(handle) = self.active_peers.get_mut(&addr) else {
                continue;
            };
            if let Some(decision) = decisions.get(&handle.id).copied() {
                let (upload_choked, delivery_failed) = Self::try_apply_choke_decision(
                    &handle.cmd_tx,
                    &handle.upload_control,
                    handle.upload_choked,
                    decision,
                );
                handle.upload_choked = upload_choked;
                if delivery_failed {
                    queue_full = queue_full.saturating_add(1);
                }
            }
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    /// Apply the local choke state only after the command has entered the
    /// bounded peer mailbox. A full mailbox is a delivery failure, not a
    /// successful protocol transition; leaving the old state intact lets the
    /// next choker pass retry the command instead of permanently lying about
    /// what the remote peer received.
    pub(super) fn try_apply_choke_decision(
        tx: &mpsc::Sender<PeerCommand>,
        control: &RateLimitCancellation,
        currently_choked: bool,
        decision: ChokeDecision,
    ) -> (bool, bool) {
        let (desired, command) = match decision {
            ChokeDecision::Unchoke if currently_choked => (false, PeerCommand::Unchoke),
            ChokeDecision::Choke if !currently_choked => (true, PeerCommand::Choke),
            _ => return (currently_choked, false),
        };
        match tx.try_send(command) {
            Ok(()) => {
                control.cancel();
                (desired, false)
            }
            Err(_) => (currently_choked, true),
        }
    }

    pub(super) async fn refill_peer_requests(&mut self, peer: SocketAddr) {
        let Some(handle) = self.active_peers.get(&peer) else {
            self.rate_waiting_peers.remove(&peer);
            return;
        };
        let transfer_conn = handle.transfer_conn;
        if handle.choked {
            self.network_budget
                .retire_download_demand(TransferPeerId::new(
                    self.transfer_rate_torrent,
                    transfer_conn,
                ));
            self.rate_waiting_peers.remove(&peer);
            return;
        }
        let rate_peer = TransferPeerId::new(self.transfer_rate_torrent, transfer_conn);
        // The ledger already maintains this torrent-wide count. Subtract the
        // serial webseed request and this peer's requests to avoid scanning
        // every active peer on every refill.
        let webseed_outstanding = self
            .webseed_transfer_conn
            .map_or(0, |conn| self.transfer_ledger.outstanding(conn));
        let own_outstanding = self.transfer_ledger.outstanding(transfer_conn);
        let other_sources_outstanding = self
            .transfer_ledger
            .in_flight()
            .saturating_sub(own_outstanding);
        let other_peers_outstanding = other_sources_outstanding.saturating_sub(webseed_outstanding);
        let plane = handle.plane;
        let download_rate = handle.download_rate;
        let download_rate_started = handle.download_rate_window_started;
        let available = PeerRequestPieces {
            available: &handle.peer_has,
            ledger: &self.transfer_ledger,
            conn: transfer_conn,
        };
        let peer_buffer = self.resources.snapshot().classes[MemoryClass::PeerBuffer as usize];
        let peer_buffer_available_bytes =
            peer_buffer.cap_bytes.saturating_sub(peer_buffer.used_bytes);
        let buffer_blocks =
            usize::try_from(peer_buffer_available_bytes / u64::from(MAX_BLOCK_SIZE))
                .unwrap_or(usize::MAX);
        // The tail block of a piece can be much smaller than the protocol
        // maximum. Any positive headroom gets one bounded attempt; an exact
        // lease failure below arms the normal memory retry path.
        let buffer_blocks = if peer_buffer_available_bytes > 0 {
            buffer_blocks.max(1)
        } else {
            0
        };
        let rate_credit_blocks = rate_credit_blocks(
            Some(
                self.network_budget
                    .download_available_credit_bytes_for(TransferPeerId::new(
                        self.transfer_rate_torrent,
                        handle.transfer_conn,
                    )),
            ),
            MAX_BLOCK_SIZE,
        );
        let (device_queue_capacity, device_queue_available) = self.storage.device_queue_load();
        let device_backlog = if device_queue_capacity == 0 {
            f64::NAN
        } else {
            device_queue_capacity.saturating_sub(device_queue_available) as f64
                / device_queue_capacity as f64
        };
        let memory_pipeline = memory_aware_request_pipeline(
            self.piece_assembly_bytes,
            self.piece_assembly_soft_cap_bytes,
        );
        let adaptive_pipeline = adaptive_request_pipeline(
            memory_pipeline,
            peer_rate(download_rate, download_rate_started) as f64,
            other_peers_outstanding,
        );
        let window_inputs = WindowInputs {
            // Compute the current window ceiling before counting picker work.
            // Work beyond the number of slots this ceiling can open cannot
            // change admission, so the picker need only count up to that many
            // blocks. Actual requests still pass through picker selection and
            // the transfer ledger below.
            useful_missing: usize::MAX,
            outstanding: handle.outstanding,
            credit_blocks: rate_credit_blocks,
            buffer_blocks,
            // A burst of already-leased blocks can momentarily occupy
            // every completion slot on an idle device. Bound that queue
            // at ingress. Shrink network demand on device pressure without
            // penalizing the same burst for a second time here.
            device_backlog,
        };
        let request_target = adaptive_pipeline.min(handle.request_window.window(&window_inputs));
        let additional_request_slots = request_target.saturating_sub(handle.outstanding);
        // When memory is exhausted the window cannot open a request yet, but
        // keep probing for one useful block so the existing capacity retry is
        // armed only when work can resume.
        let useful_limit = additional_request_slots.max(usize::from(buffer_blocks == 0));
        let useful_fresh = self
            .picker
            .useful_missing_for_peer(&available, useful_limit);
        let useful_missing = if useful_fresh >= useful_limit
            || !self.picker.endgame_active()
            || other_sources_outstanding == 0
        {
            useful_fresh
        } else {
            useful_fresh.saturating_add(self.picker.useful_endgame_duplicate_work_for_peer(
                &available,
                &handle.requested,
                useful_limit.saturating_sub(useful_fresh),
            ))
        };
        let controlled_window = handle.request_window.window(&WindowInputs {
            useful_missing,
            ..window_inputs
        });

        let request_pipeline = adaptive_pipeline.min(controlled_window);
        // The request window can avoid a doomed allocation entirely when
        // less than one full block of payload headroom remains. Keep the
        // capacity retry armed for that path too, or a peer can stay idle
        // after memory returns without receiving another protocol event.
        let memory_headroom_blocked = useful_missing > 0 && buffer_blocks == 0;

        let mut queue_full = 0u64;
        let mut memory_retry = false;
        let mut rate_wait_delay = None;
        let mut rate_demand_waiting = false;
        let mut rate_admission_error = None;
        {
            let picker = &mut self.picker;
            let peers = &mut self.active_peers;
            let transfer_ledger = &mut self.transfer_ledger;
            let transfer_piece_memory_leases = &mut self.transfer_piece_memory_leases;
            let resources = &self.resources;
            let network_budget = &self.network_budget;
            let hybrid_geometry = self
                .hybrid_v2
                .as_ref()
                .and_then(|hybrid| hybrid.geometry.clone());
            let source_admission = network_budget.source_admission_for_torrent(rate_peer.torrent);
            let Some(handle) = peers.get_mut(&peer) else {
                return;
            };
            while handle.outstanding < request_pipeline {
                let available = PeerRequestPieces {
                    available: &handle.peer_has,
                    ledger: transfer_ledger,
                    conn: transfer_conn,
                };
                let (req, mode) = match picker.pick(&available) {
                    Some(req) => (req, ReserveMode::Exclusive),
                    None => {
                        let Some(req) = picker.pick_endgame(&available, &handle.requested) else {
                            break;
                        };
                        (req, ReserveMode::Endgame)
                    }
                };
                let block = BlockExtent::new(req.piece, req.begin, req.length);
                let wire_block = match plane {
                    Plane::V1 => Some(block),
                    Plane::V2 => hybrid_geometry
                        .as_ref()
                        .and_then(|geometry| geometry.canonical_v2_block_for_v1(block)),
                };
                let synthesize_padding = wire_block.is_none()
                    && plane == Plane::V2
                    && hybrid_geometry
                        .as_ref()
                        .and_then(|geometry| geometry.v1().block_content_ranges(block).ok())
                        .is_some_and(|ranges| {
                            !ranges.is_empty() && ranges.iter().all(|range| range.content.pad)
                        });
                if wire_block.is_none() && !synthesize_padding {
                    picker.cancel_request(req.piece as usize, req.begin);
                    debug!(
                        component = "transfer",
                        operation = "map_hybrid_download_request",
                        torrent = %self.info_hash_hex,
                        peer = %peer,
                        piece = req.piece,
                        begin = req.begin,
                        result = "deferred",
                        "picker candidate has no matching extent on the negotiated peer plane"
                    );
                    break;
                }
                let Some(memory_lease) =
                    resources.try_acquire(MemoryClass::PeerBuffer, u64::from(req.length))
                else {
                    memory_retry = true;
                    picker.cancel_request(req.piece as usize, req.begin);
                    break;
                };
                if !Self::ensure_transfer_piece_memory(
                    transfer_ledger,
                    transfer_piece_memory_leases,
                    resources,
                    req.piece,
                ) {
                    memory_retry = true;
                    picker.cancel_request(req.piece as usize, req.begin);
                    break;
                }
                if let Err(error) = transfer_ledger.reserve_peer(transfer_conn, block, &mode) {
                    picker.cancel_request(req.piece as usize, req.begin);
                    if transfer_ledger.piece_progress(req.piece).is_none() {
                        transfer_piece_memory_leases.remove(&req.piece);
                    }
                    debug!(
                        component = "transfer",
                        operation = "reserve_download_block",
                        torrent = %self.info_hash_hex,
                        peer = %peer,
                        piece = req.piece,
                        begin = req.begin,
                        result = "deferred",
                        reason = ?error,
                        "shared transfer ledger refused a picker candidate"
                    );
                    break;
                }
                let rate_grant = if let Some(wire_block) = wire_block {
                    match network_budget
                        .try_acquire_download(rate_peer, u64::from(wire_block.length))
                    {
                        Ok(RateAdmissionAttempt::Granted(grant)) => Some(grant),
                        Ok(RateAdmissionAttempt::Wait(delay)) => {
                            transfer_ledger.on_reject_peer(transfer_conn, block);
                            picker.cancel_request(req.piece as usize, req.begin);
                            if transfer_ledger.piece_progress(req.piece).is_none() {
                                transfer_piece_memory_leases.remove(&req.piece);
                            }
                            drop(memory_lease);
                            rate_wait_delay = Some(delay);
                            rate_demand_waiting = true;
                            break;
                        }
                        Ok(RateAdmissionAttempt::WaitForChange) => {
                            transfer_ledger.on_reject_peer(transfer_conn, block);
                            picker.cancel_request(req.piece as usize, req.begin);
                            if transfer_ledger.piece_progress(req.piece).is_none() {
                                transfer_piece_memory_leases.remove(&req.piece);
                            }
                            drop(memory_lease);
                            rate_demand_waiting = true;
                            break;
                        }
                        Err(error) => {
                            transfer_ledger.on_reject_peer(transfer_conn, block);
                            picker.cancel_request(req.piece as usize, req.begin);
                            if transfer_ledger.piece_progress(req.piece).is_none() {
                                transfer_piece_memory_leases.remove(&req.piece);
                            }
                            drop(memory_lease);
                            rate_admission_error = Some(error.to_string());
                            break;
                        }
                    }
                } else {
                    None
                };
                let source_permit = if wire_block.is_some() {
                    match source_admission
                        .as_ref()
                        .and_then(|admission| admission.try_acquire(rate_peer))
                    {
                        Some(permit) => Some(permit),
                        None => {
                            transfer_ledger.on_reject_peer(transfer_conn, block);
                            picker.cancel_request(req.piece as usize, req.begin);
                            if transfer_ledger.piece_progress(req.piece).is_none() {
                                transfer_piece_memory_leases.remove(&req.piece);
                            }
                            drop(memory_lease);
                            drop(rate_grant);
                            rate_wait_delay = Some(Duration::from_millis(50));
                            break;
                        }
                    }
                } else {
                    None
                };
                if handle
                    .cmd_tx
                    .try_send(PeerCommand::Request {
                        request: req,
                        download_generation: handle.download_generation,
                        memory_lease,
                        rate_grant,
                        source_permit,
                    })
                    .is_err()
                {
                    transfer_ledger.on_reject_peer(transfer_conn, block);
                    queue_full = queue_full.saturating_add(1);
                    picker.cancel_request(req.piece as usize, req.begin);
                    break;
                }
                handle.outstanding += 1;
                handle.requested.push(req);
            }
        }
        if let Some(error) = rate_admission_error {
            warn!(
                component = "transfer",
                operation = "admit_download_request",
                torrent = %self.info_hash_hex,
                peer = %peer,
                result = "deferred",
                error = %error,
                "download request could not reserve its rate-tree peer"
            );
            let deadline = Instant::now() + Duration::from_secs(1);
            self.download_rate_wake = Some(
                self.download_rate_wake
                    .map_or(deadline, |current| current.min(deadline)),
            );
        }
        if memory_retry || memory_headroom_blocked {
            self.peer_request_memory_retry_pending = true;
        }
        if memory_pipeline < PEER_REQUEST_PIPELINE_NORMAL {
            self.peer_request_window_reductions =
                self.peer_request_window_reductions.saturating_add(1);
        }
        if !rate_demand_waiting {
            // A previous denial can stop being runnable when the peer's
            // window fills, useful work disappears, or another admission
            // path makes the refill complete without another rate wait.
            self.network_budget.retire_download_demand(rate_peer);
        }
        if rate_demand_waiting {
            self.rate_waiting_peers.insert(peer);
        } else {
            self.rate_waiting_peers.remove(&peer);
        }
        if let Some(wait) = rate_wait_delay {
            let deadline = Instant::now() + wait;
            self.download_rate_wake = Some(
                self.download_rate_wake
                    .map_or(deadline, |current| current.min(deadline)),
            );
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    pub(super) async fn retry_memory_denied_peer_requests(&mut self) {
        if !self.peer_request_memory_retry_pending {
            return;
        }
        self.peer_request_memory_retry_pending = false;
        if self.paused {
            return;
        }
        let peers: Vec<SocketAddr> = self.active_peers.keys().copied().collect();
        for peer in peers {
            self.refill_peer_requests(peer).await;
        }
    }

    /// Retry only peers that were parked on rate admission after a change to
    /// the picker or transfer ledger can make their request useful again.
    pub(super) async fn retry_rate_waiting_peers(&mut self) {
        if self.paused || self.rate_waiting_peers.is_empty() {
            return;
        }
        let peers: Vec<SocketAddr> = self.rate_waiting_peers.drain().collect();
        for peer in peers {
            if self.active_peers.contains_key(&peer) {
                self.refill_peer_requests(peer).await;
            }
        }
    }

    pub(super) fn ensure_pending_transfer_piece(&mut self, piece: u32) -> &mut PendingPieceWork {
        if !self.pending_transfer_pieces.contains_key(&piece) {
            self.next_transfer_generation = self
                .next_transfer_generation
                .checked_add(1)
                .expect("torrent transfer-attempt generation exhausted");
            let generation = self.next_transfer_generation;
            self.pending_transfer_pieces.insert(
                piece,
                PendingPieceWork {
                    generation,
                    ..PendingPieceWork::default()
                },
            );
        }
        self.pending_transfer_pieces
            .get_mut(&piece)
            .expect("transfer work was inserted or already existed")
    }

    pub(super) async fn handle_block(&mut self, event: LeasedBlockEvent) {
        self.handle_block_with_owner(event, None, None).await;
    }

    fn reject_transfer_block(&mut self, conn: ConnectionId, block: BlockExtent, peer_owned: bool) {
        if peer_owned {
            self.transfer_ledger.on_reject_peer(conn, block);
        } else {
            self.transfer_ledger.on_reject(conn, block);
        }
    }

    async fn handle_block_with_owner(
        &mut self,
        event: LeasedBlockEvent,
        transfer_conn: Option<ConnectionId>,
        peer: Option<SocketAddr>,
    ) {
        let piece = event.block.piece;
        let offset = event.block.offset;
        let block_length = u32::try_from(event.block.data.len()).unwrap_or(u32::MAX);
        let network_bytes = event
            .network_bytes
            .unwrap_or_else(|| u64::from(block_length));
        let transfer_block = BlockExtent::new(piece, offset, block_length);
        let accepted_at = self.transfer_now();
        let response_delay = event.response_delay_nanos;
        if !self.picker.is_piece_in_progress(piece as usize) {
            if let Some(conn) = transfer_conn {
                self.reject_transfer_block(conn, transfer_block, peer.is_some());
            }
            debug!(
                component = "torrent",
                operation = "receive_block",
                torrent = %self.info_hash_hex,
                piece,
                offset,
                result = "ignored",
                reason = "piece_not_in_progress",
                "dropping a late block after the piece request state was released"
            );
            return;
        }
        if self.picker.is_block_received(piece as usize, offset)
            || self.pending_transfer_blocks.contains_key(&(piece, offset))
        {
            if let Some(conn) = transfer_conn {
                self.reject_transfer_block(conn, transfer_block, peer.is_some());
            }
            debug!(
                component = "torrent",
                operation = "receive_block",
                torrent = %self.info_hash_hex,
                piece,
                offset,
                result = "ignored",
                reason = "duplicate_block",
                "dropping a duplicate block already accepted for this piece"
            );
            return;
        }
        if self
            .pending_transfer_pieces
            .get(&piece)
            .is_some_and(|work| work.failed)
        {
            if let Some(conn) = transfer_conn {
                self.reject_transfer_block(conn, transfer_block, peer.is_some());
            }
            self.picker.cancel_request(piece as usize, offset);
            return;
        }
        if let Err(error) =
            validate_padding_block(&self.piece_map, piece, offset, &event.block.data)
        {
            warn!(
                component = "torrent",
                operation = "receive_block",
                torrent = %self.info_hash_hex,
                piece,
                offset,
                result = "rejected",
                error = %error,
                "peer supplied non-zero or malformed BEP 47 padding data"
            );
            if let Some(conn) = transfer_conn {
                self.reject_transfer_block(conn, transfer_block, peer.is_some());
            }
            self.picker.cancel_request(piece as usize, offset);
            let has_in_flight_writes =
                if let Some(work) = self.pending_transfer_pieces.get_mut(&piece) {
                    work.failed = true;
                    work.writes_in_flight > 0
                } else {
                    false
                };
            if !has_in_flight_writes {
                self.fail_piece_transfer(piece);
            }
            return;
        }
        let aggregate_piece_write = self.can_aggregate_piece_write(piece);
        if !aggregate_piece_write && self.transfer_jobs.len() >= MAX_TRANSFER_COMPLETION_JOBS {
            // The peer has already delivered the block, but retaining another
            // payload would exceed this torrent's storage-work bound. Return
            // both owners so the block can be requested again.
            if let Some(conn) = transfer_conn {
                self.reject_transfer_block(conn, transfer_block, peer.is_some());
            }
            self.picker.cancel_request(piece as usize, offset);
            return;
        }
        if let Some(conn) = transfer_conn {
            let outcome = if peer.is_some() {
                self.transfer_ledger
                    .on_block_peer_piece_affine(conn, transfer_block)
            } else {
                self.transfer_ledger.on_block(conn, transfer_block)
            };
            match outcome {
                ReceiveOutcome::Accepted { actions, .. } => {
                    // The ledger returns one exact cancel action for every
                    // other owner of this block. Keep duplicate cancellation
                    // here instead of rescanning every peer's request vector
                    // on the per-block hot path.
                    self.apply_transfer_actions(actions);
                    if let Some(peer) = peer {
                        if let Some(handle) = self.active_peers.get_mut(&peer) {
                            if let Some(delay) = response_delay {
                                handle.request_window.on_response_delay(delay);
                            }
                            handle
                                .request_window
                                .on_delivery(network_bytes, accepted_at);
                        }
                    }
                }
                ReceiveOutcome::Duplicate | ReceiveOutcome::IgnoredForPieceAffinity => {
                    self.picker.cancel_request(piece as usize, offset);
                    return;
                }
                ReceiveOutcome::StaleConnection
                | ReceiveOutcome::Unsolicited
                | ReceiveOutcome::Invalid(_) => {
                    self.picker.cancel_request(piece as usize, offset);
                    return;
                }
            }
        }
        if aggregate_piece_write {
            if let Err(e) = self.record_piece_block(&event.block).await {
                warn!(
                    component = "torrent",
                    operation = "assemble_piece",
                    torrent = %self.info_hash_hex,
                    piece,
                    offset,
                    result = "error",
                    error = %e,
                    "failed to assemble in-memory piece for verification"
                );
                self.remove_piece_assembly(piece);
                self.fail_piece_transfer(piece);
                return;
            }
            self.record_download(event.network_bytes.unwrap_or(event.block.data.len() as u64))
                .await;
            let complete = self.picker.block_received_pending(piece as usize, offset);
            if complete {
                let work = self.ensure_pending_transfer_piece(piece);
                work.aggregate_write = true;
                work.verify_ready = true;
            } else {
                self.pending_transfer_pieces.remove(&piece);
            }
            self.start_ready_transfer_jobs();
            if !complete && !self.picker.is_complete() {
                self.persist_progress_throttled(false).await;
            }
            return;
        }

        let work = self.ensure_pending_transfer_piece(piece);
        let generation = work.generation;
        work.aggregate_write = false;
        work.writes_in_flight = work.writes_in_flight.saturating_add(1);
        self.pending_transfer_blocks
            .insert((piece, offset), generation);

        let length = event.block.data.len() as u64;
        let downloaded_bytes = event.network_bytes.unwrap_or(length);
        let context = self.transfer_io_context();
        self.transfer_jobs.push(Box::pin(async move {
            let result = write_transfer_block(&context, event)
                .await
                .map_err(|error| error.to_string());
            TransferCompletion::BlockWritten {
                piece,
                generation,
                offset,
                downloaded_bytes,
                result,
            }
        }));
    }

    pub(super) fn start_ready_transfer_jobs(&mut self) {
        if self.transfer_jobs.len() >= MAX_TRANSFER_COMPLETION_JOBS {
            return;
        }
        let ready_pieces: Vec<u32> = self
            .pending_transfer_pieces
            .iter()
            .filter_map(|(&piece, work)| {
                (work.writes_in_flight == 0
                    && !work.failed
                    && !work.verify_in_flight
                    && (work.verify_ready || work.aggregate_write_ready))
                    .then_some(piece)
            })
            .collect();
        let mut ready_pieces = ready_pieces;
        ready_pieces.sort_unstable();
        for piece in ready_pieces {
            if self.transfer_jobs.len() >= MAX_TRANSFER_COMPLETION_JOBS {
                break;
            }
            let Some(work) = self.pending_transfer_pieces.get(&piece) else {
                continue;
            };
            let writing_aggregate = work.aggregate_write_ready;
            let aggregate_piece = work.aggregate_write;
            let generation = work.generation;
            let verified_payload = work.verified_payload.clone();
            let assembled = if !writing_aggregate && aggregate_piece {
                self.piece_assemblies.get(&piece).and_then(|assembly| {
                    assembly
                        .completed_data
                        .as_ref()
                        .cloned()
                        .map(|data| (data, assembly._memory_lease.as_ref().map(Arc::clone)))
                })
            } else {
                None
            };
            let Some(work) = self.pending_transfer_pieces.get_mut(&piece) else {
                continue;
            };
            if !writing_aggregate && aggregate_piece && assembled.is_none() {
                // An assembly may have been spilled to disk while waiting for
                // another bounded job slot. Its bytes are now verified from
                // the payload files and need no second aggregate write.
                work.aggregate_write = false;
            }
            work.verify_ready = false;
            work.aggregate_write_ready = false;
            work.verify_in_flight = true;

            let context = self.transfer_io_context();
            if writing_aggregate {
                let Some((data, lease)) = verified_payload else {
                    self.fail_piece_transfer(piece);
                    continue;
                };
                self.transfer_jobs.push(Box::pin(async move {
                    let result = write_transfer_piece(&context, piece, data, lease)
                        .await
                        .map_err(|error| error.to_string());
                    TransferCompletion::AggregatePieceWritten {
                        piece,
                        generation,
                        result,
                    }
                }));
            } else {
                let hybrid_v2 = self.hybrid_v2.clone();
                if assembled.is_some() {
                    self.completed_piece_verify_from_memory =
                        self.completed_piece_verify_from_memory.saturating_add(1);
                } else {
                    self.completed_piece_verify_from_disk =
                        self.completed_piece_verify_from_disk.saturating_add(1);
                }
                self.transfer_jobs.push(Box::pin(async move {
                    let result = verify_transfer_piece(
                        context,
                        hybrid_v2,
                        piece,
                        assembled
                            .clone()
                            .map(|(data, lease)| (data.clone(), lease.clone())),
                    )
                    .await;
                    TransferCompletion::PieceVerified {
                        piece,
                        generation,
                        result,
                        assembled,
                    }
                }));
            }
        }
    }

    async fn hold_transfer(&mut self, reason: String) {
        if self.paused {
            return;
        }
        self.paused = true;
        self.recheck_restore_state = Some(TorrentState::Paused);
        self.cancel_tracker_announces();
        if let Some(mut entry) = self.registry.write().await.get_mut(&self.info_hash_hex) {
            entry.error_message = Some(reason);
        }
        let _ = self.set_state_checked(TorrentState::Error).await;
        self.save_fastresume(false).await;
    }

    pub(super) async fn handle_transfer_completion(&mut self, completion: TransferCompletion) {
        match completion {
            TransferCompletion::BlockWritten {
                piece,
                generation,
                offset,
                downloaded_bytes,
                result,
            } => {
                let coordinate = (piece, offset);
                let block_generation = self.pending_transfer_blocks.get(&coordinate).copied();
                let current_generation = self
                    .pending_transfer_pieces
                    .get(&piece)
                    .map(|work| work.generation);
                if block_generation != Some(generation) || current_generation != Some(generation) {
                    if block_generation == Some(generation) {
                        self.pending_transfer_blocks.remove(&coordinate);
                    }
                    if result.is_ok() {
                        self.note_data_write();
                        self.record_download(downloaded_bytes).await;
                    }
                    debug!(
                        component = "storage",
                        operation = "apply_block_completion",
                        torrent = %self.info_hash_hex,
                        piece,
                        offset,
                        generation,
                        result = "ignored",
                        reason = "stale_transfer_generation",
                        "ignoring a block completion from a replaced piece attempt"
                    );
                    self.start_ready_transfer_jobs();
                    return;
                }
                self.pending_transfer_blocks.remove(&coordinate);
                let Some(work) = self.pending_transfer_pieces.get_mut(&piece) else {
                    return;
                };
                let succeeded = result.is_ok();
                let error = result.err();
                let failure = error
                    .as_ref()
                    .map(|error| format!("Download stopped on disk write failure: {error}"));
                work.writes_in_flight = work.writes_in_flight.saturating_sub(1);
                if let Some(error) = error {
                    work.failed = true;
                    warn!(
                        component = "storage",
                        operation = "write_block",
                        torrent = %self.info_hash_hex,
                        piece,
                        offset,
                        result = "error",
                        error = %error,
                        "block write failed"
                    );
                }
                let accept_written_block = succeeded && !work.failed;
                let failed_after_drain = work.failed && work.writes_in_flight == 0;

                if succeeded {
                    self.note_data_write();
                    self.record_download(downloaded_bytes).await;
                }
                let mut complete_piece = false;
                if accept_written_block {
                    complete_piece = self.picker.block_received_pending(piece as usize, offset);
                    if complete_piece {
                        if let Some(work) = self.pending_transfer_pieces.get_mut(&piece) {
                            work.verify_ready = true;
                        }
                    }
                }

                let clear_partial_state =
                    self.pending_transfer_pieces
                        .get(&piece)
                        .is_some_and(|work| {
                            !work.failed
                                && work.writes_in_flight == 0
                                && !work.verify_ready
                                && !work.verify_in_flight
                                && !work.aggregate_write_ready
                        });
                if clear_partial_state && !complete_piece {
                    self.pending_transfer_pieces.remove(&piece);
                }

                if let Some(message) = failure {
                    self.hold_transfer(message).await;
                }
                if failed_after_drain {
                    self.fail_piece_transfer(piece);
                } else {
                    self.start_ready_transfer_jobs();
                    if !complete_piece && !self.picker.is_complete() {
                        self.persist_progress_throttled(false).await;
                    }
                }
            }
            TransferCompletion::PieceVerified {
                piece,
                generation,
                result,
                assembled,
            } => {
                if self
                    .pending_transfer_pieces
                    .get(&piece)
                    .map(|work| work.generation)
                    != Some(generation)
                {
                    debug!(
                        component = "storage",
                        operation = "apply_piece_verification",
                        torrent = %self.info_hash_hex,
                        piece,
                        generation,
                        result = "ignored",
                        reason = "stale_transfer_generation",
                        "ignoring verification from a replaced piece attempt"
                    );
                    self.start_ready_transfer_jobs();
                    return;
                }
                let Some(work) = self.pending_transfer_pieces.get_mut(&piece) else {
                    return;
                };
                work.verify_in_flight = false;
                let aggregate_piece = work.aggregate_write;
                let force_checkpoint = match result {
                    VerifyResult::Valid if aggregate_piece => {
                        if let Some(work) = self.pending_transfer_pieces.get_mut(&piece) {
                            work.aggregate_write_ready = true;
                            work.verified_payload = assembled;
                        }
                        self.start_ready_transfer_jobs();
                        false
                    }
                    VerifyResult::Valid => {
                        self.integrity_strikes = 0;
                        self.finish_verified_piece(piece).await;
                        false
                    }
                    VerifyResult::Invalid => {
                        warn!(piece, torrent = %self.info_hash_hex, "piece verification failed");
                        self.integrity_strikes = self.integrity_strikes.saturating_add(1);
                        if self.integrity_strikes >= 3 {
                            self.hold_transfer(
                                "Repeated invalid pieces. Check sources before resuming.".into(),
                            )
                            .await;
                        }
                        self.fail_piece_transfer(piece);
                        true
                    }
                    VerifyResult::Missing { file_index, reason } => {
                        warn!(
                            piece,
                            file_index,
                            reason = %reason,
                            torrent = %self.info_hash_hex,
                            "piece verification could not read data"
                        );
                        self.fail_piece_transfer(piece);
                        true
                    }
                };
                if !self.picker.is_complete() {
                    // A failed complete-piece verification can invalidate a
                    // previously trusted resume bit. Record that correction
                    // even when this is the actor's first checkpoint window.
                    self.persist_progress_throttled(force_checkpoint).await;
                }
            }
            TransferCompletion::AggregatePieceWritten {
                piece,
                generation,
                result,
            } => {
                if self
                    .pending_transfer_pieces
                    .get(&piece)
                    .map(|work| work.generation)
                    != Some(generation)
                {
                    if result.is_ok() {
                        self.note_data_write();
                    }
                    debug!(
                        component = "storage",
                        operation = "apply_aggregate_write_completion",
                        torrent = %self.info_hash_hex,
                        piece,
                        generation,
                        result = "ignored",
                        reason = "stale_transfer_generation",
                        "ignoring aggregate write completion from a replaced piece attempt"
                    );
                    self.start_ready_transfer_jobs();
                    return;
                }
                match result {
                    Ok(()) => {
                        self.note_data_write();
                        self.integrity_strikes = 0;
                        self.finish_verified_piece(piece).await;
                        if !self.picker.is_complete() {
                            self.persist_progress_throttled(false).await;
                        }
                    }
                    Err(error) => {
                        warn!(
                            component = "storage",
                            operation = "write_completed_piece",
                            torrent = %self.info_hash_hex,
                            piece,
                            result = "error",
                            error = %error,
                            "completed piece write failed"
                        );
                        self.hold_transfer(format!(
                            "Download stopped on disk write failure: {error}"
                        ))
                        .await;
                        self.fail_piece_transfer(piece);
                        self.persist_progress_throttled(false).await;
                    }
                }
            }
        }
        self.start_ready_transfer_jobs();
    }

    pub(super) fn fail_piece_transfer(&mut self, piece: u32) {
        let (_, actions) = self.transfer_ledger.piece_failed_with_actions(piece);
        self.apply_transfer_actions(actions);
        self.release_transfer_piece_memory(piece);
        self.picker.reject_piece(piece as usize);
        self.restored_partial_pieces.remove(&piece);
        self.remove_piece_assembly(piece);
        if let Some(work) = self.pending_transfer_pieces.remove(&piece) {
            self.pending_transfer_blocks
                .retain(|_, generation| *generation != work.generation);
        }
    }

    async fn finish_verified_piece(&mut self, piece: u32) {
        let actions = self.transfer_ledger.mark_have(piece);
        self.apply_transfer_actions(actions);
        self.release_transfer_piece_memory(piece);
        self.picker.mark_have(piece as usize);
        self.restored_partial_pieces.remove(&piece);
        self.remove_piece_assembly(piece);
        if let Some(work) = self.pending_transfer_pieces.remove(&piece) {
            self.pending_transfer_blocks
                .retain(|_, generation| *generation != work.generation);
        }
        self.dirty_pieces_since_barrier.insert(piece);
        info!(
            component = "torrent",
            operation = "complete_piece",
            torrent = %self.info_hash_hex,
            piece,
            result = "ok",
            "piece complete"
        );
        self.send_have_to_peers(piece).await;
        if self.picker.is_complete() {
            self.on_download_complete().await;
        }
    }

    pub(super) fn can_aggregate_piece_write(&self, piece: u32) -> bool {
        self.piece_length(piece)
            .map(|len| {
                len as usize <= self.piece_assembly_soft_cap_bytes
                    && !self.restored_partial_pieces.contains(&piece)
            })
            .unwrap_or(false)
    }

    pub(super) async fn record_piece_block(&mut self, block: &BlockEvent) -> anyhow::Result<()> {
        let len = self.piece_length(block.piece)? as usize;
        if len > self.piece_assembly_soft_cap_bytes {
            return Ok(());
        }

        let inserted = if self.piece_assemblies.contains_key(&block.piece) {
            false
        } else {
            let memory_lease = reserve_piece_assembly_bytes(&self.resources, len)?;
            self.piece_assembly_bytes = self.piece_assembly_bytes.saturating_add(len);
            self.piece_assemblies.insert(
                block.piece,
                PieceAssembly::with_memory_lease(len, memory_lease),
            );
            true
        };

        let result = self
            .piece_assemblies
            .get_mut(&block.piece)
            .expect("piece assembly inserted or already present")
            .insert(block.offset, &block.data);
        if result.is_err() && inserted {
            self.remove_piece_assembly(block.piece);
        }
        result?;
        self.enforce_piece_assembly_budget(block.piece).await;
        Ok(())
    }

    pub(super) fn remove_piece_assembly(&mut self, piece: u32) {
        if let Some(assembly) = self.piece_assemblies.remove(&piece) {
            self.piece_assembly_bytes = self.piece_assembly_bytes.saturating_sub(assembly.len());
        }
    }

    pub(super) fn clear_piece_assemblies(&mut self) {
        let discarded_pieces = self.piece_assemblies.keys().copied().collect::<Vec<_>>();
        self.piece_assemblies.clear();
        self.piece_assembly_bytes = 0;
        // In-memory assemblies contain the only copy of partial blocks when
        // aggregation is enabled. Any clear that is not preceded by a
        // successful fastresume flush must also release the picker's partial
        // reservations, otherwise a later peer can be asked only for the
        // missing suffix while the discarded prefix is no longer available.
        for piece in discarded_pieces {
            self.fail_piece_transfer(piece);
        }
    }

    pub(super) async fn enforce_piece_assembly_budget(&mut self, current_piece: u32) {
        let evicted = evict_piece_assemblies_to_budget(
            &mut self.piece_assemblies,
            &mut self.piece_assembly_bytes,
            current_piece,
            MAX_IN_MEMORY_PIECE_ASSEMBLIES,
            self.piece_assembly_soft_cap_bytes,
        );
        self.piece_assembly_evictions = self
            .piece_assembly_evictions
            .saturating_add(evicted.len() as u64);
        for (piece, assembly) in evicted {
            // The assembly is the only copy of these blocks. Re-requesting
            // them would spend network bytes, picker state and time to undo a
            // memory bound, so spill what was received into the payload files
            // through the same direct-write path restored partial pieces use.
            // The picker keeps its received state and the piece completes by
            // verifying from disk.
            let mut spilled = true;
            let received_blocks = match assembly.into_received_blocks(piece) {
                Ok(blocks) => blocks,
                Err(error) => {
                    warn!(
                        component = "storage",
                        operation = "spill_piece_assembly",
                        torrent = %self.info_hash_hex,
                        piece,
                        result = "error",
                        error = %error,
                        "could not reserve memory to spill an evicted piece assembly"
                    );
                    spilled = false;
                    Vec::new()
                }
            };
            for (offset, data) in received_blocks {
                if let Err(error) = self.write_leased_block(&data).await {
                    warn!(
                        component = "storage",
                        operation = "spill_piece_assembly",
                        torrent = %self.info_hash_hex,
                        piece,
                        offset,
                        result = "error",
                        error = %error,
                        "failed to spill an evicted piece assembly; re-requesting its blocks"
                    );
                    spilled = false;
                    break;
                }
            }
            if spilled {
                self.restored_partial_pieces.insert(piece);
            } else {
                // Dropping the assembly while leaving the picker's
                // received-bit state intact would make the next block
                // recreate an incomplete zero-filled assembly. Fall back to
                // requesting the affected blocks again.
                self.fail_piece_transfer(piece);
            }
        }
    }

    pub(super) async fn send_have_to_peers(&mut self, piece: u32) {
        if self.super_seeding && self.picker.is_complete() {
            return;
        }
        let v2_piece_has_content = self.plane_piece_has_content(Plane::V2, piece);
        let peers: Vec<SocketAddr> = self.active_peers.keys().copied().collect();
        let mut queue_full = 0u64;
        for peer in peers {
            if let Some(handle) = self.active_peers.get_mut(&peer) {
                if handle.plane == Plane::V2 && !v2_piece_has_content {
                    continue;
                }
                if !Self::try_send_have(&handle.cmd_tx, &mut handle.pending_have, piece) {
                    queue_full = queue_full.saturating_add(1);
                }
            }
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    pub(super) fn retry_pending_peer_controls(&mut self) {
        let mut queue_full = 0u64;
        for handle in self.active_peers.values_mut() {
            while let Some(piece) = handle.pending_have.first_set_u32() {
                match handle.cmd_tx.try_send(PeerCommand::Have(piece)) {
                    Ok(()) => handle.pending_have.set(piece as usize, false),
                    Err(_) => {
                        queue_full = queue_full.saturating_add(1);
                        break;
                    }
                }
            }
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    pub(super) fn try_send_have(
        tx: &mpsc::Sender<PeerCommand>,
        pending: &mut PieceBitmap,
        piece: u32,
    ) -> bool {
        match tx.try_send(PeerCommand::Have(piece)) {
            Ok(()) => {
                pending.set(piece as usize, false);
                true
            }
            Err(_) => {
                pending.set(piece as usize, true);
                false
            }
        }
    }

    pub(super) fn merge_unique_block_requests(
        mut requests: Vec<BlockRequest>,
        additional: Vec<BlockRequest>,
    ) -> Vec<BlockRequest> {
        let mut seen = requests
            .iter()
            .map(|request| (request.piece, request.begin))
            .collect::<HashSet<_>>();
        for request in additional {
            if seen.insert((request.piece, request.begin)) {
                requests.push(request);
            }
        }
        requests
    }

    pub(super) fn reconcile_fast_choke_requests(
        actor_requested: Vec<BlockRequest>,
        peer_outstanding: Vec<BlockRequest>,
    ) -> (Vec<BlockRequest>, Vec<BlockRequest>) {
        let peer_coordinates = peer_outstanding
            .iter()
            .map(|request| (request.piece, request.begin))
            .collect::<std::collections::HashSet<_>>();
        let actor_coordinates = actor_requested
            .iter()
            .map(|request| (request.piece, request.begin))
            .collect::<std::collections::HashSet<_>>();
        let mut on_wire = Vec::new();
        let mut cancel = Vec::new();
        for request in actor_requested {
            if peer_coordinates.contains(&(request.piece, request.begin)) {
                on_wire.push(request);
            } else {
                cancel.push(request);
            }
        }
        for request in peer_outstanding {
            if !actor_coordinates.contains(&(request.piece, request.begin)) {
                on_wire.push(request);
            }
        }
        (on_wire, cancel)
    }

    pub(super) async fn drain_transfer_jobs(&mut self) {
        while let Some(completion) = self.transfer_jobs.next().await {
            self.handle_transfer_completion(completion).await;
        }
    }

    pub(super) async fn shutdown_peers(&mut self) {
        if self.shutting_down_peers {
            return;
        }
        self.shutting_down_peers = true;
        self.rate_waiting_peers.clear();
        self.close_webseed_transfer_connection();
        // Accepted transfer writes and hashes own their payload leases and
        // piece generation until completion. Drain them before resetting the
        // picker or changing file policy so no completion can cross that
        // boundary.
        self.drain_transfer_jobs().await;
        let handles: Vec<PeerShutdownHandle> = self
            .active_peers
            .values_mut()
            .map(|peer| {
                (
                    peer.cmd_tx.clone(),
                    peer.peer_task.take(),
                    peer.upload_control.clone(),
                    peer.shutdown_control.clone(),
                    peer.transfer_conn,
                    Arc::clone(&peer.upload_accounting),
                )
            })
            .collect();

        for peer in self.active_peers.values() {
            remove_peer_availability(&mut self.picker.availability, &peer.peer_has);
        }
        for (tx, peer_task, upload_control, shutdown_control, transfer_conn, _) in &handles {
            upload_control.cancel();
            shutdown_control.cancel();
            self.network_budget
                .remove_transfer_peer(TransferPeerId::new(
                    self.transfer_rate_torrent,
                    *transfer_conn,
                ));
            self.transfer_ledger.disconnect_peer(*transfer_conn);
            let _ = tx.try_send(PeerCommand::Shutdown);
            if let Some(peer_task) = peer_task {
                peer_task.abort();
            }
        }
        let mut uploaded = 0u64;
        for (_, peer_task, _, _, _, pending_uploaded_bytes) in handles {
            if let Some(peer_task) = peer_task {
                peer_task.join().await;
            }
            uploaded = uploaded.saturating_add(
                pending_uploaded_bytes
                    .pending_uploaded_bytes
                    .swap(0, Ordering::Relaxed),
            );
        }
        if uploaded != 0 {
            self.last_upload_at = Instant::now();
            self.update_transfer(uploaded, true).await;
        }
        self.active_peers.clear();
        self.peer_owner = None;
        self.picker.reset_outstanding_requests();
        self.clear_piece_assemblies();
        self.pending_transfer_blocks.clear();
        self.pending_transfer_pieces.clear();
        while self.peer_event_rx.try_recv().is_ok() {}
        while self.peer_disconnect_rx.try_recv().is_ok() {}
        self.shutting_down_peers = false;
    }

    /// A ban update can race a full torrent command queue. Re-check the
    /// authoritative policy on a timer so an active connection is eventually
    /// evicted even if the best-effort control message was not enqueued.
    pub(super) async fn evict_banned_peers(&mut self) {
        if self.active_peers.is_empty() {
            return;
        }
        let registry = self.registry.read().await;
        let victims = self
            .active_peers
            .keys()
            .copied()
            .filter(|peer| registry.is_peer_banned(*peer))
            .collect::<Vec<_>>();
        drop(registry);
        for peer in victims {
            self.evict_peer(peer).await;
        }
    }

    pub(super) async fn record_download(&mut self, bytes: u64) {
        self.update_transfer(bytes, false).await;
    }

    pub(super) async fn flush_pending_upload_accounting(&mut self) {
        let mut uploaded = 0u64;
        for handle in self.active_peers.values_mut() {
            let bytes = handle
                .upload_accounting
                .pending_uploaded_bytes
                .swap(0, Ordering::Relaxed);
            if bytes != 0 {
                record_peer_transfer(handle, true, bytes);
                uploaded = uploaded.saturating_add(bytes);
            }
        }
        if uploaded != 0 {
            self.record_upload(uploaded).await;
        }
    }

    pub(super) async fn record_upload(&mut self, bytes: u64) {
        self.last_upload_at = Instant::now();
        let transfer_totals = self.update_transfer(bytes, true).await;
        self.enforce_seed_limits_with_totals(transfer_totals).await;
    }

    pub(super) async fn update_transfer(&mut self, bytes: u64, upload: bool) -> (u64, u64) {
        let mut reg = self.registry.write().await;
        let Some(mut entry) = reg.get_mut(&self.info_hash_hex) else {
            return (0, 0);
        };
        if upload {
            entry.stats.add_upload(bytes);
        } else {
            entry.stats.add_download(bytes);
        }
        self.transfer_stats_dirty = true;
        (entry.stats.uploaded, entry.stats.downloaded)
    }

    pub(super) async fn enforce_seed_limits(&mut self) {
        if self.paused || !self.picker.is_complete() {
            return;
        }
        let (uploaded, downloaded) = self.transfer_snapshot().await;
        self.enforce_seed_limits_with_totals((uploaded, downloaded))
            .await;
    }

    async fn enforce_seed_limits_with_totals(&mut self, (uploaded, downloaded): (u64, u64)) {
        if self.paused || !self.picker.is_complete() {
            return;
        }
        let ratio_reached = self
            .seed_ratio_limit
            .is_some_and(|limit| downloaded > 0 && (uploaded as f64 / downloaded as f64) >= limit);
        let idle_reached = self.seed_idle_limit.is_some_and(|limit| {
            self.seeding_started_at
                .is_some_and(|started| started.elapsed() >= limit)
                && self.last_upload_at.elapsed() >= limit
        });
        let elapsed_reached = self.seed_clock.reached(self.seeding_started_at);
        if !(ratio_reached || idle_reached || elapsed_reached) {
            return;
        }
        let previous_recheck_restore_state = self.recheck_restore_state;
        self.paused = true;
        self.recheck_restore_state = Some(TorrentState::Paused);
        self.cancel_tracker_announces();
        self.announce_stopped_with_control_deadline().await;
        self.save_fastresume(false).await;
        self.shutdown_peers().await;
        match self.set_state_checked(TorrentState::Paused).await {
            Ok(()) => {
                self.tracker_event = TrackerEvent::Started;
            }
            Err(error) => {
                self.paused = false;
                self.recheck_restore_state = previous_recheck_restore_state;
                self.restart_tracker_session();
                warn!(
                    component = "torrent",
                    operation = "seed_limit",
                    torrent = %self.info_hash_hex,
                    result = "error",
                    error = %error,
                    "failed to persist seed-limit pause; retaining active state"
                );
                return;
            }
        }
        info!(
            component = "torrent",
            operation = "seed_limit",
            torrent = %self.info_hash_hex,
            ratio_reached,
            elapsed_reached,
            idle_reached,
            result = "paused",
            "torrent paused after reaching its seeding limit"
        );
    }

    pub(super) async fn transfer_snapshot(&mut self) -> (u64, u64) {
        let reg = self.registry.read().await;
        reg.get(&self.info_hash_hex)
            .map(|entry| (entry.stats.uploaded, entry.stats.downloaded))
            .unwrap_or((0, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_piece_selection_respects_hybrid_ownership_without_restricting_v1() {
        for hybrid in [false, true] {
            let piece_length = u64::from(MAX_BLOCK_SIZE) * 2;
            let path = SafeRelPath::from_name("selection.bin", false).unwrap();
            let v1 = Arc::new(
                PieceMap::new(
                    piece_length,
                    vec![FileSpan {
                        file_index: 0,
                        path: path.clone(),
                        content_offset: 0,
                        length: piece_length * 2,
                    }],
                )
                .unwrap(),
            );
            let mut ledger = TransferLedger::new_bounded(Arc::clone(&v1), 4);
            if hybrid {
                let v2 = Arc::new(
                    V2PieceMap::new(
                        piece_length,
                        vec![V2FileSpan {
                            file_index: 0,
                            path,
                            piece_offset: 0,
                            length: piece_length * 2,
                            pad: false,
                        }],
                    )
                    .unwrap(),
                );
                assert!(ledger.attach_hybrid_geometry(Arc::new(HybridGeometry::new(v1, v2))));
            }
            let mut picker = PiecePicker::new(2, piece_length as u32, piece_length as u32);
            picker.availability.add_have(0);
            picker.availability.add_have(1);
            let bitmap = PieceBitmap::from_bools(&[true, true]);
            let first = ledger.try_connect(4).unwrap();
            let second = ledger.try_connect(4).unwrap();
            let request = picker.pick(&bitmap).unwrap();
            ledger
                .reserve_peer(
                    first,
                    BlockExtent::new(request.piece, request.begin, request.length),
                    &ReserveMode::Exclusive,
                )
                .unwrap();
            let candidates = PeerRequestPieces {
                available: &bitmap,
                ledger: &ledger,
                conn: second,
            };
            assert_eq!(
                picker.useful_missing_for_peer(&candidates, 8),
                if hybrid { 2 } else { 3 }
            );
            let next = picker.pick(&candidates).unwrap();
            assert_eq!(request.piece == next.piece, !hybrid);
            ledger
                .reserve_peer(
                    second,
                    BlockExtent::new(next.piece, next.begin, next.length),
                    &ReserveMode::Exclusive,
                )
                .expect("selection must satisfy the ownership rule");
            if hybrid {
                let next_first = picker
                    .pick(&PeerRequestPieces {
                        available: &bitmap,
                        ledger: &ledger,
                        conn: first,
                    })
                    .unwrap();
                assert_eq!(next_first.piece, request.piece);
            }
        }
    }
}
