//! Bounded upload preparation and socket progress, separate from peer lifecycle
//! and download/control operations. A batch retains its backing through settlement.

use super::*;

pub(super) async fn send_upload_batch(
    io: &mut PeerIo,
    batch: &UploadBatchCompletion,
    following: Option<&UploadBatchCompletion>,
    ready: &[usize],
    cursor: &mut UploadWriteCursor,
    direct: Option<ready_upload::Direct<'_>>,
) -> Result<usize, (usize, anyhow::Error)> {
    #[cfg(all(target_os = "linux", feature = "seed-mmap"))]
    if let Ok(UploadPayloadBatch::Mapped { data, .. }) = &batch.result {
        let PeerIo::Tcp(framed) = io else {
            return Err((0, anyhow::anyhow!("mapped upload requires plaintext TCP")));
        };
        match timeout(PEER_SOCKET_WRITE_TIMEOUT, framed.flush()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err((0, error.into())),
            Err(_) => return Err((0, anyhow::anyhow!("peer socket write timed out"))),
        }
        return write_mapped_upload(framed.get_mut(), data, &batch.requests, ready, cursor).await;
    }
    let count = ready.len() + following.map_or(0, |next| next.admitted);
    if count == 0 {
        return Ok(0);
    }
    debug_assert!(following.is_none() || count <= UPLOAD_GROUP_BLOCKS);
    // Project the selected slots directly into the writer. Retain the
    // original backing until both the socket and credit cursor settle.
    let frame = |slot: usize| {
        let (group, index) = if let Some(&index) = ready.get(slot) {
            (batch, index)
        } else {
            (
                following.expect("slot belongs to paired upload"),
                slot - ready.len(),
            )
        };
        let request = group.requests[index];
        (request.wire_piece, request.wire_begin, group.data(index))
    };
    debug!(
        target: "torrentng::upload_batches",
        operation = "ready_frame_group",
        frames = count,
        payload_bytes = (0..count).map(|i| frame(i).2.len() as u64).sum::<u64>(),
        "writing ready peer Piece frames"
    );

    match io {
        PeerIo::Tcp(framed) => {
            // A raw TCP stream has no userspace buffer beneath Framed.
            // Preserve any pending control frames before writing payload.
            if !framed.write_buffer().is_empty() {
                match timeout(PEER_SOCKET_WRITE_TIMEOUT, framed.flush()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err((0, error.into())),
                    Err(_) => {
                        return Err((0, anyhow::anyhow!("peer socket write timed out")));
                    }
                }
            }
            let mut prefix = ready_upload::Prefix::default();
            if let Some(ready_write) = direct.filter(|_| {
                following.is_none() && ready == &ORDERED_UPLOAD_SLOTS[..UPLOAD_GROUP_BLOCKS]
            }) {
                prefix = ready_upload::try_group(framed.get_ref(), batch, cursor, ready_write.0)
                    .map_err(|error| (0, anyhow::Error::from(error)))?;
                if prefix.completed == UPLOAD_GROUP_BLOCKS {
                    return Ok(prefix.completed);
                }
            }
            let frames = WireFrames::prepare((0..count).map(frame))
                .map_err(|error| (0, anyhow::Error::from(error)))?;
            write_prepared_frames(framed.get_mut(), &frames, cursor, prefix)
                .await
                .map_err(|(completed, error)| (completed, error.into()))
        }
        PeerIo::Utp(io) => {
            for index in 0..count {
                let (piece, begin, data) = frame(index);
                match timeout(
                    PEER_SOCKET_WRITE_TIMEOUT,
                    io.send(Message::Piece {
                        piece,
                        begin,
                        data: bytes::Bytes::copy_from_slice(data),
                    }),
                )
                .await
                {
                    Ok(Ok(())) => cursor.record(data.len()),
                    Ok(Err(error)) => return Err((index, error)),
                    Err(_) => {
                        return Err((index, anyhow::anyhow!("peer socket write timed out")));
                    }
                }
            }
            Ok(count)
        }
    }
}

