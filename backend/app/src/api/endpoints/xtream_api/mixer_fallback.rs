use crate::api::model::AppState;
use shared::{
    defaults::TS_EXT,
    model::{MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistItemType, StreamProperties, XtreamPlaylistItem},
};
use std::sync::Arc;
use tuliprox_core::{
    mixer_qos_ranking::rank_mixer_candidates,
    model::{ConfigTarget, SourcesConfig},
    MixerQosClass,
};
use tuliprox_repository::read_mixer_live_candidate;

fn standard_ts(item: &XtreamPlaylistItem) -> bool {
    item.item_type == PlaylistItemType::Live
        && reqwest::Url::parse(&item.url)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.path().ends_with(TS_EXT))
        && !matches!(item.additional_properties.as_ref(), Some(StreamProperties::Live(properties))
            if !properties.direct_source.trim().is_empty())
}

/// Return only measured, sustainable alternatives for one unambiguously published Mixer channel.
/// These rows are never persisted; only the provider route fields change on the Target-owned row.
pub(super) async fn measured_ts_alternatives(
    state: &AppState,
    sources: &Arc<SourcesConfig>,
    target: &ConfigTarget,
    published: &XtreamPlaylistItem,
) -> Vec<XtreamPlaylistItem> {
    if !standard_ts(published) || !target.enabled {
        return Vec::new();
    }
    let Some(source_index) = sources.sources.iter().position(|source| {
        source.targets.iter().any(|configured| configured.id == target.id && configured.name == target.name)
    }) else {
        return Vec::new();
    };
    // A Mixer Target carries its mix; a legacy-bound Target names a source-local Mixer.
    let live: Vec<MixerLiveChannelDto> = if let Some(mix) = sources.mixer_target(&target.name) {
        mix.live.clone()
    } else {
        let Some(mixer_name) = sources.target_mixers.get(&target.name) else { return Vec::new() };
        let Some(mixer) = sources
            .mixers
            .get(source_index)
            .and_then(|mixers| mixers.iter().find(|mixer| mixer.enabled && mixer.name == *mixer_name))
        else {
            return Vec::new();
        };
        mixer.live.clone()
    };
    let is_representative = |candidate: &MixerLiveCandidateDto| {
        candidate.input == published.input_name && candidate.stream_id == published.input_stream_id
    };
    let mut definitions = live.iter().filter(|definition| {
        definition.name == published.name.as_ref() && definition.candidates.iter().any(is_representative)
    });
    let Some(definition) = definitions.next() else { return Vec::new() };
    if definitions.next().is_some() {
        return Vec::new();
    }
    let samples = state.mixer_measurements.read(sources, source_index, &definition.candidates);
    let mut alternatives = Vec::new();
    for (index, class) in rank_mixer_candidates(&samples).ranked {
        let candidate = &definition.candidates[index];
        if class == MixerQosClass::Insufficient || is_representative(candidate) {
            continue;
        }
        let Ok(Some((input, row, _))) =
            read_mixer_live_candidate(&state.app_config, sources, source_index, &candidate.input, &candidate.stream_id)
                .await
        else {
            continue;
        };
        if !standard_ts(&row)
            || !input.enabled
            || input.get_user_info().is_none()
            || state.maintenance.is_in_maintenance(&input.name)
        {
            continue;
        }
        alternatives.push(XtreamPlaylistItem {
            provider_id: row.provider_id,
            input_name: row.input_name,
            input_stream_id: row.input_stream_id,
            url: row.url,
            upstream_user_agent: row.upstream_user_agent,
            ..published.clone()
        });
    }
    if Arc::ptr_eq(sources, &state.app_config.sources.load_full()) {
        alternatives
    } else {
        Vec::new()
    }
}
