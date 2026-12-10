use crate::api::model::AppState;
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    Extension, Json,
};
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tuliprox_core::{
    model::{ConfigInput, ConfigInputFlags, ProviderConfig},
    MixerCandidateTestError, MixerHttpProbe, MixerHttpProbeLimits, MixerHttpSampleUse, MixerProbeKey,
    MixerSharedCandidateTestContext, MixerSharedProbeCache, MixerTestCandidate,
};
use tuliprox_processing::processor::{MixerProbeAdmission, MixerProbeAdmissionError};
use tuliprox_repository::resolve_mixer_catalog_candidate;

const HTTP_BYTES: u64 = 40 * 1024 * 1024;
const HTTP_FIRST_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_SAMPLE_WINDOW: Duration = Duration::from_secs(15);
const FFPROBE_BYTES: u64 = 2 * 1024 * 1024;

pub(super) fn sample_cache() -> Arc<MixerSharedProbeCache> {
    let capacity = NonZeroUsize::new(256).unwrap_or(NonZeroUsize::MIN);
    Arc::new(MixerSharedProbeCache::new(capacity, Duration::from_secs(60)))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MixerProbeRequest {
    source_index: usize,
    input: String,
    stream_id: String,
}

#[derive(serde::Serialize)]
pub(super) struct MixerProbeResponse {
    cached: bool,
    measured_at_ms: u64,
    throughput_bps: u64,
    ttff_ms: u64,
    required_bitrate_bps: Option<u64>,
}

pub(super) async fn probe_mixer_candidate(
    State(state): State<Arc<AppState>>,
    Extension(cache): Extension<Arc<MixerSharedProbeCache>>,
    headers: HeaderMap,
    Json(request): Json<MixerProbeRequest>,
) -> Result<Json<MixerProbeResponse>, StatusCode> {
    if !headers.contains_key(header::IF_MATCH) {
        return Err(StatusCode::PRECONDITION_REQUIRED);
    }
    let sources = state.playlist_sources_for_request(&headers)?;
    let (input, stream_id, has_direct_source) = resolve_mixer_catalog_candidate(
        &state.app_config,
        &sources,
        request.source_index,
        &request.input,
        &request.stream_id,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::NOT_FOUND)?;
    if has_direct_source
        || state.maintenance.is_in_maintenance(&input.name)
        || !Arc::ptr_eq(&sources, &state.app_config.sources.load_full())
    {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }

    let config = state.app_config.config.load_full();
    // Do not silently bypass an explicit proxy or omit custom provider headers.
    if config.proxy.is_some() || !input.headers.is_empty() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let admission = MixerProbeAdmission::acquire(&state.active_provider, &input).map_err(|err| match err {
        MixerProbeAdmissionError::Unavailable => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    let url = admitted_url(&input, admission.provider(), stream_id).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    // Use the same environment/system rules as reqwest, including NO_PROXY.
    // Reject proxy routes before looking up a cached sample or opening either read.
    let destination: axum::http::Uri = url.as_str().parse().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if hyper_util::client::proxy::matcher::Matcher::from_system().intercept(&destination).is_some() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let user_agent = config.default_user_agent.as_deref().filter(|agent| !agent.is_empty());
    let mut profile = blake3::Hasher::new();
    for value in ["mixer-checkout-direct-v1", &admission.provider().name, url.as_str(), user_agent.unwrap_or_default()]
    {
        profile.update(&value.len().to_le_bytes());
        profile.update(value.as_bytes());
    }
    let profile = profile.finalize().to_hex();
    let builder = || {
        let builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .http1_only()
            .retry(reqwest::retry::never());
        if let Some(value) = user_agent {
            builder.user_agent(value)
        } else {
            builder
        }
    };
    let limits =
        MixerHttpProbeLimits { max_sample_bytes: HTTP_BYTES, max_redirects: 0, timeout: HTTP_FIRST_PAYLOAD_TIMEOUT };
    let http = MixerHttpProbe::new(builder(), limits)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .with_sample_window(HTTP_SAMPLE_WINDOW);
    let ffprobe = builder().build().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let context = MixerSharedCandidateTestContext {
        now_ms: u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default(),
        ffprobe_client: &ffprobe,
        user_agent,
        analyze_duration: 1_000_000,
        probe_size: FFPROBE_BYTES,
        timeout_secs: 8,
        cancel: Some(admission.cancel_token()),
    };
    let key = MixerProbeKey { input: &input.name, stream_id: &request.stream_id, profile: profile.as_str() };
    let completion = admission.register_transport().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    // The awaited future owns both local response bodies. On request drop it
    // drops before completion, which in turn drops before the admission handle.
    let result = http.test_candidate_shared(&cache, MixerTestCandidate { key, url }, context).await;
    drop(completion);
    drop(admission);

    let result = result.map_err(|err| match err {
        MixerCandidateTestError::Cancelled => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_GATEWAY,
    })?;
    let sample = result.enriched.http;
    if Arc::ptr_eq(&sources, &state.app_config.sources.load_full()) {
        state.record_mixer_candidate_measurement(
            &sources,
            request.source_index,
            &request.input,
            &request.stream_id,
            sample.measurement,
        );
    }
    Ok(Json(MixerProbeResponse {
        cached: result.http_sample_use == MixerHttpSampleUse::Cached,
        measured_at_ms: sample.measured_at_ms,
        throughput_bps: sample.measurement.throughput_bps,
        ttff_ms: sample.measurement.ttff_ms,
        required_bitrate_bps: sample.measurement.required_bitrate_bps,
    }))
}

fn admitted_url(input: &ConfigInput, provider: &ProviderConfig, stream_id: u32) -> Option<reqwest::Url> {
    let mut url = reqwest::Url::parse(&provider.url).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let username = provider.username.as_deref()?;
    let password = provider.password.as_deref()?;
    if [username, password].into_iter().any(|value| matches!(value, "" | "." | "..")) {
        return None;
    }
    let stream = if input.has_flag(ConfigInputFlags::XtreamLiveStreamWithoutExtension) {
        stream_id.to_string()
    } else {
        format!("{stream_id}.ts")
    };
    {
        let mut path = url.path_segments_mut().ok()?;
        path.pop_if_empty();
        if input.has_flag(ConfigInputFlags::XtreamLiveStreamUsePrefix) {
            path.push("live");
        }
        path.extend([username, password, stream.as_str()]);
    }
    Some(url)
}
