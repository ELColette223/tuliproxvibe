use crate::{
    error::Error,
    model::mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
    services::{MixerProbeFailure, MixerProbeMetrics},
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
    Ready(std::rc::Rc<CatalogMatches>),
    Forbidden,
    Failed,
}

#[derive(Default)]
pub(super) struct InputCatalog {
    pub catalog: Catalog,
    pub request: Option<CatalogRequest>,
}

/// Checkout-local identity; removing a channel never reuses its callbacks for a different one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ChannelId(u64);

impl std::fmt::Display for ChannelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
}

#[derive(PartialEq)]
pub(super) struct CatalogRow {
    pub pair: MixerLiveCandidateDto,
    pub title: Arc<str>,
}

/// Local indexes into the full saved catalog, in its original order. An empty query borrows
/// the catalog directly; a nonempty query scans it once, not on scroll or a channel switch.
pub(super) struct CatalogMatches {
    rows: std::rc::Rc<Vec<CatalogRow>>,
    matched: Option<Vec<usize>>,
}

impl CatalogMatches {
    pub fn new(rows: std::rc::Rc<Vec<CatalogRow>>, query: &str) -> Self {
        let query = query.trim().to_lowercase();
        let matched = (!query.is_empty()).then(|| {
            rows.iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    (row.title.to_lowercase().contains(&query) || row.pair.stream_id.to_lowercase().contains(&query))
                        .then_some(index)
                })
                .collect()
        });
        Self { rows, matched }
    }

    fn refilter(&self, query: &str) -> Self { Self::new(self.rows.clone(), query) }

    pub fn len(&self) -> usize { self.matched.as_ref().map_or(self.rows.len(), Vec::len) }

    pub fn is_empty(&self) -> bool { self.len() == 0 }

    pub fn catalog_is_empty(&self) -> bool { self.rows.is_empty() }

    pub fn get(&self, index: usize) -> Option<&CatalogRow> {
        self.rows.get(match &self.matched {
            Some(matched) => *matched.get(index)?,
            None => index,
        })
    }

    pub fn row_index(&self, stream_id: &str) -> Option<usize> {
        if let Some(matched) = &self.matched {
            matched.iter().position(|&index| self.rows[index].pair.stream_id.as_ref() == stream_id)
        } else {
            self.rows.iter().position(|row| row.pair.stream_id.as_ref() == stream_id)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Previous,
    Next,
}

impl Direction {
    fn adjacent(self, index: usize, count: usize) -> Option<usize> {
        match self {
            Self::Previous => index.checked_sub(1),
            Self::Next => index.checked_add(1).filter(|&next| next < count),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct ProbeAttempt {
    generation: u64,
    pub source_index: usize,
    pub candidate: MixerLiveCandidateDto,
    pub revision: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeStatus {
    Idle,
    Queued,
    Running,
    Ready(MixerProbeMetrics),
    Failed(MixerProbeFailure),
}

impl ProbeStatus {
    pub fn pending(self) -> bool { matches!(self, Self::Queued | Self::Running) }
}

pub(super) enum Edit {
    MixerName(String),
    AddChannel,
    SelectChannel(ChannelId),
    BeginChannelName(ChannelId),
    FinishChannelName(ChannelId),
    RenameChannel(ChannelId, String),
    DeleteChannel(ChannelId),
    SetCandidate(ChannelId, u64, MixerLiveCandidateDto, bool),
    RemoveCandidate(ChannelId, MixerLiveCandidateDto),
    MoveCandidate(ChannelId, MixerLiveCandidateDto, Direction),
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
    Open(MixerCheckoutStep),
    ContinueWithoutTest,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CheckoutIssue {
    Draft(MixerCheckoutError),
    MissingMixerName,
    DuplicateChannelName(usize),
    MissingCategoryName(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusHint {
    MixerName,
    Channel,
    Catalog,
    Origins,
    Category(usize),
}

impl CheckoutIssue {
    pub fn focus_hint(&self) -> Option<FocusHint> {
        match self {
            Self::MissingMixerName => Some(FocusHint::MixerName),
            Self::MissingCategoryName(index)
            | Self::Draft(MixerCheckoutError::DanglingCategoryChannel { category: index, .. }) => {
                Some(FocusHint::Category(*index))
            }
            Self::DuplicateChannelName(_) | Self::Draft(MixerCheckoutError::MissingChannelName { .. }) => {
                Some(FocusHint::Channel)
            }
            Self::Draft(MixerCheckoutError::MissingCandidates { .. }) => Some(FocusHint::Catalog),
            _ => self.invalid_channel().map(|_| FocusHint::Origins),
        }
    }

    fn invalid_step(&self) -> Option<MixerCheckoutStep> {
        match self {
            Self::MissingMixerName | Self::DuplicateChannelName(_) => Some(MixerCheckoutStep::Channels),
            Self::MissingCategoryName(_) | Self::Draft(MixerCheckoutError::DanglingCategoryChannel { .. }) => {
                Some(MixerCheckoutStep::Categories)
            }
            _ => self.invalid_channel().map(|_| MixerCheckoutStep::Channels),
        }
    }

    fn invalid_channel(&self) -> Option<usize> {
        match self {
            Self::DuplicateChannelName(channel)
            | Self::Draft(
                MixerCheckoutError::MissingChannelName { channel }
                | MixerCheckoutError::MissingCandidates { channel }
                | MixerCheckoutError::UnknownInput { channel, .. }
                | MixerCheckoutError::MissingStreamId { channel, .. }
                | MixerCheckoutError::DuplicateCandidate { channel, .. },
            ) => Some(*channel),
            _ => None,
        }
    }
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
    input_catalogs: HashMap<Arc<str>, InputCatalog>,
    catalog_query: String,
    browsing_catalogs: bool,
    channel_ids: Vec<ChannelId>,
    active_channel_id: Option<ChannelId>,
    editing_channel_name: Option<ChannelId>,
    selected_test_channel: Option<ChannelId>,
    probe_entries: Vec<(ProbeAttempt, ProbeStatus)>,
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
        let mut state = Self { source: source_index, is_existing, draft: Some(draft), ..Self::default() };
        state.channel_ids = (0..state.draft.as_ref().map_or(0, |draft| draft.mixer().live.len()))
            .map(|_| state.new_channel_id())
            .collect();
        state.active_channel_id = state.channel_ids.first().copied();
        state
    }

    fn new_channel_id(&mut self) -> ChannelId {
        self.generation += 1;
        ChannelId(self.generation)
    }

    fn channel_index(&self, id: ChannelId) -> Option<usize> { self.channel_ids.iter().position(|key| *key == id) }

    pub fn channels(&self) -> impl Iterator<Item = (ChannelId, &MixerLiveChannelDto)> {
        self.channel_ids.iter().copied().zip(self.draft.iter().flat_map(|draft| &draft.mixer().live))
    }

    pub fn active_channel(&self) -> Option<(ChannelId, &MixerLiveChannelDto)> {
        let id = self.active_channel_id?;
        Some((id, self.draft.as_ref()?.mixer().live.get(self.channel_index(id)?)?))
    }

    pub fn editing_channel_name(&self) -> Option<ChannelId> { self.editing_channel_name }

    pub fn channel_position(&self) -> Option<(usize, usize)> {
        Some((self.channel_index(self.active_channel_id?)? + 1, self.channel_ids.len()))
    }

    pub fn adjacent_channel(&self, direction: Direction) -> Option<ChannelId> {
        let index = self.channel_index(self.active_channel_id?)?;
        self.channel_ids.get(direction.adjacent(index, self.channel_ids.len())?).copied()
    }

    pub fn catalog_query(&self) -> &str { &self.catalog_query }

    pub fn set_catalog_query(&mut self, query: String) {
        if query.trim().to_lowercase() != self.catalog_query.trim().to_lowercase() {
            for catalog in self.input_catalogs.values_mut() {
                if let Catalog::Ready(matches) = &mut catalog.catalog {
                    *matches = std::rc::Rc::new(matches.refilter(&query));
                }
            }
        }
        self.catalog_query = query;
    }

    pub fn open_catalogs(&mut self) {
        if self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Channels) {
            self.browsing_catalogs = true;
        }
    }

    /// Queue each unopened catalog during an explicit browse or a global search. Already
    /// loaded catalogs and errors retain their state; a failed card can be retried separately.
    pub fn queue_requested_catalogs(
        &mut self,
        inputs: &[Arc<str>],
        registered: impl Fn(&str) -> bool,
    ) -> Vec<CatalogRequest> {
        if (!self.browsing_catalogs && self.catalog_query.trim().is_empty())
            || self.draft.as_ref().is_none_or(|draft| draft.step() != MixerCheckoutStep::Channels)
        {
            return Vec::new();
        }
        inputs
            .iter()
            .filter_map(|input| {
                if self.input_catalog(input).is_some() {
                    return None;
                }
                self.load_connected_catalog(input, registered(input))
            })
            .collect()
    }

    pub fn start_catalog_request(&mut self, request: &CatalogRequest) -> bool {
        let Some(catalog) = self.input_catalogs.get_mut(&request.input) else { return false };
        if catalog.request.as_ref() != Some(request) || !matches!(catalog.catalog, Catalog::Loading) {
            return false;
        }
        if self.draft.as_ref().is_none_or(|draft| draft.step() != MixerCheckoutStep::Channels) {
            // The operator left Channels before this queued read started. Reopening it can retry.
            self.input_catalogs.remove(&request.input);
            return false;
        }
        true
    }

    #[cfg(test)]
    pub fn select_source(&mut self, index: Option<usize>, sources: &[SourceChoice]) {
        let selected = index.and_then(|index| sources.get(index).map(|source| (index, source)));
        self.source = selected.map(|(index, _)| index);
        self.is_existing = false;
        self.draft = selected.map(|(index, source)| {
            MixerCheckoutDraft::new(Arc::from(index.to_string()), source.inputs.iter().cloned(), MixerDto::default())
        });
        self.channel_ids.clear();
        self.active_channel_id = None;
        self.selected_test_channel = None;
        self.editing_channel_name = None;
        self.browsing_catalogs = false;
        self.catalog_query.clear();
        self.clear_input();
        self.clear_probes();
    }

    pub fn clear_input(&mut self) { self.input_catalogs.clear(); }

    pub fn input_catalog(&self, input: &str) -> Option<&InputCatalog> { self.input_catalogs.get(input) }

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
            return None;
        }
        self.generation += 1;
        let request = CatalogRequest { generation: self.generation, input: input.clone() };
        let catalog = self.input_catalogs.entry(input).or_default();
        catalog.catalog = Catalog::Loading;
        catalog.request = Some(request.clone());
        Some(request)
    }

    pub fn complete_catalog(&mut self, request: &CatalogRequest, result: Result<Vec<UiPlaylistItem>, Error>) -> bool {
        let Some(catalog) = self.input_catalogs.get_mut(&request.input) else { return false };
        if catalog.request.as_ref() != Some(request) || !matches!(catalog.catalog, Catalog::Loading) {
            return false;
        }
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
                Catalog::Ready(std::rc::Rc::new(CatalogMatches::new(std::rc::Rc::new(rows), &self.catalog_query)))
            }
        };
        true
    }

    fn current_catalog_contains(&self, pair: &MixerLiveCandidateDto, generation: u64) -> bool {
        self.input_catalog(&pair.input).is_some_and(|catalog| {
            catalog.request.as_ref().is_some_and(|request| request.generation == generation)
                && matches!(&catalog.catalog, Catalog::Ready(matches) if matches.rows.iter().any(|row| row.pair == *pair))
        })
    }

    pub fn origin_title(&self, candidate: &MixerLiveCandidateDto) -> Option<&str> {
        let Catalog::Ready(matches) = &self.input_catalog(&candidate.input)?.catalog else { return None };
        matches.rows.iter().find(|row| row.pair == *candidate && !row.title.is_empty()).map(|row| row.title.as_ref())
    }

    pub fn test_channel_id(&self) -> Option<ChannelId> {
        self.selected_test_channel.filter(|id| self.channel_ids.contains(id)).or(self.active_channel_id)
    }

    pub fn select_test_channel(&mut self, id: ChannelId) {
        if self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Test)
            && self.channel_index(id).is_some()
        {
            self.selected_test_channel = Some(id);
        }
    }

    pub fn test_channel(&self, id: ChannelId) -> Option<&MixerLiveChannelDto> {
        self.draft.as_ref()?.mixer().live.get(self.channel_index(id)?)
    }

    fn candidate_probe_source(&self, candidate: &MixerLiveCandidateDto, sources: &[SourceChoice]) -> Option<usize> {
        let draft = self.draft.as_ref()?;
        if !draft.allows_input(&candidate.input) {
            return None;
        }
        let index = probe_source_index(sources, self.source, draft.mixer(), &candidate.input)?;
        sources.get(index)?.inputs.contains(&candidate.input).then_some(index)
    }

    pub fn can_test_candidate(&self, candidate: &MixerLiveCandidateDto, sources: &[SourceChoice]) -> bool {
        self.candidate_probe_source(candidate, sources).is_some()
    }

    pub fn probe_status(
        &self,
        candidate: &MixerLiveCandidateDto,
        revision: Option<&str>,
        sources: &[SourceChoice],
    ) -> ProbeStatus {
        let Some(index) = self.candidate_probe_source(candidate, sources) else { return ProbeStatus::Idle };
        self.probe_entries
            .iter()
            .find(|(attempt, _)| {
                attempt.source_index == index
                    && &attempt.candidate == candidate
                    && Some(attempt.revision.as_str()) == revision
            })
            .map_or(ProbeStatus::Idle, |(_, status)| *status)
    }

    pub fn queue_probes(
        &mut self,
        channel: ChannelId,
        candidate: Option<&MixerLiveCandidateDto>,
        revision: Option<&str>,
        sources: &[SourceChoice],
    ) -> Vec<ProbeAttempt> {
        let Some(revision) = revision.filter(|value| !value.is_empty()) else { return Vec::new() };
        if self.draft.as_ref().is_none_or(|draft| draft.step() != MixerCheckoutStep::Test) {
            return Vec::new();
        }
        if self.test_channel_id() != Some(channel) {
            return Vec::new();
        }
        let Some(channel) = self.test_channel(channel) else { return Vec::new() };
        let mut seen = HashSet::new();
        let selected = channel
            .candidates
            .iter()
            .filter(|origin| candidate.is_none_or(|wanted| wanted == *origin))
            .filter(|origin| seen.insert((origin.input.as_ref(), origin.stream_id.as_ref())))
            .filter_map(|origin| {
                self.candidate_probe_source(origin, sources).map(|source_index| (source_index, origin.clone()))
            })
            .collect::<Vec<_>>();
        let mut queued = Vec::new();
        for (source_index, candidate) in selected {
            let previous = self.probe_entries.iter().position(|(attempt, _)| {
                attempt.source_index == source_index && attempt.candidate == candidate && attempt.revision == revision
            });
            if previous.is_some_and(|index| self.probe_entries[index].1.pending()) {
                continue;
            }
            self.generation += 1;
            let attempt =
                ProbeAttempt { generation: self.generation, source_index, candidate, revision: revision.to_owned() };
            let entry = (attempt.clone(), ProbeStatus::Queued);
            if let Some(index) = previous {
                self.probe_entries[index] = entry;
            } else {
                self.probe_entries.push(entry);
            }
            queued.push(attempt);
        }
        queued
    }

    pub fn start_probe(&mut self, attempt: &ProbeAttempt) -> bool {
        let Some((_, status)) = self.probe_entries.iter_mut().find(|(current, _)| current == attempt) else {
            return false;
        };
        if *status != ProbeStatus::Queued {
            return false;
        }
        *status = ProbeStatus::Running;
        true
    }

    #[cfg(test)]
    pub fn begin_probe(
        &mut self,
        candidate: &MixerLiveCandidateDto,
        revision: Option<&str>,
        sources: &[SourceChoice],
    ) -> Option<ProbeAttempt> {
        let channel = self.test_channel_id()?;
        let attempt = self.queue_probes(channel, Some(candidate), revision, sources).pop()?;
        self.start_probe(&attempt).then_some(attempt)
    }

    pub fn complete_probe(
        &mut self,
        attempt: &ProbeAttempt,
        result: Result<MixerProbeMetrics, MixerProbeFailure>,
    ) -> bool {
        let Some((_, status)) = self.probe_entries.iter_mut().find(|(current, _)| current == attempt) else {
            return false;
        };
        if !status.pending() {
            return false;
        }
        *status = match result {
            Ok(metrics) => ProbeStatus::Ready(metrics),
            Err(failure) => ProbeStatus::Failed(failure),
        };
        true
    }

    pub fn clear_probes(&mut self) { self.probe_entries.clear(); }

    pub fn edit(&mut self, edit: Edit) -> Result<(), CheckoutIssue> {
        if self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Confirmation) {
            return Err(MixerCheckoutError::ReadOnlyConfirmation.into());
        }
        let at_channels = self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Channels);
        let active_index = |state: &Self, id| {
            (at_channels && state.active_channel_id == Some(id)).then(|| state.channel_index(id)).flatten()
        };
        match edit {
            Edit::SelectChannel(id) => {
                if at_channels && self.channel_index(id).is_some() && self.active_channel_id != Some(id) {
                    self.active_channel_id = Some(id);
                    self.editing_channel_name = None;
                }
                return Ok(());
            }
            Edit::BeginChannelName(id) => {
                if active_index(self, id).is_some() {
                    self.editing_channel_name = Some(id);
                }
                return Ok(());
            }
            Edit::FinishChannelName(id) => {
                if at_channels && self.editing_channel_name == Some(id) {
                    self.editing_channel_name = None;
                }
                return Ok(());
            }
            _ => (),
        }
        if let Edit::SetCandidate(channel, generation, ref pair, selected) = edit {
            let Some(index) = active_index(self, channel) else { return Ok(()) };
            if !self.current_catalog_contains(pair, generation) {
                return Ok(());
            }
            let Some(draft) = self.draft.as_mut().filter(|draft| draft.step() == MixerCheckoutStep::Channels) else {
                return Ok(());
            };
            let present = draft.mixer().live[index].candidates.contains(pair);
            if selected && !present {
                draft.add_candidate(index, &pair.input, &pair.stream_id)?;
            } else if !selected && present {
                let mut next = draft.mixer().clone();
                next.live[index].candidates.retain(|candidate| candidate != pair);
                draft.replace_mixer(next)?;
            }
            return Ok(());
        }
        let Some(mut next) = self.draft.as_ref().map(|draft| draft.mixer().clone()) else { return Ok(()) };
        match edit {
            Edit::SetCandidate(..)
            | Edit::SelectChannel(_)
            | Edit::BeginChannelName(_)
            | Edit::FinishChannelName(_) => {
                return Ok(());
            }
            Edit::MixerName(name) if at_channels && !self.is_existing => next.name = name,
            Edit::MixerName(_) => return Ok(()),
            Edit::AddChannel if at_channels => {
                let id = self.new_channel_id();
                self.channel_ids.push(id);
                self.active_channel_id = Some(id);
                self.editing_channel_name = Some(id);
                next.live.push(MixerLiveChannelDto { name: String::new(), candidates: vec![] });
            }
            Edit::AddChannel => return Ok(()),
            Edit::RenameChannel(id, name) => {
                if let Some(index) = active_index(self, id) {
                    next.live[index].name = name;
                }
            }
            Edit::DeleteChannel(id) => {
                if let Some(index) = active_index(self, id) {
                    self.channel_ids.remove(index);
                    next.live.remove(index);
                    self.active_channel_id = self.channel_ids.get(index).or_else(|| self.channel_ids.last()).copied();
                    self.editing_channel_name = None;
                }
            }
            Edit::RemoveCandidate(id, pair) => {
                if let Some(index) = active_index(self, id) {
                    next.live[index].candidates.retain(|candidate| *candidate != pair);
                }
            }
            Edit::MoveCandidate(id, pair, direction) => {
                if let Some(index) = active_index(self, id) {
                    let candidates = &mut next.live[index].candidates;
                    if let Some(from) = candidates.iter().position(|candidate| *candidate == pair) {
                        if let Some(to) = direction.adjacent(from, candidates.len()) {
                            candidates.swap(from, to);
                        }
                    }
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
        let Some(draft) = self.draft.as_mut() else { return Ok(()) };
        draft.replace_mixer(next)?;
        Ok(())
    }

    pub fn navigate(&mut self, navigation: Navigation) -> Result<MixerCheckoutStep, CheckoutIssue> {
        let Some(draft) = self.draft.as_mut() else { return Ok(MixerCheckoutStep::Channels) };
        let previous = draft.step();
        let result = move_to_step(draft, navigation);
        self.editing_channel_name = None;
        if let Err(issue) = &result {
            if let Some(step) = issue.invalid_step() {
                draft.open_step(step)?;
            }
            if let Some(&id) = issue.invalid_channel().and_then(|index| self.channel_ids.get(index)) {
                self.active_channel_id = Some(id);
                if issue.focus_hint() == Some(FocusHint::Channel) {
                    self.editing_channel_name = Some(id);
                }
            }
        }
        if previous == MixerCheckoutStep::Test && draft.step() != MixerCheckoutStep::Test {
            self.clear_probes();
            self.selected_test_channel = None;
        }
        result
    }
}

fn move_to_step(draft: &mut MixerCheckoutDraft, navigation: Navigation) -> Result<MixerCheckoutStep, CheckoutIssue> {
    let validate_names = |step: MixerCheckoutStep, mixer: &MixerDto| {
        if step == MixerCheckoutStep::Channels || step == MixerCheckoutStep::Confirmation {
            if mixer.name.trim().is_empty() {
                return Err(CheckoutIssue::MissingMixerName);
            }
            let mut names = HashSet::new();
            for (index, channel) in mixer.live.iter().enumerate() {
                if !channel.name.trim().is_empty() && !names.insert(&channel.name) {
                    return Err(CheckoutIssue::DuplicateChannelName(index));
                }
            }
        }
        if step == MixerCheckoutStep::Categories || step == MixerCheckoutStep::Confirmation {
            if let Some(index) = mixer.categories.iter().position(|category| category.name.trim().is_empty()) {
                return Err(CheckoutIssue::MissingCategoryName(index));
            }
        }
        Ok(())
    };
    let next = match navigation {
        Navigation::Next => {
            validate_names(draft.step(), draft.mixer())?;
            draft.advance()?
        }
        Navigation::Back => draft.back().unwrap_or(MixerCheckoutStep::Channels),
        Navigation::Open(step) => {
            if step == MixerCheckoutStep::Confirmation {
                validate_names(step, draft.mixer())?;
            }
            draft.open_step(step)?
        }
        Navigation::ContinueWithoutTest => {
            validate_names(MixerCheckoutStep::Confirmation, draft.mixer())?;
            draft.continue_without_probe()?
        }
    };
    Ok(next)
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
