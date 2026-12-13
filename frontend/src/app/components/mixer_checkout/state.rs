use crate::{
    error::Error,
    model::mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
    services::MixerProbeMetrics,
};
use shared::model::{
    MixerCategoryDto, MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistItemType, SourcesConfigDto,
    UiPlaylistItem, XtreamCluster,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, PartialEq)]
pub(super) struct SourceChoice {
    source_key: String,
    pub inputs: Vec<Arc<str>>,
    #[cfg(test)]
    pub mixers: Vec<MixerDto>,
}

pub(super) fn source_choices(config: &SourcesConfigDto) -> Vec<SourceChoice> {
    let registered: HashSet<&str> =
        config.inputs.iter().filter(|input| input.input_type.is_xtream()).map(|input| input.name.as_ref()).collect();
    config
        .sources
        .iter()
        .map(|source| {
            let mut seen = HashSet::new();
            SourceChoice {
                source_key: source.source_key.clone(),
                inputs: source
                    .inputs
                    .iter()
                    .filter(|name| {
                        !name.trim().is_empty() && registered.contains(name.as_ref()) && seen.insert((*name).clone())
                    })
                    .cloned()
                    .collect(),
                #[cfg(test)]
                mixers: source.mixers.clone(),
            }
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CatalogRequest {
    pub generation: u64,
    pub input: Arc<str>,
}

#[derive(Default)]
pub(super) enum Catalog {
    #[default]
    Idle,
    Unsaved,
    Loading,
    Ready(std::rc::Rc<Vec<CatalogRow>>),
    Forbidden,
    Failed,
}

#[derive(Default)]
pub(super) struct InputCatalog {
    pub catalog: Catalog,
    pub request: Option<CatalogRequest>,
    pub picked: Option<MixerLiveCandidateDto>,
}

#[derive(PartialEq)]
pub(super) struct CatalogRow {
    pub pair: MixerLiveCandidateDto,
    pub title: Arc<str>,
}

pub(super) fn catalog_matches<'a>(rows: &'a [CatalogRow], query: &str, limit: usize) -> Vec<&'a CatalogRow> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .filter(|row| {
            query.is_empty()
                || row.title.to_lowercase().contains(&query)
                || row.pair.stream_id.to_lowercase().contains(&query)
        })
        .take(limit)
        .collect()
}

