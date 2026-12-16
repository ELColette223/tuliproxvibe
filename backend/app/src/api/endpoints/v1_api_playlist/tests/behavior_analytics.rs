use crate::{
    api::{
        endpoints::v1_api_playlist::{
            analytics::{compute_target_next_scheduled, parse_playlist_schedule_next_runs},
            v1_api_playlist_register_with_permissions,
        },
        model::{create_test_app_state, AppState},
    },
    auth::create_jwt_web_user,
    model::{
        Config, ConfigSource, ConfigTarget, M3uTargetOutput, ScheduleConfig, SourcesConfig, TargetOutput,
        XtreamTargetFlagsSet, XtreamTargetOutput,
    },
    repository::{ensure_target_storage_path, save_target_analytics, save_target_analytics_unmapped_csv},
};
use arc_swap::ArcSwapOption;
use axum::{
    body::{to_bytes, Body},
    http::{header, Request, StatusCode},
    response::Response,
    Router,
};
use chrono::{DateTime, FixedOffset};
use shared::{
    foundation::Filter,
    model::{
        ClusterAnalytics, Permission, ProcessingOrder, ScheduleTaskType, TargetAnalyticsDto,
        TargetAnalyticsResponseDto, TargetType, UserId, WebAuthConfigDto, WebUiConfigDto, TARGET_ANALYTICS_VERSION,
    },
};
use std::sync::Arc;
use tower::ServiceExt;

struct Fixture {
    _dir: tempfile::TempDir,
    app_state: Arc<AppState>,
    router: Router,
    reader: String,
    epg_only: String,
}

fn target(id: u16, name: &str, output: TargetOutput) -> Arc<ConfigTarget> {
    Arc::new(ConfigTarget {
        managed_channels: Vec::new(),
        curation: None,
        id,
        enabled: true,
        name: name.to_string(),
        options: None,
        sort: None,
        filter: Filter::default().into(),
        output: vec![output],
        rename: None,
        mapping_ids: None,
        mapping: Arc::new(ArcSwapOption::new(None)),
        favourites: None,
        processing_order: ProcessingOrder::default(),
        execution_plan: tuliprox_core::model::TargetExecutionPlan::default(),
        watch: None,
        use_memory_cache: false,
    })
}

fn m3u_output() -> TargetOutput {
    TargetOutput::M3u(M3uTargetOutput {
        filename: None,
        include_type_in_url: false,
        mask_redirect_url: false,
        filter: None,
    })
}

fn xtream_output() -> TargetOutput {
    TargetOutput::Xtream(XtreamTargetOutput { flags: XtreamTargetFlagsSet::new(), trakt: None, filter: None })
}