#[cfg(all(target_os = "linux", feature = "seed-mmap"))]
async fn write_mapped_upload(
    socket: &TcpStream,
    data: &rt_storage::mapped_upload::MappedUploadRead,
    requests: &CompletedRequests,
    ready: &[usize],
    cursor: &mut UploadWriteCursor,
) -> Result<usize, (usize, anyhow::Error)> {
    use std::os::fd::AsFd;
    if ready.len() > MAX_UPLOAD_WRITE_FRAMES {
        return Err((0, anyhow::anyhow!("too many mapped upload frames")));
    }
    let mut headers = [[0u8; 13]; MAX_UPLOAD_WRITE_FRAMES];
    for (slot, &index) in ready.iter().enumerate() {
        let request = requests[index];
        headers[slot][..4].copy_from_slice(&(9 + request.length).to_be_bytes());
        headers[slot][4] = 7;
        headers[slot][5..9].copy_from_slice(&request.wire_piece.to_be_bytes());
        headers[slot][9..13].copy_from_slice(&request.wire_begin.to_be_bytes());
    }
    let deadline = TokioInstant::now() + PEER_SOCKET_WRITE_TIMEOUT;
    let mut completed = 0;
    let mut header_offset = 0;
    let mut payload_offset = 0;
    while completed < ready.len() {
        let result = tokio::time::timeout_at(deadline, async {
            loop {
                socket.writable().await?;
                let frames = ready
                    .iter()
                    .enumerate()
                    .skip(completed)
                    .map(|(slot, &index)| {
                        let request = requests[index];
                        let consumed = if slot == completed { payload_offset } else { 0 };
                        let head = if slot == completed { header_offset } else { 0 };
                        (
                            &headers[slot][head..],
                            (request.begin - requests[0].begin) as usize + consumed,
                            request.length as usize - consumed,
                        )
                    })
                    .collect::<UploadBatch<_>>();
                match socket.try_io(tokio::io::Interest::WRITABLE, || {
                    data.try_send_frames(socket.as_fd(), &frames)
                }) {
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                    result => return result,
                }
            }
        })
        .await;
        let mut written = match result {
            Ok(Ok(0)) => {
                return Err((
                    completed,
                    std::io::Error::from(std::io::ErrorKind::WriteZero).into(),
                ))
            }
            Ok(Ok(written)) => written,
            Ok(Err(error)) => return Err((completed, error.into())),
            Err(_) => return Err((completed, anyhow::anyhow!("peer socket write timed out"))),
        };
        while written > 0 && completed < ready.len() {
            let head = written.min(13 - header_offset);
            header_offset += head;
            written -= head;
            let payload = written.min(requests[ready[completed]].length as usize - payload_offset);
            payload_offset += payload;
            cursor.record(payload);
            written -= payload;
            if header_offset == 13 && payload_offset == requests[ready[completed]].length as usize {
                completed += 1;
                header_offset = 0;
                payload_offset = 0;
            }
        }
        debug_assert_eq!(written, 0);
    }
    Ok(completed)
}

#[cfg(test)]
pub(super) async fn write_piece_vectored<W>(
    stream: &mut W,
    header: &[u8; 13],
    payload: &[u8],
) -> std::io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;

    let mut header_offset = 0;
    let mut payload_offset = 0;
    while header_offset < header.len() || payload_offset < payload.len() {
        let header_slice = &header[header_offset..];
        let payload_slice = &payload[payload_offset..];
        let buffers = [IoSlice::new(header_slice), IoSlice::new(payload_slice)];
        debug!(
            target: "torrentng::upload_batches",
            operation = "socket_write",
            frames = 1,
            payload_remaining = payload_slice.len(),
            vectored_slices = buffers.len(),
            "writing peer Piece frame"
        );
        let written = stream.write_vectored(&buffers).await?;
        if written == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "failed to write peer piece frame",
            ));
        }
        let header_written = written.min(header_slice.len());
        header_offset += header_written;
        payload_offset += written - header_written;
    }
    Ok(())
}

