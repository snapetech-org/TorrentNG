//! Optional receive batching for busy, rate-limited plaintext Linux seeders.
//! The peer loop exclusively owns the stream. On task abort it closes the
//! socket. Restore the original low water mark before processing a
//! message or command. A concurrent read may seek credit, but it restores
//! the socket before handling its completion or leaving paced mode.

use super::PeerIo;
use crate::upload_probe::UploadProbe;
use std::sync::atomic::Ordering::Relaxed;

/// Only a complete plaintext v1 seed may hold off polling for more requests.
/// A fixed pause parks the whole upload. Overlap keeps the already queued
/// read and its credit deadline live while replacement requests accumulate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Refill {
    Immediate,
    Pause,
    Overlap,
}

impl Refill {
    pub(super) fn from_setting(
        value: Option<&str>,
        plain: bool,
        complete: impl FnOnce() -> bool,
    ) -> Self {
        let mode = match value {
            Some("1") => Self::Pause,
            Some("overlap") => Self::Overlap,
            _ => return Self::Immediate,
        };
        if plain && complete() {
            mode
        } else {
            Self::Immediate
        }
    }

    pub(super) fn delay(self) -> std::time::Duration {
        std::time::Duration::from_millis(if self == Self::Overlap { 3 } else { 1 })
    }
}

#[derive(Default)]
pub(super) struct Threshold {
    pub(super) blocks: u8,
    active: bool,
    #[cfg(target_os = "linux")]
    original: Option<libc::c_int>,
}

pub(super) enum Resume {
    Read,
    Socket,
    Command,
    Deadline,
}