async fn setup_fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let web_ui = WebUiConfigDto {
        auth: Some(WebAuthConfigDto {
            enabled: true,
            issuer: "analytics-test".to_owned(),
            secret: "analytics-test-secret".to_owned(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let schedules = vec![
        ScheduleConfig {
            schedule: "0 0 12 * * * *".to_string(),
            task_type: ScheduleTaskType::PlaylistUpdate,
            targets: Some(vec!["target-alpha".to_string()]),
            plugin: None,
            task: None,
        },
        ScheduleConfig {
            schedule: "0 0 18 * * * *".to_string(),
            task_type: ScheduleTaskType::PlaylistUpdate,
            targets: None,
            plugin: None,
            task: None,
        },
        ScheduleConfig {
            schedule: "0 0 6 * * * *".to_string(),
            task_type: ScheduleTaskType::GeoIpUpdate,
            targets: None,
            plugin: None,
            task: None,
        },
    ];
    let config = Config {
        web_ui: Some((&web_ui).into()),
        storage_dir: dir.path().to_string_lossy().into_owned(),
        schedules: Some(schedules),
        ..Config::default()
    };
    let web_auth = config.web_ui.as_ref().and_then(|ui| ui.auth.as_ref()).expect("web auth");
    let token = |name: &str, permission: Permission| {
        create_jwt_web_user(web_auth, name, permission.into(), 0, UserId::from(format!("web:{name}").as_str()))
            .expect("jwt")
    };
    let reader = token("reader", Permission::PlaylistRead);
    let epg_only = token("epg_only", Permission::EpgRead);

    let app_state = create_test_app_state(config);
    let sources = SourcesConfig {
        sources: vec![ConfigSource {
            inputs: vec![],
            targets: vec![
                target(1, "target-alpha", m3u_output()),
                target(2, "target-beta", xtream_output()),
                target(3, "target-gamma", m3u_output()),
            ],
        }],
        ..SourcesConfig::default()
    };
    app_state.app_config.sources.store(Arc::new(sources));

    // Target 1: valid analytics and unmapped CSV
    let cfg = app_state.app_config.config.load_full();
    let alpha_path = ensure_target_storage_path(&cfg, "target-alpha").await.expect("alpha storage");
    let alpha_dto = TargetAnalyticsDto {
        version: TARGET_ANALYTICS_VERSION,
        success: true,
        updated_at: 1_700_000_000,
        took_secs: 3,
        inputs: vec!["provider1".to_string()],
        live: ClusterAnalytics { count: 42, groups: 4, input_count: 50 },
        vod: ClusterAnalytics::default(),
        series: ClusterAnalytics::default(),
        episodes: None,
        episodes_complete: false,
        catchup_channels: 5,
        catchup_max_days: Some(3),
        top_live_groups: vec![],
        epg: None,
    };
    save_target_analytics(&alpha_path, &alpha_dto).await.expect("save alpha analytics");
    save_target_analytics_unmapped_csv(&alpha_path, "group,name,epg_channel_id,input\nNews,BBC One,bbc.one,p1\n")
        .await
        .expect("save alpha unmapped csv");

    // Target 2: left empty (missing analytics and missing csv)
    let _ = ensure_target_storage_path(&cfg, "target-beta").await.expect("beta storage");

    // Target 3: corrupt analytics.json
    let gamma_path = ensure_target_storage_path(&cfg, "target-gamma").await.expect("gamma storage");
    std::fs::write(gamma_path.join("analytics.json"), b"invalid json content").expect("write corrupt json");

    let router =
        v1_api_playlist_register_with_permissions(Router::new(), &app_state).with_state(Arc::clone(&app_state));
    Fixture { _dir: dir, app_state, router, reader, epg_only }
}

impl Fixture {
    async fn call(&self, uri: &str, token: Option<&str>) -> Response {
        let mut request = Request::builder().method("GET").uri(uri);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        self.router.clone().oneshot(request.body(Body::empty()).expect("request")).await.expect("response")
    }

    async fn get(&self, uri: &str) -> Response { self.call(uri, Some(&self.reader)).await }
}

#[tokio::test]
async fn playlist_analytics_lists_all_targets_with_analytics_and_schedules() {
    let fixture = setup_fixture().await;
    let response = fixture.get("/playlist/analytics").await;
    assert_eq!(response.status(), StatusCode::OK);

    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.expect("body");
    let dto: TargetAnalyticsResponseDto = serde_json::from_slice(&bytes).expect("parse json");

    assert_eq!(dto.targets.len(), 3, "preserves 3 configured targets in order");

    // Target 1: target-alpha
    let alpha = &dto.targets[0];
    assert_eq!(alpha.target_id, 1);
    assert_eq!(alpha.name, "target-alpha");
    assert_eq!(alpha.outputs, vec![TargetType::M3u]);
    assert!(alpha.next_scheduled.is_some(), "alpha has matching schedule");
    let alpha_analytics = alpha.analytics.as_ref().expect("alpha has analytics");
    assert_eq!(alpha_analytics.version, TARGET_ANALYTICS_VERSION);
    assert!(alpha_analytics.success);
    assert_eq!(alpha_analytics.live.count, 42);

    // Target 2: target-beta (missing file)
    let beta = &dto.targets[1];
    assert_eq!(beta.target_id, 2);
    assert_eq!(beta.name, "target-beta");
    assert_eq!(beta.outputs, vec![TargetType::Xtream]);
    assert!(beta.analytics.is_none(), "beta has no analytics file");
    assert!(beta.next_scheduled.is_some(), "beta is covered by global schedule");

    // Target 3: target-gamma (corrupted file)
    let gamma = &dto.targets[2];
    assert_eq!(gamma.target_id, 3);
    assert_eq!(gamma.name, "target-gamma");
    assert_eq!(gamma.outputs, vec![TargetType::M3u]);
    assert!(gamma.analytics.is_none(), "gamma parse failure falls back to None");
    assert!(gamma.next_scheduled.is_some(), "gamma is covered by global schedule");
}

#[tokio::test]
async fn mixer_status_requires_playlist_read_and_does_not_select_another_target() {
    use shared::{model::MixerTargetDto, utils::HEADER_PLAYLIST_SCOPE_REVISION};
    let fixture = setup_fixture().await;
    let mut sources = (*fixture.app_state.app_config.sources.load_full()).clone();
    sources.target_mixes.insert("target-beta".into(), MixerTargetDto::default());
    let revision = sources.playlist_update_scope().revision();
    fixture.app_state.app_config.sources.store(Arc::new(sources));

    let response = fixture.get("/playlist/analytics").await;
    assert_eq!(response.headers().get(HEADER_PLAYLIST_SCOPE_REVISION).unwrap(), revision.as_str());
    let analytics: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(analytics["targets"][0]["is_mixer"], false);
    assert_eq!(analytics["targets"][1]["is_mixer"], true, "an empty Mixer is still a Mixer");

    let get = |id, bearer, scope: Option<&str>| {
        let mut request = Request::builder().method("GET").uri(format!("/playlist/analytics/{id}/mixer-status"));
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        }
        if let Some(scope) = scope {
            request = request.header(header::IF_MATCH, scope);
        }
        fixture.router.clone().oneshot(request.body(Body::empty()).unwrap())
    };
    assert_eq!(get(2, None, Some(&revision)).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    assert_eq!(get(2, Some(&fixture.epg_only), Some(&revision)).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(get(2, Some(&fixture.reader), None).await.unwrap().status(), StatusCode::PRECONDITION_REQUIRED);
    assert_eq!(get(2, Some(&fixture.reader), Some("old")).await.unwrap().status(), StatusCode::PRECONDITION_FAILED);
    assert_eq!(get(1, Some(&fixture.reader), Some(&revision)).await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(get(99, Some(&fixture.reader), Some(&revision)).await.unwrap().status(), StatusCode::NOT_FOUND);
    let response = get(2, Some(&fixture.reader), Some(&revision)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap();
    assert_eq!(status["target_id"], 2);
    assert_eq!(status["channels"], serde_json::json!([]));
    assert_eq!(status["published_live_count"], serde_json::Value::Null);
    assert_eq!(fixture.app_state.active_provider.get_provider_connections_count(), 0);
    let beta_path =
        crate::repository::get_target_storage_path(&fixture.app_state.app_config.config.load(), "target-beta").unwrap();
    assert_eq!(std::fs::read_dir(beta_path).unwrap().count(), 0, "viewing status does not write a catalogue");
}

#[tokio::test]
async fn mixer_status_ranks_only_fresh_sustainable_origins_of_the_selected_mixer() {
    use crate::api::model::{MixerProbeFailure, MixerProbeObservation, MixerProbeOutcome};
    use shared::model::{MixerCategoryDto, MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto};
    use std::time::Duration;
    use tokio::time::Instant;
    use tuliprox_core::MixerProbeMeasurement;

    let fixture = setup_fixture().await;
    let state = &fixture.app_state;
    let origin = |input: &str| MixerLiveCandidateDto { input: input.into(), stream_id: "007".into() };
    let candidates = ["in-a", "in-b", "in-c", "in-expired", "in-unknown"].map(origin);
    let mut sources = (*state.app_config.sources.load_full()).clone();
    let target_beta = Arc::clone(&sources.sources[0].targets[1]);
    let target_gamma = Arc::clone(&sources.sources[0].targets[2]);
    sources.sources[0].targets.truncate(1);
    let inputs = candidates.iter().map(|candidate| candidate.input.clone()).collect::<Vec<_>>();
    sources.sources.push(ConfigSource { inputs: inputs.clone(), targets: vec![target_beta] });
    sources.sources.push(ConfigSource { inputs, targets: vec![target_gamma] });
    sources.target_mixes.insert(
        "target-beta".into(),
        MixerTargetDto {
            live: vec![MixerLiveChannelDto { name: "News".into(), candidates: candidates.to_vec() }],
            categories: vec![MixerCategoryDto { name: "Local news".into(), channels: vec!["News".into()] }],
        },
    );
    sources.target_mixes.insert(
        "target-gamma".into(),
        MixerTargetDto {
            live: vec![MixerLiveChannelDto { name: "Sports".into(), candidates: vec![candidates[0].clone()] }],
            categories: vec![],
        },
    );
    let sources = Arc::new(sources);
    state.app_config.sources.store(sources.clone());
    let now = Instant::now();
    let measured = |bits, required, elapsed| MixerProbeOutcome::Measured {
        sample: MixerProbeMeasurement { throughput_bps: bits, required_bitrate_bps: required, ttff_ms: 21 },
        measured_at_ms: 40,
        measured_at: now - Duration::from_secs(elapsed),
        cached: false,
        bitrate_estimated: false,
    };
    let record = |source_index, origin: &MixerLiveCandidateDto, outcome| {
        state
            .mixer_measurements
            .begin_observation(&sources, source_index, &origin.input, &origin.stream_id)
            .finish(MixerProbeObservation { finished_at_ms: 100, finished_at: now, outcome });
    };
    record(1, &candidates[0], measured(1_000_000, Some(1_000_000), 0));
    record(1, &candidates[1], measured(2_000_000, Some(1_000_000), 0));
    record(
        1,
        &candidates[2],
        MixerProbeOutcome::Failed(MixerProbeFailure {
            code: "mixer_probe_upstream_status",
            stage: Some("http"),
            upstream_status: Some(404),
            redirect_reason: None,
        }),
    );
    record(1, &candidates[3], measured(9_000_000, Some(1_000_000), 65));
    record(1, &candidates[4], measured(7_000_000, None, 0));
    record(2, &candidates[0], measured(7_000_000, Some(1_000_000), 0));

    let revision = sources.playlist_update_scope().revision();
    for (id, expected_channel, expected_best) in [(2, "News", 1), (3, "Sports", 0)] {
        let request = Request::builder()
            .uri(format!("/playlist/analytics/{id}/mixer-status"))
            .header(header::AUTHORIZATION, format!("Bearer {}", fixture.reader))
            .header(header::IF_MATCH, &revision)
            .body(Body::empty())
            .unwrap();
        let response = fixture.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let status: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let channels = status["channels"].as_array().unwrap();
        assert_eq!(channels.len(), 1);
        let channel = &channels[0];
        assert_eq!(channel["name"], expected_channel);
        assert_eq!(channel["recommended_origin"], expected_best);
        assert_eq!(channel["publication"], "no_catalog");
        if id == 2 {
            assert_eq!(channel["categories"], serde_json::json!(["Local news"]));
            assert_eq!(channel["sustainable_origins"], 2);
            assert_eq!(channel["origins"][2]["last_test"]["failure"]["upstream_status"], 404);
            assert_eq!(channel["origins"][3]["last_test"]["valid_for_ms"], 0);
            assert_eq!(channel["origins"][4]["last_test"]["measurement"]["qos"], serde_json::Value::Null);
            assert_eq!(status["servers"][0]["input"], "in-b");
            assert_eq!(status["servers"][0]["recommended_channels"], 1);
        } else {
            assert_eq!(channel["origins"].as_array().unwrap().len(), 1);
            assert_eq!(channel["origins"][0]["last_test"]["measurement"]["throughput_bps"], 7_000_000);
        }
        assert!(!String::from_utf8_lossy(&bytes).contains("://"));
    }
    assert_eq!(state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn mixer_status_matches_only_the_selected_targets_saved_live_origin() {
    use crate::repository::{m3u_get_file_path_for_db, xtream_get_file_path, xtream_get_storage_path, BPlusTree};
    use shared::model::{
        M3uPlaylistItem, MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto, PlaylistItem, PlaylistItemHeader,
        PlaylistItemType, VirtualId, XtreamCluster, XtreamPlaylistItem,
    };
    let fixture = setup_fixture().await;
    let state = &fixture.app_state;
    let mut sources = (*state.app_config.sources.load_full()).clone();
    let origin = MixerLiveCandidateDto { input: "input-a".into(), stream_id: "007".into() };
    sources.sources[0].inputs = vec![origin.input.clone()];
    for name in ["target-alpha", "target-beta"] {
        sources.target_mixes.insert(
            name.into(),
            MixerTargetDto {
                live: vec![MixerLiveChannelDto { name: "News".into(), candidates: vec![origin.clone()] }],
                categories: vec![],
            },
        );
    }
    let revision = sources.playlist_update_scope().revision();
    state.app_config.sources.store(Arc::new(sources));
    let config = state.app_config.config.load_full();
    let alpha = m3u_get_file_path_for_db(&crate::repository::get_target_storage_path(&config, "target-alpha").unwrap());
    let beta = xtream_get_file_path(&xtream_get_storage_path(&config, "target-beta").unwrap(), XtreamCluster::Live);
    std::fs::create_dir_all(alpha.parent().unwrap()).unwrap();
    std::fs::create_dir_all(beta.parent().unwrap()).unwrap();
    let mut xtream = BPlusTree::new();
    xtream.insert(
        1_u32,
        XtreamPlaylistItem::from(&PlaylistItem {
            header: PlaylistItemHeader {
                id: "7".into(),
                input_stream_id: "7".into(),
                input_name: origin.input.clone(),
                name: "News".into(),
                item_type: PlaylistItemType::Live,
                xtream_cluster: XtreamCluster::Live,
                ..Default::default()
            },
        }),
    );
    xtream.store(&beta).unwrap();
    let mut m3u = BPlusTree::new();
    m3u.insert(
        1_u32,
        M3uPlaylistItem {
            virtual_id: VirtualId::new(1),
            provider_id: "7".into(),
            name: "News".into(),
            chno: 1,
            logo: "".into(),
            logo_small: "".into(),
            group: "Mixer".into(),
            title: "News".into(),
            parent_code: "".into(),
            audio_track: "".into(),
            time_shift: "".into(),
            rec: "".into(),
            url: "http://fixture.invalid/placeholder".into(),
            epg_channel_id: None,
            input_name: origin.input,
            item_type: PlaylistItemType::Live,
            t_stream_url: "".into(),
            t_resource_url: None,
            t_catchup_source: None,
            t_catchup_mode: None,
            source_ordinal: 0,
            additional_properties: None,
            input_stream_id: origin.stream_id,
            upstream_user_agent: None,
            input_url: "".into(),
        },
    );
    m3u.store(&alpha).unwrap();
    let status = |id| {
        let request = Request::builder()
            .uri(format!("/playlist/analytics/{id}/mixer-status"))
            .header(header::AUTHORIZATION, format!("Bearer {}", fixture.reader))
            .header(header::IF_MATCH, &revision)
            .body(Body::empty())
            .unwrap();
        let response = fixture.router.clone().oneshot(request);
        async move {
            let response = response.await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("fixture.invalid"));
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        }
    };
    let first = status(1).await;
    assert_eq!(first["published_live_count"], 1);
    assert_eq!(first["channels"][0]["publication"], "published");
    assert_eq!(first["channels"][0]["published_origin"], 0);
    let second = status(2).await;
    assert_eq!(second["published_live_count"], 1);
    assert_eq!(second["channels"][0]["publication"], "no_matching_row", "007 is not 7");
    assert!(second["channels"][0]["published_origin"].is_null());

    std::fs::write(&beta, b"invalid catalogue").unwrap();
    let unavailable = status(2).await;
    assert_eq!(unavailable["channels"][0]["publication"], "unavailable");
    assert!(unavailable["published_live_count"].is_null());
    assert_eq!(state.active_provider.get_provider_connections_count(), 0);
}

#[tokio::test]
async fn unmapped_csv_endpoint_returns_200_with_headers_and_body() {
    let fixture = setup_fixture().await;
    let response = fixture.get("/playlist/analytics/1/unmapped.csv").await;
    assert_eq!(response.status(), StatusCode::OK);

    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/csv; charset=utf-8")
    );
    assert_eq!(
        response.headers().get(header::CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()),
        Some("attachment; filename=\"target-alpha-unmapped.csv\"")
    );

    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.expect("body");
    let content = String::from_utf8(bytes.to_vec()).expect("utf-8");
    assert_eq!(content, "group,name,epg_channel_id,input\nNews,BBC One,bbc.one,p1\n");
}

#[tokio::test]
async fn unmapped_csv_endpoint_returns_404_for_unknown_id_and_missing_file() {
    let fixture = setup_fixture().await;

    // Unknown target id
    let response = fixture.get("/playlist/analytics/999/unmapped.csv").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Target 2 exists but unmapped.csv does not exist
    let response = fixture.get("/playlist/analytics/2/unmapped.csv").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn analytics_routes_require_playlist_read() {
    let fixture = setup_fixture().await;
    for uri in ["/playlist/analytics", "/playlist/analytics/1/unmapped.csv"] {
        let response = fixture.call(uri, None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri} without token");

        let response = fixture.call(uri, Some(&fixture.epg_only)).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri} with EpgRead only");

        let response = fixture.call(uri, Some(&fixture.reader)).await;
        assert_eq!(response.status(), StatusCode::OK, "{uri} with PlaylistRead");
    }
}

#[test]
fn test_schedule_filtering_and_next_run_helper() {
    let offset = FixedOffset::east_opt(0).expect("utc offset");
    let now = DateTime::parse_from_rfc3339("2026-10-31T10:00:00Z").expect("valid rfc3339").with_timezone(&offset);

    let schedules = vec![
        ScheduleConfig {
            schedule: "0 0 12 * * * *".to_string(), // next: 12:00 (timestamp: 1761912000)
            task_type: ScheduleTaskType::PlaylistUpdate,
            targets: Some(vec!["target-alpha".to_string()]),
            plugin: None,
            task: None,
        },
        ScheduleConfig {
            schedule: "0 0 14 * * * *".to_string(), // next: 14:00 (timestamp: 1761919200)
            task_type: ScheduleTaskType::PlaylistUpdate,
            targets: None, // applies to all
            plugin: None,
            task: None,
        },
        ScheduleConfig {
            schedule: "0 0 11 * * * *".to_string(),   // next: 11:00
            task_type: ScheduleTaskType::GeoIpUpdate, // must be ignored
            targets: None,
            plugin: None,
            task: None,
        },
    ];

    let runs = parse_playlist_schedule_next_runs(&schedules, &now);
    assert_eq!(runs.len(), 2, "GeoIpUpdate is omitted from playlist schedule runs");

    // target-alpha matches both schedule 1 (12:00) and schedule 2 (14:00); min is 12:00
    let alpha_next = compute_target_next_scheduled(&runs, "TARGET-ALPHA");
    let expected_alpha = DateTime::parse_from_rfc3339("2026-10-31T12:00:00Z").unwrap().timestamp();
    assert_eq!(alpha_next, Some(expected_alpha));

    // target-beta matches only schedule 2 (14:00)
    let beta_next = compute_target_next_scheduled(&runs, "target-beta");
    let expected_beta = DateTime::parse_from_rfc3339("2026-10-31T14:00:00Z").unwrap().timestamp();
    assert_eq!(beta_next, Some(expected_beta));

    // Empty schedules list yields None
    assert_eq!(compute_target_next_scheduled(&[], "target-alpha"), None);
}
