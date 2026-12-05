use super::{
    shared_cache::CacheLookup,
    tests::{client_builder, http_sample, limits, pcm_wav_response, start_http_fixture, start_recording_http_fixture},
    MixerCandidateTestError, MixerHttpProbe, MixerHttpProbeLimits, MixerHttpSampleUse, MixerProbeError, MixerProbeKey,
    MixerProbeResult, MixerSharedCandidateTestContext, MixerSharedProbeCache, MixerTestCandidate,
};
use crate::utils::ffmpeg::ProbeFailureKind;
use std::{
    num::NonZeroUsize,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{advance, timeout},
};

const TTL: Duration = Duration::from_secs(10);
const SAMPLE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde";

fn key(stream_id: &str) -> MixerProbeKey<'_> { MixerProbeKey { input: "input", stream_id, profile: "account-a" } }

fn cache(capacity: usize) -> MixerSharedProbeCache {
    MixerSharedProbeCache::new(NonZeroUsize::new(capacity).unwrap(), TTL)
}

fn hit(cache: &MixerSharedProbeCache, key: MixerProbeKey<'_>) -> MixerProbeResult {
    match cache.begin(key) {
        CacheLookup::Hit(sample) => sample,
        CacheLookup::Miss(_) => panic!("expected a ready HTTP sample"),
    }
}

#[tokio::test(start_paused = true)]
async fn shared_cache_expires_ready_samples_from_publication_without_sliding_on_hit() {
    let cache = cache(1);
    let key = key("1");
    let CacheLookup::Miss(Some(attempt)) = cache.begin(key) else { panic!("expected a new reservation") };
    advance(TTL / 2).await;
    let sample = http_sample();
    attempt.publish(sample.clone());
    advance(TTL.checked_sub(Duration::from_millis(1)).unwrap()).await;
    assert_eq!(hit(&cache, key), sample);
    advance(Duration::from_millis(1)).await;
    assert!(matches!(cache.begin(key), CacheLookup::Miss(Some(_))));
}

#[test]
fn shared_cache_zero_ttl_does_not_reserve_or_return_samples() {
    let cache = MixerSharedProbeCache::new(NonZeroUsize::new(1).unwrap(), Duration::ZERO);
    for _ in 0..2 {
        assert!(matches!(cache.begin(key("1")), CacheLookup::Miss(None)));
    }
}

#[test]
fn shared_cache_key_debug_omits_candidate_and_profile_material() {
    let key = MixerProbeKey { input: "synthetic-input", stream_id: "synthetic-stream", profile: "synthetic-account" };
    let debug = format!("{key:?}");
    for raw in [key.input, key.stream_id, key.profile] {
        assert!(!debug.contains(raw));
    }
}

#[test]
fn shared_cache_keys_isolate_profiles_and_frame_candidate_fields() {
    let cache = cache(4);
    let first = MixerProbeKey { input: "ab", stream_id: "c", profile: "account-a" };
    let CacheLookup::Miss(Some(attempt)) = cache.begin(first) else { panic!("expected a new reservation") };
    attempt.publish(http_sample());

    for other in [
        MixerProbeKey { profile: "account-b", ..first },
        MixerProbeKey { input: "a", stream_id: "bc", ..first },
        MixerProbeKey { input: "other", ..first },
        MixerProbeKey { stream_id: "other", ..first },
    ] {
        assert!(matches!(cache.begin(other), CacheLookup::Miss(Some(_))));
    }
    assert_eq!(hit(&cache, first), http_sample());
    assert!(matches!(self::cache(1).begin(first), CacheLookup::Miss(Some(_))));
}

#[test]
fn shared_cache_bounds_pending_and_ready_together_and_evicts_least_recently_used() {
    let cache = cache(2);
    let CacheLookup::Miss(Some(ready)) = cache.begin(key("ready")) else { panic!("expected a new reservation") };
    ready.publish(http_sample());
    let CacheLookup::Miss(Some(evicted)) = cache.begin(key("pending")) else { panic!("expected a new reservation") };
    assert_eq!(hit(&cache, key("ready")), http_sample());
    let CacheLookup::Miss(Some(recent)) = cache.begin(key("recent")) else { panic!("expected a new reservation") };
    evicted.publish(http_sample());
    recent.publish(http_sample());

    assert_eq!(hit(&cache, key("ready")), http_sample());
    assert_eq!(hit(&cache, key("recent")), http_sample());
    let CacheLookup::Miss(Some(new)) = cache.begin(key("pending")) else { panic!("evicted attempt must not publish") };
    assert_eq!(hit(&cache, key("recent")), http_sample());
    assert!(matches!(cache.begin(key("ready")), CacheLookup::Miss(Some(_))));
    drop(new);
}

