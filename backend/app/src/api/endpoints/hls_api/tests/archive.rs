use super::{
    access_lease_id_from_variant_uri, cache_test_m3u_hls_item, configure_default_test_server, enable_hls_cache,
    m3u_archive_epg_reference_ts, m3u_catchup_epg_reference_from_session_token, proxy_session_id_from_variant_uri,
    resolve_leaked_hls_relative_origin, single_variant_master_playlist, store_test_sources_with_target, test_app_state,
    test_fingerprint, test_hls_access_context, test_hls_entry_stream_context, test_hls_input, test_hls_share_target,
    test_m3u_hls_item, test_m3u_hls_share_target,
};
use crate::{
    api::model::{
        build_proxy_session_id, ConnectionKind, HlsAccessLeaseId, HlsOriginSource, HlsOriginSourceKind, ProxySessionId,
    },
    model::{ConfigInput, ProxyUserCredentials},
};
use axum::{
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use shared::model::{InputType, PlaylistItemType, UserConnectionPermission, XtreamCluster};
use std::sync::Arc;

#[test]
fn archive_epg_reference_supports_query_and_path_formats() {
    assert_eq!(
        m3u_archive_epg_reference_ts("http://provider/live/42.m3u8?utc=1700000000&lutc=1700003600"),
        Some(1_700_000_000)
    );
    assert_eq!(
        m3u_archive_epg_reference_ts("http://provider/live/archive-1700003600-1700007200.m3u8"),
        Some(1_700_003_600)
    );
    assert_eq!(m3u_archive_epg_reference_ts("http://provider/live/timeshift_abs-1700007200.ts"), Some(1_700_007_200));
    assert_eq!(
        m3u_archive_epg_reference_ts("http://provider/live/42.m3u8?start=1700000000&end=1700003600"),
        Some(1_700_000_000)
    );
}

#[test]
fn archive_epg_reference_rejects_plain_start_queries() {
    assert_eq!(m3u_archive_epg_reference_ts("http://provider/live/42.m3u8?start=1700000000"), None);
}

#[test]
fn date_tree_path_recovers_bittv_archive_epg_reference() {
    assert_eq!(super::super::epg_reference_ts_from_date_tree_path("2026/07/24/14/13/38-06800.ts"), Some(1_784_902_418));
    assert_eq!(
        super::super::epg_reference_ts_from_date_tree_path("dvr-2026/07/24/14/13/38-06800.ts"),
        super::super::epg_reference_ts_from_date_tree_path("2026/07/24/14/13/38-06800.ts")
    );
    assert!(super::super::looks_like_archive_media_path("2026/07/24/14/13/38-06800.ts"));
}

#[test]
fn archive_media_path_does_not_accept_plain_202_prefixed_segments() {
    assert!(!super::super::looks_like_archive_media_path("2026.ts"));
    assert!(!super::super::looks_like_archive_media_path("202_media.ts"));
}

#[test]
fn session_token_recovers_archive_epg_reference_when_media_url_lost_markers() {
    assert_eq!(
        m3u_catchup_epg_reference_from_session_token("m3u-catchup|user|42|archive|1717200000|3600"),
        Some(1_717_200_000)
    );
    assert_eq!(m3u_catchup_epg_reference_from_session_token("m3u-catchup|user|42|live"), None);
}

#[test]
fn append_catchup_session_hint_keeps_m3u_catchup_token_without_shared_hls_cache() {
    let fingerprint = test_fingerprint();
    let hint = "m3u-catchup|fp|alice|42|deadbeef";
    let token = super::super::hls_entry_user_session_token(&fingerprint, "alice", 42, Some(hint), Some(1_717_200_000));
    assert_eq!(token, hint);
    assert!(super::super::is_m3u_catchup_session_token(&token));

    let from_archive = super::super::hls_entry_user_session_token(&fingerprint, "alice", 42, None, Some(1_717_200_000));
    assert!(from_archive.contains("|archive|1717200000|0"));
    assert!(super::super::is_m3u_catchup_session_token(&from_archive));
    assert!(super::super::is_m3u_catchup_session_token("m3u-catchup|fp|alice|42|timeshift_abs|1717200000|0"));
}

#[test]
fn leaked_dvr_relative_joins_against_media_playlist_and_dvr_session_root() {
    assert_eq!(
        resolve_leaked_hls_relative_origin(
            "http://cdn.example/big/aa_1/media.m3u8",
            "dvr-2026/07/26/15/30/59-06000.ts",
            Some("token=abc"),
        ),
        Some("http://cdn.example/big/aa_1/dvr-2026/07/26/15/30/59-06000.ts?token=abc".to_string())
    );
    assert_eq!(
        resolve_leaked_hls_relative_origin(
            "http://cdn.example/big/aa_1/dvr-2026/07/26/15/30/59-06000.ts?token=old",
            "dvr-2026/07/26/15/31/05-06000.ts",
            Some("token=new"),
        ),
        Some("http://cdn.example/big/aa_1/dvr-2026/07/26/15/31/05-06000.ts?token=new".to_string())
    );
    assert_eq!(
        resolve_leaked_hls_relative_origin("http://cdn.example/big/aa_1/media.m3u8", "segment001.ts", None,),
        None
    );
    assert_eq!(
        resolve_leaked_hls_relative_origin(
            "http://cdn.example/big/aa_1/media.m3u8",
            "dvr-2026/07/26/15/30/../59-06000.ts",
            None,
        ),
        None
    );
    assert_eq!(resolve_leaked_hls_relative_origin("http://cdn.example/live.m3u8", "./dvr-2026/a.ts", None), None);
}

#[test]
fn archive_epg_reference_supports_contextual_start_aliases() {
    assert_eq!(
        m3u_archive_epg_reference_ts("http://provider/live/42.m3u8?offset=-3600&utcstart=1717200000"),
        Some(1_717_200_000)
    );
    assert_eq!(
        m3u_archive_epg_reference_ts("http://provider/live/42.m3u8?timestamp=1717200000&offset=120"),
        Some(1_717_200_000)
    );
}

#[test]
fn hls_cache_session_tokens_separate_live_and_archive_playback() {
    let fingerprint = test_fingerprint();
    let live = super::super::create_hls_cache_user_session_token(&fingerprint, "user", 31, None, None);
    let archive =
        super::super::create_hls_cache_user_session_token(&fingerprint, "user", 31, None, Some(1_784_898_000));

    assert!(!super::super::is_m3u_catchup_session_token(&live));
    assert!(super::super::is_m3u_catchup_session_token(&archive));
    assert_ne!(live, archive);
}

#[test]
fn hls_cache_session_token_preserves_existing_m3u_catchup_identity() {
    let fingerprint = test_fingerprint();
    let existing = "m3u-catchup|fp|user|31|archive|1784898000|3600";
    let token = super::super::create_hls_cache_user_session_token(
        &fingerprint,
        "user",
        31,
        Some(existing),
        Some(1_784_898_000),
    );

    assert!(token.starts_with(existing));
    assert!(token.contains("|hls-cache|"));
}

#[tokio::test]
async fn hls_cache_stream_channel_uses_archive_epg_context() {
    let app_state = test_app_state();
    let mut access = test_hls_access_context(
        ProxySessionId("proxy-archive".to_string()),
        HlsAccessLeaseId("lease-archive".to_string()),
    );
    access.epg_reference_ts = Some(1_784_898_000);
    access.archive_origin_url = Some("http://provider/channel/timeshift_abs-1784898000.m3u8".to_string());
    let origin_source =
        HlsOriginSource::new(1, Arc::from("test-input"), "80510", HlsOriginSourceKind::M3uMediaPlaylist)
            .with_archive_reference(1_784_898_000);

    let channel = super::super::build_hls_cache_stream_channel(
        &app_state,
        &access,
        &origin_source,
        &ProxySessionId("proxy-archive".to_string()),
    )
    .await;

    assert_eq!(channel.item_type, PlaylistItemType::Catchup);
    assert_eq!(channel.cluster, XtreamCluster::Video);
    assert_eq!(channel.epg_reference_ts, Some(1_784_898_000));
}

#[tokio::test]
async fn hls_cache_manifest_context_restores_leased_archive_origin() -> Result<(), StatusCode> {
    let app_state = test_app_state();
    enable_hls_cache(&app_state);
    let input = ConfigInput {
        id: 1,
        name: Arc::from("test-input"),
        input_type: InputType::Xtream,
        enabled: true,
        ..ConfigInput::default()
    };
    let mut target = test_m3u_hls_share_target();
    target.name = "default".to_string();
    store_test_sources_with_target(&app_state, input.clone(), target.clone());
    cache_test_m3u_hls_item(
        &app_state,
        &target,
        test_m3u_hls_item(&input, 12345, "80510", "http://provider/channel/mono.m3u8"),
    )
    .await;

    let archive_url = "http://provider/channel/timeshift_abs-1784898000.m3u8";
    let mut access = test_hls_access_context(
        ProxySessionId("proxy-archive".to_string()),
        HlsAccessLeaseId("lease-archive".to_string()),
    );
    access.stream_ref = "80510".to_string();
    access.epg_reference_ts = Some(1_784_898_000);
    access.archive_origin_url = Some(archive_url.to_string());

    let context =
        super::super::resolve_hls_playback_manifest_request_context(&app_state, &access, &HeaderMap::new()).await?;

    assert_eq!(context.hls_url, archive_url);
    assert_eq!(context.origin_source.stream_ref, "80510");
    assert_eq!(context.origin_source.archive_reference, Some(1_784_898_000));
    Ok(())
}

#[tokio::test]
async fn hls_cache_archive_entry_uses_distinct_identity_and_preserves_origin() -> Result<(), &'static str> {
    let app_state = test_app_state();
    enable_hls_cache(&app_state);
    configure_default_test_server(&app_state);
    let mut user = ProxyUserCredentials::default();
    user.username = "hls-user".to_string();
    user.password = "hls-pass".to_string();
    let input = test_hls_input();
    let target = test_hls_share_target(true);
    let archive_url = "http://origin.example.com/live/user/pass/timeshift_abs-1784898000.m3u8";

    let response = super::super::handle_hls_stream_request(
        &test_fingerprint(),
        &app_state,
        &user,
        &target,
        None,
        None,
        archive_url,
        Some(1_784_898_000),
        test_hls_entry_stream_context(12345, "80510", None),
        &input,
        &HeaderMap::new(),
        UserConnectionPermission::Allowed,
        Some(ConnectionKind::Normal),
        &super::super::build_virtual_hls_entry_path(&target, &user, 12345),
        super::super::HlsRequestStage::Entry,
    )
    .await
    .into_response();

    assert_eq!(response.status(), StatusCode::OK);
    let (_, media_playlist_uri) = single_variant_master_playlist(response).await;
    let proxy_session_id = ProxySessionId(proxy_session_id_from_variant_uri(&media_playlist_uri).to_string());
    let live_source = super::super::build_hls_origin_source(&input, "80510");
    let archive_source =
        super::super::build_hls_origin_source_for_playback(&input, "80510", Some(1_784_898_000), Some(archive_url));
    assert_ne!(proxy_session_id, build_proxy_session_id(&live_source.session_key(), &app_state.get_encrypt_secret()));
    assert_eq!(
        proxy_session_id,
        build_proxy_session_id(&archive_source.session_key(), &app_state.get_encrypt_secret())
    );

    let access_lease_id = HlsAccessLeaseId(access_lease_id_from_variant_uri(&media_playlist_uri).to_string());
    let lease = app_state
        .hls
        .proxy
        .access_leases()
        .write()
        .await
        .response_snapshot(&access_lease_id, &proxy_session_id, super::super::current_time_millis())
        .ok_or("archive access lease")?;
    assert_eq!(lease.stream_ref, "80510");
    assert_eq!(lease.epg_reference_ts, Some(1_784_898_000));
    assert_eq!(lease.archive_origin_url.as_deref(), Some(archive_url));
    assert!(super::super::is_m3u_catchup_session_token(&lease.user_session_token));
    Ok(())
}

#[test]
fn cache_enabled_legacy_hls_route_only_allows_existing_m3u_catchup_session() {
    assert!(super::super::legacy_hls_route_allowed_with_cache(
        true,
        Some("m3u-catchup|session"),
        Some("m3u-catchup|session")
    ));
    assert!(super::super::legacy_hls_route_allowed_with_cache(true, Some("catchup|session"), Some("catchup|session")));
    assert!(!super::super::legacy_hls_route_allowed_with_cache(
        true,
        Some("m3u-catchup|session"),
        Some("m3u-catchup|other")
    ));
    assert!(!super::super::legacy_hls_route_allowed_with_cache(true, Some("legacy-session"), Some("legacy-session")));
    assert!(!super::super::legacy_hls_route_allowed_with_cache(true, None, None));
    assert!(super::super::legacy_hls_route_allowed_with_cache(false, None, None));
}
