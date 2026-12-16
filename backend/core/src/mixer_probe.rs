use crate::utils::ffmpeg::{FfmpegExecutor, ProbeFailureKind, ProbeParams, ProbeStreamStats, ProbeUrlOutcome};
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

mod shared_cache;
mod transport;
use shared_cache::CacheLookup;
pub use shared_cache::MixerSharedProbeCache;
use transport::{request_error, MixerProbeTransport};

/// Limits that bound one HTTP source-channel measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerHttpProbeLimits {
    pub max_sample_bytes: u64,
    pub max_redirects: u16,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MixerProbeError {
    #[error("Mixer probe only supports HTTP(S) URLs")]
    UnsupportedScheme,
    #[error("Mixer probe limits must permit a non-empty sample within a non-zero timeout")]
    InvalidLimits,
    #[error("Mixer probe request failed")]
    Request,
    #[error("Mixer probe redirect rejected: {0:?}")]
    Redirect(MixerProbeRedirectFailure),
    #[error("Mixer probe received HTTP status {0}")]
    HttpStatus(u16),
    #[error("Mixer probe response stream failed")]
    Stream,
    #[error("Mixer probe received no payload bytes")]
    EmptySample,
    #[error("Mixer probe ended before the full sampling window")]
    IncompleteSample,
    #[error("Mixer probe timed out")]
    Timeout,
}

/// The check that stopped a redirect. No variant carries any origin-provided data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerProbeRedirectFailure {
    DestinationPolicy,
    CredentialEcho,
    NonPublicAddress,
    InvalidDestination,
    HttpsDowngrade,
    MissingLocation,
    MultipleLocations,
    InvalidLocation,
    LimitReached,
    LoopDetected,
}

impl MixerProbeRedirectFailure {
    /// Stable, log-only detail; the HTTP API exposes a coarser reason.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DestinationPolicy => "destination_policy",
            Self::CredentialEcho => "credential_echo",
            Self::NonPublicAddress => "non_public_address",
            Self::InvalidDestination => "invalid_destination",
            Self::HttpsDowngrade => "https_downgrade",
            Self::MissingLocation => "missing_location",
            Self::MultipleLocations => "multiple_locations",
            Self::InvalidLocation => "invalid_location",
            Self::LimitReached => "limit_reached",
            Self::LoopDetected => "loop_detected",
        }
    }
}

/// Identifies one candidate and probe profile in the in-memory cache.
#[derive(Clone, Copy)]
pub struct MixerProbeKey<'a> {
    pub input: &'a str,
    pub stream_id: &'a str,
    /// For shared tests, identify the admitted account, resolved source/route,
    /// and effective HTTP settings that determine the measurement. Change the
    /// profile when any of those change; do not pass raw credentials or URLs.
    pub profile: &'a str,
}

impl std::fmt::Debug for MixerProbeKey<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MixerProbeKey").finish_non_exhaustive()
    }
}

/// A server-resolved candidate. The caller is responsible for matching the key
/// to the URL and invalidating its cache namespace when source routing changes.
pub struct MixerTestCandidate<'a> {
    pub key: MixerProbeKey<'a>,
    pub url: reqwest::Url,
}

/// Caller-owned limits and cancellation for one candidate test.
#[derive(Clone, Copy)]
pub struct MixerCandidateTestContext<'a> {
    pub now_ms: u64,
    pub ttl_ms: u64,
    pub analyze_duration: u64,
    pub probe_size: u64,
    pub timeout_secs: u64,
    pub cancel: Option<&'a CancellationToken>,
}

/// Caller-owned ffprobe settings and cancellation for a shared test.
#[derive(Clone, Copy)]
pub struct MixerSharedCandidateTestContext<'a> {
    /// Measurement timestamp for the result only. Shared freshness is determined
    /// by the cache's monotonic clock and fixed TTL.
    pub now_ms: u64,
    pub analyze_duration: u64,
    pub probe_size: u64,
    pub timeout_secs: u64,
    pub cancel: Option<&'a CancellationToken>,
}

