use super::Fixture;
use crate::{
    api::model::create_test_app_state,
    model::{Config, ConfigInput, ConfigSource, EpgConfig, EpgSource, M3uTargetOutput, SourcesConfig, TargetOutput},
    processing::processor::{exec_processing, ProcessingRun},
};
use shared::model::{EpgSourceDto, InputType, NoopSink};
use std::{path::Path, sync::Arc};
use tempfile::TempDir;

const MIXED: &str = "Festival.Mix";
const LOWER: &str = "festival.mix";

async fn live_input(root: &Path, id: u16, spelling: &str, start: i64) -> ConfigInput {
    let name = format!("Feed {id}");
    let guide = root.join(format!("{id}.xml"));
    let stamp = |t| chrono::DateTime::from_timestamp(t, 0).unwrap().format("%Y%m%d%H%M%S +0000").to_string();
    std::fs::write(
        &guide,
        format!(
            r#"<tv><channel id="{spelling}"><display-name>{name}</display-name></channel>
<programme channel="{spelling}" start="{}" stop="{}"><title>Film {id}</title>
<episode-num system="themoviedb.org">movie/1356670</episode-num></programme></tv>"#,
            stamp(start),
            stamp(start + 300)
        ),
    )
    .unwrap();
    let base = xtream_origin(Some((id, name.clone(), spelling.to_owned()))).await;
    ConfigInput {
        id,
        name: name.into(),
        url: base,
        username: Some("origin".into()),
        password: Some("secret".into()),
        epg: Some(EpgConfig {
            sources: vec![EpgSource::from(&EpgSourceDto { url: guide.to_str().unwrap().into(), ..Default::default() })],
            smart_match: None,
            configured_sources: None,
        }),
        input_type: InputType::Xtream,
        enabled: true,
        ..Default::default()
    }
}

async fn xtream_origin(live: Option<(u16, String, String)>) -> String {
    use axum::{extract::Query, routing::get, Json, Router};
    use serde_json::json;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/player_api.php", get(move |Query(query): Query<std::collections::HashMap<String, String>>| {
            let live = live.clone();
            async move {
                Json(match (query.get("action").map(String::as_str), live) {
                    (None, _) => json!({"user_info":{"status":"Active"}}),
                    (Some("get_live_categories"), Some(_)) => json!([{"category_id":"1","category_name":"Live"}]),
                    (Some("get_live_streams"), Some((id, name, epg))) => json!([
                        {"stream_id":id,"category_id":"1","name":name,"epg_channel_id":epg}
                    ]),
                    (Some("get_vod_categories"), None) => json!([{"category_id":"2","category_name":"Movies"}]),
                    (Some("get_vod_streams"), None) => json!([
                        {"stream_id":1356670,"category_id":"2","name":"Film","tmdb":1356670,"container_extension":"mp4"}
                    ]),
                    _ => json!([]),
                })
            }
        }))
        .route("/movie/origin/secret/1356670.mp4", get(|| async { (axum::http::StatusCode::PARTIAL_CONTENT,"feature") }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    base
}

/// Start at acquisition, not at `persist_playlist`: each input adopts its own guide's spelling first.
async fn process_inputs(dir: TempDir, starts: [i64; 2], disk: bool, adopt: bool, lowercase: bool) -> Fixture {
    let storage = dir.path().to_str().unwrap();
    let app = create_test_app_state(Config {
        storage_dir: storage.into(),
        disk_based_processing: disk,
        ..Default::default()
    });
    let inputs = vec![
        Arc::new(live_input(dir.path(), 1, MIXED, starts[0]).await),
        Arc::new(live_input(dir.path(), 2, LOWER, starts[1]).await),
        Arc::new(ConfigInput {
            id: 3,
            name: "films".into(),
            input_type: InputType::Xtream,
            url: xtream_origin(None).await,
            username: Some("origin".into()),
            password: Some("secret".into()),
            enabled: true,
            ..Default::default()
        }),
    ];
    let mut target = super::super::short_epg_target();
    target.use_memory_cache = !disk;
    target.output.push(TargetOutput::M3u(M3uTargetOutput {
        filename: Some(dir.path().join("published.m3u").to_str().unwrap().into()),
        ..Default::default()
    }));
    let options = &mut target.options.get_or_insert_with(Default::default).epg_output;
    options.adopt_guide_id_case = adopt;
    options.lowercase_ids = lowercase;
    options.vod_catchup.insert(if lowercase { LOWER } else { MIXED }.into(), 7u16.try_into().unwrap());
    let target = Arc::new(target);
    let sources = SourcesConfig {
        sources: vec![ConfigSource {
            inputs: inputs.iter().map(|i| i.name.clone()).collect(),
            targets: vec![target.clone()],
        }],
        inputs,
        ..Default::default()
    };
    let selected = sources.validate_targets(None).unwrap();
    app.app_config.sources.store(Arc::new(sources));
    exec_processing(
        ProcessingRun::new(reqwest::Client::new(), app.app_config.clone(), Arc::new(selected), NoopSink)
            .with_playlist_state(app.playlists.clone()),
    )
    .await;
    Fixture::from_parts(dir, app, target, String::new())
}

#[tokio::test]
async fn vod_catchup_two_inputs_follow_the_published_guide_id() {
    let t = chrono::Utc::now().timestamp() - 7200;
    let starts = [t, t + 900];
    for disk in [false, true] {
        for (adopt, lowercase, published, playlist_ids) in [
            (true, false, MIXED, [MIXED, MIXED]),
            (false, false, MIXED, [MIXED, LOWER]),
            (true, true, LOWER, [LOWER, LOWER]),
            (false, true, LOWER, [LOWER, LOWER]),
        ] {
            let fix = process_inputs(tempfile::tempdir().unwrap(), starts, disk, adopt, lowercase).await;
            let guide = fix.guide_at("/xmltv.php?username=alice&password=pass").await;
            assert_eq!(guide.channel.len(), 1);
            assert_eq!(guide.channel[0].id, published);
            assert_eq!(guide.programme.len(), 2);
            for (p, start) in guide.programme.iter().zip(starts) {
                assert_eq!(p.channel, published);
                assert_eq!(p.replay.as_deref(), Some(start.to_string().as_str()));
            }
            let mut live = fix.streams("live").await;
            live.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            assert_eq!(live.len(), 2);
            assert_ne!(live[0]["stream_id"], live[1]["stream_id"]);
            let m3u = std::fs::read_to_string(fix.dir.path().join("published.m3u")).unwrap();
            for ((item, name), id) in live.iter().zip(["Feed 1", "Feed 2"]).zip(playlist_ids) {
                assert_eq!(item["name"], name);
                assert_eq!(item["tv_archive_duration"], 7, "{name}: disk={disk}, adopt={adopt}, lowercase={lowercase}");
                assert_eq!(item["tv_archive"], 1);
                assert_eq!(item["epg_channel_id"], id);
                assert!(m3u
                    .lines()
                    .any(|line| line.ends_with(&format!(",{name}")) && line.contains(&format!("tvg-id=\"{id}\""))));
                let vid = item["stream_id"].as_u64().unwrap().to_string();
                let rows = fix.table(&vid).await.epg_listings;
                assert_eq!(rows.len(), 2);
                for (row, airing) in rows.iter().zip(&guide.programme) {
                    assert_eq!(row.channel_id.as_ref(), id);
                    assert_eq!(row.start_timestamp, airing.replay.as_deref().unwrap());
                    assert_eq!(row.has_archive, Some(1));
                    fix.assert_replay(&vid, airing.replay.as_deref().unwrap(), Some("feature")).await;
                }
            }
        }
    }
}
