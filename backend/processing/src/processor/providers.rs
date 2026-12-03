//! The [`PlaylistProvider`] implementations whose orchestration lives in this crate.
use shared::{error::TuliproxError, model::PlaylistGroup};
use tuliprox_core::model::ConfigInput;
use tuliprox_iptv::provider::{PlaylistFetch, PlaylistFetchRequest, PlaylistProvider};
use tuliprox_media_server::{
    media_server_catalog_snapshot_to_playlist, refresh_media_server_catalog_complete_before_publish,
    MediaServerCatalogRefreshPolicy, MediaServerHttpClient,
};

/// Media server catalog import for Emby and Jellyfin inputs.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaServerProvider;

impl PlaylistProvider for MediaServerProvider {
    fn name(&self) -> &'static str { "media-server" }

    async fn fetch(&self, request: &PlaylistFetchRequest<'_>) -> PlaylistFetch {
        let (groups, errors) = download_media_server_playlist(request.client, request.input).await;
        PlaylistFetch::groups(groups).with_errors(errors)
    }
}

async fn download_media_server_playlist(
    client: &reqwest::Client,
    input: &ConfigInput,
) -> (Vec<PlaylistGroup>, Vec<TuliproxError>) {
    let Some(media_server) = input.media_server.as_ref() else {
        return (
            vec![],
            vec![TuliproxError::Download(format!(
                "media-server input '{}' is missing media_server configuration",
                input.name
            ))],
        );
    };
    let http_client = MediaServerHttpClient::new(client.clone());
    let catalog_client = match input.media_server_catalog_client(http_client) {
        Ok(client) => client,
        Err(error) => return (vec![], vec![TuliproxError::Download(error.to_string())]),
    };
    let policy = MediaServerCatalogRefreshPolicy {
        page_size: usize::from(media_server.catalog.page_size),
        request_delay_ms: media_server.catalog.request_delay_ms,
    };

    match refresh_media_server_catalog_complete_before_publish(&catalog_client, policy).await {
        Ok(snapshot) => (media_server_catalog_snapshot_to_playlist(&snapshot), vec![]),
        Err(error) => (vec![], vec![TuliproxError::Download(error.to_string())]),
    }
}

#[cfg(test)]
mod tests {
    use super::{download_media_server_playlist, MediaServerProvider};
    use shared::{error::ErrorKind, model::InputType};
    use tuliprox_core::model::ConfigInput;
    use tuliprox_iptv::provider::PlaylistProvider;

    #[tokio::test]
    async fn media_server_inputs_without_media_server_block_report_download_error() {
        let client = reqwest::Client::new();
        for input_type in [InputType::Emby, InputType::Jellyfin] {
            let input = ConfigInput { name: "ms".into(), input_type, media_server: None, ..ConfigInput::default() };

            let (groups, errors) = download_media_server_playlist(&client, &input).await;

            assert!(groups.is_empty());
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].kind(), ErrorKind::Download, "{input_type:?}");
            assert!(errors[0].message().contains("media_server"), "{}", errors[0].message());
        }
    }

    #[test]
    fn media_server_provider_is_named_media_server() {
        assert_eq!(MediaServerProvider.name(), "media-server");
    }
}
