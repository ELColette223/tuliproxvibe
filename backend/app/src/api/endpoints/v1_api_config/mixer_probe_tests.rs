use super::{v1_api_config_register, v1_api_config_register_with_permissions};
use crate::{api::model::create_test_app_state, auth::create_jwt_web_user, model::Config};
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use shared::model::{
    ConfigInputOptionsDto, InputType, LiveStreamProperties, Permission, PlaylistItem, PlaylistItemHeader,
    PlaylistItemType, StreamProperties, UserId, WebAuthConfigDto, WebUiConfigDto, XtreamCluster, XtreamPlaylistItem,
};
use std::{net::SocketAddr, path::Path, sync::Arc};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tower::ServiceExt;
use tuliprox_core::model::{ConfigInput, ConfigInputOptions, ConfigSource, SourcesConfig};
use tuliprox_repository::{build_input_storage_path, xtream_get_file_path, BPlusTree};
use tuliprox_session::{ConnectionKind, ManagedProviderHandle};

const PROBE_PATH: &str = "/config/mixer/probe";
const CANDIDATE: &str = r#"{"source_index":0,"input":"fixture-input","stream_id":"123"}"#;

fn secured_config() -> Config {
    let web_ui = WebUiConfigDto {
        auth: Some(WebAuthConfigDto {
            enabled: true,
            issuer: "mixer-router-fixture".to_owned(),
            secret: "mixer-router-fixture-only".to_owned(),
            ..Default::default()
        }),
        ..Default::default()
    };
    Config { web_ui: Some((&web_ui).into()), ..Default::default() }
}

fn token(config: &Config, name: &str, permission: Permission) -> String {
    let auth = config.web_ui.as_ref().and_then(|ui| ui.auth.as_ref()).unwrap();
    create_jwt_web_user(auth, name, permission.into(), 0, UserId::web(name)).unwrap()
}

async fn probe_status(router: &Router, bearer: Option<&str>, revision: Option<&str>, body: &'static str) -> StatusCode {
    probe_request(router, bearer, revision, body).await.status()
}

async fn probe_request(
    router: &Router,
    bearer: Option<&str>,
    revision: Option<&str>,
    body: &'static str,
) -> axum::response::Response {
    let mut request =
        Request::builder().method("POST").uri(PROBE_PATH).header(header::CONTENT_TYPE, "application/json");
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(revision) = revision {
        request = request.header(header::IF_MATCH, revision);
    }
    router.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap()
}