#[tokio::test(start_paused = true)]
async fn shared_cache_prunes_expired_pending_and_ready_before_evicting_a_fresh_sample() {
    let cache = cache(3);
    let CacheLookup::Miss(Some(old_pending)) = cache.begin(key("old-pending")) else {
        panic!("expected a new reservation")
    };
    let CacheLookup::Miss(Some(old_ready)) = cache.begin(key("old-ready")) else {
        panic!("expected a new reservation")
    };
    old_ready.publish(http_sample());
    advance(TTL / 2).await;
    let CacheLookup::Miss(Some(fresh)) = cache.begin(key("fresh")) else { panic!("expected a new reservation") };
    fresh.publish(http_sample());
    // Make the old Ready entry more recently used, without renewing its TTL.
    assert_eq!(hit(&cache, key("old-ready")), http_sample());
    advance(TTL / 2).await;
    for name in ["one", "two"] {
        let CacheLookup::Miss(Some(attempt)) = cache.begin(key(name)) else { panic!("expected a new reservation") };
        attempt.publish(http_sample());
    }
    old_pending.publish(http_sample());
    assert_eq!(hit(&cache, key("fresh")), http_sample());
    assert_eq!(hit(&cache, key("one")), http_sample());
    assert_eq!(hit(&cache, key("two")), http_sample());
}

#[test]
fn shared_cache_late_publication_cannot_overwrite_or_recreate_after_eviction() {
    for evict in [false, true] {
        let cache = cache(1);
        let CacheLookup::Miss(Some(older)) = cache.begin(key("same")) else { panic!("expected older reservation") };
        let CacheLookup::Miss(Some(newer)) = cache.begin(key("same")) else { panic!("pending must not block") };
        let newer_sample = MixerProbeResult { measured_at_ms: 1001, ..http_sample() };
        newer.publish(newer_sample.clone());
        if evict {
            let CacheLookup::Miss(Some(other)) = cache.begin(key("other")) else { panic!("expected eviction") };
            other.publish(http_sample());
        }
        older.publish(http_sample());
        if evict {
            assert_eq!(hit(&cache, key("other")), http_sample());
            assert!(matches!(cache.begin(key("same")), CacheLookup::Miss(Some(_))));
        } else {
            assert_eq!(hit(&cache, key("same")), newer_sample);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn shared_cache_expired_reservation_cannot_publish() {
    let cache = cache(1);
    let key = key("1");
    let CacheLookup::Miss(Some(attempt)) = cache.begin(key) else { panic!("expected a new reservation") };
    advance(TTL).await;
    attempt.publish(http_sample());
    assert!(matches!(cache.begin(key), CacheLookup::Miss(Some(_))));
}

#[test]
fn shared_cache_dropped_reservation_frees_capacity_without_clearing_its_replacement() {
    let cache = cache(2);
    let CacheLookup::Miss(Some(ready)) = cache.begin(key("ready")) else { panic!("expected a new reservation") };
    ready.publish(http_sample());
    let CacheLookup::Miss(Some(older)) = cache.begin(key("pending")) else { panic!("expected older reservation") };
    let CacheLookup::Miss(Some(newer)) = cache.begin(key("pending")) else { panic!("expected replacement") };
    drop(older);
    newer.publish(http_sample());
    assert_eq!(hit(&cache, key("pending")), http_sample());
    assert_eq!(hit(&cache, key("ready")), http_sample());

    let CacheLookup::Miss(Some(aborted)) = cache.begin(key("aborted")) else { panic!("expected a new reservation") };
    assert_eq!(hit(&cache, key("ready")), http_sample());
    drop(aborted);
    let CacheLookup::Miss(Some(retry)) = cache.begin(key("retry")) else { panic!("expected a new reservation") };
    retry.publish(http_sample());
    assert_eq!(hit(&cache, key("ready")), http_sample());
    assert_eq!(hit(&cache, key("retry")), http_sample());
}

fn context(client: &reqwest::Client) -> MixerSharedCandidateTestContext<'_> {
    MixerSharedCandidateTestContext {
        now_ms: 1_000,
        ffprobe_client: client,
        user_agent: None,
        analyze_duration: 1_000_000,
        probe_size: 0,
        timeout_secs: 6,
        cancel: None,
    }
}

fn candidate(stream_id: &str, addr: std::net::SocketAddr) -> MixerTestCandidate<'_> {
    MixerTestCandidate { key: key(stream_id), url: format!("http://{addr}/{stream_id}").parse().unwrap() }
}

#[tokio::test]
async fn shared_candidate_allows_an_independent_read_while_http_is_stalled() {
    let stalled_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stalled_address = stalled_listener.local_addr().unwrap();
    let (fast_address, fast_requests, fixture) = start_http_fixture(vec![SAMPLE.to_vec()]).await;
    let cache = Arc::new(cache(2));
    let probe = MixerHttpProbe::new(
        client_builder(),
        MixerHttpProbeLimits { timeout: Duration::from_secs(30), ..limits(5, 0) },
    )
    .unwrap();
    let client = client_builder().build().unwrap();
    let stalled = tokio::spawn({
        let (cache, probe, client) = (Arc::clone(&cache), probe.clone(), client.clone());
        async move { probe.test_candidate_shared(&cache, candidate("stalled", stalled_address), context(&client)).await }
    });
    let (mut socket, _) = timeout(Duration::from_secs(5), stalled_listener.accept()).await.unwrap().unwrap();
    let mut request = [0_u8; 1024];
    assert!(timeout(Duration::from_secs(5), socket.read(&mut request)).await.unwrap().unwrap() > 0);

    let fast = timeout(Duration::from_secs(5), async {
        let fast_context = context(&client);
        for _ in 0..2 {
            assert_eq!(
                probe.test_candidate_shared(&cache, candidate("fast", fast_address), fast_context).await,
                Err(MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other)),
            );
        }
    });
    fast.await.expect("independent read and cache hit must not wait for the other HTTP response");
    assert!(!stalled.is_finished());
    assert_eq!(fast_requests.load(Ordering::SeqCst), 1);
    let raw = hit(&cache, key("fast"));
    assert_eq!(raw.bytes_sampled, 5);
    assert_eq!(raw.measurement.required_bitrate_bps, None);
    assert_eq!(raw.measured_at_ms, 1_000);

    socket.write_all(SAMPLE).await.unwrap();
    assert_eq!(stalled.await.unwrap(), Err(MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other)));
    fixture.abort();
}

