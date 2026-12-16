use crate::api::model::{AppState, MixerProbeFailure, MixerProbeObservation, MixerProbeOutcome};
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use log::{info, warn, Level};
use std::{fmt, num::NonZeroUsize, sync::Arc, time::Duration};
use tuliprox_core::{
    model::{ConfigInput, ConfigInputFlags, ProviderConfig, SourcesConfig},
    MixerCandidateTestError, MixerHttpProbe, MixerHttpProbeLimits, MixerHttpSampleUse, MixerProbeError, MixerProbeKey,
    MixerProbeRedirectFailure, MixerQosClass, MixerSharedCandidateTestContext, MixerSharedProbeCache,
    MixerTestCandidate,
};
use tuliprox_processing::processor::{MixerProbeAdmission, MixerProbeAdmissionError};
use tuliprox_repository::resolve_mixer_catalog_candidate;

const HTTP_BYTES: u64 = 40 * 1024 * 1024;
const HTTP_FIRST_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_SAMPLE_WINDOW: Duration = Duration::from_secs(15);
const MAX_REDIRECTS: u16 = 5;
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
    qos: Option<MixerQosClass>,
    bitrate_estimated: bool,
}

#[derive(serde::Serialize)]
struct MixerProbeDiagnostic {
    error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstream_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    redirect_reason: Option<&'static str>,
    #[serde(skip)]
    redirect_detail: Option<MixerProbeRedirectFailure>,
}

pub(super) struct MixerProbeRouteError(StatusCode, Option<MixerProbeDiagnostic>, Option<&'static str>);

impl MixerProbeRouteError {
    fn code(status: StatusCode, error: &'static str) -> Self {
        Self(
            status,
            Some(MixerProbeDiagnostic {
                error,
                stage: None,
                upstream_status: None,
                redirect_reason: None,
                redirect_detail: None,
            }),
            None,
        )
    }

    fn read_failure(stage: &'static str, err: MixerProbeError) -> Self {
        use MixerProbeRedirectFailure as Redirect;
        let (status, error, upstream_status) = match err {
            MixerProbeError::Timeout => (StatusCode::GATEWAY_TIMEOUT, "mixer_probe_timeout", None),
            MixerProbeError::Redirect(_) => (StatusCode::BAD_GATEWAY, "mixer_probe_redirect_rejected", None),
            MixerProbeError::HttpStatus(status) => {
                (StatusCode::BAD_GATEWAY, "mixer_probe_upstream_status", Some(status))
            }
            MixerProbeError::EmptySample | MixerProbeError::IncompleteSample => {
                (StatusCode::BAD_GATEWAY, "mixer_probe_incomplete_sample", None)
            }
            _ => (StatusCode::BAD_GATEWAY, "mixer_probe_upstream_request", None),
        };
        let (redirect_reason, redirect_detail) = match err {
            MixerProbeError::Redirect(detail) => {
                let reason = match detail {
                    Redirect::LimitReached | Redirect::LoopDetected => "limit_or_loop",
                    Redirect::MissingLocation | Redirect::MultipleLocations | Redirect::InvalidLocation => {
                        "invalid_location"
                    }
                    Redirect::DestinationPolicy
                    | Redirect::CredentialEcho
                    | Redirect::NonPublicAddress
                    | Redirect::InvalidDestination
                    | Redirect::HttpsDowngrade => "destination_policy",
                };
                (Some(reason), Some(detail))
            }
            _ => (None, None),
        };
        Self(
            status,
            Some(MixerProbeDiagnostic { error, stage: Some(stage), upstream_status, redirect_reason, redirect_detail }),
            None,
        )
    }

    fn observed_failure(&self) -> MixerProbeFailure {
        let diagnostic = self.1.as_ref();
        MixerProbeFailure {
            code: self.2.or_else(|| diagnostic.map(|d| d.error)).unwrap_or("mixer_probe_failed"),
            stage: diagnostic.and_then(|d| d.stage),
            upstream_status: diagnostic.and_then(|d| d.upstream_status),
            redirect_reason: diagnostic.and_then(|d| d.redirect_reason),
        }
    }
}

impl From<StatusCode> for MixerProbeRouteError {
    fn from(status: StatusCode) -> Self {
        if status == StatusCode::SERVICE_UNAVAILABLE {
            Self::code(status, "mixer_probe_unavailable")
        } else {
            Self(status, None, None)
        }
    }
}

impl IntoResponse for MixerProbeRouteError {
    fn into_response(self) -> Response {
        match self.1 {
            Some(body) => (self.0, Json(body)).into_response(),
            None => self.0.into_response(),
        }
    }
}

struct ProbeLogIdentity<'a> {
    source_index: usize,
    configured_input: Option<&'a str>,
    stream_id: Option<u32>,
}

