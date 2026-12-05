use super::*;
use shared::{
    model::{
        EpisodeStreamProperties, PlaylistItem, PlaylistItemHeader, PlaylistItemType, StreamProperties,
        VideoStreamProperties, XtreamCluster,
    },
    utils::Internable,
};

fn video(title: &str, tmdb: Option<u32>, year: Option<u32>) -> PlaylistItem {
    let mut properties = VideoStreamProperties { tmdb, year, ..Default::default() };
    properties.name = title.intern();
    PlaylistItem {
        header: PlaylistItemHeader {
            name: title.intern(),
            item_type: PlaylistItemType::Video,
            xtream_cluster: XtreamCluster::Video,
            additional_properties: Some(StreamProperties::Video(Box::new(properties))),
            ..Default::default()
        },
    }
}

fn episode(series: &str, season: u32, episode: u32, tmdb: Option<u32>) -> PlaylistItem {
    PlaylistItem {
        header: PlaylistItemHeader {
            name: series.intern(),
            item_type: PlaylistItemType::Series,
            xtream_cluster: XtreamCluster::Series,
            additional_properties: Some(StreamProperties::Episode(Box::new(EpisodeStreamProperties {
                episode,
                season,
                episode_id: 0,
                added: None,
                release_date: None,
                series_release_date: None,
                plot: None,
                tmdb,
                movie_image: "".intern(),
                container_extension: "".intern(),
                video: None,
                audio: None,
            }))),
            ..Default::default()
        },
    }
}

#[test]
fn mixer_media_identity_prefers_tmdb_and_falls_back_to_normalized_metadata() {
    assert_eq!(mixer_media_identity(&video("Movie [4K]", Some(42), Some(2020))), Some("vod:tmdb:42".to_string()));
    assert_eq!(
        mixer_media_identity(&video("  The   Movie ", None, Some(2020))),
        Some("vod:title:the movie:2020".to_string())
    );
    assert_eq!(
        mixer_media_identity(&episode("The Show", 2, 5, None)),
        Some("episode:title:the show:s02:e05".to_string())
    );
    assert_eq!(mixer_media_identity(&episode("The Show", 2, 5, Some(9001))), Some("episode:tmdb:9001".to_string()));
}
