use super::AppState;

#[cfg(test)]
#[path = "mixer_observations_tests.rs"]
mod observation_tests;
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
pub(crate) struct MixerCandidateMeasurements {
    playback: Mutex<LruCache<CandidateKey, Entry>>,
    observations: Mutex<LruCache<CandidateKey, ObservationEntry>>,
}

impl Default for MixerCandidateMeasurements {
    fn default() -> Self { Self::with_capacity(NonZeroUsize::new(256).unwrap_or(NonZeroUsize::MIN)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MixerProbeFailure {
    pub code: &'static str,
    pub stage: Option<&'static str>,
    pub upstream_status: Option<u16>,
    pub redirect_reason: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixerProbeOutcome {
    Measured {
        sample: MixerProbeMeasurement,
        measured_at_ms: u64,
        measured_at: tokio::time::Instant,
        cached: bool,
        bitrate_estimated: bool,
    },
    Failed(MixerProbeFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MixerProbeObservation {
    pub finished_at_ms: u64,
    pub finished_at: tokio::time::Instant,
    pub outcome: MixerProbeOutcome,
}

impl MixerProbeObservation {
    pub(crate) fn remaining_validity(self, now: tokio::time::Instant) -> Duration {
        let based_on = match self.outcome {
            MixerProbeOutcome::Measured { measured_at, .. } => measured_at,
            MixerProbeOutcome::Failed(_) => self.finished_at,
        };
        MEASUREMENT_TTL.saturating_sub(now.saturating_duration_since(based_on))
    }

    pub(crate) fn fresh_sample(self, now: tokio::time::Instant) -> Option<MixerProbeMeasurement> {
        match self.outcome {
            MixerProbeOutcome::Measured { sample, .. } if !self.remaining_validity(now).is_zero() => Some(sample),
            _ => None,
        }
    }
}

struct ObservationEntry {
    sources: Weak<SourcesConfig>,
    attempt: Arc<()>,
    latest: Option<MixerProbeObservation>,
}

/// The reservation owns no lock; an older or evicted attempt cannot replace its successor.
pub(crate) struct MixerProbeObservationAttempt<'a> {
    cache: &'a MixerCandidateMeasurements,
    key: CandidateKey,
    attempt: Arc<()>,
}

impl MixerProbeObservationAttempt<'_> {
    pub(crate) fn finish(self, observation: MixerProbeObservation) {
        let mut entries = self.cache.observations.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.get_mut(&self.key).filter(|entry| Arc::ptr_eq(&entry.attempt, &self.attempt)) {
            entry.latest = Some(observation);
        }
    }
}

impl MixerCandidateMeasurements {
    fn with_capacity(capacity: NonZeroUsize) -> Self {
        Self { playback: Mutex::new(LruCache::new(capacity)), observations: Mutex::new(LruCache::new(capacity)) }
    }

    pub(crate) fn begin_observation(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        input: &str,
        stream_id: &str,
    ) -> MixerProbeObservationAttempt<'_> {
        let key = (source_index, Arc::from(input), Arc::from(stream_id));
        let sources = Arc::downgrade(sources);
        let attempt = Arc::new(());
        let mut entries = self.observations.lock().unwrap_or_else(PoisonError::into_inner);
        let latest = entries.peek(&key).filter(|entry| entry.sources.ptr_eq(&sources)).and_then(|entry| entry.latest);
        entries.put(key.clone(), ObservationEntry { sources, attempt: Arc::clone(&attempt), latest });
        MixerProbeObservationAttempt { cache: self, key, attempt }
    }

    pub(crate) fn observations(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        candidates: &[MixerLiveCandidateDto],
    ) -> Vec<Option<MixerProbeObservation>> {
        let entries = self.observations.lock().unwrap_or_else(PoisonError::into_inner);
        let identity = Arc::downgrade(sources);
        candidates
            .iter()
            .map(|candidate| {
                entries
                    .peek(&(source_index, candidate.input.clone(), candidate.stream_id.clone()))
                    .filter(|entry| entry.sources.ptr_eq(&identity))
                    .and_then(|entry| entry.latest)
            })
            .collect()
    }

    pub(crate) fn record(
        &self,
        sources: &Arc<SourcesConfig>,
        source_index: usize,
        input: &str,
        stream_id: &str,
        sample: MixerProbeMeasurement,
    ) {
        self.playback.lock().unwrap_or_else(PoisonError::into_inner).put(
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
        let mut entries = self.playback.lock().unwrap_or_else(PoisonError::into_inner);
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
