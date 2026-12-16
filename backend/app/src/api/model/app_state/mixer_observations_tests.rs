use super::{MixerCandidateMeasurements, MixerProbeFailure, MixerProbeObservation, MixerProbeOutcome, MEASUREMENT_TTL};
use shared::model::MixerLiveCandidateDto;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::time::Instant;
use tuliprox_core::{model::SourcesConfig, MixerProbeMeasurement};

fn candidate(input: &str) -> MixerLiveCandidateDto {
    MixerLiveCandidateDto { input: input.into(), stream_id: "007".into() }
}

fn measurement() -> MixerProbeMeasurement {
    MixerProbeMeasurement { throughput_bps: 8_000_000, required_bitrate_bps: Some(4_000_000), ttff_ms: 35 }
}

#[test]
fn mixer_status_observation_keeps_expired_sample_without_refreshing_its_age() {
    let cache = MixerCandidateMeasurements::default();
    let sources = Arc::new(SourcesConfig::default());
    let candidate = candidate("input-a");
    let measured_at = Instant::now();
    let completed_at = measured_at + Duration::from_secs(40);
    let observation = MixerProbeObservation {
        finished_at_ms: 120_000,
        finished_at: completed_at,
        outcome: MixerProbeOutcome::Measured {
            sample: measurement(),
            measured_at_ms: 80_000,
            measured_at,
            cached: true,
            bitrate_estimated: true,
        },
    };
    cache.begin_observation(&sources, 0, &candidate.input, &candidate.stream_id).finish(observation);

    let read = || cache.observations(&sources, 0, std::slice::from_ref(&candidate))[0].unwrap();
    let retained = read();
    assert_eq!(retained.fresh_sample(measured_at + MEASUREMENT_TTL - Duration::from_millis(1)), Some(measurement()));
    assert_eq!(read().fresh_sample(measured_at + MEASUREMENT_TTL), None);
    assert_eq!(read(), observation, "an expired observation remains available for display");
}

#[test]
fn mixer_status_observation_newer_error_wins_without_altering_playback_measurement() {
    let cache = MixerCandidateMeasurements::default();
    let sources = Arc::new(SourcesConfig::default());
    let candidate = candidate("input-a");
    let sample = measurement();
    cache.record(&sources, 0, &candidate.input, &candidate.stream_id, sample);
    let older = cache.begin_observation(&sources, 0, &candidate.input, &candidate.stream_id);
    let newer = cache.begin_observation(&sources, 0, &candidate.input, &candidate.stream_id);
    let now = Instant::now();
    let failure = MixerProbeObservation {
        finished_at_ms: 9,
        finished_at: now,
        outcome: MixerProbeOutcome::Failed(MixerProbeFailure {
            code: "mixer_probe_upstream_status",
            stage: Some("http"),
            upstream_status: Some(404),
            redirect_reason: None,
        }),
    };
    newer.finish(failure);
    older.finish(MixerProbeObservation {
        finished_at_ms: 10,
        finished_at: now,
        outcome: MixerProbeOutcome::Measured {
            sample,
            measured_at_ms: 0,
            measured_at: now,
            cached: false,
            bitrate_estimated: false,
        },
    });
    assert_eq!(cache.observations(&sources, 0, std::slice::from_ref(&candidate)), [Some(failure)]);
    assert_eq!(failure.fresh_sample(now), None);
    assert_eq!(cache.read(&sources, 0, &[candidate]), [Some(sample)], "do not change existing fallback state");
}

#[test]
fn mixer_status_observation_is_bounded_and_scoped_to_the_exact_origin_and_config() {
    let cache = MixerCandidateMeasurements::with_capacity(NonZeroUsize::new(1).unwrap());
    let sources = Arc::new(SourcesConfig::default());
    let replaced = Arc::new(SourcesConfig::default());
    let a = candidate("input-a");
    let b = candidate("input-b");
    let failure = MixerProbeObservation {
        finished_at_ms: 0,
        finished_at: Instant::now(),
        outcome: MixerProbeOutcome::Failed(MixerProbeFailure {
            code: "mixer_probe_timeout",
            stage: Some("metadata"),
            upstream_status: None,
            redirect_reason: None,
        }),
    };
    cache.begin_observation(&sources, 1, &a.input, &a.stream_id).finish(failure);
    let candidates = [a.clone(), b.clone()];
    assert_eq!(cache.observations(&sources, 1, &candidates), [Some(failure), None]);
    assert_eq!(cache.observations(&sources, 0, &candidates), [None, None]);
    assert_eq!(cache.observations(&replaced, 1, &candidates), [None, None]);
    assert_eq!(
        cache.observations(&sources, 1, &[MixerLiveCandidateDto { input: a.input.clone(), stream_id: "7".into() }]),
        [None]
    );
    let evicted = cache.begin_observation(&sources, 1, &a.input, &a.stream_id);
    cache.begin_observation(&sources, 1, &b.input, &b.stream_id).finish(failure);
    evicted.finish(failure);
    assert_eq!(cache.observations(&sources, 1, &candidates), [None, Some(failure)]);
}
