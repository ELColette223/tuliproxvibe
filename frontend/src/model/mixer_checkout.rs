//! In-memory Mixer checkout state. This module does not run probes or persist the draft.

use shared::model::{MixerDto, MixerLiveCandidateDto};
use std::{collections::HashSet, sync::Arc};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerCheckoutStep {
    Channels,
    Categories,
    Test,
    Confirmation,
}

/// Validation errors use zero-based positions in the current draft.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MixerCheckoutError {
    #[error("At least one live channel is required")]
    MissingChannels,
    #[error("Live channel {channel} does not exist")]
    UnknownChannel { channel: usize },
    #[error("Live channel {channel} needs a name")]
    MissingChannelName { channel: usize },
    #[error("Live channel {channel} needs at least one candidate")]
    MissingCandidates { channel: usize },
    #[error("Candidate {candidate} in live channel {channel} needs a stable stream ID")]
    MissingStreamId { channel: usize, candidate: usize },
    #[error("Candidate {candidate} in live channel {channel} is not from an input in this Source")]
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

#[derive(Debug, Clone)]
pub struct MixerCheckoutDraft {
    source_id: Arc<str>,
    allowed_inputs: HashSet<Arc<str>>,
    mixer: MixerDto,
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
            step: MixerCheckoutStep::Channels,
        }
    }

    pub fn source_id(&self) -> &str { &self.source_id }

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
        if self.mixer.live.is_empty() {
            return Err(MixerCheckoutError::MissingChannels);
        }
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
