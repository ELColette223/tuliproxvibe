use crate::{
    emby::EmbyCatalogClient, jellyfin::JellyfinCatalogClient, MediaServerCatalogClient, MediaServerEpisode,
    MediaServerError, MediaServerImageRef, MediaServerLibrary, MediaServerLibraryRef, MediaServerMovie,
    MediaServerPage, MediaServerPageRequest, MediaServerSeason, MediaServerSeries, MediaServerStatus,
    MediaServerStreamRef, MediaServerStreamResponse,
};

/// Statically dispatched catalog client for any supported media-server kind.
///
/// `MediaServerCatalogClient` is not object safe, so callers that only learn the
/// kind from configuration hold this enum instead of a trait object.
pub enum AnyMediaServerCatalogClient {
    Emby(EmbyCatalogClient),
    Jellyfin(JellyfinCatalogClient),
}

/// Forwards one trait method call to whichever client the enum holds.
macro_rules! dispatch {
    ($client:expr, $method:ident($($arg:expr),*)) => {
        match $client {
            AnyMediaServerCatalogClient::Emby(client) => client.$method($($arg),*).await,
            AnyMediaServerCatalogClient::Jellyfin(client) => client.$method($($arg),*).await,
        }
    };
}

impl MediaServerCatalogClient for AnyMediaServerCatalogClient {
    async fn discover(&self) -> Result<MediaServerStatus, MediaServerError> { dispatch!(self, discover()) }

    async fn list_libraries(&self) -> Result<Vec<MediaServerLibrary>, MediaServerError> {
        dispatch!(self, list_libraries())
    }

    async fn list_available_libraries(&self) -> Result<Vec<MediaServerLibrary>, MediaServerError> {
        dispatch!(self, list_available_libraries())
    }

    async fn list_movies(
        &self,
        library: &MediaServerLibraryRef,
        page: MediaServerPageRequest,
    ) -> Result<MediaServerPage<MediaServerMovie>, MediaServerError> {
        dispatch!(self, list_movies(library, page))
    }

    async fn list_series(
        &self,
        library: &MediaServerLibraryRef,
        page: MediaServerPageRequest,
    ) -> Result<MediaServerPage<MediaServerSeries>, MediaServerError> {
        dispatch!(self, list_series(library, page))
    }

    async fn list_seasons(
        &self,
        library: &MediaServerLibraryRef,
        page: MediaServerPageRequest,
    ) -> Result<MediaServerPage<MediaServerSeason>, MediaServerError> {
        dispatch!(self, list_seasons(library, page))
    }

    async fn list_episodes(
        &self,
        library: &MediaServerLibraryRef,
        page: MediaServerPageRequest,
    ) -> Result<MediaServerPage<MediaServerEpisode>, MediaServerError> {
        dispatch!(self, list_episodes(library, page))
    }

    async fn open_stream(
        &self,
        stream_ref: &MediaServerStreamRef,
        range: Option<&str>,
    ) -> Result<MediaServerStreamResponse, MediaServerError> {
        dispatch!(self, open_stream(stream_ref, range))
    }

    async fn open_image(&self, image_ref: &MediaServerImageRef) -> Result<MediaServerStreamResponse, MediaServerError> {
        dispatch!(self, open_image(image_ref))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{emby::client::EmbyClientSettings, MediaServerErrorKind, MediaServerHttpClient};
    use std::sync::Arc;

    const INPUT: &str = "any-client-input";
    const CLOSED_PORT_URL: &str = "http://127.0.0.1:1";

    fn http() -> MediaServerHttpClient { MediaServerHttpClient::new(reqwest::Client::new()) }

    fn emby_settings() -> EmbyClientSettings {
        EmbyClientSettings { token: Some("secret".to_string()), ..EmbyClientSettings::default() }
    }

    fn all_clients(url: &str) -> [(&'static str, AnyMediaServerCatalogClient); 2] {
        let name: Arc<str> = Arc::from(INPUT);
        [
            (
                "emby",
                AnyMediaServerCatalogClient::Emby(
                    EmbyCatalogClient::new(name.clone(), url, &emby_settings(), http()).expect("emby client"),
                ),
            ),
            (
                "jellyfin",
                AnyMediaServerCatalogClient::Jellyfin(
                    JellyfinCatalogClient::new(name, url, &emby_settings(), http()).expect("jellyfin client"),
                ),
            ),
        ]
    }

    fn foreign_stream_ref(provider: &str) -> MediaServerStreamRef {
        let (input_name, server_id, item_id): (Arc<str>, Arc<str>, Arc<str>) =
            (Arc::from(INPUT), Arc::from("server"), Arc::from("item"));
        match provider {
            "emby" => MediaServerStreamRef::Jellyfin { input_name, server_id, item_id, media_source_id: None },
            "jellyfin" => MediaServerStreamRef::Emby { input_name, server_id, item_id, media_source_id: None },
            _ => unreachable!("unknown test provider: {provider}"),
        }
    }

    #[tokio::test]
    async fn open_stream_routes_to_each_variant_and_rejects_foreign_refs() {
        for (provider, client) in all_clients(CLOSED_PORT_URL) {
            let err = client
                .open_stream(&foreign_stream_ref(provider), None)
                .await
                .err()
                .unwrap_or_else(|| panic!("{provider} accepted a foreign stream ref"));

            assert_eq!(err.kind, MediaServerErrorKind::MediaServerStreamOpenFailed, "{provider}");
            assert_eq!(err.provider, Some(provider));
        }
    }

    #[tokio::test]
    async fn discover_routes_to_each_variant_and_fails_without_panicking_on_closed_port() {
        for (provider, client) in all_clients(CLOSED_PORT_URL) {
            assert!(client.discover().await.is_err(), "{provider} discovery must fail on a closed port");
        }
    }
}
