use super::{publication::playlist_has_items, target::publish_all_cluster_catalogs, InputPlaylistPersistOptions};
use crate::{
    get_input_storage_path, load_input_media_server_playlist, load_input_xtream_playlist,
    persist_input_media_server_playlist, MediaServerDiskPlaylistSource, MemoryPlaylistSource, PlaylistSource,
    XtreamDiskPlaylistSource, FILE_SUFFIX_DB,
};
use log::warn;
use shared::{
    error::TuliproxError,
    model::{xtream_const::XTREAM_CLUSTER, InputPersistence, PlaylistGroup, XtreamCluster},
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};
use tuliprox_core::model::{AppConfig, ConfigInput};

pub async fn persist_input_playlist(
    app_config: &Arc<AppConfig>,
    input: &ConfigInput,
    playlist: Vec<PlaylistGroup>,
) -> (Vec<PlaylistGroup>, Option<TuliproxError>) {
    persist_input_playlist_with_options(app_config, input, playlist, InputPlaylistPersistOptions::default()).await
}

pub async fn persist_input_playlist_with_options(
    app_config: &Arc<AppConfig>,
    input: &ConfigInput,
    mut playlist: Vec<PlaylistGroup>,
    options: InputPlaylistPersistOptions,
) -> (Vec<PlaylistGroup>, Option<TuliproxError>) {
    let persistence = input.get_download_input_type().persistence();
    let accepts_empty = persistence == InputPersistence::Xtream && !options.accepted_empty_clusters.is_empty();
    if !playlist_has_items(&playlist) && !accepts_empty {
        let empty_error = TuliproxError::RepositoryPlaylist(format!(
            "Refusing to persist empty playlist for input '{}'; existing data was retained",
            input.name
        ));
        warn!("{empty_error}");
        return match load_input_playlist(app_config, input, None).await {
            Ok(mut previous) => {
                if previous.is_empty() {
                    (playlist, Some(empty_error))
                } else {
                    (previous.take_groups(), Some(empty_error))
                }
            }
            Err(load_err) => (
                playlist,
                Some(TuliproxError::RepositoryPlaylist(format!(
                    "{empty_error}; failed to load the retained input playlist: {load_err}"
                ))),
            ),
        };
    }
    playlist.iter_mut().for_each(PlaylistGroup::on_load);
    let cfg = app_config.config.load();
    let storage_path = match get_input_storage_path(&input.name, &cfg.storage_dir).await {
        Ok(storage_path) => storage_path,
        Err(err) => {
            return (
                playlist,
                Some(TuliproxError::Config(format!(
                    "Error creating input storage directory for input '{}' failed: {err}",
                    input.name
                ))),
            );
        }
    };

    let (persisted_playlist, err) = match persistence {
        InputPersistence::Xtream => {
            crate::persist_input_xtream_playlist_with_empty_replacements(
                app_config,
                &storage_path,
                playlist,
                options.accepted_empty_clusters,
            )
            .await
        }

        InputPersistence::MediaServer => {
            let file_path = get_input_media_server_playlist_file_path(&storage_path, &input.name);
            let (playlist, result) = persist_input_media_server_playlist(app_config, &file_path, playlist).await;
            if let Err(err) = result {
                return (playlist, Some(err));
            }
            (playlist, None)
        }
    };

    if err.is_none() {
        return publish_all_cluster_catalogs(app_config, &storage_path, &input.name, persisted_playlist).await;
    }

    (persisted_playlist, err)
}

pub async fn load_input_playlist(
    app_config: &Arc<AppConfig>,
    input: &ConfigInput,
    clusters: Option<&[XtreamCluster]>,
) -> Result<PlaylistSource, TuliproxError> {
    let cfg = app_config.config.load();
    let storage_path = get_input_storage_path(&input.name, &cfg.storage_dir)
        .await
        .map_err(|e| TuliproxError::Config(format!("Error getting input path: {e}")))?;
    let disk_based_processing = cfg.disk_based_processing;

    match input.get_download_input_type().persistence() {
        InputPersistence::Xtream => {
            let clusters_to_load = clusters.unwrap_or(&XTREAM_CLUSTER);
            if disk_based_processing {
                let source =
                    PlaylistSource::xtream_disk(XtreamDiskPlaylistSource::new(app_config, &storage_path).await?);
                Ok(PlaylistSource::filtered(source, skipped_clusters(clusters_to_load)))
            } else {
                let groups = load_input_xtream_playlist(app_config, &storage_path, clusters_to_load).await?;
                Ok(MemoryPlaylistSource::new(groups).into_source())
            }
        }
        InputPersistence::MediaServer => {
            let file_path = get_input_media_server_playlist_file_path(&storage_path, &input.name);
            if disk_based_processing && file_path.exists() {
                Ok(PlaylistSource::media_server_disk(MediaServerDiskPlaylistSource::new(app_config, &file_path).await?))
            } else {
                let groups = load_input_media_server_playlist(app_config, &file_path).await?;
                Ok(MemoryPlaylistSource::new(groups).into_source())
            }
        }
    }
}

pub(super) fn skipped_clusters(clusters_to_load: &[XtreamCluster]) -> HashSet<XtreamCluster> {
    XTREAM_CLUSTER.iter().copied().filter(|cluster| !clusters_to_load.contains(cluster)).collect()
}

pub fn get_input_media_server_playlist_file_path(storage_path: &Path, input_name: &Arc<str>) -> PathBuf {
    let sanitized_input_name: String = input_name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    storage_path.join(format!("media_server_{sanitized_input_name}.{FILE_SUFFIX_DB}"))
}
