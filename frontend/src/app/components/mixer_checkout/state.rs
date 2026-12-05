use crate::{
    error::Error,
    model::mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
};
use shared::model::{
    MixerCategoryDto, MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto, PlaylistItemType, SourcesConfigDto,
    UiPlaylistItem, XtreamCluster,
};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone, PartialEq)]
pub(super) struct SourceChoice {
    pub inputs: Vec<Arc<str>>,
    pub targets: Vec<String>,
}

pub(super) fn source_choices(config: &SourcesConfigDto) -> Vec<SourceChoice> {
    let registered: HashSet<&str> = config.inputs.iter().map(|input| input.name.as_ref()).collect();
    config
        .sources
        .iter()
        .map(|source| {
            let mut seen = HashSet::new();
            SourceChoice {
                inputs: source
                    .inputs
                    .iter()
                    .filter(|name| {
                        !name.trim().is_empty() && registered.contains(name.as_ref()) && seen.insert((*name).clone())
                    })
                    .cloned()
                    .collect(),
                targets: source.targets.iter().map(|target| target.name.clone()).collect(),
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
    Loading,
    Ready(Vec<CatalogRow>),
    Failed,
}

pub(super) struct CatalogRow {
    pub pair: MixerLiveCandidateDto,
    pub title: Arc<str>,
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
    draft: Option<MixerCheckoutDraft>,
    generation: u64,
    pub request: Option<CatalogRequest>,
    pub catalog: Catalog,
    pub picked: Option<usize>,
}

impl CheckoutState {
    pub fn draft(&self) -> Option<&MixerCheckoutDraft> { self.draft.as_ref() }

    pub fn select_source(&mut self, index: Option<usize>, sources: &[SourceChoice]) {
        let selected = index.and_then(|index| sources.get(index).map(|source| (index, source)));
        self.source = selected.map(|(index, _)| index);
        self.draft = selected.map(|(index, source)| {
            MixerCheckoutDraft::new(Arc::from(index.to_string()), source.inputs.iter().cloned(), MixerDto::default())
        });
        self.clear_input();
    }

    pub fn clear_input(&mut self) {
        self.request = None;
        self.catalog = Catalog::Idle;
        self.picked = None;
    }

    pub fn load_input(&mut self, input: &str, sources: &[SourceChoice]) -> Option<CatalogRequest> {
        if self.draft.as_ref()?.step() != MixerCheckoutStep::Channels {
            return None;
        }
        let input = sources.get(self.source?)?.inputs.iter().find(|name| name.as_ref() == input)?.clone();
        self.generation += 1;
        let request = CatalogRequest { generation: self.generation, input };
        self.request = Some(request.clone());
        self.catalog = Catalog::Loading;
        self.picked = None;
        Some(request)
    }

    pub fn complete_catalog(&mut self, request: &CatalogRequest, result: Result<Vec<UiPlaylistItem>, Error>) -> bool {
        // Source changes clear the request; selecting the same input later still gets a new generation.
        if self.request.as_ref() != Some(request) || !matches!(self.catalog, Catalog::Loading) {
            return false;
        }
        self.catalog = result.map_or(Catalog::Failed, |rows| {
            let mut seen = HashSet::new();
            Catalog::Ready(
                rows.into_iter()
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
                    .collect(),
            )
        });
        true
    }

    pub fn pick_candidate(&mut self, generation: u64, index: usize) {
        if self.request.as_ref().is_some_and(|request| request.generation == generation) {
            self.picked = match &self.catalog {
                Catalog::Ready(rows) if index < rows.len() => Some(index),
                _ => None,
            };
        }
    }

    pub fn picked_pair(&self) -> Option<&MixerLiveCandidateDto> {
        match &self.catalog {
            Catalog::Ready(rows) => rows.get(self.picked?).map(|row| &row.pair),
            _ => None,
        }
    }

    pub fn edit(&mut self, edit: Edit) -> Result<(), CheckoutIssue> {
        if self.draft.as_ref().is_some_and(|draft| draft.step() == MixerCheckoutStep::Confirmation) {
            return Err(MixerCheckoutError::ReadOnlyConfirmation.into());
        }
        if let Edit::AddCandidate(channel, generation) = edit {
            if self.request.as_ref().is_some_and(|request| request.generation == generation) {
                if let (Some(pair), Some(draft)) = (self.picked_pair().cloned(), self.draft.as_mut()) {
                    draft.add_candidate(channel, &pair.input, &pair.stream_id)?;
                }
            }
            return Ok(());
        }
        let Some(draft) = self.draft.as_mut() else { return Ok(()) };
        let mut next = draft.mixer().clone();
        match edit {
            Edit::MixerName(name) => next.name = name,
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
            Edit::AddCandidate(..) => unreachable!("handled against the current catalog"),
        }
        draft.replace_mixer(next)?;
        Ok(())
    }

    pub fn navigate(&mut self, navigation: Navigation) -> Result<MixerCheckoutStep, CheckoutIssue> {
        let Some(draft) = self.draft.as_mut() else { return Ok(MixerCheckoutStep::Channels) };
        match navigation {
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
                Ok(draft.advance()?)
            }
            Navigation::Back => Ok(draft.back().unwrap_or(MixerCheckoutStep::Channels)),
            Navigation::ContinueWithoutTest => Ok(draft.continue_without_probe()?),
        }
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
