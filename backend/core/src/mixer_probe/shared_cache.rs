use super::{MixerProbeKey, MixerProbeResult};
use lru::LruCache;
use parking_lot::Mutex;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::time::Instant;

/// Instance-owned LRU for successful raw Mixer HTTP measurements.
/// Pending reservations and ready samples share one capacity limit. They expire
/// from reservation and publication respectively; a zero TTL disables caching.
/// Pending reservations do not coalesce concurrent reads for the same key.
pub struct MixerSharedProbeCache {
    digest_key: [u8; 32],
    ttl: Duration,
    entries: Mutex<LruCache<Digest, Entry>>,
}

type Digest = [u8; 32];

struct Entry {
    since: Instant,
    state: EntryState,
}

enum EntryState {
    Pending(Arc<()>),
    Ready(MixerProbeResult),
}

pub(super) enum CacheLookup<'a> {
    Hit(MixerProbeResult),
    Miss(Option<Reservation<'a>>),
}

// Holds no lock. Dropping an unsuccessful or aborted attempt only removes
// its own reservation, never a replacement. Identity is allocation identity,
// so a still-live attempt cannot match a token created after eviction.
pub(super) struct Reservation<'a> {
    cache: Option<&'a MixerSharedProbeCache>,
    digest: Digest,
    token: Arc<()>,
}

impl MixerSharedProbeCache {
    #[must_use]
    pub fn new(capacity: NonZeroUsize, ttl: Duration) -> Self {
        Self { digest_key: rand::random(), ttl, entries: Mutex::new(LruCache::new(capacity)) }
    }

    fn digest(&self, key: MixerProbeKey<'_>) -> Digest {
        let mut hasher = blake3::Hasher::new_keyed(&self.digest_key);
        for field in [key.input, key.stream_id, key.profile] {
            hasher.update(&(field.len() as u64).to_le_bytes());
            hasher.update(field.as_bytes());
        }
        *hasher.finalize().as_bytes()
    }

    pub(super) fn begin(&self, key: MixerProbeKey<'_>) -> CacheLookup<'_> {
        if self.ttl.is_zero() {
            return CacheLookup::Miss(None);
        }
        let digest = self.digest(key);
        let mut entries = self.entries.lock();
        let now = Instant::now();
        if let Some(entry) = entries.get(&digest) {
            if let EntryState::Ready(sample) = &entry.state {
                if now.duration_since(entry.since) < self.ttl {
                    return CacheLookup::Hit(sample.clone());
                }
            }
        } else if entries.len() == entries.cap().get() {
            // Reclaim expired entries before a new key can evict a live one.
            entries.retain(|_, entry| now.duration_since(entry.since) < self.ttl);
        }
        let token = Arc::new(());
        entries.put(digest, Entry { since: now, state: EntryState::Pending(Arc::clone(&token)) });
        CacheLookup::Miss(Some(Reservation { cache: Some(self), digest, token }))
    }
}

impl Reservation<'_> {
    pub(super) fn publish(mut self, sample: MixerProbeResult) { self.finish(Some(sample)); }

    fn finish(&mut self, sample: Option<MixerProbeResult>) {
        let Some(cache) = self.cache.take() else { return };
        let mut entries = cache.entries.lock();
        let Some(entry) = entries.peek(&self.digest) else { return };
        if !matches!(&entry.state, EntryState::Pending(token) if Arc::ptr_eq(&self.token, token)) {
            return;
        }
        let now = Instant::now();
        if let Some(sample) = sample.filter(|_| now.duration_since(entry.since) < cache.ttl) {
            entries.put(self.digest, Entry { since: now, state: EntryState::Ready(sample) });
        } else {
            entries.pop(&self.digest);
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) { self.finish(None); }
}