impl<'a> ProbeLogIdentity<'a> {
    fn new(request: &MixerProbeRequest, sources: Option<&'a SourcesConfig>) -> Self {
        Self {
            source_index: request.source_index,
            // Use the configured name, never the caller's arbitrary string. In particular, a
            // rejected caller cannot place a URL, credential, or multiline text in these logs.
            configured_input: sources.and_then(|sources| {
                sources
                    .sources
                    .get(request.source_index)?
                    .inputs
                    .iter()
                    .find(|name| name.as_ref() == request.input)
                    .map(AsRef::as_ref)
            }),
            stream_id: request.stream_id.parse().ok().filter(|id| *id != 0),
        }
    }

    fn rejected(&self, level: Level, status: StatusCode, reason: &'static str) -> MixerProbeRouteError {
        log::log!(level, "Mixer probe rejected: {self} status={} reason={reason}", status.as_u16());
        let mut failure = MixerProbeRouteError::from(status);
        failure.2 = Some(reason);
        failure
    }
}

impl fmt::Display for ProbeLogIdentity<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "source_index={} input=", self.source_index)?;
        // Quote the label (including control characters) and omit URL-shaped configured labels.
        match self.configured_input.filter(|name| !name.contains("://")) {
            Some(input) => write!(f, "{input:?}")?,
            None => f.write_str("<unavailable>")?,
        }
        match self.stream_id {
            Some(stream_id) => write!(f, " stream_id={stream_id}"),
            None => f.write_str(" stream_id=<invalid>"),
        }
    }
}

