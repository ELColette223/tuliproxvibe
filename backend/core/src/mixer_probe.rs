use crate::utils::ffmpeg::{FfmpegExecutor, ProbeFailureKind, ProbeParams, ProbeStreamStats, ProbeUrlOutcome};
use futures::StreamExt;
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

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
    #[error("Mixer probe redirect is missing a location")]
    MissingRedirectLocation,
    #[error("Mixer probe redirect location is invalid")]
    InvalidRedirectLocation,
    #[error("Mixer probe exceeded its redirect limit")]
    RedirectLimit,
    #[error("Mixer probe received HTTP status {0}")]
    HttpStatus(u16),
    #[error("Mixer probe response stream failed")]
    Stream,
    #[error("Mixer probe received no payload bytes")]
    EmptySample,
    #[error("Mixer probe timed out")]
    Timeout,
}

/// Identifies one candidate and probe profile in the in-memory cache.
#[derive(Debug, Clone, Copy)]
pub struct MixerProbeKey<'a> {
    pub input: &'a str,
    pub stream_id: &'a str,
    pub profile: &'a str,
}

/// Bounded redirect-aware HTTP source-channel measurement.
#[derive(Clone)]
pub struct MixerHttpProbe {
    client: reqwest::Client,
    limits: MixerHttpProbeLimits,
}

impl MixerHttpProbe {
    pub fn new(client: reqwest::ClientBuilder, limits: MixerHttpProbeLimits) -> Result<Self, MixerProbeError> {
        let client =
            client.redirect(reqwest::redirect::Policy::none()).build().map_err(|_| MixerProbeError::Request)?;
        Ok(Self { client, limits })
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
        if self.limits.max_sample_bytes == 0 || self.limits.timeout.is_zero() {
            return Err(MixerProbeError::InvalidLimits);
        }
        tokio::time::timeout(
            self.limits.timeout,
            self.measure_within_timeout(url, required_bitrate_bps, measured_at_ms),
        )
        .await
        .map_err(|_| MixerProbeError::Timeout)?
    }

    async fn measure_within_timeout(
        &self,
        mut url: reqwest::Url,
        required_bitrate_bps: Option<u64>,
        measured_at_ms: u64,
    ) -> Result<MixerProbeResult, MixerProbeError> {
        let started_at = Instant::now();
        let mut redirects_followed = 0;
        let response = loop {
            let response = self
                .client
                .get(url.clone())
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .header(reqwest::header::RANGE, format!("bytes=0-{}", self.limits.max_sample_bytes.saturating_sub(1)))
                .send()
                .await
                .map_err(|_| MixerProbeError::Request)?;
            if !response.status().is_redirection() {
                break response;
            }
            if redirects_followed >= self.limits.max_redirects {
                return Err(MixerProbeError::RedirectLimit);
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .ok_or(MixerProbeError::MissingRedirectLocation)?
                .to_str()
                .map_err(|_| MixerProbeError::InvalidRedirectLocation)?;
            url = url.join(location).map_err(|_| MixerProbeError::InvalidRedirectLocation)?;
            if !matches!(url.scheme(), "http" | "https") {
                return Err(MixerProbeError::UnsupportedScheme);
            }
            redirects_followed += 1;
        };

        if !response.status().is_success() {
            return Err(MixerProbeError::HttpStatus(response.status().as_u16()));
        }

        let mut stream = response.bytes_stream();
        let mut bytes_sampled = 0_u64;
        let mut first_payload_at = None;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| MixerProbeError::Stream)?;
            if chunk.is_empty() {
                continue;
            }
            let now = Instant::now();
            first_payload_at.get_or_insert(now);
            let remaining = self.limits.max_sample_bytes.saturating_sub(bytes_sampled);
            bytes_sampled += remaining.min(chunk.len() as u64);
            if bytes_sampled == self.limits.max_sample_bytes {
                break;
            }
        }

        let Some(first_payload_at) = first_payload_at else {
            return Err(MixerProbeError::EmptySample);
        };
        let payload_duration = first_payload_at.elapsed().max(Duration::from_millis(1));
        let throughput_bps = u64::try_from(u128::from(bytes_sampled) * 8 * 1_000 / payload_duration.as_millis().max(1))
            .unwrap_or(u64::MAX);
        let ttff_ms = u64::try_from(first_payload_at.duration_since(started_at).as_millis()).unwrap_or(u64::MAX);