impl<'a> MixerSharedCandidateTestContext<'a> {
    fn from_local(context: MixerCandidateTestContext<'a>) -> Self {
        let MixerCandidateTestContext { now_ms, analyze_duration, probe_size, timeout_secs, cancel, .. } = context;
        Self { now_ms, analyze_duration, probe_size, timeout_secs, cancel }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerHttpSampleUse {
    Fresh,
    Cached,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixerCandidateTestResult {
    pub http_sample_use: MixerHttpSampleUse,
    pub enriched: MixerEnrichedProbeResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MixerCandidateTestError {
    #[error("Mixer candidate test cancelled")]
    Cancelled,
    #[error("Mixer candidate HTTP measurement failed: {0}")]
    Http(#[from] MixerProbeError),
    #[error("Mixer candidate metadata read failed: {0}")]
    Metadata(MixerProbeError),
    #[error("Mixer candidate ffprobe failed: {0:?}")]
    Ffprobe(ProbeFailureKind),
}

/// Bounded redirect-aware HTTP source-channel measurement.
#[derive(Clone)]
pub struct MixerHttpProbe {
    transport: MixerProbeTransport,
    limits: MixerHttpProbeLimits,
    sample_window: Option<Duration>,
}

impl MixerHttpProbe {
    #[must_use]
    pub fn new(limits: MixerHttpProbeLimits) -> Self {
        Self { transport: MixerProbeTransport::default(), limits, sample_window: None }
    }

    pub fn with_user_agent(mut self, agent: &str) -> Result<Self, MixerProbeError> {
        self.transport.user_agent = Some(agent.parse().map_err(|_| MixerProbeError::Request)?);
        Ok(self)
    }

    #[must_use]
    pub fn with_destination_policy(mut self, allowed: impl Fn(&reqwest::Url) -> bool + Send + Sync + 'static) -> Self {
        self.transport.destination_allowed = Some(std::sync::Arc::new(allowed));
        self
    }

    #[must_use]
    pub fn with_admitted_credentials(mut self, username: String, password: String) -> Self {
        self.transport.credentials = Some(std::sync::Arc::new((username, password)));
        self
    }

    #[must_use]
    pub fn destination_allowed(&self, url: &reqwest::Url) -> bool {
        self.transport.destination_allowed.as_ref().is_none_or(|allowed| allowed(url))
    }

    /// Measure for a full window after the first payload byte. In this mode `limits.timeout`
    /// bounds the time to first payload, and reaching EOF or the byte cap early is an error.
    pub fn with_sample_window(mut self, window: Duration) -> Self {
        self.sample_window = Some(window);
        self
    }

    /// Tests one resolved candidate. Both reads start from the same URL; the
    /// caller must obtain provider admission and supply its effective destination policy.
    /// A failed ffprobe run does not invalidate a successful HTTP sample.
    ///
    /// # Errors
    /// Returns cancellation or the typed failure of the HTTP or ffprobe stage.
    pub async fn test_candidate(
        &self,
        cache: &mut MixerProbeCache,
        candidate: MixerTestCandidate<'_>,
        context: MixerCandidateTestContext<'_>,
    ) -> Result<MixerCandidateTestResult, MixerCandidateTestError> {
        Self::validate_candidate(&candidate.url, context.cancel)?;
        let MixerProbeKey { input, stream_id, profile } = candidate.key;
        let cached = cache.get_fresh(input, stream_id, profile, context.now_ms, context.ttl_ms);
        let (http, http_sample_use) = if let Some(cached) = cached {
            (cached.clone(), MixerHttpSampleUse::Cached)
        } else {
            let result = self.measure_candidate_http(candidate.url.clone(), context.now_ms, context.cancel).await?;
            cache.insert(input, stream_id, profile, result.clone());
            (result, MixerHttpSampleUse::Fresh)
        };
        self.enrich_candidate(
            http,
            http_sample_use,
            &candidate.url,
            MixerSharedCandidateTestContext::from_local(context),
        )
        .await
    }

    /// Tests one resolved candidate with an instance-owned cache for the raw HTTP sample.
    /// As with [`Self::test_candidate`], the caller owns provider admission. The
    /// candidate's profile must distinguish the admitted account, route, and HTTP
    /// measurement settings. A hit skips only the HTTP measurement, not ffprobe.
    /// Successful HTTP samples are eligible for publication before ffprobe starts.
    ///
    /// # Errors
    /// Returns cancellation or the typed failure of the HTTP or ffprobe stage.
    pub async fn test_candidate_shared(
        &self,
        cache: &MixerSharedProbeCache,
        candidate: MixerTestCandidate<'_>,
        context: MixerSharedCandidateTestContext<'_>,
    ) -> Result<MixerCandidateTestResult, MixerCandidateTestError> {
        Self::validate_candidate(&candidate.url, context.cancel)?;
        let (http, http_sample_use) = match cache.begin(candidate.key) {
            CacheLookup::Hit(sample) => (sample, MixerHttpSampleUse::Cached),
            CacheLookup::Miss(reservation) => {
                let sample = self.measure_candidate_http(candidate.url.clone(), context.now_ms, context.cancel).await?;
                if let Some(reservation) = reservation {
                    reservation.publish(sample.clone());
                }
                (sample, MixerHttpSampleUse::Fresh)
            }
        };
        self.enrich_candidate(http, http_sample_use, &candidate.url, context).await
    }

    fn validate_candidate(
        url: &reqwest::Url,
        cancel: Option<&CancellationToken>,
    ) -> Result<(), MixerCandidateTestError> {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(MixerCandidateTestError::Cancelled);
        }
        if !matches!(url.scheme(), "http" | "https") {
            return Err(MixerProbeError::UnsupportedScheme.into());
        }
        Ok(())
    }

    async fn measure_candidate_http(
        &self,
        url: reqwest::Url,
        now_ms: u64,
        cancel: Option<&CancellationToken>,
    ) -> Result<MixerProbeResult, MixerCandidateTestError> {
        let measure = self.measure(url, None, now_ms);
        if let Some(cancel) = cancel {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(MixerCandidateTestError::Cancelled),
                result = measure => Ok(result?),
            }
        } else {
            Ok(measure.await?)
        }
    }

    async fn enrich_candidate(
        &self,
        http: MixerProbeResult,
        http_sample_use: MixerHttpSampleUse,
        url: &reqwest::Url,
        context: MixerSharedCandidateTestContext<'_>,
    ) -> Result<MixerCandidateTestResult, MixerCandidateTestError> {
        let params = ProbeParams {
            url: url.as_str(),
            user_agent: None,
            analyze_duration: context.analyze_duration,
            probe_size: context.probe_size,
            timeout_secs: context.timeout_secs,
        };
        let enriched = self.probe_ffprobe(&http, &params, context.cancel).await?;
        Ok(MixerCandidateTestResult { http_sample_use, enriched })
    }

    async fn probe_ffprobe(
        &self,
        http: &MixerProbeResult,
        params: &ProbeParams<'_>,
        cancel: Option<&CancellationToken>,
    ) -> Result<MixerEnrichedProbeResult, MixerCandidateTestError> {
        let run = tokio::time::timeout(Duration::from_secs(params.timeout_secs), async {
            if params.probe_size == 0 {
                return Err(MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other));
            }
            let url = reqwest::Url::parse(params.url).map_err(|_| MixerProbeError::UnsupportedScheme);
            let (response, _, first_chunk) = self
                .open_with_first_payload(url.map_err(MixerCandidateTestError::Metadata)?)
                .await
                .map_err(MixerCandidateTestError::Metadata)?;
            let (outcome, bitrate_estimated) = FfmpegExecutor::probe_mixer_pipe(response, first_chunk, params)
                .await
                .map_err(MixerCandidateTestError::Metadata)?;
            match outcome {
                ProbeUrlOutcome::Success(_, video, audio, stats) => {
                    let mut metadata = MixerFfprobeMetadata::from_probe_output(stats, video, audio);
                    metadata.bitrate_estimated = bitrate_estimated;
                    Ok(http.enrich_with_ffprobe(Some(metadata)))
                }
                ProbeUrlOutcome::Failed(kind) => Err(MixerCandidateTestError::Ffprobe(kind)),
            }
        });
        let result = if let Some(token) = cancel {
            tokio::select! {
                biased;
                () = token.cancelled() => return Err(MixerCandidateTestError::Cancelled),
                result = run => result,
            }
        } else {
            run.await
        };
        result.unwrap_or(Err(MixerCandidateTestError::Metadata(MixerProbeError::Timeout)))
    }

    pub async fn measure_cached(
        &self,
        cache: &mut MixerProbeCache,
        key: MixerProbeKey<'_>,
        url: reqwest::Url,
        required_bitrate_bps: Option<u64>,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<MixerProbeResult, MixerProbeError> {
        if let Some(result) = cache.get_fresh(key.input, key.stream_id, key.profile, now_ms, ttl_ms) {
            return Ok(result.clone());
        }
        let result = self.measure(url, required_bitrate_bps, now_ms).await?;
        cache.insert(key.input, key.stream_id, key.profile, result.clone());
        Ok(result)
    }

    pub async fn measure(
        &self,
        url: reqwest::Url,
        required_bitrate_bps: Option<u64>,
        measured_at_ms: u64,
    ) -> Result<MixerProbeResult, MixerProbeError> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(MixerProbeError::UnsupportedScheme);
        }
        if self.limits.max_sample_bytes == 0
            || self.limits.timeout.is_zero()
            || self.sample_window.is_some_and(|window| window.is_zero())
        {
            return Err(MixerProbeError::InvalidLimits);
        }
        self.measure_within_limits(url, required_bitrate_bps, measured_at_ms).await
    }

    async fn open_with_first_payload(
        &self,
        url: reqwest::Url,
    ) -> Result<(reqwest::Response, u16, bytes::Bytes), MixerProbeError> {
        tokio::time::timeout(self.limits.timeout, async {
            let (mut response, redirects) = self.transport.open(url, self.limits.max_redirects).await?;
            while let Some(chunk) =
                response.chunk().await.map_err(|err| request_error(&err, MixerProbeError::Stream))?
            {
                if !chunk.is_empty() {
                    return Ok((response, redirects, chunk));
                }
            }
            Err(MixerProbeError::EmptySample)
        })
        .await
        .map_err(|_| MixerProbeError::Timeout)?
    }

    async fn measure_within_limits(
        &self,
        url: reqwest::Url,
        required_bitrate_bps: Option<u64>,
        measured_at_ms: u64,
    ) -> Result<MixerProbeResult, MixerProbeError> {
        let started_at = Instant::now();
        let first_deadline = started_at.checked_add(self.limits.timeout).ok_or(MixerProbeError::InvalidLimits)?;
        let (mut response, redirects_followed, first_chunk) = self.open_with_first_payload(url).await?;
        let first_chunk_len = first_chunk.len() as u64;
        drop(first_chunk);
        let first_payload_at = Instant::now();
        let sample_deadline = if let Some(window) = self.sample_window {
            first_payload_at.checked_add(window).ok_or(MixerProbeError::InvalidLimits)?
        } else {
            first_deadline
        };
        let byte_cap = self.limits.max_sample_bytes;
        let mut bytes_sampled = byte_cap.min(first_chunk_len);
        let deadline = tokio::time::sleep_until(sample_deadline);
        tokio::pin!(deadline);
        let window_elapsed = loop {
            if bytes_sampled == byte_cap {
                break false;
            }
            let next = tokio::select! {
                biased;
                () = &mut deadline => break true,
                chunk = response.chunk() => chunk.map_err(|err| request_error(&err, MixerProbeError::Stream))?,
            };
            let Some(chunk) = next else { break false };
            bytes_sampled += (byte_cap - bytes_sampled).min(chunk.len() as u64);
        };
        let payload_duration = match (self.sample_window, window_elapsed) {
            (Some(window), true) => window,
            (Some(_), false) => return Err(MixerProbeError::IncompleteSample),
            (None, true) => return Err(MixerProbeError::Timeout),
            (None, false) => first_payload_at.elapsed().max(Duration::from_millis(1)),
        };
        let throughput_bps = u64::try_from(u128::from(bytes_sampled) * 8 * 1_000 / payload_duration.as_millis().max(1))
            .unwrap_or(u64::MAX);
        let ttff_ms = u64::try_from(first_payload_at.duration_since(started_at).as_millis()).unwrap_or(u64::MAX);

        Ok(MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps, required_bitrate_bps, ttff_ms },
            bytes_sampled,
            redirects_followed,
            measured_at_ms,
            sampled_at: Instant::now(),
        })
    }
}

