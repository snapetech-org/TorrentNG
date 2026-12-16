//! Negotiated peer-protocol request obligations (NET-105).
//!
//! Advertising the Fast extension (BEP 6) is a contract, not a bandwidth
//! hint: every request a peer sends us must end in a Piece or a Reject, a
//! choke no longer implicitly discards requests, and requests for
//! allowed-fast pieces survive a choke. Without Fast, the legacy rules apply:
//! excess or choked requests are dropped silently and a choke clears the
//! queue. This module is the pure state machine for the *inbound* half (what
//! peers ask of us); the outbound half (what we asked) lives in the ledger.
//!
//! The wire obligation does not depend on the hash plane. Live v1, pure-v2,
//! and hybrid peer loops use this owner after translating v2 requests to the
//! actor's canonical v1 coordinates and projecting replies back to the wire.

use std::collections::{HashSet, VecDeque};

use super::coords::{BlockExtent, BLOCK_SIZE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    Choked,
    PieceNotHeld,
    QueueFull,
    /// The requested range cannot be served (read failed, content changed).
    Unavailable,
    /// We started choking this peer.
    ChokeTransition,
    /// The peer cancelled it.
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundDecision {
    /// Admitted: it will be served.
    Queue,
    /// Fast negotiated: answer with Reject Request.
    Reject(RejectReason),
    /// Legacy peer: no answer exists; drop silently.
    Drop(RejectReason),
    /// Already queued or being served; answered once, not again.
    Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reject {
    pub block: BlockExtent,
    pub reason: RejectReason,
}

/// Outcome of attempting to serve a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Served {
    /// A Piece was sent.
    Sent,
    /// It could not be served (read error, content moved, shutdown).
    Failed,
    /// We started choking while it was in flight and the data was dropped.
    Discarded,
}

#[derive(Debug)]
pub struct InboundObligations {
    fast: bool,
    /// We are choking this peer.
    choked: bool,
    allowed_fast: HashSet<u32>,
    /// Reads occupy the prefix, followed by waiting requests in FIFO order.
    /// Starting a read moves the boundary without copying the coordinates.
    queue: VecDeque<BlockExtent>,
    in_service_len: usize,
    /// Deep pipelines get a duplicate index. Keep it across refills so that
    /// oscillating around the threshold cannot repeatedly rebuild the table.
    index: Option<HashSet<BlockExtent>>,
    max_outstanding: usize,
}

const LINEAR_LIMIT: usize = 64;

impl InboundObligations {
    pub fn new(fast_negotiated: bool, max_outstanding: usize) -> Self {
        Self {
            fast: fast_negotiated,
            choked: true,
            allowed_fast: HashSet::new(),
            queue: VecDeque::new(),
            index: None,
            in_service_len: 0,
            max_outstanding,
        }
    }

    pub fn fast_negotiated(&self) -> bool {
        self.fast
    }

    pub fn is_choked(&self) -> bool {
        self.choked
    }

    pub fn queued_len(&self) -> usize {
        self.queue.len() - self.in_service_len
    }

    pub fn in_service_len(&self) -> usize {
        self.in_service_len
    }

    /// Number of unique queued and in-service request obligations.
    pub fn outstanding_len(&self) -> usize {
        self.queue.len()
    }

    pub fn allow_fast(&mut self, piece: u32) {
        self.allowed_fast.insert(piece);
    }

    pub fn is_allowed_fast(&self, piece: u32) -> bool {
        self.fast && self.allowed_fast.contains(&piece)
    }

    fn refuse(&self, reason: RejectReason) -> InboundDecision {
        if self.fast {
            InboundDecision::Reject(reason)
        } else {
            InboundDecision::Drop(reason)
        }
    }

    fn request_decision(&self, block: BlockExtent, have_piece: bool) -> InboundDecision {
        let duplicate = match &self.index {
            Some(index) => index.contains(&block),
            None => self.queue.contains(&block),
        };
        if duplicate {
            return InboundDecision::Duplicate;
        }
        if block.length == 0 || block.length > BLOCK_SIZE {
            return self.refuse(RejectReason::Unavailable);
        }
        if self.choked && !self.is_allowed_fast(block.piece) {
            return self.refuse(RejectReason::Choked);
        }
        if !have_piece {
            return self.refuse(RejectReason::PieceNotHeld);
        }
        if self.queue.len() >= self.max_outstanding {
            return self.refuse(RejectReason::QueueFull);
        }
        InboundDecision::Queue
    }

    /// Whether this request would add a new queued obligation. Runtime
    /// adapters use this to reserve metadata memory before mutating the FIFO
    /// and request index.
    pub fn would_queue(&self, block: BlockExtent, have_piece: bool) -> bool {
        self.request_decision(block, have_piece) == InboundDecision::Queue
    }

    /// A request arrived. `have_piece` is whether we can serve its piece.
    pub fn on_request(&mut self, block: BlockExtent, have_piece: bool) -> InboundDecision {
        self.on_request_with_memory_admission(block, have_piece, true)
    }

    /// Runtime adapters can refuse a logically valid request when its bounded
    /// bookkeeping allocation could not be admitted. The protocol response
    /// matches the ordinary queue-full path for Fast and legacy peers.
    pub fn on_request_with_memory_admission(
        &mut self,
        block: BlockExtent,
        have_piece: bool,
        memory_admitted: bool,
    ) -> InboundDecision {
        self.on_request_with_admission(block, have_piece, |_| memory_admitted)
    }

    /// Admit a request while allowing the runtime adapter to lease its
    /// bookkeeping capacity. The callback runs only for a valid new request,
    /// after protocol checks and duplicate detection have completed.
    pub(crate) fn on_request_with_admission(
        &mut self,
        block: BlockExtent,
        have_piece: bool,
        admit_memory: impl FnOnce(usize) -> bool,
    ) -> InboundDecision {
        let decision = self.request_decision(block, have_piece);
        if decision != InboundDecision::Queue {
            return decision;
        }
        let required_slots = self.queue.len().saturating_add(1);
        if !admit_memory(required_slots) {
            return self.refuse(RejectReason::QueueFull);
        }
        // Reserve only after the lease succeeds. Publish a new index only
        // once it has room for every existing obligation plus this request.
        if self.queue.try_reserve(1).is_err() {
            return self.refuse(RejectReason::QueueFull);
        }
        if let Some(index) = &mut self.index {
            if index.try_reserve(1).is_err() {
                return self.refuse(RejectReason::QueueFull);
            }
            index.insert(block);
        } else if required_slots > LINEAR_LIMIT {
            let mut index = HashSet::new();
            if index.try_reserve(required_slots).is_err() {
                return self.refuse(RejectReason::QueueFull);
            }
            index.extend(self.queue.iter().copied());
            index.insert(block);
            self.index = Some(index);
        }
        self.queue.push_back(block);
        InboundDecision::Queue
    }

    /// The peer cancelled. A queued request is removed; under Fast it is
    /// answered with a Reject (harmless if the peer already forgot it, and
    /// it keeps the one-answer-per-request rule unconditional). A request
    /// already being served finishes normally.
    pub fn on_cancel(&mut self, block: BlockExtent) -> Option<Reject> {
        if self
            .index
            .as_ref()
            .is_some_and(|index| !index.contains(&block))
        {
            return None;
        }
        // A repeated cancellation of an active read should stop in the
        // bounded prefix, even when thousands of requests are waiting.
        let pos = self.queue.iter().position(|&b| b == block)?;
        if pos < self.in_service_len {
            return None;
        }
        self.queue.remove(pos);
        if let Some(index) = &mut self.index {
            index.remove(&block);
        }
        self.fast.then_some(Reject {
            block,
            reason: RejectReason::Cancelled,
        })
    }

    /// We now choke the peer. Returns the rejects to send (Fast) for queued
    /// requests that do not survive; allowed-fast requests stay queued.
    /// Requests already in service are resolved by their `finish` result.
    pub fn on_local_choke(&mut self) -> Vec<Reject> {
        self.choked = true;
        if !self.fast {
            // Legacy Choke implicitly ends even reads that have started.
            self.close();
            return Vec::new();
        }
        let mut rejects = Vec::new();
        let mut active = self.in_service_len;
        self.queue.retain(|block| {
            if active != 0 {
                active -= 1;
                return true;
            }
            if self.allowed_fast.contains(&block.piece) {
                return true;
            }
            if let Some(index) = &mut self.index {
                index.remove(block);
            }
            rejects.push(Reject {
                block: *block,
                reason: RejectReason::ChokeTransition,
            });
            false
        });
        rejects
    }

    pub fn on_local_unchoke(&mut self) {
        self.choked = false;
    }

    /// The request `next_request` would return, without dequeuing it.
    pub fn peek_request(&self) -> Option<BlockExtent> {
        self.queue.get(self.in_service_len).copied()
    }

    /// Next request to serve, if any.
    pub fn next_request(&mut self) -> Option<BlockExtent> {
        let next = self.peek_request()?;
        if self.choked && !self.is_allowed_fast(next.piece) {
            return None;
        }
        self.in_service_len += 1;
        Some(next)
    }

    // Only the bounded set of active reads can be requeued or retired.
    fn active_position(&self, block: &BlockExtent) -> Option<usize> {
        self.queue
            .range(..self.in_service_len)
            .position(|b| b == block)
    }

    /// Return an in-service request to the front of the queue when a
    /// cancellable rate wait ends before storage work can finish. Its
    /// obligation stays live and it keeps its original priority relative to
    /// requests accepted later.
    pub fn requeue_front(&mut self, block: BlockExtent) -> bool {
        let Some(pos) = self.active_position(&block) else {
            return false;
        };
        self.in_service_len -= 1;
        if pos != self.in_service_len {
            self.queue.remove(pos);
            self.queue.insert(self.in_service_len, block);
        }
        true
    }

    /// Whether the data for an in-service request may still be sent: we must
    /// not send a Piece to a peer we have since choked (except allowed-fast).
    pub fn may_send(&self, block: &BlockExtent) -> bool {
        self.active_position(block).is_some() && (!self.choked || self.is_allowed_fast(block.piece))
    }

    /// Check an ordered batch in one pass. A second read group, or one
    /// that completed out of order, can start elsewhere in the active prefix.
    pub(crate) fn may_send_group(&self, blocks: impl Iterator<Item = BlockExtent>) -> bool {
        blocks.enumerate().all(|(i, block)| {
            (i < self.in_service_len && self.queue[i] == block
                || self.active_position(&block).is_some())
                && (!self.choked || self.is_allowed_fast(block.piece))
        })
    }

    /// Retire complete frames. Drain an ordered run once, falling back to
    /// exact active membership for skipped, stale or reordered completions.
    pub(crate) fn finish_sent_group(&mut self, blocks: impl Iterator<Item = BlockExtent>) {
        let mut prefix = 0;
        for block in blocks {
            if prefix < self.in_service_len && self.queue[prefix] == block {
                prefix += 1;
            } else {
                self.retire_prefix(prefix);
                prefix = 0;
                self.finish(block, Served::Sent);
            }
        }
        self.retire_prefix(prefix);
    }

    fn retire_prefix(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.in_service_len -= count;
        let retired = self.queue.drain(..count);
        if let Some(index) = &mut self.index {
            for block in retired {
                index.remove(&block);
            }
        }
    }

    /// Resolve an in-service request. A Fast peer gets a Reject for anything
    /// that did not end in a Piece.
    pub fn finish(&mut self, block: BlockExtent, served: Served) -> Option<Reject> {
        let pos = self.active_position(&block)?;
        self.queue.remove(pos);
        self.in_service_len -= 1;
        if let Some(index) = &mut self.index {
            index.remove(&block);
        }
        match (served, self.fast) {
            (Served::Sent, _) => None,
            (Served::Failed, true) => Some(Reject {
                block,
                reason: RejectReason::Unavailable,
            }),
            (Served::Discarded, true) => Some(Reject {
                block,
                reason: RejectReason::ChokeTransition,
            }),
            (_, false) => None,
        }
    }

    /// Connection closed: every outstanding obligation ends with it.
    pub fn close(&mut self) -> usize {
        let outstanding = self.queue.len();
        self.queue.clear();
        if let Some(index) = &mut self.index {
            index.clear();
        }
        self.in_service_len = 0;
        outstanding
    }

    /// Every admitted request is in exactly one of queued / in service.
    pub fn check_invariants(&self) -> Result<(), String> {
        if self.in_service_len > self.queue.len() || self.queue.len() > self.max_outstanding {
            return Err("invalid request queue bounds".into());
        }
        let unique: HashSet<_> = self.queue.iter().copied().collect();
        if unique.len() != self.queue.len() {
            return Err("duplicate request obligation".into());
        }
        match &self.index {
            None if self.queue.len() > LINEAR_LIMIT => return Err("missing request index".into()),
            Some(index) if index != &unique => {
                return Err("request index disagrees with queue".into())
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(piece: u32) -> BlockExtent {
        BlockExtent::new(piece, 0, 16 * 1024)
    }

    #[test]
    fn fast_peer_gets_an_answer_for_every_refusal() {
        let mut fast = InboundObligations::new(true, 2);
        // Choked: rejected, not dropped.
        assert_eq!(
            fast.on_request(b(1), true),
            InboundDecision::Reject(RejectReason::Choked)
        );
        fast.on_local_unchoke();
        assert_eq!(
            fast.on_request(b(1), false),
            InboundDecision::Reject(RejectReason::PieceNotHeld)
        );
        assert_eq!(fast.on_request(b(1), true), InboundDecision::Queue);
        assert_eq!(fast.on_request(b(2), true), InboundDecision::Queue);
        assert_eq!(
            fast.on_request(b(3), true),
            InboundDecision::Reject(RejectReason::QueueFull)
        );
    }

    #[test]
    fn legacy_peer_refusals_are_silent_drops() {
        let mut legacy = InboundObligations::new(false, 1);
        assert_eq!(
            legacy.on_request(b(1), true),
            InboundDecision::Drop(RejectReason::Choked)
        );
        legacy.on_local_unchoke();
        assert_eq!(legacy.on_request(b(1), true), InboundDecision::Queue);
        assert_eq!(
            legacy.on_request(b(2), true),
            InboundDecision::Drop(RejectReason::QueueFull)
        );
        // A choke clears the queue and sends nothing.
        assert!(legacy.on_local_choke().is_empty());
        assert_eq!(legacy.queued_len(), 0);
    }

    #[test]
    fn invalid_wire_lengths_are_rejected_for_fast_and_dropped_for_legacy() {
        let mut fast = InboundObligations::new(true, 8);
        let mut legacy = InboundObligations::new(false, 8);
        fast.on_local_unchoke();
        legacy.on_local_unchoke();

        for length in [0, BLOCK_SIZE + 1] {
            let block = BlockExtent::new(3, 0, length);
            assert_eq!(
                fast.on_request(block, true),
                InboundDecision::Reject(RejectReason::Unavailable)
            );
            assert_eq!(
                legacy.on_request(block, true),
                InboundDecision::Drop(RejectReason::Unavailable)
            );
        }
        assert_eq!(fast.queued_len(), 0);
        assert_eq!(legacy.queued_len(), 0);
    }

    #[test]
    fn duplicates_are_answered_once() {
        let mut ob = InboundObligations::new(true, 8);
        ob.on_local_unchoke();
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Queue);
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Duplicate);
        let block = ob.next_request().unwrap();
        assert_eq!(ob.on_request(block, true), InboundDecision::Duplicate);
        assert_eq!(ob.finish(block, Served::Sent), None);
        // Once served, the same coordinates are a fresh request.
        assert_eq!(ob.on_request(block, true), InboundDecision::Queue);
    }

    #[test]
    fn admission_leases_memory_once_after_protocol_and_duplicate_checks() {
        let mut ob = InboundObligations::new(true, 2);
        ob.on_local_unchoke();

        let mut reservations = Vec::new();
        assert_eq!(
            ob.on_request_with_admission(b(1), true, |slots| {
                reservations.push(slots);
                true
            }),
            InboundDecision::Queue
        );
        assert_eq!(reservations, [1]);

        let mut duplicate_requested_memory = false;
        assert_eq!(
            ob.on_request_with_admission(b(1), true, |_| {
                duplicate_requested_memory = true;
                true
            }),
            InboundDecision::Duplicate
        );
        assert!(!duplicate_requested_memory);

        let mut rejected_requested_memory = false;
        assert_eq!(
            ob.on_request_with_admission(b(3), false, |_| {
                rejected_requested_memory = true;
                true
            }),
            InboundDecision::Reject(RejectReason::PieceNotHeld)
        );
        assert!(!rejected_requested_memory);
        ob.check_invariants().unwrap();
    }

    #[test]
    fn duplicate_at_capacity_stays_a_duplicate_and_total_work_is_bounded() {
        let mut ob = InboundObligations::new(true, 2);
        ob.on_local_unchoke();
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Queue);
        assert_eq!(ob.on_request(b(2), true), InboundDecision::Queue);
        assert_eq!(ob.next_request(), Some(b(1)));
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Duplicate);
        assert_eq!(
            ob.on_request(b(3), true),
            InboundDecision::Reject(RejectReason::QueueFull)
        );
        ob.check_invariants().unwrap();
    }

    #[test]
    fn choke_rejects_queued_requests_but_keeps_allowed_fast() {
        let mut ob = InboundObligations::new(true, 8);
        ob.allow_fast(7);
        ob.on_local_unchoke();
        ob.on_request(b(1), true);
        ob.on_request(b(7), true);
        let rejects = ob.on_local_choke();
        assert_eq!(
            rejects,
            vec![Reject {
                block: b(1),
                reason: RejectReason::ChokeTransition
            }]
        );
        assert_eq!(ob.queued_len(), 1, "the allowed-fast request survives");
        // While choked, allowed-fast pieces are still admitted.
        // The allowed-fast request is still queued, so a repeat is a duplicate;
        // a *new* allowed-fast request is admitted even while choked.
        assert_eq!(ob.on_request(b(7), true), InboundDecision::Duplicate);
        ob.allow_fast(8);
        assert_eq!(ob.on_request(b(8), true), InboundDecision::Queue);
        assert_eq!(ob.next_request(), Some(b(7)));
        assert!(ob.may_send(&b(7)));
        ob.check_invariants().unwrap();
    }

    #[test]
    fn data_is_not_sent_to_a_peer_choked_mid_read() {
        let mut ob = InboundObligations::new(true, 8);
        ob.on_local_unchoke();
        ob.on_request(b(1), true);
        let block = ob.next_request().unwrap();
        assert!(ob.may_send(&block));
        ob.on_local_choke();
        assert!(!ob.may_send(&block));
        // The discarded read is still answered under Fast.
        assert_eq!(
            ob.finish(block, Served::Discarded),
            Some(Reject {
                block,
                reason: RejectReason::ChokeTransition
            })
        );
    }

    #[test]
    fn legacy_choke_ends_in_service_obligations_without_rejects() {
        let mut ob = InboundObligations::new(false, 8);
        ob.on_local_unchoke();
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Queue);
        let block = ob.next_request().unwrap();
        assert_eq!(ob.in_service_len(), 1);

        assert!(ob.on_local_choke().is_empty());
        assert_eq!(ob.in_service_len(), 0);
        assert_eq!(ob.finish(block, Served::Failed), None);
        ob.check_invariants().unwrap();
    }

    #[test]
    fn failed_reads_are_rejected_for_fast_and_silent_for_legacy() {
        let mut fast = InboundObligations::new(true, 8);
        let mut legacy = InboundObligations::new(false, 8);
        for ob in [&mut fast, &mut legacy] {
            ob.on_local_unchoke();
            ob.on_request(b(1), true);
        }
        let fb = fast.next_request().unwrap();
        let lb = legacy.next_request().unwrap();
        assert_eq!(
            fast.finish(fb, Served::Failed),
            Some(Reject {
                block: fb,
                reason: RejectReason::Unavailable
            })
        );
        assert_eq!(legacy.finish(lb, Served::Failed), None);
    }

    #[test]
    fn cancel_removes_a_queued_request_and_fast_still_answers_it() {
        let mut fast = InboundObligations::new(true, 8);
        fast.on_local_unchoke();
        fast.on_request(b(1), true);
        assert_eq!(
            fast.on_cancel(b(1)),
            Some(Reject {
                block: b(1),
                reason: RejectReason::Cancelled
            })
        );
        assert_eq!(fast.on_cancel(b(1)), None);
        assert_eq!(fast.queued_len(), 0);
        fast.check_invariants().unwrap();
    }

    #[test]
    fn interrupted_in_service_request_can_be_requeued_without_losing_its_obligation() {
        let mut ob = InboundObligations::new(true, 8);
        ob.on_local_unchoke();
        assert_eq!(ob.on_request(b(1), true), InboundDecision::Queue);
        assert_eq!(ob.on_request(b(2), true), InboundDecision::Queue);

        let first = ob.next_request().unwrap();
        assert_eq!(first, b(1));
        assert_eq!(ob.on_cancel(first), None, "in-service work remains owed");
        assert!(ob.requeue_front(first));
        assert_eq!(ob.queued_len(), 2);
        assert_eq!(ob.in_service_len(), 0);
        assert_eq!(ob.next_request(), Some(first));
        assert_eq!(ob.finish(first, Served::Sent), None);
        assert_eq!(ob.next_request(), Some(b(2)));
        ob.check_invariants().unwrap();
    }

    #[test]
    fn closing_ends_every_obligation() {
        let mut ob = InboundObligations::new(true, 8);
        ob.on_local_unchoke();
        ob.on_request(b(1), true);
        ob.on_request(b(2), true);
        ob.next_request();
        assert_eq!(ob.close(), 2);
        assert_eq!(ob.queued_len() + ob.in_service_len(), 0);
    }
    #[test]
    fn group_retirement_handles_skips_and_never_retires_a_waiting_request() {
        let mut peer = InboundObligations::new(true, 6);
        peer.on_local_unchoke();
        for i in 0..6 {
            assert_eq!(peer.on_request(b(i), true), InboundDecision::Queue);
        }
        for i in 0..5 {
            assert_eq!(peer.next_request(), Some(b(i)));
        }
        assert!(peer.may_send_group([b(2), b(3)].into_iter()));
        assert!(!peer.may_send_group([b(4), b(5)].into_iter()));
        assert!(!peer.may_send_group([b(0), b(9)].into_iter()));
        assert_eq!(peer.on_cancel(b(2)), None);
        // Two completed frames, a skipped read and a completion from the
        // following group. A stale frame cannot consume the queued suffix.
        peer.finish_sent_group([b(0), b(1), b(4), b(1), b(5)].into_iter());
        assert_eq!((peer.in_service_len(), peer.queued_len()), (2, 1));
        assert_eq!(peer.peek_request(), Some(b(5)));
        assert!(peer.requeue_front(b(2)));
        assert_eq!(peer.peek_request(), Some(b(2)));
        assert!(peer.may_send(&b(3)));
        assert!(!peer.may_send(&b(2)));
        assert_eq!(peer.next_request(), Some(b(2)));
        peer.finish_sent_group([b(2), b(3)].into_iter());
        assert_eq!(peer.next_request(), Some(b(5)));
        assert_eq!(peer.close(), 1);
        peer.check_invariants().unwrap();
    }

    #[test]
    fn deep_index_promotes_only_on_admission_and_tracks_wrapped_refills() {
        let limit = LINEAR_LIMIT as u32;
        let mut peer = InboundObligations::new(true, LINEAR_LIMIT + 1);
        peer.on_local_unchoke();
        for i in 0..limit {
            assert_eq!(peer.on_request(b(i), true), InboundDecision::Queue);
        }
        for i in 0..8 {
            assert_eq!(peer.next_request(), Some(b(i)));
        }
        assert_eq!(
            peer.on_request_with_memory_admission(b(limit), true, false),
            InboundDecision::Reject(RejectReason::QueueFull)
        );
        assert!(peer.index.is_none());
        assert_eq!(peer.on_request(b(limit), true), InboundDecision::Queue);
        assert!(peer.index.is_some());
        assert_eq!(peer.on_cancel(b(0)), None);
        assert_eq!(peer.on_cancel(b(7)), None);
        assert_eq!(peer.in_service_len(), 8);
        assert_eq!(peer.peek_request(), Some(b(8)));
        peer.check_invariants().unwrap();
        assert_eq!(peer.on_request(b(0), true), InboundDecision::Duplicate);
        assert_eq!(peer.on_request(b(limit), true), InboundDecision::Duplicate);
        peer.finish_sent_group((0..8).map(b));
        for start in (8..=limit * 4).step_by(8) {
            for i in start..start + 8 {
                assert_eq!(
                    peer.on_request(b(i + limit - 7), true),
                    InboundDecision::Queue
                );
                assert_eq!(peer.next_request(), Some(b(i)));
            }
            assert!(peer.may_send_group((start..start + 8).map(b)));
            peer.finish_sent_group((start..start + 8).map(b));
            peer.check_invariants().unwrap();
        }
        let next = peer.peek_request().unwrap().piece;
        peer.allow_fast(next + 1);
        peer.allow_fast(next + 4);
        assert_eq!(peer.next_request(), Some(b(next)));
        assert_eq!(peer.next_request(), Some(b(next + 1)));
        assert_eq!(
            peer.on_cancel(b(next + 3)).unwrap().reason,
            RejectReason::Cancelled
        );
        let rejects = peer.on_local_choke();
        assert_eq!(rejects[0].block, b(next + 2));
        assert_eq!(rejects[1].block, b(next + 5));
        assert!(!peer.may_send_group([b(next), b(next + 1)].into_iter()));
        assert!(peer.may_send_group([b(next + 1)].into_iter()));
        assert_eq!(peer.peek_request(), Some(b(next + 4)));
        assert_eq!(
            peer.finish(b(next), Served::Discarded).unwrap().reason,
            RejectReason::ChokeTransition
        );
        assert_eq!(peer.close(), 2);
        peer.check_invariants().unwrap();
        assert_eq!(peer.on_request(b(next + 1), true), InboundDecision::Queue);
    }

    #[test]
    fn legacy_group_cannot_finish_fresh_queued_work_after_choke() {
        let mut peer = InboundObligations::new(false, LINEAR_LIMIT + 1);
        peer.on_local_unchoke();
        for i in 0..=LINEAR_LIMIT as u32 {
            assert_eq!(peer.on_request(b(i), true), InboundDecision::Queue);
        }
        assert_eq!(peer.next_request(), Some(b(0)));
        assert!(peer.on_local_choke().is_empty());
        peer.on_local_unchoke();
        assert_eq!(peer.on_request(b(0), true), InboundDecision::Queue);
        assert!(!peer.may_send_group([b(0)].into_iter()));
        peer.finish_sent_group([b(0)].into_iter());
        assert_eq!(peer.next_request(), Some(b(0)));
        peer.check_invariants().unwrap();
    }
}
