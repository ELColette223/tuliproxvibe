use super::{resolve_provider_url_for_request, test_app_config, test_app_state};
use crate::model::{AppConfig, Config, ConfigInput, ConfigProvider, ConfigSource, ConfigTarget, SourcesConfig};
use arc_swap::{ArcSwap, ArcSwapOption};
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use shared::{
    foundation::Filter,
    model::{
        provider_saturation::build_group_lookup, ConfigPaths, ConfigProviderDto, PlaylistRequest,
        PlaylistUrlResolveRequest, ProcessingOrder, XtreamCluster,
    },
    utils::Internable,
};
use std::sync::Arc;
use tower::ServiceExt;

#[test]
fn resolve_provider_url_for_input_request_rewrites_provider_scheme() {
    let provider = ConfigProvider::from(&ConfigProviderDto {
        name: "demo".intern(),
        urls: vec!["http://provider.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let input = Arc::new(ConfigInput {
        id: 7,
        name: "input".intern(),
        provider_configs: Some(vec![Arc::new(provider)]),
        ..Default::default()
    });
    let source = ConfigSource { inputs: vec![Arc::clone(&input.name)], targets: vec![] };
    let app_config = test_app_config(input, source);
    let resolved = resolve_provider_url_for_request(
        &app_config.sources.load(),
        &PlaylistRequest::Input("input".to_string()),
        "provider://demo/live/user/pass/1359.ts",
    );

    assert_eq!(resolved, "http://provider.example/live/user/pass/1359.ts");
}

#[tokio::test]
async fn resolve_provider_url_for_target_rejects_reused_id_with_stale_scope() {
    let provider = ConfigProvider::from(&ConfigProviderDto {
        name: "demo".intern(),
        urls: vec!["http://provider.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let input = Arc::new(ConfigInput {
        id: 7,
        name: "input".intern(),
        provider_configs: Some(vec![Arc::new(provider)]),
        ..Default::default()
    });
    let target = Arc::new(ConfigTarget {
        managed_channels: Vec::new(),
        id: 11,
        enabled: true,
        name: "target".to_string(),
        options: None,
        sort: None,
        filter: Filter::default().into(),
        output: vec![],
        rename: None,
        mapping_ids: None,
        mapping: Arc::default(),
        favourites: None,
        processing_order: ProcessingOrder::default(),
        execution_plan: tuliprox_core::model::TargetExecutionPlan::default(),
        watch: None,
        use_memory_cache: false,
        curation: None,
    });
    let source = ConfigSource { inputs: vec![Arc::clone(&input.name)], targets: vec![target] };
    let app_config = test_app_config(input, source);
    let original = app_config.sources.load_full();
    let scope = original.playlist_update_scope().revision();
    let app_state = test_app_state(Arc::new(app_config));
    let router = super::super::v1_api_playlist_register_protected(Router::new()).with_state(Arc::clone(&app_state));
    let request = |scope: &str| {
        let body = serde_json::to_vec(&PlaylistUrlResolveRequest::Provider {
            playlist_request: PlaylistRequest::Target(11),
            url: "provider://demo/stream.ts".into(),
        })
        .unwrap();
        Request::post("/playlist/resolve_url")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, scope)
            .body(Body::from(body))
            .unwrap()
    };

    let response = router.clone().oneshot(request(&scope)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(axum::body::to_bytes(response.into_body(), 1024).await.unwrap(), "http://provider.example/stream.ts");

    let mut replacement = original.as_ref().clone();
    Arc::make_mut(&mut replacement.sources[0].targets[0]).name = "replacement".into();
    Arc::make_mut(&mut replacement.inputs[0]).provider_configs =
        Some(vec![Arc::new(ConfigProvider::from(&ConfigProviderDto {
            name: "demo".intern(),
            urls: vec!["http://other.example".intern()],
            provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
            dns: None,
        }))]);
    let current_scope = replacement.playlist_update_scope().revision();
    app_state.app_config.sources.store(Arc::new(replacement));

    let stale = router.clone().oneshot(request(&scope)).await.unwrap();
    assert_eq!(stale.status(), StatusCode::PRECONDITION_FAILED);
    assert!(axum::body::to_bytes(stale.into_body(), 1024).await.unwrap().is_empty());

    let current = router.oneshot(request(&current_scope)).await.unwrap();
    assert_eq!(current.status(), StatusCode::OK);
    assert_eq!(axum::body::to_bytes(current.into_body(), 1024).await.unwrap(), "http://other.example/stream.ts");
}

#[test]
fn resolve_provider_url_passthrough_for_unresolved_provider_input_request() {
    let provider = ConfigProvider::from(&ConfigProviderDto {
        name: "demo".intern(),
        urls: vec!["http://provider.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let input = Arc::new(ConfigInput {
        id: 7,
        name: "input".intern(),
        provider_configs: Some(vec![Arc::new(provider)]),
        ..Default::default()
    });
    let source = ConfigSource { inputs: vec![Arc::clone(&input.name)], targets: vec![] };
    let app_config = test_app_config(input, source);
    let original = "provider://unknown/live/user/pass/1359.ts";
    let resolved = resolve_provider_url_for_request(
        &app_config.sources.load(),
        &PlaylistRequest::Input("input".to_string()),
        original,
    );

    assert_eq!(resolved, original);
}

#[test]
fn resolve_provider_url_passthrough_for_unresolved_provider_target_request() {
    let provider = ConfigProvider::from(&ConfigProviderDto {
        name: "demo".intern(),
        urls: vec!["http://provider.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let input = Arc::new(ConfigInput {
        id: 7,
        name: "input".intern(),
        provider_configs: Some(vec![Arc::new(provider)]),
        ..Default::default()
    });
    let target = Arc::new(ConfigTarget {
        managed_channels: Vec::new(),
        id: 11,
        enabled: true,
        name: "target".to_string(),
        options: None,
        sort: None,
        filter: Filter::default().into(),
        output: vec![],
        rename: None,
        mapping_ids: None,
        mapping: Arc::default(),
        favourites: None,
        processing_order: ProcessingOrder::default(),
        execution_plan: tuliprox_core::model::TargetExecutionPlan::default(),
        watch: None,
        use_memory_cache: false,
        curation: None,
    });
    let source = ConfigSource { inputs: vec![Arc::clone(&input.name)], targets: vec![target] };
    let app_config = test_app_config(input, source);
    let original = "provider://unknown/live/user/pass/1359.ts";
    let resolved = resolve_provider_url_for_request(&app_config.sources.load(), &PlaylistRequest::Target(11), original);

    assert_eq!(resolved, original);
}

#[test]
fn resolve_provider_url_passthrough_for_ambiguous_target_request() {
    let provider_a = ConfigProvider::from(&ConfigProviderDto {
        name: "shared".intern(),
        urls: vec!["http://provider-a.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let provider_b = ConfigProvider::from(&ConfigProviderDto {
        name: "shared".intern(),
        urls: vec!["http://provider-b.example".intern()],
        provider_url_selection_policy: shared::model::ProviderUrlSelectionPolicy::default(),
        dns: None,
    });
    let input_a = Arc::new(ConfigInput {
        id: 7,
        name: "input-a".intern(),
        provider_configs: Some(vec![Arc::new(provider_a)]),
        ..Default::default()
    });
    let input_b = Arc::new(ConfigInput {
        id: 8,
        name: "input-b".intern(),
        provider_configs: Some(vec![Arc::new(provider_b)]),
        ..Default::default()
    });
    let target = Arc::new(ConfigTarget {
        managed_channels: Vec::new(),
        curation: None,
        id: 11,
        enabled: true,
        name: "target".to_string(),
        options: None,
        sort: None,
        filter: Filter::default().into(),
        output: vec![],
        rename: None,
        mapping_ids: None,
        mapping: Arc::default(),
        favourites: None,
        processing_order: ProcessingOrder::default(),
        execution_plan: tuliprox_core::model::TargetExecutionPlan::default(),
        watch: None,
        use_memory_cache: false,
    });
    let source =
        ConfigSource { inputs: vec![Arc::clone(&input_a.name), Arc::clone(&input_b.name)], targets: vec![target] };
    let inputs = vec![input_a, input_b];
    let sources = SourcesConfig {
        batch_files: vec![],
        provider: vec![],
        group_lookup: build_group_lookup(&inputs),
        inputs,
        sources: vec![source],
        mixers: vec![],
        target_mixers: std::collections::HashMap::new(),
        target_mixes: std::collections::HashMap::new(),
        templates: None,
    };

    let app_config = AppConfig {
        config: Arc::new(ArcSwap::from_pointee(Config::default())),
        sources: Arc::new(ArcSwap::from_pointee(sources)),
        hdhomerun: Arc::new(ArcSwapOption::empty()),
        plugins: Arc::default(),
        api_proxy: Arc::new(ArcSwapOption::empty()),
        file_locks: Arc::new(crate::utils::FileLockManager::default()),
        paths: Arc::new(ArcSwap::from_pointee(ConfigPaths {
            home_path: String::new(),
            config_path: String::new(),
            storage_path: String::new(),
            config_file_path: String::new(),
            sources_file_path: String::new(),
            mapping_file_path: None,
            mapping_files_used: None,
            template_file_path: None,
            template_files_used: None,
            failover_file_path: None,
            api_proxy_file_path: String::new(),
            custom_stream_response_path: None,
        })),
        custom_stream_response: Arc::new(ArcSwapOption::empty()),
        access_token_secret: [0; 32],
        encrypt_secret: [0; 16],
        media_tools: Arc::new(crate::model::MediaToolCapabilities::default()),
        failover: Arc::default(),
    };

    let original = "provider://shared/live/user/pass/1359.ts";
    let resolved = resolve_provider_url_for_request(&app_config.sources.load(), &PlaylistRequest::Target(11), original);

    assert_eq!(resolved, original);
}

#[test]
fn build_playlist_webplayer_url_uses_cluster_stream_type() {
    let live =
        super::super::build_playlist_webplayer_url("http://player.example", "token123", 1, 42, XtreamCluster::Live);
    let movie =
        super::super::build_playlist_webplayer_url("http://player.example", "token123", 1, 42, XtreamCluster::Video);
    let series =
        super::super::build_playlist_webplayer_url("http://player.example", "token123", 1, 42, XtreamCluster::Series);

    assert_eq!(live, "http://player.example/api/v1/playlist/webplayer/token123/1/live/42");
    assert_eq!(movie, "http://player.example/api/v1/playlist/webplayer/token123/1/movie/42");
    assert_eq!(series, "http://player.example/api/v1/playlist/webplayer/token123/1/series/42");
}
