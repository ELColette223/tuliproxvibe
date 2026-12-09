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
fn mixer_media_catalog_collapses_equivalent_vod_candidates_by_identity() {
    let catalog = vec![
        PlaylistGroup {
            id: 10,
            title: "Provider A".intern(),
            channels: vec![video("Movie HD", Some(42), Some(2020))],
            xtream_cluster: XtreamCluster::Video,
        },
        PlaylistGroup {
            id: 20,
            title: "Provider B".intern(),
            channels: vec![video("Movie 4K", Some(42), Some(2020))],
            xtream_cluster: XtreamCluster::Video,
        },
    ];

    let catalog = mixer_media_catalog(catalog);

    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].channels.len(), 1);
    assert_eq!(catalog[0].channels[0].header.name.as_ref(), "Movie HD");
}

#[test]
fn mixer_media_catalog_keeps_distinct_episodes_with_an_inherited_series_tmdb_id() {
    use shared::model::{SeriesStreamDetailEpisodeProperties, SeriesStreamDetailProperties, SeriesStreamProperties};

    let provider_episodes = |input_name: &str, positions: &[(u32, u32, u32)]| {
        let input =
            ConfigInput { name: input_name.intern(), url: "https://provider.example".into(), ..Default::default() };
        let episodes = positions
            .iter()
            .map(|&(id, season, episode_num)| SeriesStreamDetailEpisodeProperties {
                id,
                season,
                episode_num,
                title: format!("Episode {season}-{episode_num}").into(),
                container_extension: "mp4".into(),
                ..Default::default()
            })
            .collect();
        let series = SeriesStreamProperties {
            tmdb: Some(9001),
            details: Some(SeriesStreamDetailProperties { year: None, seasons: None, episodes: Some(episodes) }),
            ..Default::default()
        };
        crate::parser::xtream::parse_xtream_series_info(
            &UUIDType::from_valid_uuid(input_name),
            &series,
            input_name,
            &"The Show".intern(),
            &input,
            None,
            0,
        )
        .expect("Xtream episode fixtures must parse")
    };

    let catalog = mixer_media_catalog(vec![
        PlaylistGroup {
            id: 1,
            title: "provider-a".intern(),
            channels: provider_episodes("provider-a", &[(101, 1, 1), (102, 1, 2), (201, 2, 1)]),
            xtream_cluster: XtreamCluster::Series,
        },
        PlaylistGroup {
            id: 2,
            title: "provider-b".intern(),
            channels: provider_episodes("provider-b", &[(501, 1, 1)]),
            xtream_cluster: XtreamCluster::Series,
        },
    ]);

    let selected = catalog
        .iter()
        .flat_map(|group| &group.channels)
        .map(|item| (item.header.input_name.as_ref(), item.header.input_stream_id.as_ref()))
        .collect::<Vec<_>>();
    assert_eq!(selected, [("provider-a", "101"), ("provider-a", "102"), ("provider-a", "201")]);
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
    let episode_identity = mixer_media_identity(&episode("The Show", 2, 5, Some(9001)));
    assert!(episode_identity.is_some());
    assert_eq!(episode_identity, mixer_media_identity(&episode("Alternate title", 2, 5, Some(9001))));
}