#[cfg(test)]
pub(super) async fn write_piece_frames_vectored<W>(
    stream: &mut W,
    pieces: &[(u32, u32, &[u8])],
    cursor: &mut UploadWriteCursor,
) -> Result<usize, (usize, std::io::Error)>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let frames = WireFrames::prepare(pieces.iter().copied()).map_err(|error| (0, error))?;
    write_prepared_frames(stream, &frames, cursor, ready_upload::Prefix::default()).await
}

// Store only wire headers and borrowed payload slices across a blocked
// write. A full 16-frame group no longer spills a second vector of
// (piece, offset, bytes) tuples. Validate all frames before writing.
pub(super) struct WireFrames<'a> {
    headers: [[u8; 13]; MAX_UPLOAD_WRITE_FRAMES],
    bodies: [&'a [u8]; MAX_UPLOAD_WRITE_FRAMES],
    len: usize,
}

impl<'a> WireFrames<'a> {
    pub(super) fn prepare(
        pieces: impl Iterator<Item = (u32, u32, &'a [u8])>,
    ) -> std::io::Result<Self> {
        let mut frames = Self {
            headers: [[0; 13]; MAX_UPLOAD_WRITE_FRAMES],
            bodies: [&[]; MAX_UPLOAD_WRITE_FRAMES],
            len: 0,
        };
        for (index, (piece, begin, data)) in pieces.enumerate() {
            let header = frames.headers.get_mut(index).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "too many Piece frames in one upload batch",
                )
            })?;
            let message_len = 9usize
                .checked_add(data.len())
                .and_then(|len| u32::try_from(len).ok())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "piece frame length exceeds u32",
                    )
                })?;
            header[..4].copy_from_slice(&message_len.to_be_bytes());
            header[4] = 7;
            header[5..9].copy_from_slice(&piece.to_be_bytes());
            header[9..13].copy_from_slice(&begin.to_be_bytes());
            frames.bodies[index] = data;
            frames.len = index + 1;
        }
        Ok(frames)
    }
}

pub(super) async fn write_prepared_frames<W>(
    stream: &mut W,
    frames: &WireFrames<'_>,
    cursor: &mut UploadWriteCursor,
    prefix: ready_upload::Prefix,
) -> Result<usize, (usize, std::io::Error)>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use std::{future::poll_fn, pin::Pin};

    let headers = &frames.headers;
    let bodies = &frames.bodies[..frames.len];
    let deadline = TokioInstant::now() + PEER_SOCKET_WRITE_TIMEOUT;
    // Only the first incomplete frame can have a partial header or body.
    // Build the iovecs on the stack when the socket is polled, so neither
    // those pointers nor a cursor for every frame live in the peer task.
    let mut completed = prefix.completed;
    let mut header_offset = prefix.header;
    let mut payload_offset = prefix.payload;
    let write = async {
        while completed < bodies.len() {
            let mut written = poll_fn(|cx| {
                let mut buffers = [IoSlice::new(&[]); MAX_UPLOAD_WRITE_FRAMES * 2];
                let mut count = 0;
                for (index, data) in bodies.iter().enumerate().skip(completed) {
                    let (head, body) = if index == completed {
                        (header_offset, payload_offset)
                    } else {
                        (0, 0)
                    };
                    if head < headers[index].len() {
                        buffers[count] = IoSlice::new(&headers[index][head..]);
                        count += 1;
                    }
                    if body < data.len() {
                        buffers[count] = IoSlice::new(&data[body..]);
                        count += 1;
                    }
                }
                let result = Pin::new(&mut *stream).poll_write_vectored(cx, &buffers[..count]);
                if result.is_ready() {
                    debug!(
                        target: "torrentng::upload_batches",
                        operation = "socket_write",
                        frames = bodies.len() - completed,
                        payload_remaining = bodies[completed..].iter().map(|data| data.len()).sum::<usize>() - payload_offset,
                        vectored_slices = count,
                        "writing ready peer Piece frames"
                    );
                }
                result
            }).await?;
            if written == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "failed to write peer Piece frames",
                ));
            }
            let mut payload = 0;
            while written != 0 && completed < bodies.len() {
                let head = written.min(13 - header_offset);
                header_offset += head;
                written -= head;
                let len = bodies[completed].len();
                let body = written.min(len - payload_offset);
                payload += body;
                written -= body;
                payload_offset += body;
                if header_offset == 13 && payload_offset == len {
                    completed += 1;
                    header_offset = 0;
                    payload_offset = 0;
                }
            }
            debug_assert_eq!(written, 0);
            cursor.record(payload);
        }
        Ok(())
    };
    match tokio::time::timeout_at(deadline, write).await {
        Ok(Ok(())) => Ok(completed),
        Ok(Err(error)) => Err((completed, error)),
        Err(_) => Err((
            completed,
            std::io::Error::new(std::io::ErrorKind::TimedOut, "peer socket write timed out"),
        )),
    }
}

