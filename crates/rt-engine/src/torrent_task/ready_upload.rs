//! Optional shortcut for one paced, already funded plaintext group. The
//! ordinary peer owns cancellation, rate admission, the socket and settlement.
use super::*;
use std::io::{self, IoSlice};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) enum ReadyPath {
    #[default]
    Off,
    Write,
    Turn,
}

impl ReadyPath {
    pub(super) fn configured(plain: bool, complete: impl FnOnce() -> bool) -> Self {
        if !plain {
            return Self::Off;
        }
        let mode = match std::env::var("TNG_UPLOAD_READY").as_deref() {
            Ok("write") => Self::Write,
            Ok("turn") => Self::Turn,
            _ => return Self::Off,
        };
        if complete() {
            mode
        } else {
            Self::Off
        }
    }
}

const BLOCK: usize = MAX_BLOCK_SIZE as usize;
const HEADER: usize = 13;
const FRAME: usize = BLOCK + HEADER;
const GROUP: usize = UPLOAD_GROUP_BLOCKS * FRAME;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Prefix {
    pub completed: usize,
    pub header: usize,
    pub payload: usize,
}

impl Prefix {
    fn from_written(n: usize) -> Self {
        Self {
            completed: n / FRAME,
            header: (n % FRAME).min(HEADER),
            payload: (n % FRAME).saturating_sub(HEADER),
        }
    }
}

