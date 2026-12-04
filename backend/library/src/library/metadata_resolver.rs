use crate::{
    library::{MediaMetadata, MetadataStorage, TmdbClient},
    ptt::ptt_parse_title,
};
use log::{debug, error, warn};
use shared::{defaults::TMDB_API_KEY, utils::clean_playlist_title};
use tuliprox_core::model::MetadataUpdateConfig;

pub struct MetadataResolver {
    tmdb_client: Option<TmdbClient>,
}

impl MetadataResolver {
    // Creates a new metadata resolver from configuration
    pub fn new(metadata_update_config: Option<&MetadataUpdateConfig>, client: reqwest::Client) -> Self {
        let storage = metadata_update_config.map(|c| MetadataStorage::new(std::path::PathBuf::from(&c.cache_path)));
        Self::from_config(metadata_update_config, client, storage)
    }

    pub fn from_config(
        metadata_update_config: Option<&MetadataUpdateConfig>,
        client: reqwest::Client,
        storage: Option<MetadataStorage>,
    ) -> Self {
        let tmdb_client = match metadata_update_config.filter(|config| config.tmdb.enabled) {
            Some(config) => {
                if let Some(tmdb_storage) = storage {
                    let api_key =
                        config.tmdb.api_key.as_ref().map_or_else(|| TMDB_API_KEY.to_string(), ToString::to_string);
                    Some(TmdbClient::new(api_key, &config.tmdb, client, tmdb_storage))
                } else {
                    warn!("TMDB is enabled but metadata storage is unavailable; TMDB resolver is disabled.");
                    None
                }
            }
            None => None,
        };

        Self { tmdb_client }
    }

    /// Public helper to resolve metadata purely from a title string (Main entry point for Xtream Processors)
    pub async fn resolve_from_title(
        &self,
        title: &str,
        known_tmdb_id: Option<u32>,
        is_movie: bool,
        resolve_from_tmdb: bool,
    ) -> Option<MediaMetadata> {
        // If the title is empty or just whitespace, we can't search.
        if title.trim().is_empty() {
            return None;
        }

        // Clean common IPTV prefixes before parsing
        let cleaned_title = clean_playlist_title(title);

        let mut metadata = ptt_parse_title(&cleaned_title);

        // Fallback: If PTT parser stripped everything (e.g. unusual formatting), use original title
        if metadata.title.is_empty() {
            metadata.title = if cleaned_title.trim().is_empty() { title.to_string() } else { cleaned_title };
        }

        // Inject the known ID if available to prevent unnecessary name search
        if known_tmdb_id.is_some() {
            metadata.tmdb = known_tmdb_id;
        }
        if !resolve_from_tmdb {
            return None;
        }
        let tmdb = self.tmdb_client.as_ref()?;
        let result = if is_movie {
            tmdb.search_movie(metadata.tmdb, &metadata.title, metadata.year).await
        } else {
            tmdb.search_series(metadata.tmdb, &metadata.title, metadata.year).await
        };
        match result {
            Ok(found) => {
                if let Some(ref metadata) = found {
                    debug!("Found TMDB metadata for title: {}", metadata.title());
                }
                found
            }
            Err(err) => {
                error!("Error resolving TMDB metadata: {err}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MetadataResolver;

    #[tokio::test]
    async fn stream_title_without_tmdb_configuration_has_no_metadata() {
        let resolver = MetadataResolver::new(None, reqwest::Client::new());
        assert!(resolver.resolve_from_title("Movie (2024)", Some(123), true, true).await.is_none());
    }
}