#[derive(Clone, PartialEq)]
pub(super) struct ProbeAttempt {
    generation: u64,
    pub source_index: usize,
    pub candidate: MixerLiveCandidateDto,
    pub revision: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeFailure {
    StaleScope,
    Forbidden,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeStatus {
    Idle,
    Running,
    Ready(MixerProbeMetrics),
    Failed(ProbeFailure),
}

pub(super) enum Edit {
    MixerName(String),
    AddChannel,
    ChannelName(usize, String),
    RemoveChannel(usize),
    AddCandidate(usize, u64),
    RemoveCandidate(usize, usize),
    AddCategory,
    CategoryName(usize, String),
    RemoveCategory(usize),
    AssignChannel(usize, String),
    RemoveAssignment(usize, usize),
}

#[derive(Clone, Copy)]
pub(super) enum Navigation {
    Next,
    Back,
    Reopen(MixerCheckoutStep),
    ContinueWithoutTest,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CheckoutIssue {
    Draft(MixerCheckoutError),
    MissingMixerName,
    DuplicateChannelName(usize),
    MissingCategoryName(usize),
}

impl From<MixerCheckoutError> for CheckoutIssue {
    fn from(error: MixerCheckoutError) -> Self { Self::Draft(error) }
}

#[derive(Default)]
pub(super) struct CheckoutState {
    pub source: Option<usize>,
    is_existing: bool,
    draft: Option<MixerCheckoutDraft>,
    generation: u64,
    pub active_input: Option<Arc<str>>,
    pub input_catalogs: HashMap<Arc<str>, InputCatalog>,
    active_probe: Option<ProbeAttempt>,
    probe_results: Vec<(MixerLiveCandidateDto, ProbeStatus)>,
}

impl CheckoutState {
    pub fn draft(&self) -> Option<&MixerCheckoutDraft> { self.draft.as_ref() }

    pub fn start_with_mixer(
        source_index: Option<usize>,
        is_existing: bool,
        mixer: Option<MixerDto>,
        inputs: Vec<Arc<str>>,
    ) -> Self {
        let source_id = Arc::from(source_index.map_or_else(String::new, |index| index.to_string()));
        let mixer = mixer.unwrap_or_default();
        let draft = if is_existing {
            MixerCheckoutDraft::for_existing(source_id, inputs, mixer)
        } else {
            MixerCheckoutDraft::new(source_id, inputs, mixer)
        };
        Self { source: source_index, is_existing, draft: Some(draft), ..Self::default() }
    }

    #[cfg(test)]
    pub fn select_source(&mut self, index: Option<usize>, sources: &[SourceChoice]) {
        let selected = index.and_then(|index| sources.get(index).map(|source| (index, source)));
        self.source = selected.map(|(index, _)| index);
        self.is_existing = false;
        self.draft = selected.map(|(index, source)| {
            MixerCheckoutDraft::new(Arc::from(index.to_string()), source.inputs.iter().cloned(), MixerDto::default())
        });
        self.clear_input();
        self.clear_probes();
    }

    pub fn clear_input(&mut self) {
        self.active_input = None;
        self.input_catalogs.clear();
    }

    pub fn input_catalog(&self, input: &str) -> Option<&InputCatalog> { self.input_catalogs.get(input) }

    pub fn active_catalog(&self) -> Option<&InputCatalog> {
        self.active_input.as_deref().and_then(|input| self.input_catalogs.get(input))
    }

    #[cfg(test)]
    pub fn load_input(&mut self, input: &str, sources: &[SourceChoice]) -> Option<CatalogRequest> {
        if self.draft.as_ref()?.step() != MixerCheckoutStep::Channels {
            return None;
        }
        if !self.draft.as_ref()?.allows_input(input) {
            return None;
        }
        let registered = sources.iter().any(|source| source.inputs.iter().any(|name| name.as_ref() == input));
        self.load_connected_catalog(input, registered)
    }

    pub fn load_connected_catalog(&mut self, input: &str, registered: bool) -> Option<CatalogRequest> {
        if self
            .draft
            .as_ref()
            .is_none_or(|draft| draft.step() != MixerCheckoutStep::Channels || !draft.allows_input(input))
        {
            return None;
        }
        let input: Arc<str> = input.into();
        if !registered {
            self.input_catalogs.entry(input).or_default().catalog = Catalog::Unsaved;
            return None;
        }
        if self
            .input_catalogs
            .get(&input)
            .is_some_and(|catalog| matches!(catalog.catalog, Catalog::Loading | Catalog::Ready(_)))
        {
            self.active_input = Some(input);
            return None;
        }
        let picked = self.input_catalogs.get(&input).and_then(|catalog| catalog.picked.clone());
        self.active_input = Some(input.clone());
        self.input_catalogs.entry(input.clone()).or_default();
        self.generation += 1;
        let request = CatalogRequest { generation: self.generation, input: input.clone() };
        let catalog = self.input_catalogs.entry(input).or_default();
        catalog.catalog = Catalog::Loading;
        catalog.request = Some(request.clone());
        catalog.picked = picked;
        Some(request)
    }

    pub fn complete_catalog(&mut self, request: &CatalogRequest, result: Result<Vec<UiPlaylistItem>, Error>) -> bool {
        let Some(catalog) = self.input_catalogs.get_mut(&request.input) else { return false };
        if catalog.request.as_ref() != Some(request) || !matches!(catalog.catalog, Catalog::Loading) {
            return false;
        }
        let picked = catalog.picked.take();
        catalog.catalog = match result {
            Err(Error::Forbidden(_) | Error::Unauthorized) => Catalog::Forbidden,
            Err(_) => Catalog::Failed,
            Ok(rows) => {
                let mut seen = HashSet::new();
                let rows: Vec<_> = rows
                    .into_iter()
                    .filter(|row| {
                        row.item_type == PlaylistItemType::Live
                            && row.xtream_cluster == XtreamCluster::Live
                            && row.input_name == request.input
                            && !row.input_stream_id.trim().is_empty()
                            && seen.insert(row.input_stream_id.clone())
                    })
                    .map(|row| CatalogRow {
                        pair: MixerLiveCandidateDto { input: row.input_name, stream_id: row.input_stream_id },
                        title: if row.title.is_empty() { row.name } else { row.title },
                    })
                    .collect();
                catalog.picked = picked.filter(|picked| rows.iter().any(|row| row.pair == *picked));
                Catalog::Ready(std::rc::Rc::new(rows))
            }
        };
        true
    }

    pub fn pick_candidate(&mut self, candidate: &MixerLiveCandidateDto) {
        let Some(catalog) = self.input_catalogs.get_mut(&candidate.input) else { return };
        let Catalog::Ready(rows) = &catalog.catalog else { return };
        if rows.iter().any(|row| &row.pair == candidate) {
            self.active_input = Some(candidate.input.clone());
            catalog.picked = Some(candidate.clone());
        }
    }

    pub fn picked_pair(&self) -> Option<&MixerLiveCandidateDto> { self.active_catalog()?.picked.as_ref() }

    pub fn origin_title(&self, candidate: &MixerLiveCandidateDto) -> Option<&str> {
        let Catalog::Ready(rows) = &self.input_catalog(&candidate.input)?.catalog else { return None };
        rows.iter().find(|row| row.pair == *candidate && !row.title.is_empty()).map(|row| row.title.as_ref())
    }

    pub fn probe_running(&self) -> bool { self.active_probe.is_some() }

    pub fn can_test_candidate(&self, candidate: &MixerLiveCandidateDto, sources: &[SourceChoice]) -> bool {
        self.draft.as_ref().is_some_and(|draft| {
            probe_source_index(sources, self.source, draft.mixer(), &candidate.input)
                .and_then(|index| sources.get(index))
                .is_some_and(|source| source.inputs.contains(&candidate.input))
        })
    }

    pub fn probe_status(&self, candidate: &MixerLiveCandidateDto) -> ProbeStatus {
        if self.active_probe.as_ref().is_some_and(|attempt| &attempt.candidate == candidate) {
            ProbeStatus::Running
        } else {
            self.probe_results
                .iter()
                .find(|(pair, _)| pair == candidate)
                .map_or(ProbeStatus::Idle, |(_, status)| *status)
        }
    }

    pub fn begin_probe(
        &mut self,
        candidate: &MixerLiveCandidateDto,
        revision: Option<&str>,
        sources: &[SourceChoice],
    ) -> Option<ProbeAttempt> {
        let revision = revision.filter(|value| !value.is_empty())?;
        let draft = self.draft.as_ref()?;
        if self.probe_running()
            || draft.step() != MixerCheckoutStep::Test
            || !draft.mixer().live.iter().any(|channel| channel.candidates.contains(candidate))
        {
            return None;
        }
        let source_index = probe_source_index(sources, self.source, draft.mixer(), &candidate.input)?;
        self.generation += 1;
        let attempt = ProbeAttempt {
            generation: self.generation,
            source_index,
            candidate: candidate.clone(),
            revision: revision.to_owned(),
        };
        self.active_probe = Some(attempt.clone());
        Some(attempt)
    }

    pub fn complete_probe(&mut self, attempt: &ProbeAttempt, result: Result<MixerProbeMetrics, Error>) -> bool {
        if self.active_probe.as_ref() != Some(attempt) {
            return false;
        }
        self.active_probe = None;
        let status = match result {
            Ok(metrics) => ProbeStatus::Ready(metrics),
            Err(Error::PreconditionFailed(_) | Error::PreconditionRequired(_)) => {
                ProbeStatus::Failed(ProbeFailure::StaleScope)
            }
            Err(Error::Unauthorized | Error::Forbidden(_)) => ProbeStatus::Failed(ProbeFailure::Forbidden),
            Err(_) => ProbeStatus::Failed(ProbeFailure::Failed),
        };
        if let Some((_, previous)) = self.probe_results.iter_mut().find(|(pair, _)| pair == &attempt.candidate) {
            *previous = status;
        } else {
            self.probe_results.push((attempt.candidate.clone(), status));
        }
        true
    }

    pub fn clear_probes(&mut self) {
        self.active_probe = None;
        self.probe_results.clear();
    }

    pub fn edit(&mut self, edit: Edit) -> Result<(), CheckoutIssue> {
        if self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Confirmation) {
            return Err(MixerCheckoutError::ReadOnlyConfirmation.into());
        }
        if let Edit::AddCandidate(channel, generation) = edit {
            if self
                .active_catalog()
                .and_then(|catalog| catalog.request.as_ref())
                .is_some_and(|request| request.generation == generation)
            {
                if let (Some(pair), Some(draft)) = (self.picked_pair().cloned(), self.draft.as_mut()) {
                    draft.add_candidate(channel, &pair.input, &pair.stream_id)?;
                }
            }
            return Ok(());
        }
        let Some(draft) = self.draft.as_mut() else { return Ok(()) };
        let mut next = draft.mixer().clone();
        match edit {
            Edit::AddCandidate(..) => return Ok(()),
            Edit::MixerName(name) if !self.is_existing => next.name = name,
            Edit::MixerName(_) => return Ok(()),
            Edit::AddChannel => next.live.push(MixerLiveChannelDto { name: String::new(), candidates: vec![] }),
            Edit::ChannelName(index, name) => {
                if let Some(channel) = next.live.get_mut(index) {
                    channel.name = name;
                }
            }
            Edit::RemoveChannel(index) => remove_at(&mut next.live, index),
            Edit::RemoveCandidate(channel, index) => {
                if let Some(channel) = next.live.get_mut(channel) {
                    remove_at(&mut channel.candidates, index);
                }
            }
            Edit::AddCategory => next.categories.push(MixerCategoryDto { name: String::new(), channels: vec![] }),
            Edit::CategoryName(index, name) => {
                if let Some(category) = next.categories.get_mut(index) {
                    category.name = name;
                }
            }
            Edit::RemoveCategory(index) => remove_at(&mut next.categories, index),
            Edit::AssignChannel(category, name) => {
                if !name.is_empty() && next.live.iter().any(|channel| channel.name == name) {
                    if let Some(category) = next.categories.get_mut(category) {
                        if !category.channels.contains(&name) {
                            category.channels.push(name);
                        }
                    }
                }
            }
            Edit::RemoveAssignment(category, index) => {
                if let Some(category) = next.categories.get_mut(category) {
                    remove_at(&mut category.channels, index);
                }
            }
        }
        draft.replace_mixer(next)?;
        Ok(())
    }

    pub fn navigate(&mut self, navigation: Navigation) -> Result<MixerCheckoutStep, CheckoutIssue> {
        let Some(draft) = self.draft.as_mut() else { return Ok(MixerCheckoutStep::Channels) };
        let previous = draft.step();
        let next = match navigation {
            Navigation::Next => {
                match draft.step() {
                    MixerCheckoutStep::Channels => {
                        if draft.mixer().name.trim().is_empty() {
                            return Err(CheckoutIssue::MissingMixerName);
                        }
                        let mut names = HashSet::new();
                        for (index, channel) in draft.mixer().live.iter().enumerate() {
                            if !channel.name.trim().is_empty() && !names.insert(&channel.name) {
                                return Err(CheckoutIssue::DuplicateChannelName(index));
                            }
                        }
                    }
                    MixerCheckoutStep::Categories => {
                        if let Some(index) =
                            draft.mixer().categories.iter().position(|category| category.name.trim().is_empty())
                        {
                            return Err(CheckoutIssue::MissingCategoryName(index));
                        }
                    }
                    _ => {}
                }
                draft.advance()?
            }
            Navigation::Back => draft.back().unwrap_or(MixerCheckoutStep::Channels),
            Navigation::Reopen(step) => draft.reopen(step)?,
            Navigation::ContinueWithoutTest => draft.continue_without_probe()?,
        };
        if previous == MixerCheckoutStep::Test && next != MixerCheckoutStep::Test {
            self.clear_probes();
        }
        Ok(next)
    }
}

/// Preserve the original measurement scope for Source-local Inputs. A foreign Input can use the
/// existing probe endpoint only when one saved canvas wire identifies its Source unambiguously.
fn probe_source_index(
    sources: &[SourceChoice],
    owner: Option<usize>,
    mixer: &MixerDto,
    input: &Arc<str>,
) -> Option<usize> {
    if owner.and_then(|index| sources.get(index)).is_some_and(|source| source.inputs.contains(input)) {
        return owner;
    }
    let mut wires = mixer.input_refs.iter().filter(|wire| &wire.input_name == input);
    let Some(wire) = wires.next().filter(|wire| !wire.source_key.is_empty()) else { return owner };
    if wires.next().is_some() {
        return owner;
    }
    let mut matching = sources.iter().enumerate().filter(|(_, source)| source.source_key == wire.source_key);
    let Some((index, source)) = matching.next() else { return owner };
    if matching.next().is_none() && source.inputs.contains(input) {
        Some(index)
    } else {
        owner
    }
}

fn remove_at<T>(items: &mut Vec<T>, index: usize) {
    if index < items.len() {
        items.remove(index);
    }
}

#[cfg(test)]
#[path = "state.test.rs"]
mod tests;
