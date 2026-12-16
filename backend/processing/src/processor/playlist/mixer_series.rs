//! Reconcile already resolved series from a single explicitly ordered Mixer feed.
use super::target::MediaInputPriorities;
use shared::{
    model::{
        PlaylistEntry, PlaylistGroup, PlaylistItem, PlaylistItemType, SeriesStreamDetailEpisodeProperties,
        SeriesStreamProperties, StreamProperties, XtreamCluster,
    },
    utils::Internable,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

type EpisodeSlot = (u32, u32);
type RowIndex = (usize, usize);

struct SeriesCard<'a> {
    row: RowIndex,
    parent: Arc<str>,
    input: &'a Arc<str>,
    properties: &'a SeriesStreamProperties,
}

struct ConfirmedEpisode<'a> {
    row: RowIndex,
    detail: &'a SeriesStreamDetailEpisodeProperties,
}

type ChildRows<'a> = HashMap<&'a str, Vec<(RowIndex, &'a PlaylistItem)>>;

#[derive(Default)]
struct UnionPlan {
    cards: HashMap<RowIndex, Vec<SeriesStreamDetailEpisodeProperties>>,
    reparent: HashMap<RowIndex, Arc<str>>,
    discarded: HashSet<RowIndex>,
}

fn series_rows(groups: &[PlaylistGroup]) -> impl Iterator<Item = (RowIndex, &PlaylistItem)> {
    groups.iter().enumerate().filter(|(_, group)| group.xtream_cluster == XtreamCluster::Series).flat_map(
        |(group_index, group)| {
            group.channels.iter().enumerate().map(move |(item_index, item)| ((group_index, item_index), item))
        },
    )
}

fn indexed_cards(groups: &[PlaylistGroup]) -> HashMap<u32, Vec<SeriesCard<'_>>> {
    let mut cards = HashMap::<_, Vec<_>>::new();
    for (row, item) in series_rows(groups) {
        if item.header.item_type != PlaylistItemType::SeriesInfo {
            continue;
        }
        if let Some(StreamProperties::Series(properties)) = &item.header.additional_properties {
            if let Some(tmdb) = properties.tmdb.filter(|id| *id != 0) {
                cards.entry(tmdb).or_default().push(SeriesCard {
                    row,
                    parent: item.get_uuid().intern(),
                    input: &item.header.input_name,
                    properties,
                });
            }
        }
    }
    cards
}

fn indexed_episodes(groups: &[PlaylistGroup]) -> ChildRows<'_> {
    let mut episodes = HashMap::<_, Vec<_>>::new();
    for (row, item) in series_rows(groups) {
        if item.header.item_type == PlaylistItemType::Series {
            episodes.entry(item.header.parent_code.as_ref()).or_default().push((row, item));
        }
    }
    episodes
}