#[tokio::test]
async fn mixer_probe_route_is_authenticated_and_requires_source_write() {
    let config = secured_config();
    let reader = token(&config, "mixer-reader", Permission::SourceRead);
    let config_writer = token(&config, "mixer-config-writer", Permission::ConfigWrite);
    let state = create_test_app_state(config);
    let router = v1_api_config_register_with_permissions(&state).with_state(state);
    assert_eq!(probe_status(&router, None, None, CANDIDATE).await, StatusCode::UNAUTHORIZED);
    for bearer in [&reader, &config_writer] {
        assert_eq!(probe_status(&router, Some(bearer), None, CANDIDATE).await, StatusCode::FORBIDDEN);
    }

    let state = create_test_app_state(Config::default());
    let public_router = v1_api_config_register(Router::new()).with_state(state);
    assert_eq!(probe_status(&public_router, None, None, CANDIDATE).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mixer_probe_route_rejects_missing_or_stale_scope_and_arbitrary_url_fields() {
    let config = secured_config();
    let writer = token(&config, "mixer-writer", Permission::SourceWrite);
    let state = create_test_app_state(config);
    let revision = state.app_config.sources.load().playlist_update_scope().revision();
    let router = v1_api_config_register_with_permissions(&state).with_state(state);
    for (scope, body, expected) in [
        (None, CANDIDATE, StatusCode::PRECONDITION_REQUIRED),
        (Some("stale-scope"), CANDIDATE, StatusCode::PRECONDITION_FAILED),
        (
            Some(revision.as_str()),
            r#"{"source_index":0,"input":"fixture-input","stream_id":"123","url":"https://fixture.invalid/"}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (Some(revision.as_str()), CANDIDATE, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(probe_status(&router, Some(&writer), scope, body).await, expected, "scope: {scope:?}, body: {body}");
    }
}

const INPUT: &str = "fixture-input";
const STREAM: &str = "123";
const ORIGIN_PATH: &str = "/live/fixture-user/fixture-pass/123.ts";

struct ProbeFixture {
    storage: tempfile::TempDir,
    state: Arc<crate::api::model::AppState>,
    router: Router,
    writer: String,
    revision: String,
    input: Arc<ConfigInput>,
    requests: mpsc::UnboundedReceiver<Option<String>>,
    server: JoinHandle<()>,
}

impl Drop for ProbeFixture {
    fn drop(&mut self) { self.server.abort(); }
}

fn store_live_catalog(storage_dir: &Path, direct_source: &str) {
    let storage = build_input_storage_path(INPUT, storage_dir.to_str().unwrap());
    std::fs::create_dir_all(&storage).unwrap();
    let item = XtreamPlaylistItem::from(&PlaylistItem {
        header: PlaylistItemHeader {
            id: STREAM.into(),
            input_name: INPUT.into(),
            input_stream_id: STREAM.into(),
            item_type: PlaylistItemType::Live,
            xtream_cluster: XtreamCluster::Live,
            url: direct_source.into(),
            additional_properties: Some(StreamProperties::Live(Box::new(LiveStreamProperties {
                direct_source: direct_source.into(),
                ..Default::default()
            }))),
            ..Default::default()
        },
    });
    let mut tree = BPlusTree::new();
    tree.insert(123_u32, item);
    tree.store(&xtream_get_file_path(&storage, XtreamCluster::Live)).unwrap();
}

impl ProbeFixture {
    async fn start(origin_status: StatusCode) -> Self { Self::start_with_followup(origin_status, origin_status).await }

    async fn start_with_followup(first_status: StatusCode, followup_status: StatusCode) -> Self {
        Self::start_with_redirect(first_status, followup_status, None).await
    }

    async fn start_with_redirect(
        first_status: StatusCode,
        followup_status: StatusCode,
        location: Option<&'static str>,
    ) -> Self {
        use futures::StreamExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let seen_requests = Arc::new(AtomicUsize::new(0));
        let storage = tempfile::tempdir().unwrap();
        store_live_catalog(storage.path(), "");
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, requests) = mpsc::unbounded_channel();
        let origin = Router::new().route(
            if location.is_some() { "/fixture-media" } else { ORIGIN_PATH },
            axum::routing::get(move |headers: axum::http::HeaderMap| {
                let sender = sender.clone();
                let first = seen_requests.fetch_add(1, Ordering::Relaxed) == 0;
                let status = if first { first_status } else { followup_status };
                async move {
                    const MEDIA: &[u8] = include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../test/fixtures/hls/channel_unavailable.ts"
                    ));
                    let range = headers.get(header::RANGE).and_then(|value| value.to_str().ok()).map(str::to_owned);
                    sender.send(range).unwrap();
                    let body = if first && status.is_success() {
                        let chunks = futures::stream::iter([Ok::<_, std::convert::Infallible>(
                            bytes::Bytes::from_static(MEDIA),
                        )])
                        .chain(futures::stream::pending());
                        Body::from_stream(chunks)
                    } else {
                        Body::from(MEDIA)
                    };
                    (status, [(header::CONTENT_TYPE, "video/mp2t")], body)
                }
            }),
        );
        let origin = if let Some(location) = location {
            origin.route(
                ORIGIN_PATH,
                axum::routing::get(move || async move { (StatusCode::FOUND, [(header::LOCATION, location)]) }),
            )
        } else {
            origin
        };
        let server = tokio::spawn(async move { axum::serve(listener, origin).await.unwrap() });
        let config = Config { storage_dir: storage.path().to_str().unwrap().into(), ..secured_config() };
        let writer = token(&config, "mixer-writer", Permission::SourceWrite);
        let state = create_test_app_state(config);
        let options = ConfigInputOptionsDto { xtream_live_stream_use_prefix: true, ..Default::default() };
        let input = Arc::new(ConfigInput {
            name: INPUT.into(),
            input_type: InputType::Xtream,
            enabled: true,
            url: format!("http://{address}"),
            username: Some("fixture-user".into()),
            password: Some("fixture-pass".into()),
            max_connections: 1,
            options: Some(ConfigInputOptions::from(&options)),
            ..Default::default()
        });
        let sources = SourcesConfig {
            inputs: vec![Arc::clone(&input)],
            sources: vec![ConfigSource { inputs: vec![Arc::clone(&input.name)], targets: vec![] }],
            ..Default::default()
        };
        let revision = sources.playlist_update_scope().revision();
        state.app_config.sources.store(Arc::new(sources));
        state.active_provider.update_config(&state.app_config);
        let router = v1_api_config_register_with_permissions(&state).with_state(Arc::clone(&state));
        Self { storage, state, router, writer, revision, input, requests, server }
    }

    async fn probe(&self) -> axum::response::Response {
        probe_request(&self.router, Some(&self.writer), Some(&self.revision), CANDIDATE).await
    }
}