#[tokio::test]
async fn shared_candidate_does_not_reuse_http_failures() {
    let (address, requests, fixture) = start_http_fixture(vec![
        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        SAMPLE.to_vec(),
    ])
    .await;
    let probe = MixerHttpProbe::new(client_builder(), limits(5, 0)).unwrap();
    let client = client_builder().build().unwrap();
    let cache = cache(1);
    for error in [
        MixerCandidateTestError::Http(MixerProbeError::HttpStatus(503)),
        MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other),
        MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other),
    ] {
        assert_eq!(probe.test_candidate_shared(&cache, candidate("same", address), context(&client)).await, Err(error));
    }
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    fixture.abort();
}

#[tokio::test]
#[ignore = "requires ffprobe on PATH"]
async fn shared_candidate_reports_sample_use_without_caching_ffprobe_enrichment() {
    let (address, requests, fixture) = start_recording_http_fixture(vec![pcm_wav_response()]).await;
    let probe = MixerHttpProbe::new(client_builder(), limits(4096, 0)).unwrap();
    let client = client_builder().build().unwrap();
    let cache = cache(1);
    let context = MixerSharedCandidateTestContext { probe_size: 16_044, ..context(&client) };
    for (http_sample_use, now_ms) in [(MixerHttpSampleUse::Fresh, 1_000), (MixerHttpSampleUse::Cached, 9_000)] {
        let context = MixerSharedCandidateTestContext { now_ms, ..context };
        let result = probe.test_candidate_shared(&cache, candidate("same.wav", address), context).await.unwrap();
        assert_eq!(result.http_sample_use, http_sample_use);
        assert_eq!(result.enriched.http.measured_at_ms, 1_000);
        assert_eq!(result.enriched.http.measurement.required_bitrate_bps, Some(128_000));
    }
    assert_eq!(hit(&cache, key("same.wav")).measurement.required_bitrate_bps, None);
    assert_eq!(requests.lock().await.len(), 3);
    fixture.abort();
}
