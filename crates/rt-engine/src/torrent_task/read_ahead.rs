//! Evidence for optional Linux scatter advice. Only the peer loop mutates
//! this history. Reads see a snapshot and never affect admission or credit.
use super::{PieceMap, UploadBatchCompletion, UploadPayloadBatch, UploadReadSpan, MAX_BLOCK_SIZE};
use std::time::{Duration, Instant};

const HISTORY: usize = 64;
const REGION: u64 = 1 << 20;
const IDLE: Duration = Duration::from_millis(250);

pub(super) struct RecentWrites {
    file: usize,
    offsets: [u64; HISTORY],
    next: usize,
    filled: usize,
    revisits: u64,
    remaining: usize,
    last: Instant,
}

impl RecentWrites {
    pub(super) fn new() -> Self {
        Self {
            file: 0,
            offsets: [0; HISTORY],
            next: 0,
            filled: 0,
            revisits: 0,
            remaining: 0,
            last: Instant::now(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.next = 0;
        self.filled = 0;
        self.revisits = 0;
        self.remaining = 0;
    }

    // Called only for complete frames accepted by the socket. Neither
    // queue depth nor speculative disk completions count as progress.
    pub(super) fn record(&mut self, span: Option<UploadReadSpan>, now: Instant) {
        let Some(span) = span.filter(|s| {
            s.length == MAX_BLOCK_SIZE as usize
                && s.offset.is_multiple_of(u64::from(MAX_BLOCK_SIZE))
        }) else {
            self.reset();
            return;
        };
        if span.file_ordinal != self.file || now.duration_since(self.last) >= IDLE {
            self.reset();
        }
        self.file = span.file_ordinal;
        self.last = now;
        let mut revisit = false;
        for &prior in &self.offsets[..self.filled] {
            if prior == span.offset {
                // Repeated requests for one block give no evidence that
                // neighboring bytes are useful.
                revisit = false;
                break;
            }
            revisit |= prior / REGION == span.offset / REGION;
        }
        self.revisits = (self.revisits << 1) | u64::from(revisit);
        self.offsets[self.next] = span.offset;
        self.next = (self.next + 1) % HISTORY;
        self.filled = (self.filled + 1).min(HISTORY);
    }

    pub(super) fn eligible(&self, file: usize, now: Instant) -> bool {
        // At least one MiB written, eight distinct returns to a region,
        // and continued locality in the most recent two groups.
        self.file == file
            && self.filled == HISTORY
            && self.revisits.count_ones() >= 8
            && (self.revisits & 0xffff).count_ones() >= 2
            && now.duration_since(self.last) < IDLE
    }
}

// Keep one bounded observation window after the last confirmed miss.
// A warm peer never allocates this history. The first batch after a file
// change must supply its own evidence even when descriptors are shared.
const FOLLOW_BLOCKS: usize = 4 * HISTORY;

fn activate(
    state: &mut Option<Box<RecentWrites>>,
    file: usize,
    missed: bool,
    now: Instant,
) -> Option<&mut RecentWrites> {
    if let Some(history) = state {
        if history.file != file || now.duration_since(history.last) >= IDLE {
            history.reset();
        }
    }
    if missed {
        let history = state.get_or_insert_with(|| Box::new(RecentWrites::new()));
        history.file = file;
        history.last = now;
        history.remaining = FOLLOW_BLOCKS;
    }
    state.as_deref_mut().filter(|h| h.remaining > 0)
}

pub(super) fn record_batch(
    state: &mut Option<Box<RecentWrites>>,
    map: &PieceMap,
    batch: &UploadBatchCompletion,
    sent: impl Iterator<Item = usize>,
) {
    let Ok(UploadPayloadBatch::Packed {
        file_ordinal,
        missed,
        ..
    }) = &batch.result
    else {
        if let Some(history) = state {
            history.reset();
        }
        return;
    };
    if !missed && state.is_none() {
        return;
    }
    let now = Instant::now();
    let Some(history) = activate(state, *file_ordinal, *missed, now) else {
        return;
    };
    // A packed batch has already been validated as full v1 blocks on
    // this single file. Resolve its origin once, without a map search
    // per block or another offset array in the peer's completion.
    let Some(file) = map.file_by_ordinal(*file_ordinal) else {
        history.reset();
        return;
    };
    for index in sent {
        let block = batch.requests[index];
        let offset = u64::from(block.piece)
            .checked_mul(map.piece_length)
            .and_then(|start| start.checked_add(u64::from(block.begin)))
            .and_then(|position| position.checked_sub(file.content_offset));
        history.record(
            offset.map(|offset| UploadReadSpan {
                offset,
                file_ordinal: *file_ordinal,
                length: block.length as usize,
            }),
            now,
        );
        history.remaining = history.remaining.saturating_sub(1);
        if history.remaining == 0 {
            history.reset();
            break;
        }
    }
}

/// Exercise both worker outcomes on the scatter test's actual send list,
/// including the omitted second request. The host cache state is immaterial.
#[cfg(test)]
pub(super) fn check_sent_history(
    map: &PieceMap,
    batch: &mut UploadBatchCompletion,
    ready: &[usize],
) {
    let mut state = None;
    let set_miss = |batch: &mut UploadBatchCompletion, value| {
        let Ok(UploadPayloadBatch::Packed { missed, .. }) = &mut batch.result else {
            panic!("expected packed completion")
        };
        *missed = value;
    };
    set_miss(batch, false);
    record_batch(&mut state, map, batch, ready.iter().copied());
    assert!(state.is_none());
    set_miss(batch, true);
    record_batch(&mut state, map, batch, ready.iter().copied());
    let history = state.as_ref().unwrap();
    assert_eq!(history.filled, ready.len());
    assert_eq!(history.remaining, FOLLOW_BLOCKS - ready.len());
    let second = batch.requests[ready[1]];
    assert_eq!(
        history.offsets[1],
        u64::from(second.piece) * map.piece_length + u64::from(second.begin)
    );
    set_miss(batch, false);
    for _ in ready.len()..FOLLOW_BLOCKS - 1 {
        record_batch(&mut state, map, batch, std::iter::once(ready[0]));
    }
    assert_eq!(state.as_ref().unwrap().remaining, 1);
    record_batch(&mut state, map, batch, std::iter::once(ready[0]));
    let history = state.as_ref().unwrap();
    assert_eq!(history.remaining, 0);
    assert_eq!(history.filled, 0);
    record_batch(&mut state, map, batch, ready.iter().copied());
    assert_eq!(state.unwrap().filled, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(file: usize, offset: u64) -> Option<UploadReadSpan> {
        Some(UploadReadSpan {
            file_ordinal: file,
            offset,
            length: MAX_BLOCK_SIZE as usize,
        })
    }

    fn active(now: Instant) -> RecentWrites {
        let mut history = RecentWrites::new();
        for index in 0..64 {
            assert!(!history.eligible(1, now));
            let offset = index % 32 * REGION + index / 32 * u64::from(MAX_BLOCK_SIZE);
            history.record(block(1, offset), now);
        }
        assert!(history.eligible(1, now));
        history
    }

    #[test]
    fn warming_up_requires_a_worker_miss_on_this_peer_and_file() {
        let now = Instant::now();
        let mut state = None;
        assert!(activate(&mut state, 3, false, now).is_none());
        assert!(state.is_none());
        let history = activate(&mut state, 3, true, now).unwrap();
        history.record(block(3, 0), now);
        assert_eq!(history.remaining, FOLLOW_BLOCKS);
        assert!(activate(&mut state, 3, false, now).is_some());
        assert!(activate(&mut state, 4, false, now).is_none());
        assert!(activate(&mut state, 3, false, now).is_none());
        activate(&mut state, 4, true, now).unwrap().reset();
        assert!(activate(&mut state, 4, false, now).is_none());
        assert!(activate(&mut state, 4, true, now).is_some());
        assert!(activate(&mut state, 4, false, now + IDLE).is_none());
    }

    #[test]
    fn only_recent_same_file_full_frame_reuse_qualifies() {
        let now = Instant::now();
        let mut history = active(now);
        assert!(!history.eligible(2, now));
        assert!(!history.eligible(1, now + IDLE));
        history.record(block(1, 2 * u64::from(MAX_BLOCK_SIZE)), now + IDLE);
        assert!(!history.eligible(1, now + IDLE));
        for invalid in [
            None,
            block(1, 1),
            block(2, 0),
            Some(UploadReadSpan {
                file_ordinal: 1,
                offset: 0,
                length: 4096,
            }),
        ] {
            let mut history = active(now);
            history.record(invalid, now);
            assert!(!history.eligible(1, now));
            assert!(!history.eligible(2, now));
        }
        let mut history = active(now);
        history.reset();
        assert!(!history.eligible(1, now));
    }

    #[test]
    fn sparse_requests_and_repeated_blocks_cannot_earn_or_keep_wide_hints() {
        let now = Instant::now();
        for stride in [0, REGION] {
            let mut history = RecentWrites::new();
            for i in 0..256 {
                history.record(block(1, stride * i), now);
                assert!(!history.eligible(1, now));
            }
            let mut history = active(now);
            for i in 0..16 {
                history.record(block(1, stride * (128 + i)), now);
            }
            assert!(!history.eligible(1, now));
        }
    }
}
