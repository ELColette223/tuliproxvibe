use super::*;
use shared::{
    model::{
        MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistGroup, PlaylistItem, PlaylistItemHeader, PlaylistItemType,
        UUIDType, XtreamCluster,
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

fn live_catalog_fixture() -> ([PlaylistGroup; 2], MixerLiveChannelDto) {
    let mut provider_a = live("provider-a", "100", "Sports HD");
    provider_a.header.uuid = UUIDType::from_valid_uuid("00000000-0000-4000-8000-000000000001");
    let mut provider_b = live("provider-b", "100", "Sports Backup");
    provider_b.header.uuid = UUIDType::from_valid_uuid("00000000-0000-4000-8000-000000000002");
    let source = [
        PlaylistGroup {
            id: 10,
            title: "Provider A".intern(),
            channels: vec![provider_a],
            xtream_cluster: XtreamCluster::Live,
        },
        PlaylistGroup {
            id: 20,
            title: "Provider B".intern(),
            channels: vec![provider_b],
            xtream_cluster: XtreamCluster::Live,
        },
    ];
    let definition = MixerLiveChannelDto {
        name: "Sports".to_string(),
        candidates: vec![
            candidate("provider-b", "999"),
            candidate("provider-b", "100"),
            candidate("provider-a", "100"),
        ],
    };
    (source, definition)
}

#[test]
fn mixer_live_catalog_resolves_original_candidates_in_configured_order() {
    let (source, definition) = live_catalog_fixture();

    let resolved = resolve_mixer_live_candidates(&source, &definition).collect::<Vec<_>>();

    assert_eq!(resolved.len(), 2);
    assert!(std::ptr::eq(resolved[0], &raw const source[1].channels[0]));
    assert!(std::ptr::eq(resolved[1], &raw const source[0].channels[0]));
    assert_eq!(resolved[0].header.uuid, UUIDType::from_valid_uuid("00000000-0000-4000-8000-000000000002"));
    assert_eq!(resolved[1].header.uuid, UUIDType::from_valid_uuid("00000000-0000-4000-8000-000000000001"));
}

#[test]
fn mixer_live_catalog_omits_non_live_and_missing_candidates() {
    let source = [
        PlaylistGroup {
            id: 10,
            title: "Live".intern(),
            channels: vec![item("provider-a", "100", "Movie", PlaylistItemType::Video, XtreamCluster::Video)],
            xtream_cluster: XtreamCluster::Live,
        },
        PlaylistGroup {
            id: 20,
            title: "Movies".intern(),
            channels: vec![live("provider-a", "200", "Sports HD")],
            xtream_cluster: XtreamCluster::Video,
        },
    ];
    let definition = MixerLiveChannelDto {
        name: "Sports".to_string(),
        candidates: vec![
            candidate("provider-a", "100"),
            candidate("provider-a", "200"),
            candidate("provider-a", "300"),
        ],
    };

    assert!(resolve_mixer_live_candidates(&source, &definition).next().is_none());
    assert!(mixer_live_catalog(&source, &[definition]).is_empty());
}

#[test]
fn mixer_live_catalog_publishes_one_named_live_channel_from_the_first_available_candidate() {
    let (source, definition) = live_catalog_fixture();

    let catalog = mixer_live_catalog(&source, &[definition]);

    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].title.as_ref(), "Mixer");
    assert_eq!(catalog[0].channels.len(), 1);
    let published = &catalog[0].channels[0].header;
    let original = &source[1].channels[0].header;
    assert_eq!(published.name.as_ref(), "Sports");
    assert_eq!(published.input_name.as_ref(), "provider-b");
    assert_eq!(published.input_stream_id.as_ref(), "100");
    assert_eq!(published.uuid, original.uuid);
    assert_eq!(original.name.as_ref(), "Sports Backup");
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