pub(super) async fn probe_mixer_candidate(
    State(state): State<Arc<AppState>>,
    Extension(cache): Extension<Arc<MixerSharedProbeCache>>,
    headers: HeaderMap,
    Json(request): Json<MixerProbeRequest>,
) -> Result<Json<MixerProbeResponse>, MixerProbeRouteError> {
    if !headers.contains_key(header::IF_MATCH) {
        return Err(ProbeLogIdentity::new(&request, None).rejected(
            Level::Debug,
            StatusCode::PRECONDITION_REQUIRED,
            "missing_scope",
        ));
    }
    let sources = state
        .playlist_sources_for_request(&headers)
        .map_err(|status| ProbeLogIdentity::new(&request, None).rejected(Level::Debug, status, "stale_scope"))?;
    let identity = ProbeLogIdentity::new(&request, Some(&sources));
    let candidate = resolve_mixer_catalog_candidate(
        &state.app_config,
        &sources,
        request.source_index,
        &request.input,
        &request.stream_id,
    )
    .await
    .map_err(|err| {
        // `Display` on the repository error could include paths or arbitrary text. The
        // I/O kind and numeric OS code are useful without resorting to optional sanitization.
        warn!("Mixer probe catalog read failed: {identity} io_kind={:?} os_error={:?}", err.kind(), err.raw_os_error());
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let Some((input, stream_id, has_direct_source)) = candidate else {
        return Err(identity.rejected(Level::Warn, StatusCode::NOT_FOUND, "candidate_not_in_catalog"));
    };
    if !Arc::ptr_eq(&sources, &state.app_config.sources.load_full()) {
        return Err(identity.rejected(Level::Debug, StatusCode::SERVICE_UNAVAILABLE, "stale_snapshot"));
    }
    let attempt =
        state.mixer_measurements.begin_observation(&sources, request.source_index, &input.name, &request.stream_id);
    let result = run_probe(&state, &cache, &sources, &identity, &request, (&input, stream_id, has_direct_source)).await;
    if Arc::ptr_eq(&sources, &state.app_config.sources.load_full()) {
        let outcome = match &result {
            Ok((response, measured_at)) => MixerProbeOutcome::Measured {
                sample: tuliprox_core::MixerProbeMeasurement {
                    throughput_bps: response.throughput_bps,
                    required_bitrate_bps: response.required_bitrate_bps,
                    ttff_ms: response.ttff_ms,
                },
                measured_at_ms: response.measured_at_ms,
                measured_at: *measured_at,
                cached: response.cached,
                bitrate_estimated: response.bitrate_estimated,
            },
            Err(error) => MixerProbeOutcome::Failed(error.observed_failure()),
        };
        attempt.finish(MixerProbeObservation {
            finished_at_ms: timestamp_ms(),
            finished_at: tokio::time::Instant::now(),
            outcome,
        });
    }
    result.map(|(response, _)| Json(response))
}

fn timestamp_ms() -> u64 { u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or_default() }

#[allow(clippy::too_many_lines)]
async fn run_probe(
    state: &AppState,
    cache: &MixerSharedProbeCache,
    sources: &Arc<SourcesConfig>,
    identity: &ProbeLogIdentity<'_>,
    request: &MixerProbeRequest,
    (input, stream_id, has_direct_source): (&ConfigInput, u32, bool),
) -> Result<(MixerProbeResponse, tokio::time::Instant), MixerProbeRouteError> {
    let unavailable = |level, reason| identity.rejected(level, StatusCode::SERVICE_UNAVAILABLE, reason);
    if has_direct_source {
        return Err(unavailable(Level::Debug, "direct_source"));
    }
    if state.maintenance.is_in_maintenance(&input.name) {
        return Err(unavailable(Level::Debug, "maintenance"));
    }
    if !Arc::ptr_eq(sources, &state.app_config.sources.load_full()) {
        return Err(unavailable(Level::Debug, "stale_snapshot"));
    }

    let config = state.app_config.config.load_full();
    // Do not silently bypass an explicit proxy or omit custom provider headers.
    if config.proxy.is_some() {
        return Err(unavailable(Level::Warn, "proxy"));
    }
    if !input.headers.is_empty() {
        return Err(unavailable(Level::Warn, "custom_headers"));
    }
    let admission = MixerProbeAdmission::acquire(&state.active_provider, input).map_err(|err| match err {
        MixerProbeAdmissionError::Unavailable => {
            log::debug!("Mixer probe rejected: {identity} status=429 reason=no_free_slot");
            MixerProbeRouteError::code(StatusCode::TOO_MANY_REQUESTS, "mixer_probe_busy")
        }
        MixerProbeAdmissionError::IneligibleInput => unavailable(Level::Warn, "ineligible_input"),
        MixerProbeAdmissionError::ProviderMismatch => unavailable(Level::Warn, "provider_mismatch"),
    })?;
    let url = admitted_url(input, admission.provider(), stream_id)
        .ok_or_else(|| unavailable(Level::Warn, "invalid_provider_route"))?;
    let user_agent = config.default_user_agent.as_deref().filter(|agent| !agent.is_empty());
    let mirrors = input.transport_mirrors_for_account(&admission.provider().name, &url);
    let attempt_count = mirrors.as_ref().map_or(1, |mirrors| mirrors.urls.len());
    let proxy = hyper_util::client::proxy::matcher::Matcher::from_system();
    let limits = MixerHttpProbeLimits {
        max_sample_bytes: HTTP_BYTES,
        max_redirects: MAX_REDIRECTS,
        timeout: HTTP_FIRST_PAYLOAD_TIMEOUT / u32::try_from(attempt_count).unwrap_or(u32::MAX),
    };
    let provider = admission.provider();
    let mut http = MixerHttpProbe::new(limits)
        .with_sample_window(HTTP_SAMPLE_WINDOW)
        .with_admitted_credentials(
            provider.username.as_deref().unwrap_or_default().to_owned(),
            provider.password.as_deref().unwrap_or_default().to_owned(),
        )
        .with_destination_policy(move |url| {
            // Only the destination origin is needed for proxy matching. The
            // matcher never needs the credential-bearing path or signed query.
            url.origin()
                .ascii_serialization()
                .parse::<axum::http::Uri>()
                .is_ok_and(|destination| proxy.intercept(&destination).is_none())
        });
    if let Some(agent) = user_agent {
        http = http
            .with_user_agent(agent)
            .map_err(|_| identity.rejected(Level::Warn, StatusCode::INTERNAL_SERVER_ERROR, "invalid_user_agent"))?;
    }
    let context = MixerSharedCandidateTestContext {
        now_ms: timestamp_ms(),
        analyze_duration: 1_000_000,
        probe_size: FFPROBE_BYTES,
        timeout_secs: 8,
        cancel: Some(admission.cancel_token()),
    };
    let completion =
        admission.register_transport().ok_or_else(|| unavailable(Level::Warn, "completion_unavailable"))?;
    // The awaited future owns both local response bodies. On request drop it
    // drops before completion, which in turn drops before the admission handle.
    let mut index = 0;
    let result = loop {
        let attempt_url = if index == 0 {
            url.clone()
        } else {
            mirrors
                .as_ref()
                .and_then(|mirrors| mirrors.mirror_request_url(&url, index))
                .ok_or_else(|| unavailable(Level::Warn, "invalid_provider_route"))?
        };
        // Keep proxy rejection ahead of cache lookup, even for metadata-only hits.
        if !http.destination_allowed(&attempt_url) {
            return Err(unavailable(Level::Warn, "destination_policy"));
        }
        let mut profile = blake3::Hasher::new();
        for value in [
            "mixer-checkout-live-get-v3",
            &admission.provider().name,
            attempt_url.as_str(),
            user_agent.unwrap_or_default(),
        ] {
            profile.update(&value.len().to_le_bytes());
            profile.update(value.as_bytes());
        }
        let profile = profile.finalize().to_hex();
        let key = MixerProbeKey { input: &input.name, stream_id: &request.stream_id, profile: profile.as_str() };
        let result = http.test_candidate_shared(cache, MixerTestCandidate { key, url: attempt_url }, context).await;
        if index + 1 == attempt_count
            || !matches!(
                result,
                Err(MixerCandidateTestError::Http(MixerProbeError::Request | MixerProbeError::Timeout))
            )
        {
            break result;
        }
        index += 1;
    };
    drop(completion);
    drop(admission);

    let result = result.map_err(|err| {
        let err = match err {
            MixerCandidateTestError::Cancelled => {
                MixerProbeRouteError::code(StatusCode::SERVICE_UNAVAILABLE, "mixer_probe_cancelled")
            }
            MixerCandidateTestError::Http(err) => MixerProbeRouteError::read_failure("http", err),
            MixerCandidateTestError::Metadata(err) => MixerProbeRouteError::read_failure("metadata", err),
            MixerCandidateTestError::Ffprobe(_) => MixerProbeRouteError(
                StatusCode::BAD_GATEWAY,
                Some(MixerProbeDiagnostic {
                    error: "mixer_probe_ffprobe",
                    stage: Some("metadata"),
                    upstream_status: None,
                    redirect_reason: None,
                    redirect_detail: None,
                }),
                None,
            ),
        };
        if log::log_enabled!(Level::Warn) {
            if let Some(line) = failure_log(identity, &err) {
                warn!("{line}");
            }
        }
        err
    })?;
    let sample = result.enriched.http;
    if Arc::ptr_eq(sources, &state.app_config.sources.load_full()) {
        state.record_mixer_candidate_measurement(
            sources,
            request.source_index,
            &request.input,
            &request.stream_id,
            sample.measurement,
        );
    }
    let response = MixerProbeResponse {
        cached: result.http_sample_use == MixerHttpSampleUse::Cached,
        measured_at_ms: sample.measured_at_ms,
        throughput_bps: sample.measurement.throughput_bps,
        ttff_ms: sample.measurement.ttff_ms,
        required_bitrate_bps: sample.measurement.required_bitrate_bps,
        qos: sample.measurement.classify_known(),
        bitrate_estimated: result.enriched.ffprobe.as_ref().is_some_and(|metadata| metadata.bitrate_estimated),
    };
    info!("{}", success_log(identity, &response));
    Ok((response, sample.sampled_at))
}

/// A failure line built only from safe identity and the typed diagnostic.
fn failure_log(identity: &ProbeLogIdentity<'_>, error: &MixerProbeRouteError) -> Option<String> {
    use fmt::Write as _;
    let diagnostic = error.1.as_ref()?;
    let mut line = format!("Mixer probe failed: {identity} error={} status={}", diagnostic.error, error.0.as_u16());
    if let Some(stage) = diagnostic.stage {
        let _ = write!(line, " stage={stage}");
    }
    if let Some(status) = diagnostic.upstream_status {
        let _ = write!(line, " upstream_status={status}");
    }
    if let Some(reason) = diagnostic.redirect_reason {
        let _ = write!(line, " redirect_reason={reason}");
    }
    if let Some(detail) = diagnostic.redirect_detail {
        let _ = write!(line, " redirect_detail={}", detail.as_str());
    }
    Some(line)
}

/// One log line per successful probe with the returned measurement and `QoS`.
fn success_log(identity: &ProbeLogIdentity<'_>, response: &MixerProbeResponse) -> String {
    let qos = match response.qos {
        Some(MixerQosClass::Good) => "good",
        Some(MixerQosClass::Acceptable) => "acceptable",
        Some(MixerQosClass::Insufficient) => "insufficient",
        None => "none",
    };
    let required = response.required_bitrate_bps.map_or_else(|| "none".to_string(), |rate| rate.to_string());
    format!(
        "Mixer probe succeeded: {identity} cached={} qos={qos} throughput_bps={} ttff_ms={} required_bitrate_bps={required} bitrate_estimated={}",
        response.cached, response.throughput_bps, response.ttff_ms, response.bitrate_estimated
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::endpoints::xtream_api::{
        get_query_path_with_sources, get_xtream_player_api_stream_url, ApiStreamContext,
    };
    use shared::model::{
        ConfigInputOptionsDto, InputType, PlaylistItem, PlaylistItemHeader, PlaylistItemType, XtreamPlaylistItem,
    };
    use tuliprox_core::model::{ConfigInputAlias, ConfigInputOptions, SourcesConfig};

    #[test]
    fn mixer_probe_failure_log_keeps_identity_stage_and_typed_reason() {
        let identity = ProbeLogIdentity { source_index: 1, configured_input: Some("Test Input"), stream_id: Some(123) };
        let failure = MixerProbeRouteError::read_failure("http", MixerProbeError::HttpStatus(404));
        let line = failure_log(&identity, &failure).expect("read failures carry a diagnostic");
        assert_eq!(
            line,
            "Mixer probe failed: source_index=1 input=\"Test Input\" stream_id=123 error=mixer_probe_upstream_status status=502 stage=http upstream_status=404"
        );
        let redirect = MixerProbeRouteError::read_failure(
            "metadata",
            MixerProbeError::Redirect(MixerProbeRedirectFailure::NonPublicAddress),
        );
        let line = failure_log(&identity, &redirect).unwrap();
        assert!(line.ends_with("stage=metadata redirect_reason=destination_policy redirect_detail=non_public_address"));
        assert_eq!(
            serde_json::to_value(redirect.1.unwrap()).unwrap(),
            serde_json::json!({
                "error": "mixer_probe_redirect_rejected",
                "stage": "metadata",
                "redirect_reason": "destination_policy",
            }),
            "the specific redirect check is for the server log, not a change to the HTTP response"
        );
    }

    #[test]
    fn mixer_probe_log_identity_uses_configured_label_and_numeric_id_only() {
        use tuliprox_core::model::ConfigSource;
        let sources = SourcesConfig {
            sources: vec![ConfigSource {
                inputs: vec!["fixture\nname".into(), "https://origin.example.invalid".into()],
                targets: vec![],
            }],
            ..Default::default()
        };
        let mut request =
            MixerProbeRequest { source_index: 0, input: "not-configured".into(), stream_id: "not-an-id".into() };
        assert_eq!(
            ProbeLogIdentity::new(&request, Some(&sources)).to_string(),
            "source_index=0 input=<unavailable> stream_id=<invalid>"
        );
        request.input = sources.sources[0].inputs[0].to_string();
        request.stream_id = "123".into();
        assert_eq!(
            ProbeLogIdentity::new(&request, Some(&sources)).to_string(),
            r#"source_index=0 input="fixture\nname" stream_id=123"#
        );
        request.input = sources.sources[0].inputs[1].to_string();
        assert_eq!(
            ProbeLogIdentity::new(&request, Some(&sources)).to_string(),
            "source_index=0 input=<unavailable> stream_id=123"
        );
    }

    #[test]
    fn mixer_probe_success_log_reports_metrics_and_optional_qos() {
        let identity = ProbeLogIdentity { source_index: 0, configured_input: Some("Test Input"), stream_id: Some(123) };
        let mut response = MixerProbeResponse {
            cached: false,
            measured_at_ms: 0,
            throughput_bps: 8_000_000,
            ttff_ms: 45,
            required_bitrate_bps: Some(4_000_000),
            qos: Some(MixerQosClass::Good),
            bitrate_estimated: true,
        };
        assert_eq!(
            success_log(&identity, &response),
            "Mixer probe succeeded: source_index=0 input=\"Test Input\" stream_id=123 cached=false qos=good throughput_bps=8000000 ttff_ms=45 required_bitrate_bps=4000000 bitrate_estimated=true"
        );
        response.cached = true;
        response.required_bitrate_bps = None;
        response.qos = None;
        response.bitrate_estimated = false;
        let line = success_log(&identity, &response);
        assert!(line.contains("cached=true qos=none"));
        assert!(line.ends_with("required_bitrate_bps=none bitrate_estimated=false"));
    }

    #[test]
    fn mixer_probe_url_matches_live_playback_for_the_admitted_alias() {
        for (prefix, no_extension) in [(true, false), (false, true), (false, false), (true, true)] {
            let options = ConfigInputOptionsDto {
                xtream_live_stream_use_prefix: prefix,
                xtream_live_stream_without_extension: no_extension,
                ..Default::default()
            };
            let input = ConfigInput {
                name: "fixture".into(),
                input_type: InputType::Xtream,
                url: "https://main.invalid/".into(),
                username: Some("main-user".into()),
                password: Some("main-pass".into()),
                options: Some(ConfigInputOptions::from(&options)),
                ..Default::default()
            };
            let alias = ConfigInputAlias {
                name: "alias".into(),
                url: "https://alias.invalid/base/".into(),
                username: Some("alias-user".into()),
                password: Some("alias-pass".into()),
                id: 1,
                priority: 0,
                max_connections: 1,
                exp_date: None,
                enabled: true,
            };
            let provider =
                ProviderConfig::new_alias(&input, &alias, Arc::new(std::sync::RwLock::default()), Arc::new(|_, _| {}));
            let playback_input =
                ConfigInput { url: alias.url, username: alias.username, password: alias.password, ..input.clone() };
            let sources = SourcesConfig { inputs: vec![Arc::new(playback_input.clone())], ..Default::default() };
            let item = XtreamPlaylistItem::from(&PlaylistItem {
                header: PlaylistItemHeader {
                    id: "123".into(),
                    input_stream_id: "123".into(),
                    input_name: Arc::clone(&input.name),
                    item_type: PlaylistItemType::Live,
                    ..Default::default()
                },
            });
            assert_eq!(item.provider_id, 123);
            let (path, _) = get_query_path_with_sources("", Some(".ts"), &item, &sources);
            let playback =
                get_xtream_player_api_stream_url(&playback_input, ApiStreamContext::Live, &path, &"".into()).unwrap();
            assert_eq!(admitted_url(&input, &provider, 123).unwrap().as_str(), playback.as_ref());
        }
    }
}