/// Mixer source-test measurement. Throughput and required bitrate are both
/// expressed in bits per second; time to first byte is diagnostic only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerProbeMeasurement {
    pub throughput_bps: u64,
    pub required_bitrate_bps: Option<u64>,
    pub ttff_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixerProbeResult {
    pub measurement: MixerProbeMeasurement,
    pub bytes_sampled: u64,
    pub redirects_followed: u16,
    pub measured_at_ms: u64,
    /// End of the bandwidth read, on a monotonic clock. Kept across HTTP cache hits.
    pub sampled_at: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixerFfprobeMetadata {
    pub video: Option<Value>,
    pub audio: Option<Value>,
    pub duration_secs: Option<u32>,
    pub bitrate_bps: Option<u32>,
    pub bitrate_estimated: bool,
}

impl MixerFfprobeMetadata {
    #[must_use]
    pub fn from_probe_output(stats: ProbeStreamStats, video: Option<Value>, audio: Option<Value>) -> Self {
        Self {
            video,
            audio,
            duration_secs: stats.duration_secs,
            bitrate_bps: stats.bitrate.filter(|bitrate| *bitrate > 0),
            bitrate_estimated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixerEnrichedProbeResult {
    pub http: MixerProbeResult,
    pub ffprobe: Option<MixerFfprobeMetadata>,
}

impl MixerEnrichedProbeResult {
    #[must_use]
    pub fn classify(&self) -> MixerQosClass { self.http.measurement.classify() }
}

impl MixerProbeResult {
    #[must_use]
    pub fn enrich_with_ffprobe(&self, ffprobe: Option<MixerFfprobeMetadata>) -> MixerEnrichedProbeResult {
        let mut http = self.clone();
        if let Some(bitrate_bps) = ffprobe.as_ref().and_then(|metadata| metadata.bitrate_bps) {
            http.measurement.required_bitrate_bps = Some(u64::from(bitrate_bps));
        }
        MixerEnrichedProbeResult { http, ffprobe }
    }
}

#[derive(Debug, Default)]
pub struct MixerProbeCache {
    results: std::collections::HashMap<(String, String, String), MixerProbeResult>,
}

impl MixerProbeCache {
    pub fn insert(&mut self, input: &str, stream_id: &str, profile: &str, result: MixerProbeResult) {
        self.results.insert((input.to_string(), stream_id.to_string(), profile.to_string()), result);
    }

    #[must_use]
    pub fn get_fresh(
        &self,
        input: &str,
        stream_id: &str,
        profile: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Option<&MixerProbeResult> {
        let result = self.results.get(&(input.to_string(), stream_id.to_string(), profile.to_string()))?;
        (now_ms.saturating_sub(result.measured_at_ms) <= ttl_ms).then_some(result)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerQosClass {
    Insufficient,
    Acceptable,
    Good,
}

impl MixerProbeMeasurement {
    #[must_use]
    pub fn classify(&self) -> MixerQosClass { self.classify_known().unwrap_or(MixerQosClass::Insufficient) }

    /// Unknown and zero bitrate carry no information about playback headroom.
    #[must_use]
    pub fn classify_known(&self) -> Option<MixerQosClass> {
        let required = self.required_bitrate_bps.filter(|bitrate| *bitrate > 0)?;
        Some(if self.throughput_bps < required {
            MixerQosClass::Insufficient
        } else if self.throughput_bps / 2 >= required {
            MixerQosClass::Good
        } else {
            MixerQosClass::Acceptable
        })
    }
}

#[cfg(test)]
#[path = "mixer_probe/shared_cache_tests.rs"]
mod shared_cache_tests;

#[cfg(test)]
mod tests {
    use super::{
        MixerFfprobeMetadata, MixerHttpProbe, MixerHttpProbeLimits, MixerProbeCache, MixerProbeMeasurement,
        MixerProbeResult, MixerQosClass,
    };
    use crate::utils::ffmpeg::ProbeStreamStats;
    use serde_json::json;
    use std::{
        net::SocketAddr,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::Mutex,
    };

    pub(super) async fn start_http_fixture(
        responses: Vec<Vec<u8>>,
    ) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("fixture listener binds");
        let address = listener.local_addr().expect("fixture address");
        let requests = Arc::new(AtomicUsize::new(0));
        let fixture_requests = Arc::clone(&requests);
        let responses = Arc::new(responses);

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let response_index = fixture_requests.fetch_add(1, Ordering::SeqCst);
                let response =
                    responses.get(response_index).or_else(|| responses.last()).expect("fixture has response").clone();
                tokio::spawn(async move {
                    let mut request = [0_u8; 2048];
                    let _ = socket.read(&mut request).await;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    let _ = socket.write_all(&response).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        (address, requests, task)
    }

    pub(super) async fn start_recording_http_fixture(
        responses: Vec<Vec<u8>>,
    ) -> (SocketAddr, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("fixture listener binds");
        let address = listener.local_addr().expect("fixture address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let fixture_requests = Arc::clone(&requests);
        let responses = Arc::new(responses);
        let response_index = Arc::new(AtomicUsize::new(0));

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let requests = Arc::clone(&fixture_requests);
                let responses = Arc::clone(&responses);
                let response_index = Arc::clone(&response_index);
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    loop {
                        let mut chunk = [0_u8; 2048];
                        let read = socket.read(&mut chunk).await.expect("fixture reads request");
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(&chunk[..read]);
                        if request.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                    requests.lock().await.push(String::from_utf8_lossy(&request).into_owned());
                    let index = response_index.fetch_add(1, Ordering::SeqCst);
                    let response = responses.get(index).or_else(|| responses.last()).expect("fixture has response");
                    socket.write_all(response).await.expect("fixture writes response");
                    let _ = socket.shutdown().await;
                });
            }
        });

        (address, requests, task)
    }

    async fn start_chunked_http_fixture() -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("fixture listener binds");
        let address = listener.local_addr().expect("fixture address");
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("fixture accepts request");
            let mut request = [0_u8; 2048];
            let _ = socket.read(&mut request).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
                .await
                .expect("fixture writes headers");
            tokio::time::sleep(Duration::from_millis(10)).await;
            socket.write_all(b"a").await.expect("fixture writes first byte");
            socket.flush().await.expect("fixture flushes first byte");
            tokio::time::sleep(Duration::from_millis(100)).await;
            socket.write_all(b"b").await.expect("fixture writes second byte");
            let _ = socket.shutdown().await;
        });
        (address, task)
    }

    pub(super) fn limits(max_sample_bytes: u64, max_redirects: u16) -> MixerHttpProbeLimits {
        MixerHttpProbeLimits { max_sample_bytes, max_redirects, timeout: Duration::from_secs(1) }
    }

    #[tokio::test]
    async fn mixer_http_probe_follows_manual_redirects_without_requesting_live_seek_ranges() {
        let (address, requests, task) = start_recording_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /payload\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcdefghij".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(5, 1));

        let result = probe
            .measure(format!("http://{address}/a/start").parse().expect("fixture URL"), None, 42)
            .await
            .expect("probe result");

        assert_eq!(result.redirects_followed, 1);
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| !request.contains("\r\nrange:")));
        assert!(requests.iter().all(|request| request.contains("accept-encoding: identity")));
        assert_eq!(result.bytes_sampled, 5, "the cap is enforced locally without asking the origin to seek");
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_follows_a_relative_redirect_and_caps_sampled_bytes() {
        let (address, requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /payload\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nabcdefghijkl".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(5, 2));

        let result = probe
            .measure(format!("http://{address}/redirect").parse().expect("fixture URL"), Some(3_000_000), 42)
            .await
            .expect("probe result");

        assert_eq!(result.redirects_followed, 1);
        assert_eq!(result.bytes_sampled, 5);
        assert_eq!(result.measured_at_ms, 42);
        assert_eq!(result.measurement.required_bitrate_bps, Some(3_000_000));
        assert!(result.measurement.ttff_ms > 0);
        assert!(result.measurement.throughput_bps > 0);
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_measures_throughput_after_the_first_payload_byte() {
        let (address, task) = start_chunked_http_fixture().await;
        let probe = MixerHttpProbe::new(limits(2, 0));

        let result = probe
            .measure(format!("http://{address}/payload").parse().expect("fixture URL"), None, 42)
            .await
            .expect("probe result");

        assert_eq!(result.bytes_sampled, 2);
        assert!(result.measurement.ttff_ms < 100);
        assert!(result.measurement.throughput_bps > 80);
        task.abort();
    }

    #[tokio::test]
    async fn windowed_mixer_probe_counts_a_stall_in_the_full_sampling_window() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 2048];
            assert_ne!(socket.read(&mut request).await.unwrap(), 0);
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 16384\r\n\r\n").await.unwrap();
            socket.write_all(&[0_u8; 8192]).await.unwrap();
            // Keep the response open with no further payload. The sample window, not EOF,
            // must end the read and include the time without data in the measured rate.
            std::future::pending::<()>().await;
        });
        let probe = MixerHttpProbe::new(limits(32_768, 0)).with_sample_window(Duration::from_millis(250));
        let result = probe.measure(format!("http://{address}/live").parse().unwrap(), Some(1_000_000), 42).await;
        server.abort();

        let result = result.expect("a live response below the byte cap still yields a sample at the deadline");
        assert_eq!(result.bytes_sampled, 8192);
        assert_eq!(result.measurement.throughput_bps, 262_144);
        assert_eq!(result.measurement.classify(), MixerQosClass::Insufficient);
    }

    #[tokio::test]
    async fn windowed_mixer_probe_rejects_a_burst_at_the_byte_cap() {
        let (address, _, task) = start_http_fixture(vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\n123456789".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(8, 0)).with_sample_window(Duration::from_secs(1));
        let result = probe.measure(format!("http://{address}/live").parse().unwrap(), Some(1), 42).await;
        task.abort();

        assert_eq!(result.unwrap_err(), super::MixerProbeError::IncompleteSample);
    }

    #[tokio::test]
    async fn mixer_http_probe_reuses_fresh_cached_measurement() {
        let (address, requests, task) =
            start_http_fixture(
                vec![b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde".to_vec()],
            )
            .await;
        let probe = MixerHttpProbe::new(limits(5, 0));
        let url: reqwest::Url = format!("http://{address}/payload").parse().expect("fixture URL");
        let mut cache = MixerProbeCache::default();

        let key = super::MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let first = probe
            .measure_cached(&mut cache, key, url.clone(), Some(3_000_000), 1_000, 1_000)
            .await
            .expect("first probe result");
        let second = probe
            .measure_cached(&mut cache, key, url, Some(3_000_000), 1_500, 1_000)
            .await
            .expect("cached probe result");

        assert_eq!(second, first);
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_rejects_redirects_past_its_limit() {
        use super::{MixerProbeError, MixerProbeRedirectFailure};
        let (address, _requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(5, 0));

        let result = probe.measure(format!("http://{address}/redirect").parse().expect("fixture URL"), None, 42).await;

        assert_eq!(result, Err(MixerProbeError::Redirect(MixerProbeRedirectFailure::LimitReached)));
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_rejects_cross_origin_local_literals_and_resolved_names() {
        use super::{MixerProbeError, MixerProbeRedirectFailure};
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = target.local_addr().unwrap().port();
        for host in ["127.0.0.1", "[::ffff:127.0.0.1]", "localhost"] {
            let (address, requests, task) = start_http_fixture(vec![format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{host}:{port}/private\r\nContent-Length: 0\r\n\r\n"
            )
            .into_bytes()])
            .await;
            let probe = MixerHttpProbe::new(limits(5, 5));
            let error = probe.measure(format!("http://{address}/live").parse().unwrap(), None, 42).await;
            assert_eq!(error, Err(MixerProbeError::Redirect(MixerProbeRedirectFailure::NonPublicAddress)), "{host}");
            assert!(tokio::time::timeout(Duration::ZERO, target.accept()).await.is_err());
            assert_eq!(requests.load(Ordering::SeqCst), 1);
            task.abort();
        }
    }

    #[tokio::test]
    async fn mixer_probe_rechecks_destination_policy_and_refuses_redirect_loops() {
        use super::{MixerProbeError, MixerProbeRedirectFailure};
        let response = |target| {
            format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_bytes()
        };
        for (target, reason) in [
            ("/again", MixerProbeRedirectFailure::DestinationPolicy),
            ("/live#ignored", MixerProbeRedirectFailure::LoopDetected),
        ] {
            let (address, requests, task) = start_http_fixture(vec![response(target)]).await;
            let probe = MixerHttpProbe::new(limits(5, 5)).with_destination_policy(|url| url.path() != "/again");
            assert_eq!(
                probe.measure(format!("http://{address}/live").parse().unwrap(), None, 42).await,
                Err(MixerProbeError::Redirect(reason))
            );
            assert_eq!(requests.load(Ordering::SeqCst), 1);
            task.abort();
        }
    }

    #[tokio::test]
    async fn mixer_probe_distinguishes_timeout_and_early_eof_in_both_reads() {
        use super::{MixerCandidateTestError, MixerProbeError};
        use crate::utils::ffmpeg::ProbeParams;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut sockets = Vec::new();
            loop {
                sockets.push(listener.accept().await.unwrap());
            }
        });
        let probe = MixerHttpProbe::new(MixerHttpProbeLimits { timeout: Duration::from_millis(100), ..limits(8, 5) })
            .with_sample_window(Duration::from_secs(1));
        let url = format!("http://{address}/live");
        let params =
            ProbeParams { url: &url, user_agent: None, analyze_duration: 1_000_000, probe_size: 4096, timeout_secs: 6 };
        assert_eq!(probe.measure(url.parse().unwrap(), None, 42).await, Err(MixerProbeError::Timeout));
        assert_eq!(
            probe.probe_ffprobe(&http_sample(), &params, None).await,
            Err(MixerCandidateTestError::Metadata(MixerProbeError::Timeout))
        );
        server.abort();

        let (address, _, task) = start_http_fixture(vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\n1234".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(8, 5)).with_sample_window(Duration::from_secs(1));
        let url = format!("http://{address}/live");
        assert_eq!(probe.measure(url.parse().unwrap(), None, 42).await, Err(MixerProbeError::IncompleteSample));
        let params = ProbeParams { url: &url, ..params };
        assert_eq!(
            probe.probe_ffprobe(&http_sample(), &params, None).await,
            Err(MixerCandidateTestError::Metadata(MixerProbeError::EmptySample))
        );
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_rejects_a_failed_final_response() {
        let (address, _requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(limits(5, 2));

        let result =
            probe.measure(format!("http://{address}/unavailable").parse().expect("fixture URL"), None, 42).await;

        assert!(result.is_err());
        task.abort();
    }

    pub(super) fn pcm_wav_response() -> Vec<u8> {
        // One second of mono, 8 kHz, 16-bit PCM (128 kbps).
        let mut wav =
            b"RIFF\xa4\x3e\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x80\x3e\0\0"
                .to_vec();
        wav.resize(16_044, 0);
        let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 16044\r\nConnection: close\r\n\r\n".to_vec();
        response.extend(wav);
        response
    }

    fn candidate_context() -> super::MixerCandidateTestContext<'static> {
        super::MixerCandidateTestContext {
            now_ms: 1_000,
            ttl_ms: 500,
            analyze_duration: 1_000_000,
            probe_size: 16_044,
            timeout_secs: 6,
            cancel: None,
        }
    }

    #[tokio::test]
    #[ignore = "requires ffprobe on PATH"]
    async fn mixer_candidate_test_keeps_identity_when_reusing_http_measurement() {
        use super::{MixerHttpSampleUse, MixerProbeKey, MixerTestCandidate};

        let (address, requests, task) = start_recording_http_fixture(vec![pcm_wav_response()]).await;
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let mut cache = MixerProbeCache::default();
        let key = MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let url: reqwest::Url = format!("http://{address}/live/fixture/100.wav").parse().unwrap();
        let context = candidate_context();
        let first =
            probe.test_candidate(&mut cache, MixerTestCandidate { key, url: url.clone() }, context).await.unwrap();
        let repeat = probe
            .test_candidate(
                &mut cache,
                MixerTestCandidate { key, url },
                super::MixerCandidateTestContext { now_ms: 1200, ..context },
            )
            .await
            .unwrap();

        assert_eq!(first.http_sample_use, MixerHttpSampleUse::Fresh);
        assert_eq!(repeat.http_sample_use, MixerHttpSampleUse::Cached);
        assert_eq!(repeat.enriched.http, first.enriched.http);
        assert_eq!(repeat.enriched.http.measured_at_ms, 1_000);
        assert_eq!(repeat.enriched.http.bytes_sampled, 4096);
        assert_eq!(repeat.enriched.http.measurement.required_bitrate_bps, Some(128_000));
        let metadata = repeat.enriched.ffprobe.expect("real ffprobe metadata");
        assert_eq!(metadata.bitrate_bps, Some(128_000));
        assert_eq!(metadata.audio.unwrap()["codec_name"], "pcm_s16le");
        let raw_http = cache.get_fresh(key.input, key.stream_id, key.profile, 1200, 500).unwrap();
        assert_eq!(raw_http.measurement.required_bitrate_bps, None);
        assert_eq!(raw_http.measurement.throughput_bps, first.enriched.http.measurement.throughput_bps);
        assert_eq!(raw_http.measurement.ttff_ms, first.enriched.http.measurement.ttff_ms);
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 3);
        assert!(requests.iter().all(|request| request.starts_with("GET /live/fixture/100.wav HTTP/1.1\r\n")));
        for (request, range) in requests.iter().zip(["bytes=0-4095", "bytes=0-16043", "bytes=0-16043"]) {
            assert!(request.contains(&format!("range: {range}\r\n")));
        }
        task.abort();
    }

    #[tokio::test]
    #[ignore = "requires ffprobe on PATH"]
    async fn mixer_candidate_test_keeps_http_sample_after_failed_ffprobe() {
        use super::{
            MixerCandidateTestContext, MixerCandidateTestError, MixerHttpSampleUse, MixerProbeKey, MixerTestCandidate,
        };
        use crate::utils::ffmpeg::ProbeFailureKind;
        let (address, requests, task) = start_recording_http_fixture(vec![
            pcm_wav_response(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nnot a stream".to_vec(),
            pcm_wav_response(),
        ])
        .await;
        let url: reqwest::Url = format!("http://{address}/sample.wav").parse().unwrap();
        let key = MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let context = candidate_context();
        let mut cache = MixerProbeCache::default();

        let error =
            probe.test_candidate(&mut cache, MixerTestCandidate { key, url: url.clone() }, context).await.unwrap_err();
        assert_eq!(error, MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other));
        let retry = probe
            .test_candidate(
                &mut cache,
                MixerTestCandidate { key, url },
                MixerCandidateTestContext { now_ms: 1_001, ..context },
            )
            .await
            .unwrap();
        assert_eq!(retry.http_sample_use, MixerHttpSampleUse::Cached);
        assert_eq!(requests.lock().await.len(), 3);
        task.abort();
    }

    #[tokio::test]
    async fn mixer_candidate_test_rejects_stale_and_cross_profile_samples() {
        use super::{MixerCandidateTestError, MixerProbeError, MixerProbeKey, MixerTestCandidate};

        let (address, requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let url: reqwest::Url = format!("http://{address}/sample.wav").parse().unwrap();
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let mut cache = MixerProbeCache::default();
        let mut old = http_sample();
        old.measured_at_ms = 499;
        cache.insert("provider-a", "100", "expired", old);
        cache.insert("provider-a", "100", "other-profile", http_sample());
        cache.insert("provider-a", "200", "live", http_sample());
        for profile in ["expired", "live"] {
            let key = MixerProbeKey { input: "provider-a", stream_id: "100", profile };
            let error = probe
                .test_candidate(&mut cache, MixerTestCandidate { key, url: url.clone() }, candidate_context())
                .await
                .unwrap_err();
            assert_eq!(error, MixerCandidateTestError::Http(MixerProbeError::HttpStatus(503)));
            assert!(cache.get_fresh(key.input, key.stream_id, key.profile, 1000, 500).is_none());
        }
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        task.abort();
    }

    #[tokio::test]
    async fn mixer_candidate_test_does_not_connect_when_pre_cancelled() {
        use super::{MixerCandidateTestContext, MixerCandidateTestError, MixerProbeKey, MixerTestCandidate};
        use tokio_util::sync::CancellationToken;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut cache = MixerProbeCache::default();
        let key = MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let url = format!("http://{address}/sample.wav").parse().unwrap();
        let error = probe
            .test_candidate(
                &mut cache,
                MixerTestCandidate { key, url },
                MixerCandidateTestContext { cancel: Some(&cancel), ..candidate_context() },
            )
            .await
            .unwrap_err();
        assert_eq!(error, MixerCandidateTestError::Cancelled);
        assert!(tokio::time::timeout(Duration::ZERO, listener.accept()).await.is_err());
    }

    #[tokio::test]
    async fn mixer_candidate_test_cancels_in_flight_http_sample() {
        use super::{MixerCandidateTestContext, MixerCandidateTestError, MixerProbeKey, MixerTestCandidate};
        use tokio_util::sync::CancellationToken;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let probe = MixerHttpProbe::new(MixerHttpProbeLimits { timeout: Duration::from_secs(10), ..limits(4096, 0) });
        let cancel = CancellationToken::new();
        let fixture_cancel = cancel.clone();
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0_u8; 1024];
            assert!(socket.read(&mut buffer).await.unwrap() > 0);
            fixture_cancel.cancel();
            while socket.read(&mut buffer).await.unwrap() != 0 {}
        });
        let mut cache = MixerProbeCache::default();
        let key = MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let url = format!("http://{address}/sample.wav").parse().unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(3),
            probe.test_candidate(
                &mut cache,
                MixerTestCandidate { key, url },
                MixerCandidateTestContext { cancel: Some(&cancel), ..candidate_context() },
            ),
        )
        .await
        .expect("cancellation wins before HTTP timeout")
        .unwrap_err();
        assert_eq!(error, MixerCandidateTestError::Cancelled);
        assert!(cache.get_fresh(key.input, key.stream_id, key.profile, 1000, 500).is_none());
        fixture.abort();
    }

    #[tokio::test]
    #[ignore = "requires ffprobe on PATH"]
    async fn mixer_ffprobe_adapter_enriches_a_cached_sample_with_real_media() {
        let (address, requests, task) = start_recording_http_fixture(vec![pcm_wav_response()]).await;
        let url: reqwest::Url = format!("http://{address}/sample.wav").parse().unwrap();
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let mut cache = MixerProbeCache::default();
        let key = super::MixerProbeKey { input: "provider-a", stream_id: "100", profile: "live" };
        let original = probe.measure_cached(&mut cache, key, url.clone(), None, 1000, 5000).await.unwrap();
        let cached = probe.measure_cached(&mut cache, key, url.clone(), None, 1001, 5000).await.unwrap();
        assert_eq!(cached, original);
        assert_eq!(requests.lock().await.len(), 1);

        let params = crate::utils::ffmpeg::ProbeParams {
            url: url.as_str(),
            user_agent: None,
            analyze_duration: 1_000_000,
            probe_size: 16_044,
            timeout_secs: 6,
        };
        let enriched = probe.probe_ffprobe(&cached, &params, None).await.unwrap();
        let metadata = enriched.ffprobe.expect("real ffprobe output");
        assert_eq!(metadata.bitrate_bps, Some(128_000));
        assert_eq!(metadata.audio.unwrap()["codec_name"], "pcm_s16le");
        assert_eq!(enriched.http.measurement.required_bitrate_bps, Some(128_000));
        let mut restored = enriched.http;
        restored.measurement.required_bitrate_bps = None;
        assert_eq!(restored, original);
        assert_eq!(cache.get_fresh(key.input, key.stream_id, key.profile, 1001, 5000), Some(&original));
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(!requests[1].contains("\r\nrange:"), "metadata also uses the ordinary Live GET");
        task.abort();
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg and ffprobe on PATH"]
    async fn mixer_ffprobe_adapter_estimates_mpegts_bitrate_from_media_clock() {
        use crate::utils::ffmpeg::ProbeParams;
        let media = tokio::process::Command::new("ffmpeg")
            .kill_on_drop(true)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=64x64:r=25",
                "-t",
                "2",
                "-an",
                "-c:v",
                "mpeg2video",
                "-bf",
                "0",
                "-muxrate",
                "500000",
                "-f",
                "mpegts",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(media.status.success());
        let mut response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", media.stdout.len())
                .into_bytes();
        response.extend(media.stdout);
        let (address, _, task) = start_http_fixture(vec![response]).await;
        let url = format!("http://{address}/fixture.ts");
        let params = ProbeParams {
            url: &url,
            user_agent: None,
            analyze_duration: 1_000_000,
            probe_size: 2 * 1024 * 1024,
            timeout_secs: 6,
        };
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let enriched = probe.probe_ffprobe(&http_sample(), &params, None).await.unwrap();
        let bitrate =
            enriched.http.measurement.required_bitrate_bps.expect("a reliable media duration permits an estimate");
        assert!((425_000..=575_000).contains(&bitrate), "expected near the fixture mux rate, got {bitrate}");
        let metadata = enriched.ffprobe.unwrap();
        assert!(metadata.bitrate_estimated);
        assert_eq!(metadata.video.unwrap()["codec_name"], "mpeg2video");
        task.abort();
    }

    #[tokio::test]
    async fn mixer_ffprobe_adapter_preserves_origin_not_found() {
        use super::{MixerCandidateTestError, MixerProbeError};
        use crate::utils::ffmpeg::ProbeParams;
        let (address, requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let url = format!("http://{address}/absent");
        let params =
            ProbeParams { url: &url, user_agent: None, analyze_duration: 1_000_000, probe_size: 4096, timeout_secs: 6 };
        let probe = MixerHttpProbe::new(limits(4096, 0));
        assert_eq!(
            probe.probe_ffprobe(&http_sample(), &params, None).await,
            Err(MixerCandidateTestError::Metadata(MixerProbeError::HttpStatus(404)))
        );
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        task.abort();
    }

    pub(super) fn http_sample() -> MixerProbeResult {
        static FIXTURE_SAMPLE_INSTANT: std::sync::OnceLock<tokio::time::Instant> = std::sync::OnceLock::new();
        MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps: 256_000, required_bitrate_bps: None, ttff_ms: 17 },
            bytes_sampled: 4096,
            redirects_followed: 0,
            measured_at_ms: 1000,
            sampled_at: *std::sync::OnceLock::get_or_init(&FIXTURE_SAMPLE_INSTANT, tokio::time::Instant::now),
        }
    }

    #[tokio::test]
    async fn mixer_ffprobe_adapter_requires_http_and_a_byte_budget() {
        use super::{MixerCandidateTestError, MixerProbeError};
        use crate::utils::ffmpeg::{ProbeFailureKind, ProbeParams};
        let probe = MixerHttpProbe::new(limits(4096, 0));
        for (url, probe_size, expected) in [
            ("file:///sample.wav", 4096, MixerCandidateTestError::Metadata(MixerProbeError::UnsupportedScheme)),
            ("http://127.0.0.1:9/sample.wav", 0, MixerCandidateTestError::Ffprobe(ProbeFailureKind::Other)),
        ] {
            let params =
                ProbeParams { url, user_agent: None, analyze_duration: 1_000_000, probe_size, timeout_secs: 6 };
            assert_eq!(probe.probe_ffprobe(&http_sample(), &params, None).await, Err(expected));
        }
    }

    #[tokio::test]
    async fn mixer_ffprobe_adapter_honors_pre_cancellation() {
        use super::MixerCandidateTestError;
        use crate::utils::ffmpeg::ProbeParams;
        let probe = MixerHttpProbe::new(limits(4096, 0));
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let params = ProbeParams {
            url: "http://127.0.0.1:9/sample.wav",
            user_agent: None,
            analyze_duration: 1_000_000,
            probe_size: 4096,
            timeout_secs: 6,
        };
        assert_eq!(
            probe.probe_ffprobe(&http_sample(), &params, Some(&cancel)).await,
            Err(MixerCandidateTestError::Cancelled)
        );
    }

    #[test]
    fn mixer_ffprobe_enrichment_overlays_positive_bitrate_and_retains_raw_metadata() {
        let http = MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps: 6_000_000, required_bitrate_bps: None, ttff_ms: 50 },
            bytes_sampled: 1_500_000,
            redirects_followed: 1,
            measured_at_ms: 1_000,
            sampled_at: tokio::time::Instant::now(),
        };
        let video = json!({"codec_name": "h264"});
        let audio = json!({"codec_name": "aac"});
        let ffprobe = MixerFfprobeMetadata::from_probe_output(
            ProbeStreamStats { bitrate: Some(3_000_000), duration_secs: Some(90) },
            Some(video.clone()),
            Some(audio.clone()),
        );

        let enriched = http.enrich_with_ffprobe(Some(ffprobe));

        assert_eq!(enriched.http.measurement.throughput_bps, 6_000_000);
        assert_eq!(enriched.http.measurement.required_bitrate_bps, Some(3_000_000));
        assert_eq!(enriched.http.bytes_sampled, 1_500_000);
        assert_eq!(enriched.classify(), MixerQosClass::Good);
        let ffprobe = enriched.ffprobe.as_ref().expect("ffprobe metadata");
        assert_eq!(ffprobe.video, Some(video));
        assert_eq!(ffprobe.audio, Some(audio));
    }

    #[test]
    fn mixer_ffprobe_enrichment_keeps_existing_requirement_when_ffprobe_bitrate_is_zero_or_missing() {
        let http = MixerProbeResult {
            measurement: MixerProbeMeasurement {
                throughput_bps: 1_000_000,
                required_bitrate_bps: Some(3_000_000),
                ttff_ms: 50,
            },
            bytes_sampled: 100,
            redirects_followed: 0,
            measured_at_ms: 1_000,
            sampled_at: tokio::time::Instant::now(),
        };
        let zero = MixerFfprobeMetadata::from_probe_output(
            ProbeStreamStats { bitrate: Some(0), duration_secs: None },
            None,
            None,
        );
        let missing = MixerFfprobeMetadata::from_probe_output(ProbeStreamStats::default(), None, None);

        assert_eq!(http.enrich_with_ffprobe(Some(zero)).http.measurement.required_bitrate_bps, Some(3_000_000));
        assert_eq!(http.enrich_with_ffprobe(Some(missing)).http.measurement.required_bitrate_bps, Some(3_000_000));
        assert_eq!(http.enrich_with_ffprobe(None).ffprobe, None);
    }

    #[test]
    fn mixer_ffprobe_enrichment_remains_bandwidth_first() {
        let ffprobe = MixerFfprobeMetadata::from_probe_output(
            ProbeStreamStats { bitrate: Some(3_000_000), duration_secs: None },
            None,
            None,
        );
        let insufficient = MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps: 1_000_000, required_bitrate_bps: None, ttff_ms: 1 },
            bytes_sampled: 1,
            redirects_followed: 0,
            measured_at_ms: 1,
            sampled_at: tokio::time::Instant::now(),
        };
        let good = MixerProbeResult {
            measurement: MixerProbeMeasurement {
                throughput_bps: 6_000_000,
                required_bitrate_bps: None,
                ttff_ms: 1_000,
            },
            ..insufficient.clone()
        };

        assert_eq!(insufficient.enrich_with_ffprobe(Some(ffprobe.clone())).classify(), MixerQosClass::Insufficient);
        assert_eq!(good.enrich_with_ffprobe(Some(ffprobe)).classify(), MixerQosClass::Good);
    }

    #[test]
    fn probe_cache_uses_a_fresh_result_for_the_same_candidate_and_profile() {
        let mut cache = MixerProbeCache::default();
        let result = MixerProbeResult {
            measurement: MixerProbeMeasurement {
                throughput_bps: 6_000_000,
                required_bitrate_bps: Some(3_000_000),
                ttff_ms: 50,
            },
            bytes_sampled: 1_500_000,
            redirects_followed: 1,
            measured_at_ms: 1_000,
            sampled_at: tokio::time::Instant::now(),
        };
        cache.insert("provider-a", "100", "live", result.clone());

        assert_eq!(cache.get_fresh("provider-a", "100", "live", 1_500, 1_000), Some(&result));
        assert_eq!(cache.get_fresh("provider-a", "100", "live", 2_001, 1_000), None);
        assert_eq!(cache.get_fresh("provider-a", "200", "live", 1_500, 1_000), None);
    }

    #[test]
    fn probe_classification_prioritizes_throughput_over_latency() {
        let insufficient =
            MixerProbeMeasurement { throughput_bps: 100_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 25 };
        let acceptable =
            MixerProbeMeasurement { throughput_bps: 3_000_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 1_000 };
        let good =
            MixerProbeMeasurement { throughput_bps: 6_000_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 1_000 };

        assert_eq!(insufficient.classify(), MixerQosClass::Insufficient);
        assert_eq!(acceptable.classify(), MixerQosClass::Acceptable);
        assert_eq!(good.classify(), MixerQosClass::Good);
    }
}
