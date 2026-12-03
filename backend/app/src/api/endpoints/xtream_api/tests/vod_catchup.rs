use super::{create_test_vod_item, short_epg_live_item, short_epg_target};
use crate::{
    api::model::{create_test_app_state, AppState},
    model::{Config, ConfigInput, ConfigSource, ConfigTarget, Epg, SourcesConfig},
    repository::{persist_playlist, TargetPlaylistPersistOptions},
};
use axum::http::StatusCode;
use shared::{
    model::{
        EpgChannel, EpgEpisodeNum, EpgProgramme, InputType, PlaylistGroup, PlaylistItem, PlaylistItemType,
        StreamProperties, XtreamPlaylistItem,
    },
    utils::Internable,
};
use std::sync::Arc;

mod routes;

#[allow(clippy::too_many_lines)]
async fn publish_with(
    root: &std::path::Path,
    airings: &[(i64, i64, &str)],
    configure: impl FnOnce(&mut ConfigTarget, &mut [XtreamPlaylistItem; 3], &mut Vec<ConfigInput>, &mut EpgChannel),
) -> (Arc<AppState>, Arc<ConfigTarget>, String) {
    let app = create_test_app_state(Config {
        storage_dir: root.to_string_lossy().into_owned(),
        user_config_dir: Some(root.join("users").to_string_lossy().into_owned()),
        ..Default::default()
    });
    let mut target = short_epg_target();
    target
        .options
        .get_or_insert_with(Default::default)
        .epg_output
        .vod_catchup
        .insert("f1.calendar".into(), std::num::NonZeroU16::new(7).unwrap());
    let live = short_epg_live_item();
    let channel_id = live.epg_channel_id.clone().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let origin = axum::Router::new()
        .route(
            "/movie/u/p/{file}",
            axum::routing::get(|axum::extract::Path(file): axum::extract::Path<String>| async move {
                let bytes = if file == "1356670.mp4" { "feature" } else { "preview" };
                (StatusCode::PARTIAL_CONTENT, bytes)
            }),
        )
        .fallback(|| async { (StatusCode::PARTIAL_CONTENT, "feature") });
    tokio::spawn(async move { axum::serve(listener, origin).await.unwrap() });
    let [movie, other] = [(1_356_670, "feature"), (71, "preview")].map(|(tmdb, name)| {
        let mut movie =
            create_test_vod_item(&format!("{base_url}/movie/u/p/{tmdb}.mp4"), "mp4", PlaylistItemType::Video);
        movie.group = if name == "feature" { "Movies" } else { "Previews" }.intern();
        movie.provider_id = tmdb;
        movie.input_stream_id = tmdb.to_string().intern();
        if let Some(StreamProperties::Video(v)) = &mut movie.additional_properties {
            v.tmdb = Some(tmdb);
        }
        movie
    });
    let mut inputs = vec![
        ConfigInput {
            name: live.input_name.clone(),
            input_type: InputType::Xtream,
            url: base_url.clone(),
            username: Some("u".into()),
            password: Some("p".into()),
            enabled: true,
            ..Default::default()
        },
        ConfigInput {
            name: movie.input_name.clone(),
            input_type: InputType::Xtream,
            url: base_url,
            username: Some("u".into()),
            password: Some("p".into()),
            enabled: true,
            ..Default::default()
        },
    ];
    let mut items = [live, movie, other];
    let mut ch = EpgChannel::new(channel_id.clone());
    for &(start, stop, reference) in airings {
        let mut p = EpgProgramme::new(start, stop, channel_id.clone());
        if !reference.is_empty() {
            p.episode_nums.push(EpgEpisodeNum { system: Some("themoviedb.org".intern()), value: reference.intern() });
        }
        p.catchup_id = Some("upstream-id-is-not-authority".intern());
        ch.programmes.push(p);
    }
    configure(&mut target, &mut items, &mut inputs, &mut ch);
    let target = Arc::new(target);
    app.app_config.sources.store(Arc::new(SourcesConfig {
        sources: vec![ConfigSource {
            inputs: inputs.iter().map(|input| input.name.clone()).collect(),
            targets: vec![target.clone()],
        }],
        inputs: inputs.into_iter().map(Arc::new).collect(),
        ..Default::default()
    }));
    let mut groups = items
        .map(|item| PlaylistGroup {
            id: 1,
            title: item.group.clone(),
            xtream_cluster: item.xtream_cluster,
            channels: vec![PlaylistItem::from(&item)],
        })
        .to_vec();
    crate::processing::processor::process_favourites(&mut groups, target.favourites.as_deref());
    let channels = target.vod_catchup_channels();
    let keep_output_rows = |id: &str| channels.as_ref().is_some_and(|c| c.for_guide_id(id).is_some());
    let guide = crate::processing::parser::xmltv::flatten_tvguide(
        vec![Epg { children: vec![Arc::new(ch)], ..Default::default() }],
        Some(&keep_output_rows),
    )
    .unwrap();
    persist_playlist(
        &app.app_config,
        &mut groups,
        Some(&guide),
        &target,
        Some(&app.playlists),
        TargetPlaylistPersistOptions::default(),
    )
    .await
    .unwrap();
    (app, target, groups[0].channels[0].header.virtual_id.to_string())
}
