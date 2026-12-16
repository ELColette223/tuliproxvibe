//! In-memory Mixer checkout state and save preparation. This module does not perform I/O.

use shared::model::{MixerDto, MixerLiveCandidateDto, SourcesConfigDto};
use std::{collections::HashSet, sync::Arc};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerCheckoutStep {
    Channels,
    Categories,
    Test,
    Confirmation,
}

impl MixerCheckoutStep {
    pub const ORDER: [Self; 4] = [Self::Channels, Self::Categories, Self::Test, Self::Confirmation];

    pub fn index(self) -> usize { self as usize }
}

/// Validation errors use zero-based positions in the current draft.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MixerCheckoutError {
    #[error("Live channel {channel} does not exist")]
    UnknownChannel { channel: usize },
    #[error("Live channel {channel} needs a name")]
    MissingChannelName { channel: usize },
    #[error("Live channel {channel} needs at least one candidate")]
    MissingCandidates { channel: usize },
    #[error("Candidate {candidate} in live channel {channel} needs a stable stream ID")]
    MissingStreamId { channel: usize, candidate: usize },
    #[error("Candidate {candidate} in live channel {channel} is not from an Input connected to the Mixer")]
    UnknownInput { channel: usize, candidate: usize },
    #[error("Candidate {candidate} in live channel {channel} duplicates an input and stream pair")]
    DuplicateCandidate { channel: usize, candidate: usize },
    #[error("Channel reference {reference} in category {category} does not name a live channel")]
    DanglingCategoryChannel { category: usize, reference: usize },
    #[error("Continuing without a probe is only possible from Test")]
    NotAtTest,
    #[error("Continuing from Test requires an explicit choice to proceed without a probe")]
    ExplicitContinueRequired,
    #[error("Confirmation is read-only; go back to edit the draft")]
    ReadOnlyConfirmation,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MixerCheckoutSaveError {
    #[error("Review the draft before saving")]
    NotAtConfirmation,
    #[error("The Source file revision is missing")]
    MissingRevision,
    #[error("The Source file changed since editing began")]
    StaleRevision,
    #[error("The draft does not match the selected Source")]
    InvalidSource,
    #[error("The Mixer needs a name that is not already used on this Source")]
    InvalidMixerName,
    #[error(transparent)]
    InvalidDraft(#[from] MixerCheckoutError),
}

pub struct MixerCheckoutSave {
    pub revision: String,
    pub sources: SourcesConfigDto,
}

#[derive(Debug, Clone)]
pub struct MixerCheckoutDraft {
    source_id: Arc<str>,
    allowed_inputs: HashSet<Arc<str>>,
    mixer: MixerDto,
    original_name: Option<String>,
    step: MixerCheckoutStep,
}

impl MixerCheckoutDraft {
    /// Bind a DTO to the caller's selected Source and its configured input names.
    /// The DTO may be incomplete until the caller advances through checkout.
    pub fn new(source_id: Arc<str>, allowed_inputs: impl IntoIterator<Item = Arc<str>>, mixer: MixerDto) -> Self {
        Self {
            source_id,
            allowed_inputs: allowed_inputs.into_iter().collect(),
            mixer,
            original_name: None,
            step: MixerCheckoutStep::Channels,
        }
    }

    /// Bind an existing saved Mixer to its original source and immutable identity.
    pub fn for_existing(
        source_id: Arc<str>,
        allowed_inputs: impl IntoIterator<Item = Arc<str>>,
        mixer: MixerDto,
    ) -> Self {
        let original_name = Some(mixer.name.clone());
        Self {
            source_id,
            allowed_inputs: allowed_inputs.into_iter().collect(),
            mixer,
            original_name,
            step: MixerCheckoutStep::Channels,
        }
    }

    pub fn source_id(&self) -> &str { &self.source_id }

    pub fn allows_input(&self, input: &str) -> bool { self.allowed_inputs.contains(input) }

    pub fn step(&self) -> MixerCheckoutStep { self.step }

    pub fn mixer(&self) -> &MixerDto { &self.mixer }

    /// Edit the DTO and return to the earliest step affected by the edit.
    /// Incomplete values are allowed while editing and checked when advancing.
    pub fn replace_mixer(&mut self, mixer: MixerDto) -> Result<(), MixerCheckoutError> {
        self.ensure_editable()?;
        if self.mixer.live != mixer.live || self.mixer.name != mixer.name || self.mixer.enabled != mixer.enabled {
            self.step = MixerCheckoutStep::Channels;
        } else if self.mixer.categories != mixer.categories && self.step == MixerCheckoutStep::Test {
            self.step = MixerCheckoutStep::Categories;
        }
        self.mixer = mixer;
        Ok(())
    }

    /// Append one candidate using `UiPlaylistItem.input_name` and `UiPlaylistItem.input_stream_id`.
    /// The stable identifiers are compared exactly and are not normalized or replaced by display fields.
    pub fn add_candidate(&mut self, channel: usize, input: &str, stream_id: &str) -> Result<(), MixerCheckoutError> {
        self.ensure_editable()?;
        let live = self.mixer.live.get(channel).ok_or(MixerCheckoutError::UnknownChannel { channel })?;
        let candidate = live.candidates.len();
        self.validate_candidate_identity(channel, candidate, input, stream_id)?;
        if live.candidates.iter().any(|entry| entry.input.as_ref() == input && entry.stream_id.as_ref() == stream_id) {
            return Err(MixerCheckoutError::DuplicateCandidate { channel, candidate });
        }
        self.mixer.live[channel]
            .candidates
            .push(MixerLiveCandidateDto { input: Arc::from(input), stream_id: Arc::from(stream_id) });
        self.step = MixerCheckoutStep::Channels;
        Ok(())
    }

    /// Check the current editing step and advance one step, leaving the draft unchanged on error.
    pub fn advance(&mut self) -> Result<MixerCheckoutStep, MixerCheckoutError> {
        self.step = match self.step {
            MixerCheckoutStep::Channels => {
                self.validate_channels()?;
                MixerCheckoutStep::Categories
            }
            MixerCheckoutStep::Categories => {
                self.validate_categories()?;
                MixerCheckoutStep::Test
            }
            MixerCheckoutStep::Test => return Err(MixerCheckoutError::ExplicitContinueRequired),
            MixerCheckoutStep::Confirmation => return Err(MixerCheckoutError::ReadOnlyConfirmation),
        };
        Ok(self.step)
    }

    /// Explicitly review the valid DTO without running a probe or claiming any test result.
    pub fn continue_without_probe(&mut self) -> Result<MixerCheckoutStep, MixerCheckoutError> {
        if self.step != MixerCheckoutStep::Test {
            return Err(MixerCheckoutError::NotAtTest);
        }
        self.validate_channels()?;
        self.validate_categories()?;
        self.step = MixerCheckoutStep::Confirmation;
        Ok(self.step)
    }

    /// Prepare an explicit Confirmation write without mutating the loaded snapshot or Targets.
    pub fn prepare_save(
        &self,
        sources: &SourcesConfigDto,
        selected_source: usize,
        draft_revision: Option<&str>,
        current_revision: Option<&str>,
    ) -> Result<MixerCheckoutSave, MixerCheckoutSaveError> {
        if self.step != MixerCheckoutStep::Confirmation {
            return Err(MixerCheckoutSaveError::NotAtConfirmation);
        }
        let revision =
            draft_revision.filter(|value| !value.is_empty()).ok_or(MixerCheckoutSaveError::MissingRevision)?;
        let current =
            current_revision.filter(|value| !value.is_empty()).ok_or(MixerCheckoutSaveError::MissingRevision)?;
        if revision != current {
            return Err(MixerCheckoutSaveError::StaleRevision);
        }
        let source = sources.sources.get(selected_source).ok_or(MixerCheckoutSaveError::InvalidSource)?;
        // A candidate names a registered Input wired into the Mixer, which may belong to another Source.
        // Which Inputs are wired is enforced by the draft's allowed inputs.
        let unregistered_input = self
            .mixer
            .live
            .iter()
            .flat_map(|channel| &channel.candidates)
            .any(|candidate| !sources.inputs.iter().any(|input| input.name == candidate.input));
        if self.source_id.parse::<usize>().ok() != Some(selected_source) || unregistered_input {
            return Err(MixerCheckoutSaveError::InvalidSource);
        }
        if self.mixer.name.trim().is_empty() {
            return Err(MixerCheckoutSaveError::InvalidMixerName);
        }
        let mixer_index = if let Some(original_name) = &self.original_name {
            if self.mixer.name != *original_name {
                return Err(MixerCheckoutSaveError::InvalidMixerName);
            }
            let mut matches = source.mixers.iter().enumerate().filter(|(_, mixer)| mixer.name == *original_name);
            let (index, _) = matches.next().ok_or(MixerCheckoutSaveError::InvalidMixerName)?;
            if matches.next().is_some() {
                return Err(MixerCheckoutSaveError::InvalidMixerName);
            }
            Some(index)
        } else {
            if source.mixers.iter().any(|mixer| mixer.name == self.mixer.name) {
                return Err(MixerCheckoutSaveError::InvalidMixerName);
            }
            None
        };
        self.validate_channels()?;
        self.validate_categories()?;
        let mut sources = sources.clone();
        if let Some(index) = mixer_index {
            sources.sources[selected_source].mixers[index] = self.mixer.clone();
        } else {
            sources.sources[selected_source].mixers.push(self.mixer.clone());
        }
        Ok(MixerCheckoutSave { revision: revision.to_owned(), sources })
    }

    /// Browse any editing step. Entering Confirmation through the header still requires
    /// a valid draft; browsing Test does not start a probe or validate unrelated channels.
    pub fn open_step(&mut self, step: MixerCheckoutStep) -> Result<MixerCheckoutStep, MixerCheckoutError> {
        if step == MixerCheckoutStep::Confirmation {
            self.validate_channels()?;
            self.validate_categories()?;
        }
        self.step = step;
        Ok(step)
    }

    /// Move back one step without discarding any selections; return `None` at Channels.
    pub fn back(&mut self) -> Option<MixerCheckoutStep> {
        self.step = match self.step {
            MixerCheckoutStep::Channels => return None,
            MixerCheckoutStep::Categories => MixerCheckoutStep::Channels,
            MixerCheckoutStep::Test => MixerCheckoutStep::Categories,
            MixerCheckoutStep::Confirmation => MixerCheckoutStep::Test,
        };
        Some(self.step)
    }

    fn ensure_editable(&self) -> Result<(), MixerCheckoutError> {
        if self.step == MixerCheckoutStep::Confirmation {
            Err(MixerCheckoutError::ReadOnlyConfirmation)
        } else {
            Ok(())
        }
    }

    fn validate_candidate_identity(
        &self,
        channel: usize,
        candidate: usize,
        input: &str,
        stream_id: &str,
    ) -> Result<(), MixerCheckoutError> {
        if stream_id.trim().is_empty() {
            return Err(MixerCheckoutError::MissingStreamId { channel, candidate });
        }
        if input.trim().is_empty() || !self.allowed_inputs.contains(input) {
            return Err(MixerCheckoutError::UnknownInput { channel, candidate });
        }
        Ok(())
    }

    fn validate_channels(&self) -> Result<(), MixerCheckoutError> {
        for (channel, live) in self.mixer.live.iter().enumerate() {
            if live.name.trim().is_empty() {
                return Err(MixerCheckoutError::MissingChannelName { channel });
            }
            if live.candidates.is_empty() {
                return Err(MixerCheckoutError::MissingCandidates { channel });
            }
            let mut seen = HashSet::with_capacity(live.candidates.len());
            for (candidate, entry) in live.candidates.iter().enumerate() {
                self.validate_candidate_identity(channel, candidate, &entry.input, &entry.stream_id)?;
                if !seen.insert((entry.input.as_ref(), entry.stream_id.as_ref())) {
                    return Err(MixerCheckoutError::DuplicateCandidate { channel, candidate });
                }
            }
        }
        Ok(())
    }

    fn validate_categories(&self) -> Result<(), MixerCheckoutError> {
        let channels: HashSet<_> = self.mixer.live.iter().map(|live| live.name.as_str()).collect();
        for (category, definition) in self.mixer.categories.iter().enumerate() {
            for (reference, name) in definition.channels.iter().enumerate() {
                if !channels.contains(name.as_str()) {
                    return Err(MixerCheckoutError::DanglingCategoryChannel { category, reference });
                }
            }
        }
        Ok(())
    }
}