pub(super) async fn read_upload_batch_blocks(
    upload: &UploadReadContext,
    specs: &[UploadReadSpec],
) -> anyhow::Result<UploadPayloadBatch> {
    anyhow::ensure!(
        !specs.is_empty() && specs.len() <= MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS,
        "upload batch has an invalid request count"
    );
    if specs.iter().any(|spec| spec.span.is_none()) {
        let mut blocks = UploadBatch::new();
        for spec in specs {
            blocks.push(
                read_upload_block_with_span(
                    upload,
                    spec.request,
                    spec.choke_critical,
                    spec.span.as_ref(),
                )
                .await?,
            );
        }
        return Ok(UploadPayloadBatch::Individual(Box::new(blocks)));
    }

    anyhow::ensure!(
        upload.plane == Plane::V1,
        "only v1 upload reads can be batched"
    );
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    let validate = upload.probe.as_ref().map(|p| p.work.validate.start());
    let first = &specs[0];
    let first_span = first.span.as_ref().expect("batch span checked above");
    let mut total_len = 0usize;
    let mut scattered = false;
    for (index, spec) in specs.iter().enumerate() {
        let span = spec.span.as_ref().expect("batch span checked above");
        let block = spec.request.canonical_block();
        anyhow::ensure!(
            spec.request.wire_block() == block
                && block.length > 0
                && block.length <= MAX_BLOCK_SIZE
                && span.length == block.length as usize
                && spec.choke_critical == first.choke_critical,
            "upload batch contains an invalid or mismatched request"
        );
        if index > 0 {
            let previous = &specs[index - 1];
            let previous_span = previous.span.as_ref().expect("batch span checked above");
            let contiguous = block.piece == previous.request.piece
                && span.file_ordinal == first_span.file_ordinal
                && previous_span
                    .offset
                    .checked_add(previous_span.length as u64)
                    == Some(span.offset)
                && previous.request.begin.checked_add(previous.request.length) == Some(block.begin);
            if !contiguous || scattered {
                anyhow::ensure!(
                    (scattered || index == 1)
                        && specs.len() <= upload.storage.peer_scatter_limit()
                        && can_scatter_after(first, spec),
                    "upload batch crossed a file or an unsupported extent"
                );
                scattered = true;
            }
        }
        total_len = total_len
            .checked_add(span.length)
            .ok_or_else(|| anyhow::anyhow!("upload batch length overflow"))?;
    }
    anyhow::ensure!(
        total_len <= MAX_UPLOAD_READ_BATCH_BYTES,
        "upload batch exceeds its bounded read size"
    );

    let mut blocks = [BlockExtent::new(0, 0, 1); MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS];
    for (block, spec) in blocks.iter_mut().zip(specs) {
        *block = spec.request.canonical_block();
    }
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    drop(validate);
    let permits = upload
        .read_admission
        .acquire_read_batch_owned(&blocks[..specs.len()]);
    #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
    let permits =
        crate::upload_probe::work::timed(upload.probe.as_ref().map(|p| &p.work.reserve), permits);
    let read_permits = permits
        .await
        .map_err(|error| anyhow::anyhow!("global upload read admission failed: {error:?}"))?;
    let lease = reserve_peer_upload_bytes(
        &upload.resources,
        u32::try_from(total_len).map_err(|_| anyhow::anyhow!("upload batch exceeds u32"))?,
    )?;

    let deadline = Instant::now() + PEER_SOCKET_WRITE_TIMEOUT;
    let priority = if first.choke_critical {
        IoRequestPriority::choke_critical(deadline)
    } else {
        IoRequestPriority::deadline(deadline)
    };
    let path = upload.span_path(first_span.file_ordinal)?;
    if scattered {
        // Rate admission may have shortened the planned group. Only the
        // funded prefix reaches this call. A one-block prefix uses the
        // ordinary single read, including its normal cache policy.
        let mut offsets = [0u64; rt_storage::scheduler::MAX_PEER_SCATTER_BLOCKS];
        for (offset, spec) in offsets.iter_mut().zip(specs) {
            *offset = spec.span.expect("batch spans validated").offset;
        }
        #[cfg(target_os = "linux")]
        if let Some(data) = upload.storage.try_retained_peer_scatter(
            &path,
            &offsets[..specs.len()],
            MAX_BLOCK_SIZE as usize,
            priority,
        ) {
            return Ok(UploadPayloadBatch::Retained {
                data,
                _lease: lease,
                _read_permit: read_permits,
            });
        }
        let scatter = upload.storage.read_packed_peer_scatter(
            &path,
            &offsets[..specs.len()],
            MAX_BLOCK_SIZE as usize,
            priority,
            first.reused_regions,
        );
        #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
        let scatter = rt_storage::scheduler::upload_cpu::ScatterCpu::observe(
            upload.probe.as_ref().map(|p| &p.work.scatter),
            scatter,
        );
        let (data, missed) = scatter.await?;
        anyhow::ensure!(data.len() == total_len, "incomplete packed peer read");
        return Ok(UploadPayloadBatch::Packed {
            file_ordinal: first_span.file_ordinal,
            missed,
            data,
            _lease: lease,
            _read_permit: read_permits,
        });
    }
    #[cfg(all(target_os = "linux", feature = "seed-mmap"))]
    if upload.mapped_upload {
        if let Some(data) = upload
            .storage
            .read_upload_mapped(&path, first_span.offset, total_len, priority)
            .await?
        {
            return Ok(UploadPayloadBatch::Mapped {
                data,
                _lease: lease,
                _read_permit: read_permits,
            });
        }
    }
    let read = upload
        .storage
        .read_owned_at_with_priority(
            IoClass::PeerRead,
            &path,
            first_span.offset,
            total_len,
            priority,
        )
        .await?;
    anyhow::ensure!(
        read.len() == total_len,
        "batched upload read returned {} bytes, expected {}",
        read.len(),
        total_len
    );
    Ok(UploadPayloadBatch::Contiguous {
        data: read.into_bytes(),
        _lease: lease,
        _read_permit: read_permits,
    })
}

