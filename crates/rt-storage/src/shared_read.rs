//! Bounded sharing of exact, simultaneous Linux peer reads on one mount.
//! The table owns coordinates and completion channels only. The worker owns
//! physical admission, and each recipient keeps its own rate and peer leases.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, Weak,
};
use tokio::sync::oneshot;

use crate::file_handle::{LeasedFile, LeasedFileHandle};
use crate::scheduler::StorageRead;

const MAX_KEYS: usize = 64;
const MAX_FOLLOWERS: usize = 16;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    path: PathBuf,
    offset: u64,
    len: usize,
    epoch: u64,
}

type Reply = (Weak<LeasedFile>, bytes::Bytes);
type Listeners = Vec<oneshot::Sender<Reply>>;

#[derive(Debug, Default)]
pub(crate) struct SharedReads(Mutex<HashMap<Key, Listeners>>);

#[derive(Debug)]
pub(crate) struct Owner {
    reads: Arc<SharedReads>,
    key: Key,
    finished: bool,
}

impl Owner {
    pub(crate) fn finish(mut self, source: &LeasedFileHandle, result: StorageRead) -> StorageRead {
        let listeners = self
            .reads
            .0
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&self.key)
            .unwrap_or_default();
        self.finished = true;
        if !listeners.iter().any(|tx| !tx.is_closed()) {
            return result;
        }
        let bytes = result.into_bytes();
        for tx in listeners {
            let _ = tx.send((source.source_weak(), bytes.clone()));
        }
        StorageRead::Bytes(bytes)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if !self.finished {
            // Dropping the senders wakes followers to retry independently.
            self.reads
                .0
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .remove(&self.key);
        }
    }
}

pub(crate) enum Admission {
    Submit(Option<Owner>),
    Shared(bytes::Bytes),
}

impl SharedReads {
    pub(crate) async fn admit(
        self: &Arc<Self>,
        path: &Path,
        offset: u64,
        len: usize,
        epoch: &AtomicU64,
    ) -> Admission {
        let generation = epoch.load(Ordering::Acquire);
        let key = Key {
            path: path.to_owned(),
            offset,
            len,
            epoch: generation,
        };
        let receiver = {
            let mut table = self.0.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(listeners) = table.get_mut(&key) {
                listeners.retain(|tx| !tx.is_closed());
                if listeners.len() >= MAX_FOLLOWERS {
                    return Admission::Submit(None);
                }
                let (tx, rx) = oneshot::channel();
                listeners.push(tx);
                rx
            } else if table.len() < MAX_KEYS {
                table.insert(key.clone(), Vec::new());
                return Admission::Submit(Some(Owner {
                    reads: self.clone(),
                    key,
                    finished: false,
                }));
            } else {
                return Admission::Submit(None);
            }
        };
        if let Ok((source, bytes)) = receiver.await {
            // Keep the exact original descriptor alive across validation.
            // A bare inode number could have been recycled after eviction.
            if let Some(file) = source.upgrade() {
                if bytes.len() == len
                    && crate::warm_read::cached_extent(
                        path,
                        file.identity(),
                        offset.saturating_add(len as u64),
                    )
                    .unwrap_or(false)
                    && epoch.load(Ordering::Acquire) == generation
                {
                    return Admission::Shared(bytes);
                }
            }
        }
        Admission::Submit(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::poll;
    use std::task::Poll;

    #[tokio::test]
    async fn cancellation_releases_followers_without_stealing_newer_generation() {
        let r = Arc::new(SharedReads::default());
        let generation = AtomicU64::new(1);
        let request = || r.admit(Path::new("/tmp/item"), 4, 8, &generation);
        let Admission::Submit(Some(owner)) = request().await else {
            panic!()
        };
        let mut waiter = Box::pin(request());
        assert!(matches!(poll!(&mut waiter), Poll::Pending));
        generation.store(2, Ordering::Release);
        let Admission::Submit(Some(newer)) = request().await else {
            panic!()
        };
        drop(owner);
        assert!(matches!(waiter.await, Admission::Submit(None)));
        assert_eq!(r.0.lock().unwrap().len(), 1);
        drop(newer);
        assert!(r.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn bounded_waiters_release_slots_when_cancelled() {
        let r = Arc::new(SharedReads::default());
        let generation = AtomicU64::new(1);
        let request = || r.admit(Path::new("/tmp/item"), 0, 8, &generation);
        let Admission::Submit(Some(_owner)) = request().await else {
            panic!()
        };
        let mut waiting = Vec::new();
        for _ in 0..MAX_FOLLOWERS {
            let mut waiter = Box::pin(request());
            assert!(poll!(&mut waiter).is_pending());
            waiting.push(waiter);
        }
        assert!(matches!(request().await, Admission::Submit(None)));
        waiting.pop();
        assert!(poll!(Box::pin(request())).is_pending());
    }
}
