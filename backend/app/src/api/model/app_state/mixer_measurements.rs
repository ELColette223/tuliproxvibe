use super::AppState;
use lru::LruCache;
use shared::model::MixerLiveCandidateDto;
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::{Duration, Instant},
};
use tuliprox_core::{model::SourcesConfig, MixerProbeMeasurement};

type CandidateKey = (usize, Arc<str>, Arc<str>);
const MEASUREMENT_TTL: Duration = Duration::from_secs(60);

struct Entry {
    sources: Weak<SourcesConfig>,
    measured_at: Instant,
    sample: MixerProbeMeasurement,
}

/// Completed bandwidth and bitrate measurements, separate from reusable raw HTTP samples.
pub(crate) struct MixerCandidateMeasurements(Mutex<LruCache<CandidateKey, Entry>>);

impl Default for MixerCandidateMeasurements {
    fn default() -> Self {
        Self(Mutex::new(
            LruCache::new(NonZeroUsize::new(256).unwrap_or(NonZeroUsize::MIN)),
        ))
    }
}

impl MixerCandidateMeasurements {
    pub(crate) fn record(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        input: &str,
        stream_id: &str,
        sample: MixerProbeMeasurement,
    ) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).put(
            (source_index, Arc::from(input), Arc::from(stream_id)),
            Entry { sources: Arc::downgrade(sources), measured_at: Instant::now(), sample },
        );
    }

    pub(crate) fn read(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        candidates: &[MixerLiveCandidateDto],
    ) -> Vec<Option<MixerProbeMeasurement>> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let identity = Arc::downgrade(sources);
        candidates
            .iter()
            .map(|candidate| {
                entries
                    .get(&(source_index, candidate.input.clone(), candidate.stream_id.clone()))
                    .filter(|entry| entry.sources.ptr_eq(&identity) && entry.measured_at.elapsed() < MEASUREMENT_TTL)
                    .map(|entry| entry.sample)
            })
            .collect()
    }
}

impl AppState {
    /// Record a completed probe against the exact Sources snapshot that resolved its candidate.
    pub(crate) fn record_mixer_candidate_measurement(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        input: &str,
        stream_id: &str,
        sample: MixerProbeMeasurement,
    ) {
        self.mixer_measurements.record(sources, source_index, input, stream_id, sample);
    }
}