        Ok(MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps, required_bitrate_bps, ttff_ms },
            bytes_sampled,
            redirects_followed,
            measured_at_ms,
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct MixerFfprobeMetadata {
    pub video: Option<Value>,
    pub audio: Option<Value>,
    pub duration_secs: Option<u32>,
    pub bitrate_bps: Option<u32>,
}

impl MixerFfprobeMetadata {
    #[must_use]
    pub fn from_probe_output(stats: ProbeStreamStats, video: Option<Value>, audio: Option<Value>) -> Self {
        Self {
            video,
            audio,
            duration_secs: stats.duration_secs,
            bitrate_bps: stats.bitrate.filter(|bitrate| *bitrate > 0),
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
    /// Runs a separate, bounded ffprobe read for the same resolved HTTP(S) source
    /// candidate. The caller must supply the same resolved media URL, a source client
    /// whose redirect policy preserves that candidate, and the admission context.
    /// This does not write to the HTTP cache or change Target delivery.
    ///
    /// # Errors
    /// Returns the executor's failure, or `Other` for an invalid URL or zero byte budget.
    pub async fn probe_ffprobe(
        &self,
        client: &reqwest::Client,
        params: &ProbeParams<'_>,
        cancel: Option<&tokio_util::sync::CancellationToken>,
    ) -> Result<MixerEnrichedProbeResult, ProbeFailureKind> {
        if params.probe_size == 0
            || !reqwest::Url::parse(params.url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
        {
            return Err(ProbeFailureKind::Other);
        }
        match FfmpegExecutor::new().probe_remote_url_with_cancel(client, params, cancel).await {
            ProbeUrlOutcome::Success(_, video, audio, stats) => {
                Ok(self.enrich_with_ffprobe(Some(MixerFfprobeMetadata::from_probe_output(stats, video, audio))))
            }
            ProbeUrlOutcome::Failed(kind) => Err(kind),
        }
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerQosClass {
    Insufficient,
    Acceptable,
    Good,
}

impl MixerProbeMeasurement {
    #[must_use]
    pub fn classify(&self) -> MixerQosClass {
        let required = self.required_bitrate_bps.filter(|bitrate| *bitrate > 0).unwrap_or(u64::MAX);
        if self.throughput_bps < required {
            MixerQosClass::Insufficient
        } else if self.throughput_bps >= required.saturating_mul(2) {
            MixerQosClass::Good
        } else {
            MixerQosClass::Acceptable
        }
    }
}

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

    async fn start_http_fixture(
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

    async fn start_recording_http_fixture(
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

    fn client_builder() -> reqwest::ClientBuilder { reqwest::Client::builder().no_proxy() }

    fn limits(max_sample_bytes: u64, max_redirects: u16) -> MixerHttpProbeLimits {
        MixerHttpProbeLimits { max_sample_bytes, max_redirects, timeout: Duration::from_secs(1) }
    }

    #[tokio::test]
    async fn mixer_http_probe_disables_automatic_redirects_and_requests_a_bounded_identity_sample() {
        let (address, requests, task) = start_recording_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /payload\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nabcdefghij".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(client_builder(), limits(5, 1)).expect("probe client");

        let result = probe
            .measure(format!("http://{address}/a/start").parse().expect("fixture URL"), None, 42)
            .await
            .expect("probe result");

        assert_eq!(result.redirects_followed, 1);
        let requests = requests.lock().await;
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| request.contains("range: bytes=0-4")));
        assert!(requests.iter().all(|request| request.contains("accept-encoding: identity")));
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_follows_a_relative_redirect_and_caps_sampled_bytes() {
        let (address, requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /payload\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nabcdefghijkl".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(client_builder(), limits(5, 2)).expect("probe client");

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
        let probe = MixerHttpProbe::new(client_builder(), limits(2, 0)).expect("probe client");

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
    async fn mixer_http_probe_reuses_fresh_cached_measurement() {
        let (address, requests, task) =
            start_http_fixture(
                vec![b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde".to_vec()],
            )
            .await;
        let probe = MixerHttpProbe::new(client_builder(), limits(5, 0)).expect("probe client");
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
        let (address, _requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(client_builder(), limits(5, 0)).expect("probe client");

        let result = probe.measure(format!("http://{address}/redirect").parse().expect("fixture URL"), None, 42).await;

        assert!(result.is_err());
        task.abort();
    }

    #[tokio::test]
    async fn mixer_http_probe_rejects_a_failed_final_response() {
        let (address, _requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let probe = MixerHttpProbe::new(client_builder(), limits(5, 2)).expect("probe client");

        let result =
            probe.measure(format!("http://{address}/unavailable").parse().expect("fixture URL"), None, 42).await;

        assert!(result.is_err());
        task.abort();
    }

    #[tokio::test]
    #[ignore = "requires ffprobe on PATH"]
    async fn mixer_ffprobe_adapter_enriches_a_cached_sample_with_real_media() {
        // One second of mono, 8 kHz, 16-bit PCM (128 kbps).
        let mut wav =
            b"RIFF\xa4\x3e\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x80\x3e\0\0"
                .to_vec();
        wav.resize(16_044, 0);
        let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 16044\r\nConnection: close\r\n\r\n".to_vec();
        response.extend(wav);
        let (address, requests, task) = start_recording_http_fixture(vec![response]).await;
        let url: reqwest::Url = format!("http://{address}/sample.wav").parse().unwrap();
        let probe = MixerHttpProbe::new(client_builder(), limits(4096, 0)).unwrap();
        let client = client_builder().build().unwrap();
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
        let enriched = cached.probe_ffprobe(&client, &params, None).await.unwrap();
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
        assert!(requests[1].contains("range: bytes=0-16043"));
        task.abort();
    }

    #[tokio::test]
    #[ignore = "requires ffprobe on PATH"]
    async fn mixer_ffprobe_adapter_preserves_origin_not_found() {
        use crate::utils::ffmpeg::{ProbeFailureKind, ProbeParams};
        let (address, requests, task) = start_http_fixture(vec![
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ])
        .await;
        let url = format!("http://{address}/absent");
        let params =
            ProbeParams { url: &url, user_agent: None, analyze_duration: 1_000_000, probe_size: 4096, timeout_secs: 6 };
        let client = client_builder().build().unwrap();
        assert_eq!(http_sample().probe_ffprobe(&client, &params, None).await, Err(ProbeFailureKind::NotFound));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        task.abort();
    }

    fn http_sample() -> MixerProbeResult {
        MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps: 256_000, required_bitrate_bps: None, ttff_ms: 17 },
            bytes_sampled: 4096,
            redirects_followed: 0,
            measured_at_ms: 1000,
        }
    }

    #[tokio::test]
    async fn mixer_ffprobe_adapter_requires_http_and_a_byte_budget() {
        use crate::utils::ffmpeg::{ProbeFailureKind, ProbeParams};
        let client = client_builder().build().unwrap();
        for (url, probe_size) in [("file:///sample.wav", 4096), ("http://127.0.0.1:9/sample.wav", 0)] {
            let params =
                ProbeParams { url, user_agent: None, analyze_duration: 1_000_000, probe_size, timeout_secs: 6 };
            assert_eq!(http_sample().probe_ffprobe(&client, &params, None).await, Err(ProbeFailureKind::Other));
        }
    }

    #[tokio::test]
    async fn mixer_ffprobe_adapter_honors_pre_cancellation() {
        use crate::utils::ffmpeg::{ProbeFailureKind, ProbeParams};
        let client = client_builder().build().unwrap();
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
            http_sample().probe_ffprobe(&client, &params, Some(&cancel)).await,
            Err(ProbeFailureKind::Cancelled)
        );
    }

    #[test]
    fn mixer_ffprobe_enrichment_overlays_positive_bitrate_and_retains_raw_metadata() {
        let http = MixerProbeResult {
            measurement: MixerProbeMeasurement { throughput_bps: 6_000_000, required_bitrate_bps: None, ttff_ms: 50 },
            bytes_sampled: 1_500_000,
            redirects_followed: 1,
            measured_at_ms: 1_000,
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
