use super::*;
use shared::{
    model::{
        MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistGroup, PlaylistItem, PlaylistItemHeader, PlaylistItemType,
        XtreamCluster,
    },
    utils::Internable,
};
use std::sync::Arc;

fn candidate(input: &str, stream_id: &str) -> MixerLiveCandidateDto {
    MixerLiveCandidateDto { input: Arc::from(input), stream_id: Arc::from(stream_id) }
}

fn item(input: &str, stream_id: &str, name: &str, item_type: PlaylistItemType, cluster: XtreamCluster) -> PlaylistItem {
    PlaylistItem {
        header: PlaylistItemHeader {
            name: name.intern(),
            input_name: input.intern(),
            input_stream_id: stream_id.intern(),
            item_type,
            xtream_cluster: cluster,
            ..Default::default()
        },
    }
}

fn live(input: &str, stream_id: &str, name: &str) -> PlaylistItem {
    item(input, stream_id, name, PlaylistItemType::Live, XtreamCluster::Live)
}

#[test]
fn mixer_live_catalog_publishes_one_named_live_channel_from_the_first_available_candidate() {
    let source = vec![
        PlaylistGroup {
            id: 10,
            title: "Provider A".intern(),
            channels: vec![live("provider-a", "100", "Sports HD")],
            xtream_cluster: XtreamCluster::Live,
        },
        PlaylistGroup {
            id: 20,
            title: "Provider B".intern(),
            channels: vec![live("provider-b", "200", "Sports Backup")],
            xtream_cluster: XtreamCluster::Live,
        },
    ];
    let definition = MixerLiveChannelDto {
        name: "Sports".to_string(),
        candidates: vec![candidate("provider-b", "200"), candidate("provider-a", "100")],
    };

    let catalog = mixer_live_catalog(&source, &[definition]);

    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].title.as_ref(), "Mixer");
    assert_eq!(catalog[0].channels.len(), 1);
    assert_eq!(catalog[0].channels[0].header.name.as_ref(), "Sports");
    assert_eq!(catalog[0].channels[0].header.input_name.as_ref(), "provider-b");
    assert_eq!(catalog[0].channels[0].header.input_stream_id.as_ref(), "200");
}

#[test]
fn mixer_live_catalog_replaces_only_live_groups_and_keeps_vod_groups() {
    let source = vec![
        PlaylistGroup {
            id: 10,
            title: "Provider Live".intern(),
            channels: vec![live("provider-a", "100", "Sports HD")],
            xtream_cluster: XtreamCluster::Live,
        },
        PlaylistGroup {
            id: 20,
            title: "Movies".intern(),
            channels: vec![item("provider-a", "300", "Movie", PlaylistItemType::Video, XtreamCluster::Video)],
            xtream_cluster: XtreamCluster::Video,
        },
    ];
    let definition =
        MixerLiveChannelDto { name: "Sports".to_string(), candidates: vec![candidate("provider-a", "100")] };

    let catalog = replace_live_with_mixer_catalog(source, &[definition]);

    assert_eq!(catalog.len(), 2);
    assert_eq!(catalog[0].title.as_ref(), "Movies");
    assert_eq!(catalog[0].xtream_cluster, XtreamCluster::Video);
    assert_eq!(catalog[1].title.as_ref(), "Mixer");
    assert_eq!(catalog[1].channels[0].header.name.as_ref(), "Sports");
}
