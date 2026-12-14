use super::{
    create_test_app_state, short_epg_target, AppState, Config, ConfigInput, Fingerprint, SourcesConfig, UserApiRequest,
};
use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
use serde_json::Value;
use shared::model::{
    ClusterFlags, ConfigInputOptionsDto, InputType, MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto,
    NoopSink, PlaylistGroup, PlaylistItem, PlaylistItemHeader, PlaylistItemType, XtreamCluster,
};
use std::sync::Arc;
use tuliprox_core::model::{
    ApiProxyConfig, ConfigInputOptions, ConfigSource, ConfigTarget, ProxyUserCredentials, TargetUser,
};
use tuliprox_processing::processor::{exec_processing, ProcessingRun};
use tuliprox_repository::{
    build_input_storage_path, get_live_cat_collection_path, get_target_id_mapping_file, get_target_storage_path,
    persist_input_playlist, xtream_get_file_path, xtream_get_storage_path,
};

fn group(name: &str, id: u32, stream_id: u32, input: &str) -> PlaylistGroup {
    let mut header = PlaylistItemHeader {
        id: stream_id.to_string().into(),
        input_stream_id: stream_id.to_string().into(),
        name: format!("{name} Live").into(),
        title: format!("{name} Live").into(),
        group: name.into(),
        input_name: input.into(),
        url: format!("http://127.0.0.1:0/live/{stream_id}.ts").into(),
        item_type: PlaylistItemType::Live,
        xtream_cluster: XtreamCluster::Live,
        category_id: id,
        ..Default::default()
    };
    header.gen_uuid();
    PlaylistGroup {
        id,
        title: name.into(),
        channels: vec![PlaylistItem { header }],
        xtream_cluster: XtreamCluster::Live,
    }
}

async fn publish(state: &Arc<AppState>, name: &str, input: &ConfigInput) {
    let sources = state.app_config.sources.load_full();
    let selection = sources.validate_targets(Some(&vec![name.to_owned()])).unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    exec_processing(
        ProcessingRun::for_run(name.into(), client, state.app_config.clone(), Arc::new(selection), NoopSink)
            .with_expected_scope(Some(sources.playlist_update_scope()))
            .with_pre_processed_inputs(std::collections::HashSet::from([input.name.clone()])),
    )
    .await;
}

async fn player_catalog(state: &Arc<AppState>, username: &str, target: &ConfigTarget) -> (Value, Value) {
    let mut output = Vec::new();
    for action in ["get_live_categories", "get_live_streams"] {
        let request = UserApiRequest {
            username: username.to_owned(),
            password: "fixture-password".into(),
            action: action.into(),
            ..Default::default()
        };
        let (_, resolved) =
            crate::api::api_utils::get_user_target(&request, state).expect("the fixture account is authorized");
        assert_eq!((&resolved.name, resolved.id), (&target.name, target.id));
        let fingerprint =
            Fingerprint::from_headers_and_addr(&axum::http::HeaderMap::new(), ([127, 0, 0, 1], 21111).into());
        let response = super::super::xtream_player_api(&fingerprint, request, state).await.into_response();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        assert_eq!(status, StatusCode::OK, "action {action}: {}", String::from_utf8_lossy(&bytes));
        output.push(serde_json::from_slice::<Value>(&bytes).unwrap());
    }
    let streams = output.pop().unwrap();
    (output.pop().unwrap(), streams)
}

fn publication(state: &AppState, target: &ConfigTarget) -> [Vec<u8>; 3] {
    let config = state.app_config.config.load();
    let storage = xtream_get_storage_path(&config, &target.name).unwrap();
    let mapping = get_target_id_mapping_file(&get_target_storage_path(&config, &target.name).unwrap());
    [get_live_cat_collection_path(&storage), xtream_get_file_path(&storage, XtreamCluster::Live), mapping]
        .map(|path| std::fs::read(path).unwrap())
}