// Capture the owned inputs directly instead of retaining an async-fn
// argument copy alongside its moved locals in every reusable read slot.
// Rust 1.97 x86_64 layout: direct capture plus the delayed completion
// projection reduces each reusable future from 5,200 to 4,456 bytes.
#[allow(clippy::manual_async_fn)]
pub(super) fn upload_read_batch_future(
    specs: UploadBatch<UploadReadSpec>,
    read_context: Arc<UploadReadContext>,
) -> impl std::future::Future<Output = UploadBatchCompletion> {
    async move {
        let read = async {
            let generation = read_context.upload_control.generation();
            let mut lengths = [0u32; MAX_UPLOAD_READ_ADMISSION_BATCH_JOBS];
            anyhow::ensure!(specs.len() <= lengths.len(), "too many upload requests");
            for (slot, spec) in lengths.iter_mut().zip(&specs) {
                *slot = spec.request.wire_length;
            }
            let lengths = &lengths[..specs.len()];
            let credit = read_context
                .upload_rate
                .network_budget
                .acquire_upload_batch_observed(
                    read_context.upload_rate.peer,
                    lengths,
                    &read_context.upload_control,
                    generation,
                    read_context.probe.as_deref(),
                );
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            let credit = crate::upload_probe::work::observe(
                read_context.probe.as_deref(),
                crate::upload_probe::work::Stage::Credit,
                credit,
            );
            let credit = credit.await?;
            let Some(credit) = credit else {
                return Ok((None, 0, None));
            };
            let mut admitted = 0;
            let mut remaining = credit.bytes();
            for &length in lengths {
                if remaining == 0 {
                    break;
                }
                remaining = remaining
                    .checked_sub(u64::from(length))
                    .ok_or_else(|| anyhow::anyhow!("partial upload block grant"))?;
                admitted += 1;
            }
            anyhow::ensure!(remaining == 0 && admitted > 0, "invalid upload grant");
            #[cfg(feature = "seed-diagnostics")]
            debug!(target: "torrentng::upload_batches", operation = "funded",
                blocks = admitted, wire_bytes = credit.bytes(),
                unfunded = lengths.len() - admitted, "upload credit reserved");
            // The unfunded suffix retains only coordinates. Cancellation or
            // short writes refund the unspent part of this reservation.
            let payload = timeout(
                PEER_UPLOAD_READ_TIMEOUT,
                read_upload_batch_blocks(&read_context, &specs[..admitted]),
            );
            #[cfg(all(target_os = "linux", feature = "seed-diagnostics"))]
            let payload = crate::upload_probe::work::observe(
                read_context.probe.as_deref(),
                crate::upload_probe::work::Stage::Storage,
                payload,
            );
            let payload = payload
                .await
                .map_err(|_| anyhow::anyhow!("upload read exceeded its peer deadline"))??;
            if read_context.upload_control.generation() != generation {
                return Ok((None, 0, None));
            }
            Ok::<_, anyhow::Error>((Some(payload), admitted, Some(credit)))
        };
        let outcome = std::panic::AssertUnwindSafe(read).catch_unwind().await;
        // Preserve every slot, including an unfunded suffix, even on failure.
        let requests = CompletedRequests::from_plan(specs);
        match outcome {
            Ok(Ok((payload, admitted, credit))) => UploadBatchCompletion {
                requests,
                admitted,
                credit,
                interrupted: payload.is_none(),
                panicked: false,
                result: payload.ok_or_else(|| anyhow::anyhow!("upload admission interrupted")),
            },
            Ok(Err(error)) => UploadBatchCompletion {
                admitted: requests.len(),
                requests,
                credit: None,
                result: Err(error),
                interrupted: false,
                panicked: false,
            },
            Err(_) => UploadBatchCompletion {
                admitted: requests.len(),
                requests,
                credit: None,
                result: Err(anyhow::anyhow!("upload read panicked")),
                interrupted: false,
                panicked: true,
            },
        }
    }
}

