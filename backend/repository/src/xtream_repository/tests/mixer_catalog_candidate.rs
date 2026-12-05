use crate::{
    build_input_storage_path, read_mixer_live_candidate, resolve_mixer_catalog_candidate,
    test_config::app_config_in, xtream_get_file_path,
    BPlusTree,
};
use shared::model::{
    ConfigInputAliasDto, ConfigInputOptionsDto, InputType, PlaylistItem, PlaylistItemHeader, PlaylistItemType,
    XtreamCluster, XtreamPlaylistItem,
};
use std::{path::PathBuf, sync::Arc};
use tuliprox_core::model::{AppConfig, ConfigInput, ConfigInputAlias, ConfigInputOptions, ConfigSource, SourcesConfig};

const LOCAL: &str = "North Star Live";
const FOREIGN: &str = "Harbor Live";

fn input(name: &str, input_type: InputType, enabled: bool) -> Arc<ConfigInput> {
    Arc::new(ConfigInput { name: name.into(), input_type, enabled, ..ConfigInput::default() })
}

fn source_snapshot(inputs: Vec<Arc<ConfigInput>>, source_inputs: &[&[&str]]) -> SourcesConfig {
    let sources = source_inputs
        .iter()
        .map(|names| ConfigSource { inputs: names.iter().copied().map(Arc::from).collect(), targets: Vec::new() })
        .collect();
    SourcesConfig { inputs, sources, ..SourcesConfig::default() }
}

fn row(input_name: &str, id: &str) -> XtreamPlaylistItem {
    XtreamPlaylistItem::from(&PlaylistItem {
        header: PlaylistItemHeader {
            id: id.into(),
            input_stream_id: id.into(),
            input_name: input_name.into(),
            item_type: PlaylistItemType::Live,
            xtream_cluster: XtreamCluster::Live,
            ..PlaylistItemHeader::default()
        },
    })
}

fn storage_path(config: &AppConfig, input_name: &str) -> PathBuf {
    build_input_storage_path(input_name, &config.config.load().storage_dir)
}

fn write_catalog(
    config: &AppConfig,
    input_name: &str,
    cluster: XtreamCluster,
    rows: impl IntoIterator<Item = (u32, XtreamPlaylistItem)>,
) -> PathBuf {
    let storage = storage_path(config, input_name);
    std::fs::create_dir_all(&storage).expect("catalog storage");
    let mut tree = BPlusTree::new();
    for (key, value) in rows {
        tree.insert(key, value);
    }
    let path = xtream_get_file_path(&storage, cluster);
    tree.store(&path).expect("store raw catalog");
    path
}

#[tokio::test]
async fn mixer_catalog_candidate_resolves_the_exact_root_and_id_in_each_source() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let local = input(LOCAL, InputType::Xtream, true);
    let foreign = input(FOREIGN, InputType::XtreamBatch, true);
    let sources = source_snapshot(vec![local.clone(), foreign.clone()], &[&[LOCAL], &[FOREIGN]]);
    write_catalog(&config, LOCAL, XtreamCluster::Live, [(419, row(LOCAL, "419"))]);
    write_catalog(&config, FOREIGN, XtreamCluster::Live, [(419, row(FOREIGN, "419")), (623, row(FOREIGN, "00623"))]);

    for (index, configured_input, stable_id, numeric_id) in
        [(0, &local, "419", 419), (1, &foreign, "419", 419), (1, &foreign, "00623", 623)]
    {
        let (resolved, id, has_direct_source) =
            resolve_mixer_catalog_candidate(&config, &sources, index, &configured_input.name, stable_id)
                .await
                .unwrap()
                .expect("exact candidate");
        assert!(Arc::ptr_eq(&resolved, configured_input));
        assert_eq!(id, numeric_id);
        assert!(!has_direct_source);
        let (read_input, item, has_direct_source) =
            read_mixer_live_candidate(&config, &sources, index, &configured_input.name, stable_id)
                .await
                .unwrap()
                .expect("playback row from the same source catalog");
        assert!(Arc::ptr_eq(&read_input, configured_input));
        assert_eq!(item.provider_id, numeric_id);
        assert_eq!(item.input_stream_id.as_ref(), stable_id);
        assert!(!has_direct_source);
    }
}

#[tokio::test]
async fn mixer_catalog_candidate_never_falls_back_to_another_source_or_input() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let sources = source_snapshot(
        vec![input(LOCAL, InputType::Xtream, true), input(FOREIGN, InputType::Xtream, true)],
        &[&[LOCAL], &[FOREIGN]],
    );
    write_catalog(&config, LOCAL, XtreamCluster::Live, [(419, row(LOCAL, "419"))]);
    write_catalog(&config, FOREIGN, XtreamCluster::Live, [(419, row(FOREIGN, "419")), (623, row(FOREIGN, "623"))]);

    for (index, name, id) in [(0, FOREIGN, "419"), (1, LOCAL, "419"), (2, LOCAL, "419"), (0, LOCAL, "623")] {
        assert!(
            resolve_mixer_catalog_candidate(&config, &sources, index, name, id).await.unwrap().is_none(),
            "unexpected candidate: source {index}, input {name}, ID {id}"
        );
    }
}