#[tokio::test]
async fn mixer_probe_busy_candidate_does_not_contact_the_origin() {
    let mut fixture = ProbeFixture::start(StatusCode::OK).await;
    let manager = &fixture.state.active_provider;
    let addr = SocketAddr::from(([127, 0, 0, 1], 10_001));
    let handle = manager
        .try_acquire_connection_no_preempt(&fixture.input.name, false, &addr, 0, ConnectionKind::Normal, None)
        .unwrap();
    let active = ManagedProviderHandle::new(Arc::clone(manager), handle);

    assert_eq!(
        error_body(fixture.probe().await, StatusCode::TOO_MANY_REQUESTS).await,
        serde_json::json!({"error": "mixer_probe_busy"})
    );
    assert_eq!(manager.get_provider_connections_count(), 1);
    assert!(fixture.requests.try_recv().is_err());
    drop(active);
    assert_eq!(manager.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_rejects_direct_source_without_reading_the_standard_path() {
    let mut fixture = ProbeFixture::start(StatusCode::SERVICE_UNAVAILABLE).await;
    let direct_source = format!("{}/catalog-override.ts", fixture.input.url);
    store_live_catalog(fixture.storage.path(), &direct_source);
    assert_eq!(fixture.probe().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

async fn error_body(response: axum::response::Response, status: StatusCode) -> serde_json::Value {
    assert_eq!(response.status(), status);
    let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    serde_json::from_slice(&body).expect("stable JSON error")
}

#[tokio::test]
async fn mixer_probe_follows_relative_redirect_before_reporting_upstream_status() {
    let mut fixture =
        ProbeFixture::start_with_redirect(StatusCode::FORBIDDEN, StatusCode::FORBIDDEN, Some("/fixture-media")).await;
    let response = fixture.probe().await;
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "no seek on the redirected Live GET");
    assert_eq!(
        error_body(response, StatusCode::BAD_GATEWAY).await,
        serde_json::json!({
            "error": "mixer_probe_upstream_status", "stage": "http", "upstream_status": 403,
        })
    );
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_rejects_redirect_loop_and_releases_its_provider_slot() {
    let mut fixture = ProbeFixture::start_with_redirect(StatusCode::OK, StatusCode::OK, Some(ORIGIN_PATH)).await;
    assert_eq!(
        error_body(fixture.probe().await, StatusCode::BAD_GATEWAY).await,
        serde_json::json!({"error": "mixer_probe_redirect_rejected", "stage": "http", "redirect_reason": "limit_or_loop"})
    );
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_uses_live_get_without_a_seek_range() {
    // A Live origin may refuse seek requests even though its ordinary stream is available.
    // A finite successful body should reach measurement and be diagnosed as incomplete instead.
    use axum::routing::get;
    let mut fixture = ProbeFixture::start(StatusCode::OK).await;
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let (sender, mut seen) = mpsc::unbounded_channel();
    let new_url = format!("http://{}", listener.local_addr().unwrap());
    let origin = Router::new().route(
        ORIGIN_PATH,
        get(move |headers: axum::http::HeaderMap| {
            let sender = sender.clone();
            async move {
                let with_range = headers.contains_key(header::RANGE);
                sender.send(with_range).unwrap();
                (if with_range { StatusCode::RANGE_NOT_SATISFIABLE } else { StatusCode::OK }, "fixture")
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, origin).await.unwrap() });
    fixture.server.abort();
    fixture.server = server;
    let mut sources = (*fixture.state.app_config.sources.load_full()).clone();
    Arc::make_mut(&mut sources.inputs[0]).url = new_url;
    fixture.revision = sources.playlist_update_scope().revision();
    fixture.state.app_config.sources.store(Arc::new(sources));
    fixture.state.active_provider.update_config(&fixture.state.app_config);

    let response = fixture.probe().await;
    assert!(!seen.try_recv().unwrap(), "ordinary Live GET does not send Range");
    assert_eq!(
        error_body(response, StatusCode::BAD_GATEWAY).await,
        serde_json::json!({"error": "mixer_probe_incomplete_sample", "stage": "http"})
    );
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_reaches_authorized_mirror_after_primary_connection_failure() {
    let mut fixture = ProbeFixture::start(StatusCode::SERVICE_UNAVAILABLE).await;
    let closed = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
    let primary = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut sources = (*fixture.state.app_config.sources.load_full()).clone();
    let input = Arc::make_mut(&mut sources.inputs[0]);
    input.mirror_urls = Arc::from([std::mem::replace(&mut input.url, primary)]);
    fixture.revision = sources.playlist_update_scope().revision();
    fixture.state.app_config.sources.store(Arc::new(sources));
    fixture.state.active_provider.update_config(&fixture.state.app_config);

    assert_eq!(fixture.probe().await.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "the mirror received the probe");
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_failed_http_sample_releases_its_provider_slot() {
    let mut fixture = ProbeFixture::start(StatusCode::SERVICE_UNAVAILABLE).await;
    assert_eq!(fixture.probe().await.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "the probe sends a normal Live GET");
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn mixer_probe_honors_effective_proxy_policy() {
    const CHILD_CASE: &str = "TULIPROX_MIXER_PROXY_TEST_CASE";
    if let Some(case) = std::env::var_os(CHILD_CASE) {
        let mut fixture = ProbeFixture::start(StatusCode::SERVICE_UNAVAILABLE).await;
        let status = fixture.probe().await.status();
        if case == "bypass" {
            assert_eq!(status, StatusCode::BAD_GATEWAY, "the exempt origin should be reached");
            assert!(matches!(fixture.requests.try_recv(), Ok(None)));
        } else {
            assert_eq!(case, "proxy");
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "a proxied origin should be refused");
            assert!(fixture.requests.try_recv().is_err());
        }
        assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
        return;
    }

    // Isolate proxy variables from every other test in the parent process.
    let (_, module) = module_path!().split_once("::").unwrap();
    let test = format!("{module}::mixer_probe_honors_effective_proxy_policy");
    for (case, no_proxy) in [("bypass", "127.0.0.1"), ("proxy", "unmatched.invalid")] {
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env(CHILD_CASE, case)
            .env_remove("REQUEST_METHOD")
            .env_remove("http_proxy")
            .env_remove("no_proxy")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("NO_PROXY", no_proxy)
            .output()
            .await
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{case}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[tokio::test]
async fn mixer_probe_emits_per_origin_failure_logs() {
    const CHILD: &str = "TULIPROX_MIXER_PROBE_LOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // Isolate the process-wide logger from other tests. Nothing listens on an external address.
        let (_, module) = module_path!().split_once("::").unwrap();
        let test = format!("{module}::mixer_probe_emits_per_origin_failure_logs");
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env(CHILD, "1")
            .env_remove("no_proxy")
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .await
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let logs = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}\n{logs}");
        let identity = r#"source_index=0 input="fixture-input" stream_id=123"#;
        let missing = format!(
            "[WARN] Mixer probe failed: {identity} error=mixer_probe_upstream_status status=502 stage=http upstream_status=404"
        );
        let redirect = format!(
            "[WARN] Mixer probe failed: {identity} error=mixer_probe_redirect_rejected status=502 stage=http redirect_reason=limit_or_loop redirect_detail=loop_detected"
        );
        assert_eq!(logs.lines().collect::<Vec<_>>(), [missing.as_str(), redirect.as_str()]);
        return;
    }

    env_logger::Builder::new()
        .filter_module("tuliprox::api::endpoints::v1_api_config::mixer_probe", log::LevelFilter::Warn)
        .format(|buf, record| {
            use std::io::Write as _;
            writeln!(buf, "[{}] {}", record.level(), record.args())
        })
        .try_init()
        .expect("only this test runs in the child process");
    let not_found = ProbeFixture::start(StatusCode::NOT_FOUND).await;
    assert_eq!(
        error_body(not_found.probe().await, StatusCode::BAD_GATEWAY).await,
        serde_json::json!({"error": "mixer_probe_upstream_status", "stage": "http", "upstream_status": 404})
    );
    let redirect = ProbeFixture::start_with_redirect(StatusCode::OK, StatusCode::OK, Some(ORIGIN_PATH)).await;
    assert_eq!(
        error_body(redirect.probe().await, StatusCode::BAD_GATEWAY).await,
        serde_json::json!({"error": "mixer_probe_redirect_rejected", "stage": "http", "redirect_reason": "limit_or_loop"})
    );
}

#[tokio::test]
async fn mixer_probe_cache_hit_repeats_only_the_metadata_read_when_the_origin_rejects_it() {
    let mut fixture = ProbeFixture::start_with_followup(StatusCode::OK, StatusCode::SERVICE_UNAVAILABLE).await;
    for _ in 0..2 {
        assert_eq!(
            error_body(fixture.probe().await, StatusCode::BAD_GATEWAY).await,
            serde_json::json!({
                "error": "mixer_probe_upstream_status", "stage": "metadata", "upstream_status": 503,
            })
        );
        assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
    }
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "one initial bandwidth read");
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "first metadata read");
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "cached bandwidth still runs the second metadata read");
    assert!(fixture.requests.try_recv().is_err(), "no second HTTP measurement");
}

#[tokio::test]
#[ignore = "requires a runner or CI-built runtime with real ffprobe"]
async fn mixer_probe_reuses_http_measurement_but_reads_again_with_ffprobe() { check_real_ffprobe(None).await; }

#[tokio::test]
#[ignore = "requires a runner or CI-built runtime with real ffprobe"]
async fn mixer_probe_follows_relative_redirect_in_both_reads_with_real_ffprobe() {
    check_real_ffprobe(Some("/fixture-media")).await;
}

async fn check_real_ffprobe(location: Option<&'static str>) {
    let mut fixture = ProbeFixture::start_with_redirect(StatusCode::OK, StatusCode::OK, location).await;
    let mut measured_at = None;
    for expected_cached in [false, true] {
        let response = fixture.probe().await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let result: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(result["cached"], expected_cached);
        assert!(result["throughput_bps"].as_u64().is_some_and(|bits| bits > 0));
        if let Some(required) = result["required_bitrate_bps"].as_u64() {
            assert!(required > 0);
            assert!(matches!(result["qos"].as_str(), Some("insufficient" | "acceptable" | "good")));
        } else {
            assert!(result["qos"].is_null());
            assert_eq!(result["bitrate_estimated"], false);
        }
        let timestamp = result["measured_at_ms"].as_u64().unwrap();
        assert_eq!(*measured_at.get_or_insert(timestamp), timestamp);
        assert!(!String::from_utf8_lossy(&bytes).contains("fixture-pass"));
        assert_eq!(fixture.state.active_provider.get_provider_connections_count(), 0);
    }
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "bandwidth GET, not a seek");
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "separate metadata GET");
    assert_eq!(fixture.requests.try_recv().unwrap(), None, "metadata GET despite the cache hit");
    assert!(fixture.requests.try_recv().is_err(), "one HTTP measurement and two separate ffprobe reads");
}