/// A peer may drain two independently admitted groups in one bounded write.
/// Aggregate diagnostics are allocated only for the explicit trace target.
pub(super) struct UploadDrain {
    pub(super) enabled: bool,
    stats: Option<Box<DrainStats>>,
}

#[derive(Default)]
struct DrainStats {
    turns: u64,
    probes: u64,
    pending: u64,
    deferred: u64,
    paired: u64,
    control: u64,
    writes: u64,
    frames: u64,
    payload: u64,
    request_runs: u64,
    request_singles: u64,
    requests: u64,
    refill_waits: u64,
}

impl Drop for DrainStats {
    fn drop(&mut self) {
        if self.turns > 0 {
            debug!(
                target: "torrentng::upload_drain",
                turns = self.turns, probes = self.probes, pending = self.pending,
                deferred = self.deferred, paired = self.paired, control = self.control,
                writes = self.writes, frames = self.frames, payload = self.payload,
                request_runs = self.request_runs, request_singles = self.request_singles,
                requests = self.requests, refill_waits = self.refill_waits,
                "upload_drain_summary"
            );
        }
    }
}

impl UploadBatchCompletion {
    fn fully_funded(&self) -> bool {
        self.result.is_ok()
            && !self.interrupted
            && !self.panicked
            && self.admitted == self.requests.len()
    }

