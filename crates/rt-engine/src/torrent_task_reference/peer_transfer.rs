//! Peer protocol events, block scheduling, piece assembly, and transfer accounting.
//! Torrent state and storage completion remain ordered by the task actor.

use super::*;

impl TorrentTask {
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
            PeerEvent::Bitfield {
                peer,
                pieces,
                _memory_lease,
                ..
            } => {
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
                let outstanding = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.download_generation = download_generation;
                    handle.choked = true;
                    let requested = std::mem::take(&mut handle.requested);
                    if fast_negotiated {
                        let (on_wire, not_sent) =
                            Self::reconcile_fast_choke_requests(requested, outstanding);
                        handle.outstanding = on_wire.len();
                        handle.requested = on_wire;
                        not_sent
                    } else {
                        handle.outstanding = 0;
                        Self::merge_unique_block_requests(requested, outstanding)
                    }
                } else {
                    outstanding
                };
                for req in outstanding {
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
            }
            PeerEvent::Interested { peer, .. } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.interested = true;
                }
            }
            PeerEvent::NotInterested { peer, .. } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.interested = false;
                }
            }
            PeerEvent::Piece { peer, block, .. } => {
                // A peer task can race shutdown and leave one final block in
                // the bounded event channel. Once its handle is gone, that
                // block is stale and must not be written after a recheck or a
                // storage move has switched the torrent's filesystem state.
                let Some(handle) = self.active_peers.get_mut(&peer) else {
                    return;
                };
                handle.outstanding = handle.outstanding.saturating_sub(1);
                remove_requested_block(
                    &mut handle.requested,
                    block.block.piece,
                    block.block.offset,
                );
                record_peer_transfer(handle, false, block.len() as u64);
                self.handle_block(block).await;
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::RequestRejected { peer, rejected, .. } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.outstanding = handle.outstanding.saturating_sub(1);
                    remove_requested_block(&mut handle.requested, rejected.piece, rejected.begin);
                }
                self.picker
                    .cancel_request(rejected.piece as usize, rejected.begin);
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::Uploaded { peer, bytes, .. } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    record_peer_transfer(handle, true, bytes);
                }
                self.record_upload(bytes).await;
            }
            PeerEvent::Disconnected {
                peer, outstanding, ..
            } => {
                // The peer loop's view can omit commands still queued in its
                // mailbox. Union it with the engine's view so a disconnect
                // cannot strand picker reservations, while deduplicating the
                // same coordinate reported by both sides.
                let outstanding = if let Some(handle) = self.active_peers.get_mut(&peer) {
                    let requested = std::mem::take(&mut handle.requested);
                    Self::merge_unique_block_requests(requested, outstanding)
                } else {
                    outstanding
                };
                if let Some(handle) = self.active_peers.get(&peer) {
                    remove_peer_availability(&mut self.picker.availability, &handle.peer_has);
                }
                for req in outstanding {
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
                self.active_peers.remove(&peer);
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
                    self.picker.cancel_request(req.piece as usize, req.begin);
                }
                self.refill_peer_requests(peer).await;
            }
            PeerEvent::ExtendedHandshake {
                peer,
                ut_metadata_id,
                ut_pex_id,
                metadata_size,
                ..
            } => {
                if let Some(handle) = self.active_peers.get_mut(&peer) {
                    handle.ut_metadata_id = ut_metadata_id;
                    handle.ut_pex_id = ut_pex_id;
                    handle.metadata_size = metadata_size;
                }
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
        self.refill_download_tokens();
        let mut download_tokens = self.download_tokens;
        let download_limited = self.download_limit_bytes_per_sec.is_some();
        let other_peers_outstanding: usize = self
            .active_peers
            .iter()
            .filter(|(addr, _)| **addr != peer)
            .map(|(_, other)| other.outstanding)
            .sum();
        let Some(handle) = self.active_peers.get_mut(&peer) else {
            return;
        };
        if handle.choked {
            return;
        }

        let memory_pipeline = memory_aware_request_pipeline(
            self.piece_assembly_bytes,
            self.piece_assembly_soft_cap_bytes,
        );
        let request_pipeline = adaptive_request_pipeline(
            memory_pipeline,
            peer_rate(handle.download_rate, handle.download_rate_window_started) as f64,
            other_peers_outstanding,
        );
        if memory_pipeline < PEER_REQUEST_PIPELINE_NORMAL {
            self.peer_request_window_reductions =
                self.peer_request_window_reductions.saturating_add(1);
        }

        let mut queue_full = 0u64;
        // Bytes the bucket was short by when refilling had to stop.
        let mut tokens_missing = None;
        while handle.outstanding < request_pipeline {
            let req = match self.picker.pick(&handle.peer_has) {
                Some(req) => req,
                None => {
                    let Some(req) = self
                        .picker
                        .pick_endgame(&handle.peer_has, &handle.requested)
                    else {
                        break;
                    };
                    req
                }
            };
            if download_limited && download_tokens < u64::from(req.length) {
                self.picker.cancel_request(req.piece as usize, req.begin);
                tokens_missing = Some(u64::from(req.length) - download_tokens);
                break;
            }
            let Some(memory_lease) = self
                .resources
                .try_acquire(MemoryClass::PeerBuffer, u64::from(req.length))
            else {
                self.peer_request_memory_retry_pending = true;
                self.picker.cancel_request(req.piece as usize, req.begin);
                break;
            };
            if handle
                .cmd_tx
                .try_send(PeerCommand::Request {
                    request: req,
                    download_generation: handle.download_generation,
                    memory_lease,
                })
                .is_err()
            {
                queue_full = queue_full.saturating_add(1);
                self.picker.cancel_request(req.piece as usize, req.begin);
                break;
            }
            if download_limited {
                download_tokens = download_tokens.saturating_sub(u64::from(req.length));
            }
            handle.outstanding += 1;
            handle.requested.push(req);
        }
        if download_limited {
            self.download_tokens = download_tokens;
        }
        if let (Some(missing), Some(limit)) = (tokens_missing, self.download_limit_bytes_per_sec) {
            // Wake exactly when the missing bytes have refilled, so a rate
            // below one block per second still makes progress.
            let wait = Duration::from_secs_f64(missing as f64 / limit as f64)
                .max(Duration::from_millis(1));
            let deadline = Instant::now() + wait;
            self.download_token_wake = Some(
                self.download_token_wake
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
        let piece = event.block.piece;
        let offset = event.block.offset;
        if !self.picker.is_piece_in_progress(piece as usize) {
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
                self.picker.reject_piece(piece as usize);
                self.pending_transfer_pieces.remove(&piece);
                return;
            }
            self.record_download(event.block.data.len() as u64).await;
            let complete = self.picker.block_received_pending(piece as usize, offset);
            self.cancel_endgame_duplicates(BlockRequest {
                piece,
                begin: offset,
                length: event.block.data.len() as u32,
            });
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

        if self.transfer_jobs.len() >= MAX_TRANSFER_COMPLETION_JOBS {
            // The peer has already delivered the block, but retaining another
            // payload would exceed this torrent's storage-work bound. Return
            // the picker reservation so the block can be requested again.
            self.picker.cancel_request(piece as usize, offset);
            return;
        }
        let work = self.ensure_pending_transfer_piece(piece);
        let generation = work.generation;
        work.aggregate_write = false;
        work.writes_in_flight = work.writes_in_flight.saturating_add(1);
        self.pending_transfer_blocks
            .insert((piece, offset), generation);

        let length = event.block.data.len() as u64;
        let context = self.transfer_io_context();
        self.transfer_jobs.push(Box::pin(async move {
            let result = write_transfer_block(&context, event)
                .await
                .map_err(|error| error.to_string());
            TransferCompletion::BlockWritten {
                piece,
                generation,
                offset,
                length,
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
                length,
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
                        self.record_download(length).await;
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
                    self.record_download(length).await;
                }
                let mut complete_piece = false;
                if accept_written_block {
                    complete_piece = self.picker.block_received_pending(piece as usize, offset);
                    self.cancel_endgame_duplicates(BlockRequest {
                        piece,
                        begin: offset,
                        length: u32::try_from(length).unwrap_or(u32::MAX),
                    });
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
        self.picker.reject_piece(piece as usize);
        self.restored_partial_pieces.remove(&piece);
        self.remove_piece_assembly(piece);
        if let Some(work) = self.pending_transfer_pieces.remove(&piece) {
            self.pending_transfer_blocks
                .retain(|_, generation| *generation != work.generation);
        }
    }

    async fn finish_verified_piece(&mut self, piece: u32) {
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
            self.picker.reject_piece(piece as usize);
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
                self.picker.reject_piece(piece as usize);
            }
        }
    }

    pub(super) async fn send_have_to_peers(&mut self, piece: u32) {
        if self.super_seeding && self.picker.is_complete() {
            return;
        }
        let peers: Vec<SocketAddr> = self.active_peers.keys().copied().collect();
        let mut queue_full = 0u64;
        for peer in peers {
            if let Some(handle) = self.active_peers.get_mut(&peer) {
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

    /// Ask every other peer that has this accepted block outstanding to stop
    /// sending a duplicate. The peer loop retains an on-wire response lease
    /// until Piece, Reject, timeout, or disconnect because Cancel can race a
    /// response already in flight.
    pub(super) fn cancel_endgame_duplicates(&mut self, accepted: BlockRequest) {
        let mut queue_full = 0u64;
        for handle in self.active_peers.values() {
            let owns_request = handle.requested.iter().any(|request| {
                request.piece == accepted.piece
                    && request.begin == accepted.begin
                    && request.length == accepted.length
            });
            if owns_request
                && handle
                    .cmd_tx
                    .try_send(PeerCommand::Cancel { request: accepted })
                    .is_err()
            {
                queue_full = queue_full.saturating_add(1);
            }
        }
        self.peer_command_queue_full = self.peer_command_queue_full.saturating_add(queue_full);
    }

    pub(super) fn download_tokens_available(&mut self, bytes: u32) -> bool {
        self.refill_download_tokens();
        if self.download_limit_bytes_per_sec.is_none() {
            return true;
        }
        self.download_tokens >= u64::from(bytes)
    }

    pub(super) fn try_consume_download_tokens(&mut self, bytes: u32) -> bool {
        self.refill_download_tokens();
        let Some(limit) = self.download_limit_bytes_per_sec else {
            return true;
        };
        consume_download_tokens(&mut self.download_tokens, limit, u64::from(bytes))
    }

    pub(super) fn refill_download_tokens(&mut self) {
        let now = Instant::now();
        let Some(limit) = self.download_limit_bytes_per_sec else {
            self.download_tokens = u64::MAX;
            self.download_tokens_updated = now;
            return;
        };
        let elapsed = now.saturating_duration_since(self.download_tokens_updated);
        self.download_tokens_updated = now;
        let refill = (elapsed.as_secs_f64() * limit as f64).floor() as u64;
        self.download_tokens = self
            .download_tokens
            .saturating_add(refill)
            .min(download_bucket_capacity(limit));
    }

    pub(super) async fn drain_transfer_jobs(&mut self) {
        while let Some(completion) = self.transfer_jobs.next().await {
            self.handle_transfer_completion(completion).await;
        }
    }

    pub(super) async fn shutdown_peers(&mut self) {
        // Accepted transfer writes and hashes own their payload leases and
        // piece generation until completion. Drain them before resetting the
        // picker or changing file policy so no completion can cross that
        // boundary.
        self.drain_transfer_jobs().await;
        let handles: Vec<(
            mpsc::Sender<PeerCommand>,
            Option<tokio::task::AbortHandle>,
            RateLimitCancellation,
            RateLimitCancellation,
        )> = self
            .active_peers
            .values()
            .map(|peer| {
                (
                    peer.cmd_tx.clone(),
                    peer.abort.clone(),
                    peer.upload_control.clone(),
                    peer.shutdown_control.clone(),
                )
            })
            .collect();

        for peer in self.active_peers.values() {
            remove_peer_availability(&mut self.picker.availability, &peer.peer_has);
        }
        for (tx, abort, upload_control, shutdown_control) in handles {
            upload_control.cancel();
            shutdown_control.cancel();
            let _ = tx.try_send(PeerCommand::Shutdown);
            if let Some(abort) = abort {
                abort.abort();
            }
        }
        self.active_peers.clear();
        self.picker.reset_outstanding_requests();
        self.clear_piece_assemblies();
        self.pending_transfer_blocks.clear();
        self.pending_transfer_pieces.clear();
        while self.peer_event_rx.try_recv().is_ok() {}
        while self.peer_disconnect_rx.try_recv().is_ok() {}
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
            self.evict_peer(peer);
        }
    }

    pub(super) async fn record_download(&mut self, bytes: u64) {
        self.update_transfer(bytes, false).await;
    }

    pub(super) async fn record_upload(&mut self, bytes: u64) {
        self.last_upload_at = Instant::now();
        self.update_transfer(bytes, true).await;
        self.enforce_seed_limits().await;
    }

    pub(super) async fn update_transfer(&mut self, bytes: u64, upload: bool) {
        let mut reg = self.registry.write().await;
        let Some(mut entry) = reg.get_mut(&self.info_hash_hex) else {
            return;
        };
        if upload {
            entry.stats.add_upload(bytes);
        } else {
            entry.stats.add_download(bytes);
        }
        self.transfer_stats_dirty = true;
    }

    pub(super) async fn enforce_seed_limits(&mut self) {
        if self.paused || !self.picker.is_complete() {
            return;
        }
        let (uploaded, downloaded) = self.transfer_snapshot().await;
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
        let registry = Arc::clone(&self.registry);
        let info_hash_hex = self.info_hash_hex.clone();
        let reg = registry.read().await;
        reg.get(&info_hash_hex)
            .map(|entry| (entry.stats.uploaded, entry.stats.downloaded))
            .unwrap_or((0, 0))
    }
}
