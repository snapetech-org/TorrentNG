//! Evidence for optional Linux scatter advice. Only the peer loop mutates
//! this history. Reads see a snapshot and never affect admission or credit.
use super::{UploadReadSpan, MAX_BLOCK_SIZE};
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
            last: Instant::now(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.next = 0;
        self.filled = 0;
        self.revisits = 0;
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