#[tokio::test]
async fn mixer_catalog_candidate_rejects_disabled_unsupported_unknown_and_alias_inputs() {
    const DISABLED: &str = "Disabled Root";
    const UNSUPPORTED: &str = "Emby Root";
    const UNKNOWN: &str = "Not Configured";
    const ALIAS: &str = "North Star Alias";
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let root = Arc::new(ConfigInput {
        name: LOCAL.into(),
        input_type: InputType::Xtream,
        enabled: true,
        aliases: Some(vec![ConfigInputAlias::from(&ConfigInputAliasDto {
            name: ALIAS.into(),
            enabled: true,
            ..ConfigInputAliasDto::default()
        })]),
        ..ConfigInput::default()
    });
    let mut sources = source_snapshot(
        vec![root, input(DISABLED, InputType::Xtream, false), input(UNSUPPORTED, InputType::Emby, true)],
        &[&[LOCAL, DISABLED, UNSUPPORTED, UNKNOWN, ALIAS]],
    );
    sources.group_lookup.insert(ALIAS.into(), LOCAL.into());
    for name in [LOCAL, DISABLED, UNSUPPORTED, UNKNOWN, ALIAS] {
        write_catalog(&config, name, XtreamCluster::Live, [(419, row(name, "419"))]);
    }

    for name in [DISABLED, UNSUPPORTED, UNKNOWN, ALIAS, "north star live", " North Star Live "] {
        assert!(
            resolve_mixer_catalog_candidate(&config, &sources, 0, name, "419").await.unwrap().is_none(),
            "unexpected candidate: input {name:?}"
        );
    }
}

#[tokio::test]
async fn mixer_catalog_candidate_ignores_a_disabled_live_catalog_with_a_persisted_row() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let root = Arc::new(ConfigInput {
        name: LOCAL.into(),
        input_type: InputType::Xtream,
        enabled: true,
        options: Some(ConfigInputOptions::from(&ConfigInputOptionsDto {
            skip_live: true,
            ..ConfigInputOptionsDto::default()
        })),
        ..ConfigInput::default()
    });
    let sources = source_snapshot(vec![root], &[&[LOCAL]]);
    write_catalog(&config, LOCAL, XtreamCluster::Live, [(419, row(LOCAL, "419"))]);

    assert!(resolve_mixer_catalog_candidate(&config, &sources, 0, LOCAL, "419").await.unwrap().is_none());
}

#[tokio::test]
async fn mixer_catalog_candidate_checks_the_frozen_identity_cluster_and_exact_item_type() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let sources = source_snapshot(vec![input(LOCAL, InputType::Xtream, true)], &[&[LOCAL]]);
    write_catalog(
        &config,
        LOCAL,
        XtreamCluster::Live,
        [
            (419, row(LOCAL, "419")),
            (421, row(FOREIGN, "421")),
            (422, XtreamPlaylistItem { input_stream_id: "0422".into(), ..row(LOCAL, "422") }),
            (423, XtreamPlaylistItem { input_stream_id: "".into(), ..row(LOCAL, "423") }),
            (424, XtreamPlaylistItem { item_type: PlaylistItemType::LiveHls, ..row(LOCAL, "424") }),
            (425, XtreamPlaylistItem { xtream_cluster: XtreamCluster::Video, ..row(LOCAL, "425") }),
            (426, XtreamPlaylistItem { provider_id: 926, ..row(LOCAL, "426") }),
            (0, row(LOCAL, "0")),
        ],
    );

    for id in ["421", "422", "423", "424", "425", "426", "0", "", " 419", "419 ", "0419", "-419", "4294967296"] {
        assert!(
            resolve_mixer_catalog_candidate(&config, &sources, 0, LOCAL, id).await.unwrap().is_none(),
            "unexpected candidate: ID {id:?}"
        );
    }
}

#[tokio::test]
async fn mixer_catalog_candidate_ignores_vod_and_does_not_create_storage_on_miss() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let sources = source_snapshot(vec![input(LOCAL, InputType::Xtream, true)], &[&[LOCAL]]);
    let storage = storage_path(&config, LOCAL);
    assert!(!storage.exists());
    assert!(resolve_mixer_catalog_candidate(&config, &sources, 0, LOCAL, "782").await.unwrap().is_none());
    assert!(!storage.exists(), "a miss must not create input storage");

    let vod = XtreamPlaylistItem {
        xtream_cluster: XtreamCluster::Video,
        item_type: PlaylistItemType::Video,
        ..row(LOCAL, "782")
    };
    write_catalog(&config, LOCAL, XtreamCluster::Video, [(782, vod)]);
    assert!(resolve_mixer_catalog_candidate(&config, &sources, 0, LOCAL, "782").await.unwrap().is_none());
}

#[tokio::test]
async fn mixer_catalog_candidate_surfaces_corrupt_database_errors() {
    let temp = tempfile::tempdir().expect("temporary catalog storage");
    let config = app_config_in(temp.path());
    let sources = source_snapshot(vec![input(LOCAL, InputType::Xtream, true)], &[&[LOCAL]]);
    let path = write_catalog(&config, LOCAL, XtreamCluster::Live, [(419, row(LOCAL, "419"))]);
    std::fs::write(&path, b"not a catalog").expect("damage database header");

    let error = resolve_mixer_catalog_candidate(&config, &sources, 0, LOCAL, "419").await.expect_err("corrupt DB");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
}
