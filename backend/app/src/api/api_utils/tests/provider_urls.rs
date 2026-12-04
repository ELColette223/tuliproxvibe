use super::{
    create_test_app_config, create_test_app_state_for_config, create_test_dual_provider_app_config,
    create_test_dual_provider_app_state, create_test_dual_provider_app_state_with_type, create_test_fingerprint,
    create_test_live_channel, create_test_local_channel, create_test_provider_app_config,
    force_provider_stream_response, get_stream_alternative_url, resolve_redirect_location, resolve_streaming_strategy,
    resolve_xtream_vod_provider_url, select_provider_stream_url, spawn_range_aware_test_origin,
    stream_url_matches_provider, ForceStreamRequestContext, StreamingAcquireOptions,
};
use crate::{
    api::model::{
        ProviderConfig as RuntimeProviderConfig, ProviderConfigConnection, ProviderStreamCustomReason,
        ProviderStreamState, UserSession,
    },
    model::{ConfigInput, ConfigProvider, ProxyUserCredentials, SourcesConfig},
};
use arc_swap::ArcSwap;
use axum::{
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use http_body_util::BodyExt;
use shared::{
    model::{
        ConfigProviderDto, InputType, PlaylistItemType, ProviderUrlSelectionPolicy, UserConnectionPermission,
        VirtualId, XtreamCluster,
    },
    utils::Internable,
};
use std::{collections::HashMap, net::SocketAddr, sync::Arc};

pub(in crate::api::api_utils::tests) fn test_runtime_provider(
    url: &str,
    username: &str,
    password: &str,
) -> Arc<RuntimeProviderConfig> {
    test_runtime_provider_with_type(url, username, password, InputType::Xtream)
}

pub(in crate::api::api_utils::tests) fn test_runtime_provider_with_type(
    url: &str,
    username: &str,
    password: &str,
    input_type: InputType,
) -> Arc<RuntimeProviderConfig> {
    let url = url.to_string();
    let input = ConfigInput {
        name: "provider".intern(),
        url,
        username: Some(username.to_string()),
        password: Some(password.to_string()),
        input_type,
        ..ConfigInput::default()
    };
    Arc::new(RuntimeProviderConfig::new(
        &input,
        Arc::new(std::sync::RwLock::new(ProviderConfigConnection::default())),
        Arc::new(|_, _| {}),
    ))
}

#[test]
fn resolve_redirect_location_resolves_provider_scheme_urls() {
    let provider = ConfigProvider::from(&ConfigProviderDto {
        name: "develop".intern(),
        urls: vec!["https://provider.example".intern()],
        provider_url_selection_policy: ProviderUrlSelectionPolicy::ResumeLastWorking,
        dns: None,
    });
    let input = ConfigInput {
        name: "provider".intern(),
        provider_configs: Some(vec![Arc::new(provider)]),
        ..ConfigInput::default()
    };

    let resolved =
        resolve_redirect_location(Some(&input), "provider://develop/live/provider-user/provider-pass/33486.m3u8")
            .expect("provider url should resolve");

    assert_eq!(resolved, "https://provider.example/live/provider-user/provider-pass/33486.m3u8");
}

#[test]
fn stream_alternative_url_keeps_unmatched_urls_unchanged() {
    let input = ConfigInput {
        name: "source".intern(),
        url: "http://source.example".to_string(),
        username: Some("source-user".to_string()),
        password: Some("source-pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let alias = test_runtime_provider("http://alias.example", "alias-user", "alias-pass");
    let stream_url = "http://other.example/live/source-user/source-pass/123.ts";

    let rewritten = get_stream_alternative_url(stream_url, &input, &alias);

    assert_eq!(rewritten, None);
}

#[test]
fn stream_alternative_url_rewrites_only_query_auth_fields() {
    let input = ConfigInput {
        name: "source".intern(),
        url: "http://source.example".to_string(),
        username: Some("source-user".to_string()),
        password: Some("source-pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let alias = test_runtime_provider("http://alias.example", "alias-user", "alias-pass");
    let stream_url = "http://source.example/player?token=source-user&username=source-user&password=source-pass";

    let rewritten = get_stream_alternative_url(stream_url, &input, &alias);

    assert_eq!(
        rewritten,
        Some("http://alias.example/player?token=source-user&username=alias-user&password=alias-pass".to_string())
    );
}

#[test]
fn stream_url_matches_provider_requires_base_url_and_account_identity() {
    let provider = test_runtime_provider("http://same.example", "selected-user", "selected-pass");

    assert!(stream_url_matches_provider("http://same.example/live/selected-user/selected-pass/123.ts", &provider));
    assert!(stream_url_matches_provider(
        "http://same.example/timeshift/selected-user/selected-pass/30/2026-06-15:20-00/123.ts",
        &provider
    ));
    assert!(stream_url_matches_provider(
        "http://same.example/future-route/selected-user/selected-pass/opaque/123.ts",
        &provider
    ));
    assert!(!stream_url_matches_provider("http://same.example/live/other-user/other-pass/123.ts", &provider));
    assert!(!stream_url_matches_provider(
        "http://same.example/timeshift/other-user/other-pass/30/2026-06-15:20-00/123.ts",
        &provider
    ));
    assert!(!stream_url_matches_provider(
        "http://same.example/future-route/other-user/other-pass/opaque/123.ts",
        &provider
    ));
}

#[test]
fn stream_url_matches_provider_matches_media_server_native_url_by_base_url() {
    for input_type in [InputType::Jellyfin, InputType::Emby] {
        let provider = test_runtime_provider_with_type("http://media.example:8096/", "user", "pass", input_type);

        assert!(
            stream_url_matches_provider("http://media.example:8096/Videos/1/stream?static=true", &provider),
            "{input_type:?}"
        );
        assert!(!stream_url_matches_provider("http://other.example:8096/Videos/1/stream", &provider), "{input_type:?}");
        assert!(
            !stream_url_matches_provider("http://media.example:80960/Videos/1/stream", &provider),
            "{input_type:?}"
        );
    }
}

#[test]
fn stream_url_matches_provider_rejects_external_cdn_url_with_wrong_account_signature() {
    let provider = test_runtime_provider("http://provider.example", "selected-user", "selected-pass");

    assert!(!stream_url_matches_provider("http://cdn.example/live/other-user/other-pass/123.ts", &provider));
    assert!(!stream_url_matches_provider(
        "http://cdn.example/segment.ts?username=other-user&password=other-pass",
        &provider
    ));
}

#[test]
fn stream_url_matches_provider_rejects_open_external_cdn_url_without_account_signature_for_xtream() {
    let provider = test_runtime_provider("http://provider.example", "selected-user", "selected-pass");

    assert!(!stream_url_matches_provider("http://cdn.example/open/playlist.m3u8", &provider));
    assert!(!stream_url_matches_provider("http://cdn.example/open/segment.ts?key=signedopaque", &provider));
}

#[test]
fn stream_url_matches_provider_rejects_external_cdn_url_for_xtream_even_with_valid_account_signature() {
    let provider = test_runtime_provider("http://provider.example", "selected-user", "selected-pass");

    assert!(!stream_url_matches_provider("http://cdn.example/live/selected-user/selected-pass/123.ts", &provider));
    assert!(!stream_url_matches_provider(
        "http://cdn.example/segment.ts?username=selected-user&password=selected-pass",
        &provider
    ));
}

#[test]
fn get_stream_alternative_url_rewrites_timeshift_path_credentials_for_alias_account() {
    let input = ConfigInput {
        name: "source".intern(),
        url: "http://provider.example".to_string(),
        username: Some("source-user".to_string()),
        password: Some("source-pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let alias = test_runtime_provider("http://alias.example", "alias-user", "alias-pass");
    let stream_url = "http://provider.example/timeshift/source-user/source-pass/30/2026-06-15:20-00/123.ts";

    let rewritten = get_stream_alternative_url(stream_url, &input, &alias);
    assert_eq!(
        rewritten,
        Some("http://alias.example/timeshift/alias-user/alias-pass/30/2026-06-15:20-00/123.ts".to_string())
    );
}

#[test]
fn get_stream_alternative_url_rewrites_future_route_path_credentials_for_alias_account() {
    let input = ConfigInput {
        name: "source".intern(),
        url: "http://provider.example".to_string(),
        username: Some("source-user".to_string()),
        password: Some("source-pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let alias = test_runtime_provider("http://alias.example", "alias-user", "alias-pass");
    let stream_url = "http://provider.example/future-route/source-user/source-pass/opaque/123.ts";

    let rewritten = get_stream_alternative_url(stream_url, &input, &alias);
    assert_eq!(rewritten, Some("http://alias.example/future-route/alias-user/alias-pass/opaque/123.ts".to_string()));
}

#[test]
fn get_stream_alternative_url_does_not_passthrough_arbitrary_open_external_url_for_xtream() {
    let input = ConfigInput {
        name: "source".intern(),
        url: "http://provider.example".to_string(),
        username: Some("source-user".to_string()),
        password: Some("source-pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let alias = test_runtime_provider("http://alias.example", "alias-user", "alias-pass");
    let stream_url = "http://cdn.example/open/playlist.m3u8";

    assert_eq!(get_stream_alternative_url(stream_url, &input, &alias), None);
}

#[test]
fn xtream_vod_provider_url_requires_stored_input_identity() -> Result<(), Box<dyn std::error::Error>> {
    let config = create_test_dual_provider_app_config();
    let input = config.sources.load().inputs.first().cloned().ok_or("missing input")?;
    let provider = RuntimeProviderConfig::new(
        &input,
        Arc::new(std::sync::RwLock::new(ProviderConfigConnection::default())),
        Arc::new(|_, _| {}),
    );
    let stream_url = "http://cdn.example/r2/movie.mp4";
    let mut channel = create_test_live_channel(stream_url);
    channel.item_type = PlaylistItemType::Video;
    channel.cluster = XtreamCluster::Video;
    channel.provider_id = 100;
    assert_eq!(resolve_xtream_vod_provider_url(stream_url, &input, &provider, &channel), Some(stream_url.to_string()));
    assert_eq!(
        resolve_xtream_vod_provider_url("http://unrelated.example/movie.mp4", &input, &provider, &channel),
        None
    );
    channel.input_name = "other-input".intern();
    assert_eq!(resolve_xtream_vod_provider_url(stream_url, &input, &provider, &channel), None);
    channel.input_name = Arc::clone(&input.name);
    channel.item_type = PlaylistItemType::Live;
    assert_eq!(resolve_xtream_vod_provider_url(stream_url, &input, &provider, &channel), None);
    channel.item_type = PlaylistItemType::Video;
    channel.provider_id = 0;
    assert_eq!(resolve_xtream_vod_provider_url(stream_url, &input, &provider, &channel), None);
    channel.provider_id = 100;
    channel.url = "file:///internal/movie.mp4".intern();
    assert_eq!(resolve_xtream_vod_provider_url(&channel.url, &input, &provider, &channel), None);
    let unrelated = test_runtime_provider("http://unrelated.example", "other-user", "other-pass");
    channel.url = stream_url.intern();
    assert_eq!(resolve_xtream_vod_provider_url(stream_url, &input, &unrelated, &channel), None);
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn overlapping_vod_range_requests_return_correct_account_bytes() {
    const VOD_BODY: &[u8] = b"0123456789abcdefghij";

    let (origin_addr, origin_task) = spawn_range_aware_test_origin(VOD_BODY, 2).await;

    let input = Arc::new(ConfigInput {
        id: 1,
        name: "provider_1".intern(),
        input_type: InputType::Xtream,
        headers: HashMap::default(),
        url: format!("http://{origin_addr}"),
        enabled: true,
        priority: 0,
        max_connections: 2,
        ..ConfigInput::default()
    });
    let mut config = create_test_provider_app_config();
    config.sources =
        Arc::new(ArcSwap::from_pointee(SourcesConfig { inputs: vec![Arc::clone(&input)], ..SourcesConfig::default() }));
    let app_state = create_test_app_state_for_config(Arc::new(config));

    let client_addr = SocketAddr::from(([127, 0, 0, 1], 55_500));
    let fingerprint = create_test_fingerprint(client_addr);
    let mut user = ProxyUserCredentials::default();
    user.username = "viewer".to_string();

    let make_session = |token: &str| UserSession {
        token: token.to_string(),
        transition_version: 1,
        virtual_id: 42,
        provider: Arc::clone(&input.name),
        stream_url: format!("http://{origin_addr}/movie/1.ts").intern(),
        provider_session_headers: HashMap::new(),
        provider_session_headers_host: None,
        media_started: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        user_agent_stream_index: None,
        addr: client_addr,
        socket_bound: false,
        active_addrs: vec![client_addr],
        ts: 1,
        started_at: 1,
        permission: UserConnectionPermission::Allowed,
        connection_kind: Some(crate::api::model::ConnectionKind::Normal),
        lifecycle: crate::api::model::PlaybackLifecycle::Active,
        ..Default::default()
    };

    let make_channel = || {
        let mut channel = create_test_local_channel(&format!("http://{origin_addr}/movie/1.ts"));
        channel.provider_id = 1;
        channel.input_name = Arc::clone(&input.name);
        channel.item_type = PlaylistItemType::Video;
        channel.cluster = XtreamCluster::Video;
        channel.url = format!("http://{origin_addr}/movie/1.ts").intern();
        channel
    };

    let build_request = |range: &'static str| {
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static(range));
        let session = make_session(match range {
            "bytes=0-9" => "vod-range-1",
            _ => "vod-range-2",
        });
        (headers, session)
    };

    let (first_headers, first_session) = build_request("bytes=0-9");
    let first = force_provider_stream_response(
        &fingerprint,
        &app_state,
        &first_session,
        make_channel(),
        ForceStreamRequestContext {
            req_headers: &first_headers,
            input: &input,
            user: &user,
            session_reservation_ttl_secs: 0,
            content_representation: crate::api::model::ProviderContentRepresentationMode::Identity,
        },
        None,
    )
    .await
    .into_response();
    assert_eq!(first.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(first.headers().get(header::CONTENT_RANGE).and_then(|value| value.to_str().ok()), Some("bytes 0-9/20"));
    let first_body = first.into_body().collect().await.expect("first range body").to_bytes();
    assert_eq!(first_body.as_ref(), &VOD_BODY[0..10]);

    let (second_headers, second_session) = build_request("bytes=5-14");
    let second = force_provider_stream_response(
        &fingerprint,
        &app_state,
        &second_session,
        make_channel(),
        ForceStreamRequestContext {
            req_headers: &second_headers,
            input: &input,
            user: &user,
            session_reservation_ttl_secs: 0,
            content_representation: crate::api::model::ProviderContentRepresentationMode::Identity,
        },
        None,
    )
    .await
    .into_response();
    assert_eq!(second.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        second.headers().get(header::CONTENT_RANGE).and_then(|value| value.to_str().ok()),
        Some("bytes 5-14/20")
    );
    let second_body = second.into_body().collect().await.expect("second range body").to_bytes();
    assert_eq!(second_body.as_ref(), &VOD_BODY[5..15]);

    let requests = origin_task.await.expect("origin task completes");
    assert_eq!(requests.len(), 2, "both range requests must reach the same provider account");
    assert!(requests[0].contains("range: bytes=0-9"));
    assert!(requests[1].contains("range: bytes=5-14"));
}

#[tokio::test]
async fn resolve_streaming_strategy_rewrites_url_on_fallback_even_when_accept_requested_stream_url_is_true() {
    let app_state = create_test_dual_provider_app_state();
    let input_name = "provider_1".intern();
    let input =
        app_state.app_config.sources.load().get_input_by_name(&input_name).cloned().unwrap_or_else(|| unreachable!());
    let pinned_provider = "provider_1".intern();
    let busy_addr: SocketAddr = "127.0.0.1:55304".parse().unwrap_or_else(|_| unreachable!());
    let fallback_addr: SocketAddr = "127.0.0.1:55305".parse().unwrap_or_else(|_| unreachable!());
    let stream_url = "http://provider-1.example/movie/user1/pass1/1.mkv";

    let busy = app_state.active_provider.acquire_exact_connection_with_grace(
        &pinned_provider,
        &busy_addr,
        false,
        0,
        crate::api::model::ConnectionKind::Normal,
    );
    assert!(busy.is_some(), "setup should occupy the pinned provider");

    let fallback = resolve_streaming_strategy(
        &app_state,
        stream_url,
        &create_test_fingerprint(fallback_addr),
        &input,
        StreamingAcquireOptions {
            force_provider: Some(&pinned_provider),
            allow_forced_provider_fallback: true,
            allow_provider_grace: false,
            user_priority: 0,
            connection_kind: crate::api::model::ConnectionKind::Normal,
            session_owner: Some("vod-session"),
            playback_kind: crate::model::PlaybackKind::Vod,
            accept_requested_stream_url: true,
            capacity_wait_timeout: None,
        },
        None,
    )
    .await;

    let (ProviderStreamState::Available(Some(fallback_provider), url)
    | ProviderStreamState::GracePeriod(Some(fallback_provider), url)) = fallback.provider_stream_state
    else {
        panic!("fallback-enabled request should allocate fallback provider")
    };
    assert_eq!(fallback_provider.as_ref(), "provider_2");
    assert_eq!(url.as_ref(), "http://provider-2.example/movie/user2/pass2/1.mkv");

    app_state.active_provider.release_connection(&busy_addr);
    app_state.active_provider.release_connection(&fallback_addr);
}

/// Occupies `provider_1` and resolves `stream_url` with a pinned, fallback-enabled request, so the strategy
/// has to settle on the `provider_2` alias. `busy_addr`/`fallback_addr` are released before returning.
async fn resolve_pinned_fallback_strategy(
    input_type: InputType,
    stream_url: &str,
    busy_addr: SocketAddr,
    fallback_addr: SocketAddr,
) -> ProviderStreamState {
    let app_state = create_test_dual_provider_app_state_with_type(input_type);
    let input_name = "provider_1".intern();
    let input =
        app_state.app_config.sources.load().get_input_by_name(&input_name).cloned().unwrap_or_else(|| unreachable!());
    let pinned_provider = "provider_1".intern();

    let busy = app_state.active_provider.acquire_exact_connection_with_grace(
        &pinned_provider,
        &busy_addr,
        false,
        0,
        crate::api::model::ConnectionKind::Normal,
    );
    assert!(busy.is_some(), "setup should occupy the pinned provider");

    let strategy = resolve_streaming_strategy(
        &app_state,
        stream_url,
        &create_test_fingerprint(fallback_addr),
        &input,
        StreamingAcquireOptions {
            force_provider: Some(&pinned_provider),
            allow_forced_provider_fallback: true,
            allow_provider_grace: false,
            user_priority: 0,
            connection_kind: crate::api::model::ConnectionKind::Normal,
            session_owner: Some("vod-session"),
            playback_kind: crate::model::PlaybackKind::Vod,
            accept_requested_stream_url: false,
            capacity_wait_timeout: None,
        },
        None,
    )
    .await;

    app_state.active_provider.release_connection(&busy_addr);
    app_state.active_provider.release_connection(&fallback_addr);
    strategy.provider_stream_state
}

#[tokio::test]
async fn resolve_streaming_strategy_keeps_media_server_stream_ref_on_fallback_for_media_server_input() {
    let stream_url = "media-server://jellyfin/server-1/item-1?media_source_id=source-1";
    let state = resolve_pinned_fallback_strategy(
        InputType::Jellyfin,
        stream_url,
        "127.0.0.1:55306".parse().unwrap_or_else(|_| unreachable!()),
        "127.0.0.1:55307".parse().unwrap_or_else(|_| unreachable!()),
    )
    .await;

    let (ProviderStreamState::Available(Some(provider), url) | ProviderStreamState::GracePeriod(Some(provider), url)) =
        state
    else {
        panic!("media-server stream ref must pass through on the fallback provider")
    };
    assert_eq!(provider.as_ref(), "provider_2");
    assert_eq!(url.as_ref(), stream_url);
}

#[tokio::test]
async fn resolve_streaming_strategy_does_not_pass_native_media_server_url_of_other_account_through() {
    let state = resolve_pinned_fallback_strategy(
        InputType::Jellyfin,
        "http://provider-1.example/movie/user1/pass1/1.mkv",
        "127.0.0.1:55312".parse().unwrap_or_else(|_| unreachable!()),
        "127.0.0.1:55313".parse().unwrap_or_else(|_| unreachable!()),
    )
    .await;

    assert!(
        matches!(state, ProviderStreamState::Custom { reason: ProviderStreamCustomReason::UnmappedProviderUrl, .. }),
        "native URL of the busy account must not be accepted as-is on the fallback account"
    );
}

#[tokio::test]
async fn resolve_streaming_strategy_rejects_media_server_stream_ref_for_xtream_input() {
    let state = resolve_pinned_fallback_strategy(
        InputType::Xtream,
        "media-server://jellyfin/server-1/item-1?media_source_id=source-1",
        "127.0.0.1:55310".parse().unwrap_or_else(|_| unreachable!()),
        "127.0.0.1:55311".parse().unwrap_or_else(|_| unreachable!()),
    )
    .await;

    assert!(matches!(state, ProviderStreamState::Custom { .. }), "xtream input must not accept media-server refs");
}

#[tokio::test]
async fn get_query_path_strips_extension_for_live_with_flag() {
    use crate::model::ConfigInputFlags;
    use shared::model::{InputType, PlaylistItemType, XtreamCluster, XtreamPlaylistItem};

    let mut input = ConfigInput {
        id: 1,
        name: "provider_with_flag".intern(),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let mut options = crate::model::ConfigInputOptions::defaults().clone();
    options.flags.set(ConfigInputFlags::XtreamLiveStreamWithoutExtension);
    input.options = Some(options);

    let sources = SourcesConfig { inputs: vec![Arc::new(input)], ..SourcesConfig::default() };
    let mut app_cfg_raw = create_test_app_config();
    app_cfg_raw.sources = Arc::new(ArcSwap::from_pointee(sources));
    let app_state = create_test_app_state_for_config(Arc::new(app_cfg_raw));

    let pli = XtreamPlaylistItem {
        virtual_id: VirtualId::new(100),
        provider_id: 1,
        name: "test".intern(),
        logo: "".intern(),
        logo_small: "".intern(),
        group: "".intern(),
        title: "".intern(),
        parent_code: "".intern(),
        rec: "".intern(),
        url: "http://example.com/123".intern(),
        epg_channel_id: None,
        xtream_cluster: XtreamCluster::Live,
        additional_properties: None,
        item_type: PlaylistItemType::Live,
        category_id: 0,
        input_name: "provider_with_flag".intern(),
        channel_no: 0,
        source_ordinal: 0,
        input_stream_id: "1".intern(),
        upstream_user_agent: None,
        input_url: "".intern(),
    };

    let hls_ext = shared::defaults::HLS_EXT.to_string();
    let (query_path, extension) =
        crate::api::endpoints::xtream_api::get_query_path("", Some(&hls_ext), &pli, &app_state);

    assert_eq!(extension, "");
    assert_eq!(query_path, "1");

    let dash_ext = shared::defaults::DASH_EXT.to_string();
    let (query_path, extension) =
        crate::api::endpoints::xtream_api::get_query_path("", Some(&dash_ext), &pli, &app_state);

    assert_eq!(extension, "");
    assert_eq!(query_path, "1");
}

#[tokio::test]
async fn select_provider_stream_url_accepts_media_server_stream_ref_for_media_server_input() {
    let app_config = Arc::new(create_test_app_config());
    for input_type in [InputType::Jellyfin, InputType::Emby] {
        let input = ConfigInput {
            name: "media".intern(),
            url: "http://media.example:8096".to_string(),
            input_type,
            ..ConfigInput::default()
        };
        let provider = test_runtime_provider_with_type("http://media.example:8096", "user", "pass", input_type);
        let stream_url = "media-server://jellyfin/server-1/item-1?media_source_id=source-1";

        let selected = select_provider_stream_url(stream_url, &input, &provider, false, &app_config).await;

        assert_eq!(selected, Some((provider.name.clone(), stream_url.to_string())), "{input_type:?}");
    }
}

#[tokio::test]
async fn select_provider_stream_url_keeps_native_media_server_url_of_selected_provider() {
    let app_config = Arc::new(create_test_app_config());
    let input = ConfigInput {
        name: "media".intern(),
        url: "http://media.example:8096".to_string(),
        input_type: InputType::Jellyfin,
        ..ConfigInput::default()
    };
    let provider = test_runtime_provider_with_type("http://media.example:8096", "user", "pass", InputType::Jellyfin);
    let stream_url = "http://media.example:8096/Videos/1/stream?static=true";

    let selected = select_provider_stream_url(stream_url, &input, &provider, false, &app_config).await;

    assert_eq!(selected, Some((provider.name.clone(), stream_url.to_string())));
}

#[tokio::test]
async fn select_provider_stream_url_rejects_media_server_stream_ref_for_other_input_types() {
    let app_config = Arc::new(create_test_app_config());
    let input = ConfigInput {
        name: "xt".intern(),
        url: "http://provider.example".to_string(),
        username: Some("user".to_string()),
        password: Some("pass".to_string()),
        input_type: InputType::Xtream,
        ..ConfigInput::default()
    };
    let provider = test_runtime_provider("http://provider.example", "user", "pass");

    let selected = select_provider_stream_url(
        "media-server://jellyfin/server-1/item-1?media_source_id=source-1",
        &input,
        &provider,
        false,
        &app_config,
    )
    .await;

    assert_eq!(selected, None);
}