fn order_cards(cards: &mut [SeriesCard<'_>], priorities: &MediaInputPriorities) -> Option<()> {
    if cards.len() < 2 {
        return None;
    }
    let mut mixer_index = None;
    let mut seen_inputs = HashSet::new();
    let mut positions = HashMap::new();
    for card in cards.iter() {
        let priority = priorities.get(card.input).copied().flatten()?;
        if *mixer_index.get_or_insert(priority.mixer) != priority.mixer || !seen_inputs.insert(card.input) {
            return None;
        }
        positions.insert(card.row, priority.position);
    }
    cards.sort_unstable_by_key(|card| positions[&card.row]);
    Some(())
}

/// The automatic path only accepts overlapping episodes with matching metadata that can
/// distinguish contradictory positions or versions. More complex cases need separate review.
fn equivalent(left: &SeriesStreamDetailEpisodeProperties, right: &SeriesStreamDetailEpisodeProperties) -> bool {
    !left.title.trim().is_empty()
        && left.title.trim().to_lowercase() == right.title.trim().to_lowercase()
        && left.tmdb.filter(|id| *id != 0) == right.tmdb.filter(|id| *id != 0)
        && left.release_date == right.release_date
        && left.duration_secs == right.duration_secs
        && left.duration == right.duration
        && left.audio == right.audio
        && left.video == right.video
}

fn collect_episodes<'a>(
    card: &SeriesCard<'a>,
    children: &[(RowIndex, &PlaylistItem)],
    selected: &mut BTreeMap<EpisodeSlot, ConfirmedEpisode<'a>>,
) -> Option<()> {
    let episodes = card.properties.details.as_ref()?.episodes.as_ref()?;
    let mut details = HashMap::new();
    for detail in episodes {
        if detail.id == 0
            || detail.episode_num == 0
            || details.insert((detail.season, detail.episode_num), detail).is_some()
        {
            return None;
        }
    }
    let mut seen_slots = HashSet::new();
    for &(row, item) in children {
        let Some(StreamProperties::Episode(episode)) = &item.header.additional_properties else { return None };
        let slot = (episode.season, episode.episode);
        if &item.header.input_name != card.input || !seen_slots.insert(slot) {
            return None;
        }
        let detail = *details.get(&slot)?;
        if episode.episode_id != detail.id || item.header.input_stream_id.parse::<u32>().ok() != Some(detail.id) {
            return None;
        }
        match selected.entry(slot) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(ConfirmedEpisode { row, detail });
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                if !equivalent(entry.get().detail, detail) {
                    return None;
                }
            }
        }
    }
    Some(())
}

fn plan_series<'a>(
    mut cards: Vec<SeriesCard<'a>>,
    episodes: &ChildRows<'a>,
    priorities: &MediaInputPriorities,
    plan: &mut UnionPlan,
) -> Option<()> {
    order_cards(&mut cards, priorities)?;
    let (canonical, alternatives) = cards.split_first()?;
    let mut selected = BTreeMap::new();
    let mut all_rows = Vec::new();
    for card in &cards {
        // The Target can keep a resolved card while filtering all of its episode rows.
        let children = episodes.get(card.parent.as_ref()).map(Vec::as_slice).unwrap_or_default();
        collect_episodes(card, children, &mut selected)?;
        all_rows.extend(children.iter().map(|(row, _)| *row));
    }
    if selected.is_empty() {
        return None;
    }
    let mut details = Vec::with_capacity(selected.len());
    for selection in selected.into_values() {
        let mut detail = selection.detail.clone();
        detail.direct_source = "".intern();
        details.push(detail);
        plan.reparent.insert(selection.row, Arc::clone(&canonical.parent));
    }
    plan.cards.insert(canonical.row, details);
    plan.discarded.extend(alternatives.iter().map(|card| card.row));
    let retained_rows = &plan.reparent;
    plan.discarded.extend(all_rows.into_iter().filter(|row| !retained_rows.contains_key(row)));
    Some(())
}

pub(super) fn merge_series(groups: &mut [PlaylistGroup], priorities: &MediaInputPriorities) {
    let mut plan = UnionPlan::default();
    {
        let cards_by_tmdb = indexed_cards(groups);
        let episodes = indexed_episodes(groups);
        for cards in cards_by_tmdb.into_values() {
            let _ = plan_series(cards, &episodes, priorities, &mut plan);
        }
    }
    if plan.cards.is_empty() {
        return;
    }
    for (group_index, group) in groups.iter_mut().enumerate() {
        let mut item_index = 0;
        group.channels.retain_mut(|item| {
            let row = (group_index, item_index);
            item_index += 1;
            if plan.discarded.contains(&row) {
                return false;
            }
            if let Some(parent) = plan.reparent.remove(&row) {
                item.header.parent_code = parent;
            }
            if let Some(episodes) = plan.cards.remove(&row) {
                if let Some(StreamProperties::Series(series)) = item.header.additional_properties.as_mut() {
                    if let Some(details) = series.details.as_mut() {
                        details.episodes = Some(episodes);
                        item.header.mixer_series_union = true;
                    }
                }
            }
            true
        });
    }
}