// All headers and iovecs stay on the stack. A short write resumes through
// the existing timeout-aware writer without re-emitting or recharging a byte.
fn write_once(
    requests: &CompletedRequests,
    data: &[u8],
    cursor: &mut UploadWriteCursor,
    write: impl FnOnce(&[IoSlice<'_>]) -> io::Result<usize>,
) -> io::Result<Prefix> {
    debug_assert_eq!(requests.len(), UPLOAD_GROUP_BLOCKS);
    debug_assert_eq!(data.len(), BLOCK * UPLOAD_GROUP_BLOCKS);
    let mut headers = [[0u8; HEADER]; UPLOAD_GROUP_BLOCKS];
    let mut buffers = [IoSlice::new(&[]); 2 * UPLOAD_GROUP_BLOCKS];
    for (i, (header, body)) in headers
        .iter_mut()
        .zip(data.as_chunks::<BLOCK>().0)
        .enumerate()
    {
        let request = &requests[i];
        header[..4].copy_from_slice(&(MAX_BLOCK_SIZE + 9).to_be_bytes());
        header[4] = 7;
        header[5..9].copy_from_slice(&request.wire_piece.to_be_bytes());
        header[9..].copy_from_slice(&request.wire_begin.to_be_bytes());
        buffers[2 * i] = IoSlice::new(header);
        buffers[2 * i + 1] = IoSlice::new(body);
    }
    let n = match write(&buffers) {
        Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
        Ok(n) if n <= GROUP => n,
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(Prefix::default()),
        Err(e) => return Err(e),
    };
    let prefix = Prefix::from_written(n);
    cursor.record(prefix.completed * BLOCK + prefix.payload);
    Ok(prefix)
}

pub(super) struct Direct<'a>(pub Option<&'a crate::upload_probe::UploadProbe>);
pub(super) fn try_group(
    stream: &TcpStream,
    batch: &UploadBatchCompletion,
    cursor: &mut UploadWriteCursor,
    _probe: Option<&crate::upload_probe::UploadProbe>,
) -> io::Result<Prefix> {
    let Ok(UploadPayloadBatch::Packed {
        data: rt_storage::scheduler::PeerScatter::Single(data),
        ..
    }) = &batch.result
    else {
        return Ok(Prefix::default());
    };
    if batch.admitted != UPLOAD_GROUP_BLOCKS
        || batch.requests.len() != UPLOAD_GROUP_BLOCKS
        || data.len() != BLOCK * UPLOAD_GROUP_BLOCKS
        || cursor.credit.as_ref().map(RateAdmissionGrant::bytes) != Some(data.len() as u64)
        || !batch
            .requests
            .iter()
            .all(|r| r.length == MAX_BLOCK_SIZE && r.wire_length == MAX_BLOCK_SIZE)
    {
        return Ok(Prefix::default());
    }
    let progress = write_once(&batch.requests, data, cursor, |v| {
        stream.try_write_vectored(v)
    })?;
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    if let Some(p) = _probe {
        let counter = if progress.completed == UPLOAD_GROUP_BLOCKS {
            &p.work.direct_full
        } else if progress == Prefix::default() {
            &p.work.direct_blocked
        } else {
            &p.work.direct_partial
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
    if progress != Prefix::default() {
        debug!(target: "torrentng::upload_batches", operation = "socket_write",
            frames = UPLOAD_GROUP_BLOCKS, payload_remaining = data.len(),
            vectored_slices = 2 * UPLOAD_GROUP_BLOCKS, "writing ready peer Piece frames");
    }
    Ok(progress)
}

// The normal select also returns these values by value. Keeping the selected
// completion inline avoids an allocation for each eight-block turn.
#[allow(clippy::large_enum_variant)]
pub(super) enum PeerTurn<C, M, I> {
    Command(Option<C>),
    Message(I),
    Upload(Option<M>),
    Dispatch,
    IntakeDeadline,
    Tick,
    Accounting,
}

// Exactly one paced read, no outstanding download or accounting deadline.
// Check commands, timeouts and incoming data (including cancels and EOF)
// before spending a grant. The parent alternates with the full select so
// even a perpetually readable peer cannot starve its upload.
pub(super) async fn paced_turn<T, M, F>(
    commands: &mut mpsc::Receiver<T>,
    tick: &mut tokio::time::Interval,
    incoming: F,
    reads: &mut UploadReadTasks<M>,
) -> PeerTurn<T, M, F::Output>
where
    F: std::future::Future,
{
    use std::task::Poll;
    let mut incoming = std::pin::pin!(incoming);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(cmd) = commands.poll_recv(cx) {
            return Poll::Ready(PeerTurn::Command(cmd));
        }
        if tick.poll_tick(cx).is_ready() {
            return Poll::Ready(PeerTurn::Tick);
        }
        if let Poll::Ready(msg) = incoming.as_mut().poll(cx) {
            return Poll::Ready(PeerTurn::Message(msg));
        }
        reads.poll_group(cx, false).map(PeerTurn::Upload)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    fn requests() -> CompletedRequests {
        CompletedRequests::Inline(
            (0..UPLOAD_GROUP_BLOCKS)
                .map(|i| {
                    let block = BlockExtent::new(19 - i as u32, (i * BLOCK) as u32, MAX_BLOCK_SIZE);
                    UploadRequest::new(block, block)
                })
                .collect(),
        )
    }

    #[tokio::test]
    async fn short_writes_resume_on_every_frame_boundary_and_charge_only_payload() {
        let req = requests();
        let data = (0..BLOCK * UPLOAD_GROUP_BLOCKS)
            .map(|i| (i ^ (i >> 12)) as u8)
            .collect::<Vec<_>>();
        let expected = req
            .iter()
            .zip(data.as_chunks::<BLOCK>().0)
            .flat_map(|(r, block)| {
                Message::Piece {
                    piece: r.wire_piece,
                    begin: r.wire_begin,
                    data: bytes::Bytes::copy_from_slice(block),
                }
                .encode()
            })
            .collect::<Vec<_>>();
        let frames = upload_pipeline::WireFrames::prepare(
            req.iter()
                .zip(data.as_chunks::<BLOCK>().0)
                .map(|(r, d)| (r.wire_piece, r.wire_begin, d.as_slice())),
        )
        .unwrap();
        for i in 0..UPLOAD_GROUP_BLOCKS {
            for n in [1, HEADER - 1, HEADER, HEADER + 1, FRAME - 1, FRAME] {
                let bytes = i * FRAME + n;
                let mut written = Vec::new();
                let mut cursor = UploadWriteCursor::default();
                let prefix = write_once(&req, &data, &mut cursor, |parts| {
                    for part in parts {
                        written.extend_from_slice(&part[..part.len().min(bytes - written.len())]);
                    }
                    Ok(bytes)
                })
                .unwrap();
                assert_eq!(
                    cursor.payload_bytes as usize,
                    i * BLOCK + n.saturating_sub(HEADER)
                );
                assert_eq!(prefix.completed, bytes / FRAME);
                if bytes < GROUP {
                    assert_eq!(
                        upload_pipeline::write_prepared_frames(
                            &mut written,
                            &frames,
                            &mut cursor,
                            prefix
                        )
                        .await
                        .unwrap(),
                        UPLOAD_GROUP_BLOCKS
                    );
                } else {
                    assert_eq!(cursor.writes, 1);
                }
                assert_eq!(cursor.payload_bytes as usize, data.len());
                assert!(written == expected, "wire mismatch at {bytes}");
            }
        }
    }

    #[test]
    fn blocked_and_failed_writes_never_charge_credit() {
        let mut cursor = UploadWriteCursor::default();
        let req = requests();
        let data = vec![0u8; BLOCK * UPLOAD_GROUP_BLOCKS];
        assert_eq!(
            write_once(&req, &data, &mut cursor, |_| Err(
                io::ErrorKind::WouldBlock.into()
            ))
            .unwrap(),
            Prefix::default()
        );
        assert_eq!(
            write_once(&req, &data, &mut cursor, |_| Ok(0))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(
            write_once(&req, &data, &mut cursor, |_| Err(
                io::ErrorKind::BrokenPipe.into()
            ))
            .unwrap_err()
            .kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!((cursor.writes, cursor.payload_bytes), (0, 0));
    }

    #[tokio::test(start_paused = true)]
    async fn control_timer_and_buffered_cancel_precede_completion() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut tick = interval(Duration::from_secs(1));
        let mut reads = UploadReadTasks::default();
        reads.push(ready(42));
        tx.send(7).await.unwrap();
        assert!(matches!(
            paced_turn(&mut rx, &mut tick, ready("cancel"), &mut reads).await,
            PeerTurn::Command(Some(7))
        ));
        tokio::time::advance(Duration::from_millis(5)).await;
        assert!(matches!(
            paced_turn(&mut rx, &mut tick, ready("cancel"), &mut reads).await,
            PeerTurn::Tick
        ));
        assert!(matches!(
            paced_turn(&mut rx, &mut tick, ready("cancel"), &mut reads).await,
            PeerTurn::Message("cancel")
        ));
        assert!(!reads.is_empty());
        assert!(matches!(
            paced_turn(&mut rx, &mut tick, pending::<()>(), &mut reads).await,
            PeerTurn::Upload(Some(42))
        ));
        assert!(reads.is_empty());
        drop(tx);
        assert!(matches!(
            paced_turn(&mut rx, &mut tick, pending::<()>(), &mut reads).await,
            PeerTurn::Command(None)
        ));
    }

    #[tokio::test]
    async fn pending_read_keeps_the_real_peer_waker() {
        let (_tx, mut rx) = mpsc::channel::<u8>(1);
        let mut tick = interval(Duration::from_secs(60));
        tick.tick().await;
        let (send, receive) = tokio::sync::oneshot::channel::<u32>();
        let mut reads = UploadReadTasks::default();
        reads.push(async move { receive.await.unwrap() });
        let turn = paced_turn(&mut rx, &mut tick, pending::<()>(), &mut reads);
        tokio::join!(
            async {
                assert!(matches!(
                    tokio::time::timeout(Duration::from_secs(2), turn)
                        .await
                        .unwrap(),
                    PeerTurn::Upload(Some(19))
                ));
            },
            async {
                tokio::task::yield_now().await;
                send.send(19).unwrap();
            }
        );
    }
}