#[tokio::test]
async fn xtream_mixer_selective_publication_never_changes_another_accounts_live_catalog() {
    let storage = tempfile::tempdir().unwrap();
    let state = create_test_app_state(Config {
        storage_dir: storage.path().to_str().unwrap().to_owned(),
        ..Default::default()
    });
    let input = Arc::new(ConfigInput {
        id: 11,
        name: "shared-input".into(),
        enabled: true,
        input_type: InputType::Xtream,
        url: "http://127.0.0.1:0".into(),
        username: Some("fixture".into()),
        password: Some("fixture".into()),
        options: Some(ConfigInputOptions::from(&ConfigInputOptionsDto {
            skip_vod: true,
            skip_series: true,
            ..Default::default()
        })),
        ..Default::default()
    });
    let plain =
        Arc::new(ConfigTarget { id: 23, name: "plain-fixture".into(), use_memory_cache: false, ..short_epg_target() });
    let mix =
        Arc::new(ConfigTarget { id: 37, name: "mix-fixture".into(), use_memory_cache: false, ..short_epg_target() });
    let source =
        |target: &Arc<ConfigTarget>| ConfigSource { inputs: vec![input.name.clone()], targets: vec![target.clone()] };
    state.app_config.sources.store(Arc::new(SourcesConfig {
        inputs: vec![input.clone()],
        sources: vec![source(&mix), source(&plain)],
        target_mixes: [(mix.name.clone(), MixerTargetDto::default())].into(),
        ..Default::default()
    }));
    let user = |name: &str, target: &ConfigTarget| {
        let mut credentials = ProxyUserCredentials::default();
        credentials.username = name.to_owned();
        credentials.password = "fixture-password".into();
        credentials.output_clusters = ClusterFlags::all();
        TargetUser { target: target.name.clone(), credentials: vec![Arc::new(credentials)] }
    };
    state.app_config.api_proxy.store(Some(Arc::new(ApiProxyConfig {
        // `get_user_info` resolves the player's server entry; without `default` the account
        // endpoint answers 503 instead of the published catalog.
        server: vec![tuliprox_core::model::ApiProxyServerInfo {
            name: "default".to_owned(),
            protocol: "http".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: Some("8901".to_owned()),
            timezone: "UTC".to_owned(),
            message: String::new(),
            path: None,
        }],
        user: vec![user("owner-mix", &mix), user("owner-plain", &plain)],
        ..Default::default()
    })));
    let (_, error) = persist_input_playlist(
        &state.app_config,
        &input,
        vec![group("Original news", 1, 701, &input.name), group("Original sports", 2, 702, &input.name)],
    )
    .await;
    assert!(error.is_none(), "seed raw Live catalog: {error:?}");
    let raw_storage = build_input_storage_path(&input.name, storage.path().to_str().unwrap());
    let raw_path = xtream_get_file_path(&raw_storage, XtreamCluster::Live);
    let original_input = std::fs::read(&raw_path).unwrap();

    publish(&state, &plain.name, &input).await;
    publish(&state, &mix.name, &input).await;
    let original_plain = player_catalog(&state, "owner-plain", &plain).await;
    let original_mix = player_catalog(&state, "owner-mix", &mix).await;
    assert_eq!(original_plain.0.as_array().unwrap().len(), 2);
    assert_eq!(original_plain.1.as_array().unwrap().len(), 2);
    assert_eq!(original_mix.0.as_array().unwrap().len(), 2, "an empty mix publishes its own ordinary groups");
    let ordinary_bytes = publication(&state, &plain);

    // Model an accepted Sources reload: the new configuration becomes visible but does not
    // itself republish either target. A later explicit Update selects only the Mixer.
    let mut changed = (*state.app_config.sources.load_full()).clone();
    changed.target_mixes.get_mut(&mix.name).unwrap().live = vec![MixerLiveChannelDto {
        name: "Final news".into(),
        candidates: vec![MixerLiveCandidateDto { input: input.name.clone(), stream_id: "701".into() }],
    }];
    state.app_config.sources.store(Arc::new(changed));
    assert_eq!(player_catalog(&state, "owner-mix", &mix).await, original_mix);
    assert_eq!(player_catalog(&state, "owner-plain", &plain).await, original_plain);

    publish(&state, &mix.name, &input).await;
    assert_eq!(publication(&state, &plain), ordinary_bytes);
    assert_eq!(std::fs::read(&raw_path).unwrap(), original_input);
    assert_eq!(player_catalog(&state, "owner-plain", &plain).await, original_plain);
    let (categories, streams) = player_catalog(&state, "owner-mix", &mix).await;
    assert_eq!(categories.as_array().unwrap().len(), 1);
    assert_eq!(categories[0]["category_name"], "Mixer");
    assert_eq!(streams.as_array().unwrap().len(), 1);
    assert_eq!(streams[0]["name"], "Final news");
    let category_id = |value: &Value| value.as_u64().or_else(|| value.as_str()?.parse().ok());
    let id = category_id(&categories[0]["category_id"]).expect("published category id");
    assert_eq!(category_id(&streams[0]["category_id"]), Some(id));
    let published_mix = publication(&state, &mix);

    publish(&state, &plain.name, &input).await;
    assert_eq!(
        player_catalog(&state, "owner-plain", &plain).await,
        original_plain,
        "keep ordinary catalog names and virtual IDs"
    );
    assert_eq!(publication(&state, &mix), published_mix);
    assert_eq!(std::fs::read(raw_path).unwrap(), original_input);
}