impl Threshold {
    pub(super) fn new(seed: bool) -> Self {
        let mut this = Self::default();
        if seed && cfg!(target_os = "linux") {
            this.blocks = match std::env::var("TNG_UPLOAD_RCVLOWAT").as_deref() {
                Ok("4") => 4,
                Ok("8") => 8,
                Ok("16") => 16,
                _ => 0,
            };
        }
        this
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn arm(&mut self, io: &PeerIo, probe: Option<&UploadProbe>) {
        debug_assert!(!self.active);
        #[cfg(target_os = "linux")]
        if let PeerIo::Tcp(tcp) = io {
            let stream = tcp.get_ref();
            let original = *self
                .original
                .get_or_insert_with(|| get(stream).unwrap_or(0));
            let bytes = 17 * i32::from(self.blocks);
            if original > 0 && bytes > original && set(stream, bytes).is_ok() {
                self.active = true;
                if let Some(p) = probe {
                    p.armed.fetch_add(1, Relaxed);
                }
                return;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = io;
        self.blocks = 0;
        if let Some(p) = probe {
            p.unsupported.fetch_add(1, Relaxed);
        }
    }

    pub(super) fn restore(
        &mut self,
        io: &PeerIo,
        reason: Resume,
        probe: Option<&UploadProbe>,
    ) -> std::io::Result<()> {
        if !self.active {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let PeerIo::Tcp(tcp) = io else {
                return Err(std::io::Error::other("receive threshold lost TCP stream"));
            };
            // A failed restore terminates this peer instead of silently
            // stranding short messages behind a raised threshold.
            set(
                tcp.get_ref(),
                self.original.expect("active TCP receive threshold"),
            )?;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = io;
        self.active = false;
        if let Some(p) = probe {
            let counter = match reason {
                Resume::Socket => &p.ready,
                Resume::Read | Resume::Command => &p.interrupted,
                Resume::Deadline => &p.expired,
            };
            counter.fetch_add(1, Relaxed);
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn get(stream: &tokio::net::TcpStream) -> std::io::Result<libc::c_int> {
    use std::os::fd::AsRawFd;
    let mut value: libc::c_int = 0;
    let mut len = size_of_val(&value) as libc::socklen_t;
    // SAFETY: the stream owns a live descriptor. The out parameters are
    // initialized and the provided length is exactly one C integer.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVLOWAT,
            (&raw mut value).cast(),
            &raw mut len,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if len as usize != size_of_val(&value) {
        return Err(std::io::Error::other("unexpected SO_RCVLOWAT size"));
    }
    Ok(value)
}

#[cfg(target_os = "linux")]
fn set(stream: &tokio::net::TcpStream, value: libc::c_int) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: this descriptor stays open for the synchronous call and
    // the option receives a pointer to a live C integer of the given size.
    let status = unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVLOWAT,
            (&raw const value).cast(),
            size_of_val(&value) as libc::socklen_t,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::torrent_task::{Message, PeerCodec};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;
    use tokio_util::codec::Framed;

    async fn pair() -> (PeerIo, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        (
            PeerIo::Tcp(Framed::new(server, PeerCodec::default())),
            client,
        )
    }

    fn stream(io: &PeerIo) -> &TcpStream {
        match io {
            PeerIo::Tcp(s) => s.get_ref(),
            _ => unreachable!(),
        }
    }

    fn batch(blocks: u8) -> Threshold {
        Threshold {
            blocks,
            ..Default::default()
        }
    }

    async fn read(io: &mut PeerIo) -> Option<Message> {
        timeout(Duration::from_secs(2), io.next())
            .await
            .expect("socket stranded below threshold")
            .unwrap()
    }

    #[tokio::test]
    async fn deadline_recovers_a_lone_cancel_and_rearms_for_a_partial_frame() {
        let (mut io, mut client) = pair().await;
        let mut policy = batch(8);
        let probe = UploadProbe::default();
        let cancel = Message::Cancel {
            piece: 9,
            begin: 0,
            length: 16384,
        };
        let wire = cancel.encode();
        for n in [wire.len(), 3, 9] {
            assert!(io.try_next_ready().is_none());
            policy.arm(&io, Some(&probe));
            assert!(policy.active());
            assert_eq!(get(stream(&io)).unwrap(), 136);
            client.write_all(&wire[..n]).await.unwrap();
            // The receive future may consume a prefix before the deadline.
            // Dropping it must preserve any buffered bytes in Framed.
            let early = timeout(Duration::from_millis(2), io.next()).await;
            policy.restore(&io, Resume::Deadline, Some(&probe)).unwrap();
            assert_eq!(get(stream(&io)).unwrap(), 1);
            client.write_all(&wire[n..]).await.unwrap();
            let actual = match early {
                Ok(r) => r.unwrap(),
                Err(_) => read(&mut io).await,
            };
            assert_eq!(actual, Some(cancel.clone()));
        }
        assert_eq!(probe.expired.load(Relaxed), 3);
        assert_eq!(probe.armed.load(Relaxed), 3);
    }

    #[tokio::test]
    async fn half_close_surfaces_below_the_threshold_and_preserves_the_final_frame() {
        let (mut io, mut client) = pair().await;
        let mut policy = batch(4);
        policy.arm(&io, None);
        assert_eq!(get(stream(&io)).unwrap(), 68);
        client.write_all(&Message::Choke.encode()).await.unwrap();
        client.shutdown().await.unwrap();
        assert_eq!(read(&mut io).await, Some(Message::Choke));
        policy.restore(&io, Resume::Socket, None).unwrap();
        assert!(read(&mut io).await.is_none());
    }

    #[tokio::test]
    async fn full_burst_keeps_wire_order_and_a_command_restores_the_original_option() {
        let (mut io, mut client) = pair().await;
        set(stream(&io), 2).unwrap();
        let mut policy = batch(8);
        let probe = UploadProbe::default();
        for reason in [Resume::Command, Resume::Socket] {
            policy.arm(&io, Some(&probe));
            assert_eq!(get(stream(&io)).unwrap(), 136);
            let requests: Vec<_> = (0..8)
                .map(|piece| Message::Request {
                    piece,
                    begin: 0,
                    length: 16384,
                })
                .collect();
            let bytes: Vec<_> = requests.iter().flat_map(Message::encode).collect();
            client.write_all(&bytes).await.unwrap();
            let first = read(&mut io).await.unwrap();
            policy.restore(&io, reason, Some(&probe)).unwrap();
            assert_eq!(get(stream(&io)).unwrap(), 2);
            assert_eq!(first, requests[0]);
            for message in &requests[1..] {
                assert_eq!(read(&mut io).await.as_ref(), Some(message));
            }
        }
        assert_eq!(probe.ready.load(Relaxed), 1);
        assert_eq!(probe.interrupted.load(Relaxed), 1);
    }

    #[tokio::test]
    async fn funded_read_releases_a_cancel_below_the_sixteen_frame_threshold() {
        let (mut io, mut client) = pair().await;
        let probe = UploadProbe::default();
        let mut policy = batch(16);
        let cancel = Message::Cancel {
            piece: 3,
            begin: 0,
            length: 16384,
        };
        assert!(io.try_next_ready().is_none());
        policy.arm(&io, Some(&probe));
        assert_eq!(get(stream(&io)).unwrap(), 272);
        client.write_all(&cancel.encode()).await.unwrap();
        policy.restore(&io, Resume::Read, Some(&probe)).unwrap();
        assert!(!policy.active());
        assert_eq!(get(stream(&io)).unwrap(), 1);
        assert_eq!(read(&mut io).await, Some(cancel));
        assert_eq!(probe.interrupted.load(Relaxed), 1);
        assert_eq!(probe.armed.load(Relaxed), 1);
    }

    #[tokio::test]
    async fn preserve_a_higher_initial_threshold_and_disable_further_attempts() {
        let (io, _client) = pair().await;
        set(stream(&io), 144).unwrap();
        let mut policy = batch(4);
        let probe = UploadProbe::default();
        policy.arm(&io, Some(&probe));
        assert!(!policy.active());
        assert_eq!(policy.blocks, 0);
        assert_eq!(get(stream(&io)).unwrap(), 144);
        assert_eq!(probe.unsupported.load(Relaxed), 1);
        assert_eq!(Threshold::new(false).blocks, 0);
    }
}

#[test]
fn refill_is_opt_in_and_does_not_scan_bitfields_for_ineligible_peers() {
    use Refill::*;
    for value in [None, Some("0"), Some("unknown")] {
        assert_eq!(Refill::from_setting(value, true, || panic!()), Immediate);
    }
    for (flag, mode) in [("1", Pause), ("overlap", Overlap)] {
        assert_eq!(
            Refill::from_setting(Some(flag), false, || panic!()),
            Immediate
        );
        assert_eq!(Refill::from_setting(Some(flag), true, || false), Immediate);
        assert_eq!(Refill::from_setting(Some(flag), true, || true), mode);
    }
    assert_eq!(Pause.delay().as_millis(), 1);
    assert_eq!(Overlap.delay().as_millis(), 3);
}