    /// Only the ordinary owned-buffer path can use a shared write cursor.
    /// In particular, mapped data has a separate lifetime and socket API.
    fn can_pair(&self) -> bool {
        self.fully_funded()
            && self.admitted > 0
            && self.admitted < UPLOAD_GROUP_BLOCKS
            && self.credit.is_some()
            && self.result.as_ref().is_ok_and(|batch| match batch {
                UploadPayloadBatch::Contiguous { .. } | UploadPayloadBatch::Packed { .. } => true,
                #[cfg(target_os = "linux")]
                UploadPayloadBatch::Retained { .. } => true,
                UploadPayloadBatch::Individual(_) => false,
                #[cfg(all(target_os = "linux", feature = "seed-mmap"))]
                UploadPayloadBatch::Mapped { .. } => false,
            })
    }

    fn live(&self, state: &InboundObligations) -> bool {
        state.may_send_group(self.requests.iter().map(|r| r.canonical_block()))
    }
}

impl UploadDrain {
    pub(super) fn new(plain: bool) -> Self {
        Self {
            enabled: plain && std::env::var("TNG_UPLOAD_DRAIN").as_deref() == Ok("1"),
            stats: (plain
                && tracing::enabled!(target: "torrentng::upload_drain", tracing::Level::DEBUG))
            .then(Box::default),
        }
    }

    pub(super) fn record_requests(&mut self, count: usize) {
        if let Some(stats) = &mut self.stats {
            stats.request_runs += 1;
            stats.request_singles += u64::from(count == 1);
            stats.requests += count as u64;
        }
    }

    pub(super) fn record_refill(&mut self) {
        if let Some(stats) = &mut self.stats {
            stats.refill_waits += 1;
        }
    }

    pub(super) async fn collect(
        &mut self,
        reads: &mut UploadReadTasks<UploadBatchCompletion>,
        first: &UploadBatchCompletion,
        peer: &SharedUploadPeer,
        control: &RateLimitCancellation,
        control_pending: bool,
    ) -> (bool, Option<UploadBatchCompletion>) {
        if let Some(stats) = &mut self.stats {
            stats.turns += 1;
            stats.control += u64::from(control_pending);
        }
        if !first.fully_funded() {
            return (false, None);
        }
        if self.enabled
            && !control_pending
            && reads.pending_request_count() != 0
            && first.can_pair()
        {
            if let Some(stats) = &mut self.stats {
                stats.probes += 1;
            }
            let generation = control.generation();
            if let Some(next) = reads.try_started().await {
                let fits = next.can_pair() && first.admitted + next.admitted <= UPLOAD_GROUP_BLOCKS;
                let (live, pair) = peer.with_requests(|state, _| {
                    let live = first.live(state);
                    (
                        live,
                        live && fits && next.live(state) && control.generation() == generation,
                    )
                });
                if pair {
                    reads.finish_batch(next.requests.len());
                    reads.observe_admission(next.requests.len(), next.admitted);
                    if let Some(stats) = &mut self.stats {
                        stats.paired += 1;
                    }
                    #[cfg(feature = "seed-diagnostics")]
                    debug!(target: "torrentng::upload_batches", operation = "prepared",
                        blocks = next.admitted, withheld = 0usize,
                        wire_bytes = next.requests.iter().map(|r| u64::from(r.wire_length)).sum::<u64>(),
                        "prepared following group");
                    return (true, Some(next));
                }
                // An error, partial grant, choke or mapped group must get its
                // normal settlement pass. It still owns its original slot count.
                debug_assert!(reads.deferred.is_none());
                reads.deferred = Some(Box::new(next));
                if let Some(stats) = &mut self.stats {
                    stats.deferred += 1;
                }
                return (live, None);
            }
            if let Some(stats) = &mut self.stats {
                stats.pending += 1;
            }
        }
        (peer.with_requests(|state, _| first.live(state)), None)
    }

    pub(super) fn record(&mut self, cursor: &UploadWriteCursor, complete: usize) {
        if let Some(stats) = &mut self.stats {
            stats.writes += cursor.writes as u64;
            stats.frames += complete as u64;
            stats.payload += cursor.payload_bytes;
        }
    }
}
