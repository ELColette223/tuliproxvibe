use crate::{
    api::api_utils::tests::group_playback_support::{has_pid, member_ts, GroupPlaybackEnv},
    repository::{
        build_input_storage_path, get_target_id_mapping_file, get_target_storage_path, iter_raw_xtream_target_playlist,
        persist_playlist, xtream_get_file_path, BPlusTree, TargetPlaylistPersistOptions,
    },
};
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use futures::StreamExt;
use http_body_util::BodyExt;
use shared::model::{
    MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistGroup, PlaylistItem, PlaylistItemHeader,
    PlaylistItemType, UUIDType, VirtualId, XtreamCluster, XtreamPlaylistItem,
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tower::ServiceExt;
use tuliprox_core::{
    model::{ConfigMixer, SourcesConfig},
    MixerProbeMeasurement,
};
use tuliprox_repository::target_stream_item::{classify_virtual_id, ResolvedStreamTarget};

/// `mixer_target` registers the mix on the Target (`targets[].mix`); otherwise the legacy `mixer` binding.
async fn publish_measured_mixer(
    env: &GroupPlaybackEnv,
    mixer_target: bool,
) -> (VirtualId, MixerDto, Arc<SourcesConfig>) {
    let state = &env.app_state;
    let app_config = &state.app_config;
    let mixer = MixerDto {
        name: "Sports Mix".to_owned(),
        live: vec![MixerLiveChannelDto {
            name: "Mixer Sports".to_owned(),
            candidates: [("primary", "701"), ("fast-but-small", "702"), ("sufficient", "703")]
                .map(|(input, stream_id)| MixerLiveCandidateDto { input: input.into(), stream_id: stream_id.into() })
                .to_vec(),
        }],
        ..MixerDto::default()
    };
    let mut sources = (**app_config.sources.load()).clone();
    if mixer_target {
        sources.target_mixes.insert(
            env.target.name.clone(),
            shared::model::MixerTargetDto { live: mixer.live.clone(), ..Default::default() },
        );
    } else {
        sources.mixers = vec![vec![ConfigMixer::from(&mixer)]];
        sources.target_mixers.insert(env.target.name.clone(), Arc::from(mixer.name.as_str()));
    }
    app_config.sources.store(Arc::new(sources));
    let measurement_sources = app_config.sources.load_full();

    let mut published = None;
    for candidate in &mixer.live[0].candidates {
        let origin = &env.origins[candidate.input.as_ref()];
        let item = PlaylistItem {
            header: PlaylistItemHeader {
                uuid: UUIDType::from_valid_uuid(&format!("00000000-0000-4000-8000-000000000{}", candidate.stream_id)),
                id: candidate.stream_id.clone(),
                input_stream_id: candidate.stream_id.clone(),
                input_name: candidate.input.clone(),
                name: "Mixer Sports".into(),
                title: "Mixer Sports".into(),
                group: "Mixer".into(),
                url: format!("http://{}/live/viewer/secret/{}.ts", origin.addr, candidate.stream_id).into(),
                item_type: PlaylistItemType::Live,
                xtream_cluster: XtreamCluster::Live,
                ..PlaylistItemHeader::default()
            },
        };
        let path = build_input_storage_path(&candidate.input, &app_config.config.load().storage_dir);
        std::fs::create_dir_all(&path).unwrap();
        let mut tree = BPlusTree::new();
        tree.insert(candidate.stream_id.parse::<u32>().unwrap(), XtreamPlaylistItem::from(&item));
        tree.store(&xtream_get_file_path(&path, XtreamCluster::Live)).unwrap();
        if candidate.input.as_ref() == "primary" {
            published = Some(item);
        }
    }
    let mut playlist = [PlaylistGroup {
        id: 1,
        title: "Mixer".into(),
        channels: vec![published.expect("primary row")],
        xtream_cluster: XtreamCluster::Live,
    }];
    persist_playlist(
        app_config,
        &mut playlist,
        None,
        &env.target,
        Some(&state.playlists),
        TargetPlaylistPersistOptions::default(),
    )
    .await
    .expect("persist the ordinary Target Live row");
    let vid = playlist[0].channels[0].header.virtual_id;
    assert_ne!(vid, VirtualId::new(0));
    assert!(matches!(
        classify_virtual_id(app_config, &state.playlists, &env.target, vid).await,
        ResolvedStreamTarget::Item
    ));

    // Inject completed candidate measurements: no wall-clock loopback sampling, ffprobe, or group QoS score.
    for (input, stream_id, throughput_bps, ttff_ms) in
        [("primary", "701", 4_000_000, 50), ("fast-but-small", "702", 500_000, 1), ("sufficient", "703", 3_000_000, 90)]
    {
        state.record_mixer_candidate_measurement(
            &measurement_sources,
            0,
            input,
            stream_id,
            MixerProbeMeasurement { throughput_bps, required_bitrate_bps: Some(2_000_000), ttff_ms },
        );
    }

    (vid, mixer, measurement_sources)
}

#[tokio::test]
async fn xtream_mixer_live_retries_with_sufficient_bandwidth_without_changing_target_vid() {
    live_retries_with_the_measured_sufficient_alternative(false).await;
}

#[tokio::test]
async fn xtream_mixer_target_live_retries_with_the_measured_sufficient_alternative() {
    live_retries_with_the_measured_sufficient_alternative(true).await;
}

async fn live_retries_with_the_measured_sufficient_alternative(mixer_target: bool) {
    let env = GroupPlaybackEnv::builder(&["primary", "fast-but-small", "sufficient"])
        .origin_status("primary", 503)
        .origin_body("fast-but-small", "video/mp2t", member_ts(0x201, 100))
        .origin_body("sufficient", "video/mp2t", member_ts(0x301, 100))
        .build()
        .await;
    let state = &env.app_state;
    let app_config = &state.app_config;
    let (vid, mixer, measurement_sources) = publish_measured_mixer(&env, mixer_target).await;
    let target_path = get_target_storage_path(&app_config.config.load(), &env.target.name).unwrap();
    let mapping_path = get_target_id_mapping_file(&target_path);
    let mapping_before = std::fs::read(&mapping_path).unwrap();
    let before = env.get_xtream_live_streams().await;
    assert_eq!(before.status(), StatusCode::OK);
    let before = GroupPlaybackEnv::response_text(before).await;
    let listed: Vec<serde_json::Value> = serde_json::from_str(&before).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["stream_id"], vid.get());
    let mut unauthorized =
        Request::builder().uri(format!("/live/viewer/wrong/{}.ts", vid.get())).body(Body::empty()).unwrap();
    unauthorized.extensions_mut().insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 12345))));
    let denied = env.router.clone().oneshot(unauthorized).await.unwrap();
    assert_eq!(denied.status(), app_config.get_auth_error_status());
    assert_eq!(env.origin_hits("primary") + env.origin_hits("fast-but-small") + env.origin_hits("sufficient"), 0);

    let active_sources = app_config.sources.load_full();
    assert!(
        Arc::ptr_eq(&measurement_sources, &active_sources),
        "measurements and playback must share the Sources snapshot"
    );
    let cached = state.mixer_measurements.read(&active_sources, 0, &mixer.live[0].candidates);
    assert_eq!(cached.len(), 3);
    assert_eq!(cached.iter().filter(|measurement| measurement.is_some()).count(), 3);
    let sufficient_row =
        tuliprox_repository::read_mixer_live_candidate(app_config, &active_sources, 0, "sufficient", "703")
            .await
            .expect("candidate catalog read")
            .expect("sufficient candidate row");
    assert_eq!(sufficient_row.0.name.as_ref(), "sufficient");

    let mut target_items = iter_raw_xtream_target_playlist(app_config, &env.target, XtreamCluster::Live)
        .await
        .expect("published Target Live catalog");
    let mut published = None;
    while let Some(item) = target_items.next().await {
        if let Ok(item) = item {
            if item.virtual_id == vid {
                published = Some(item);
                break;
            }
        }
    }
    let published = published.expect("published Target representative");
    let selected =
        super::super::mixer_fallback::measured_ts_alternatives(state, &active_sources, &env.target, &published).await;
    assert_eq!(selected.len(), 1, "the live selector returns only the measured sufficient alternative");
    assert_eq!(selected[0].input_name.as_ref(), "sufficient");

    let response = tokio::time::timeout(Duration::from_secs(10), env.get_xtream_live(vid.get())).await.unwrap();
    assert_eq!(env.origin_hits("primary"), 1, "retry is triggered by the published representative's 503");
    assert_eq!(env.origin_hits("fast-but-small"), 0, "a low TTFF does not make insufficient bandwidth usable");
    assert_eq!(env.origin_hits("sufficient"), 1);
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !has_pid(&bytes, 0x301) {
            let frame = body.frame().await.expect("alternate must produce media").unwrap();
            if let Ok(data) = frame.into_data() {
                bytes.extend_from_slice(&data);
            }
        }
    })
    .await
    .expect("alternate MPEG-TS PID must be delivered");
    drop(body);
    assert_eq!(GroupPlaybackEnv::response_text(env.get_xtream_live_streams().await).await, before);
    assert_eq!(
        std::fs::read(mapping_path).unwrap(),
        mapping_before,
        "playback must not rewrite the Target VID mapping"
    );
}
