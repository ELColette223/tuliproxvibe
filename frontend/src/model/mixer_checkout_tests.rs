use super::mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutSaveError, MixerCheckoutStep};
use shared::model::{
    ConfigInputDto, ConfigSourceDto, ConfigTargetDto, MixerCategoryDto, MixerDto, MixerLiveCandidateDto,
    MixerLiveChannelDto, SourcesConfigDto, UiPlaylistItem,
};
use std::sync::Arc;

fn candidate(input: &str, stream_id: &str) -> UiPlaylistItem {
    UiPlaylistItem {
        virtual_id: 42,
        provider_id: Arc::from("display-id"),
        title: Arc::from("Display title"),
        input_name: Arc::from(input),
        input_stream_id: Arc::from(stream_id),
        ..UiPlaylistItem::default()
    }
}

fn draft() -> MixerCheckoutDraft {
    MixerCheckoutDraft::new(
        Arc::from("source-a"),
        [Arc::from("input-a"), Arc::from("input-b")],
        MixerDto {
            name: "Sports Mix".to_owned(),
            live: vec![MixerLiveChannelDto { name: "Sports".to_owned(), candidates: vec![] }],
            ..MixerDto::default()
        },
    )
}

fn ready_draft() -> MixerCheckoutDraft {
    let mut draft = draft();
    let item = candidate("input-a", "abc");
    draft.add_candidate(0, &item.input_name, &item.input_stream_id).unwrap();
    draft
}

fn saved_sources() -> SourcesConfigDto {
    let mut existing = ready_draft().mixer().clone();
    existing.name = "Existing Mix".to_owned();
    SourcesConfigDto {
        inputs: ["input-a", "input-b", "input-c"]
            .map(|name| ConfigInputDto { name: Arc::from(name), ..Default::default() })
            .to_vec(),
        sources: vec![
            ConfigSourceDto {
                source_key: String::new(),
                inputs: vec![Arc::from("input-c")],
                mixers: vec![],
                targets: vec![ConfigTargetDto { name: "Other Target".to_owned(), ..Default::default() }],
            },
            ConfigSourceDto {
                source_key: String::new(),
                inputs: vec![Arc::from("input-a"), Arc::from("input-b")],
                mixers: vec![existing],
                targets: vec![ConfigTargetDto {
                    name: "Published Target".to_owned(),
                    mixer: Some("Existing Mix".to_owned()),
                    ..Default::default()
                }],
            },
        ],
        ..Default::default()
    }
}

/// A new "Sports Mix" draft on Source 1 whose connected Inputs are `allowed`.
fn draft_on_source(allowed: [&str; 2]) -> MixerCheckoutDraft {
    MixerCheckoutDraft::new(
        Arc::from("1"),
        allowed.map(Arc::from),
        MixerDto {
            name: "Sports Mix".to_owned(),
            live: vec![MixerLiveChannelDto { name: "Sports".to_owned(), candidates: vec![] }],
            ..MixerDto::default()
        },
    )
}

fn candidate_pairs(mixer: &MixerDto) -> Vec<(&str, &str)> {
    mixer.live[0].candidates.iter().map(|candidate| (candidate.input.as_ref(), candidate.stream_id.as_ref())).collect()
}

/// `saved_sources()` with stable Source keys and canvas wires on the existing Mixer: `input-a`
/// belongs to the Mixer's Source, `input-c` to the other Source.
fn wired_sources() -> SourcesConfigDto {
    use shared::model::MixerInputRefDto;

    let mut sources = saved_sources();
    sources.sources[0].source_key = "source-other".to_owned();
    sources.sources[1].source_key = "source-owner".to_owned();
    let existing = &mut sources.sources[1].mixers[0];
    existing.input_refs = vec![
        MixerInputRefDto { source_key: "source-owner".to_owned(), input_name: Arc::from("input-a") },
        MixerInputRefDto { source_key: "source-other".to_owned(), input_name: Arc::from("input-c") },
    ];
    existing.targets = vec!["Published Target".to_owned()];
    sources
}

fn draft_for_save() -> MixerCheckoutDraft {
    // The checkout represents the selected zero-based Source position as its draft identity.
    MixerCheckoutDraft::new(Arc::from("1"), [Arc::from("input-a"), Arc::from("input-b")], ready_draft().mixer().clone())
}

fn existing_draft() -> MixerCheckoutDraft {
    let mixer = saved_sources().sources[1].mixers[0].clone();
    MixerCheckoutDraft::for_existing(Arc::from("1"), [Arc::from("input-a"), Arc::from("input-b")], mixer)
}

fn confirm(draft: &mut MixerCheckoutDraft) {
    draft.advance().unwrap();
    draft.advance().unwrap();
    draft.continue_without_probe().unwrap();
}

#[test]
fn checkout_context_notifies_reviewers_of_a_new_snapshot_even_if_sources_are_equal() {
    use crate::app::ConfigContext;
    use shared::model::AppConfigDto;
    use std::rc::Rc;

    let received = AppConfigDto { sources: saved_sources(), ..AppConfigDto::default() };
    let initial = ConfigContext { config: Some(Rc::new(received.clone())), api_proxy: None };
    let refreshed = ConfigContext { config: Some(Rc::new(received)), api_proxy: None };
    // The provider's equality gate must deliver the Rc that owns the GET revision. A consumer
    // retaining `initial` cannot obtain a revision from ConfigService after the next GET.
    assert!(!(initial == refreshed), "equal DTOs hid the new revision-bearing config snapshot from checkout");
}

#[test]
fn save_command_is_available_only_in_confirmation() {
    let mut draft = draft_for_save();
    let sources = saved_sources();
    for step in [MixerCheckoutStep::Channels, MixerCheckoutStep::Categories, MixerCheckoutStep::Test] {
        assert_eq!(draft.step(), step);
        assert!(matches!(
            draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")),
            Err(MixerCheckoutSaveError::NotAtConfirmation)
        ));
        if step != MixerCheckoutStep::Test {
            draft.advance().unwrap();
        }
    }
    draft.continue_without_probe().unwrap();
    assert!(draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")).is_ok());
    assert_eq!(draft.back(), Some(MixerCheckoutStep::Test));
    assert!(matches!(
        draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")),
        Err(MixerCheckoutSaveError::NotAtConfirmation)
    ));
}

#[test]
fn save_command_refuses_missing_or_replaced_source_revision() {
    let mut draft = draft_for_save();
    draft.advance().unwrap();
    draft.advance().unwrap();
    draft.continue_without_probe().unwrap();
    let sources = saved_sources();
    assert!(matches!(
        draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r2")),
        Err(MixerCheckoutSaveError::StaleRevision)
    ));
    for (reviewed, current) in [(None, Some("sources-r1")), (Some("sources-r1"), None)] {
        assert!(matches!(
            draft.prepare_save(&sources, 1, reviewed, current),
            Err(MixerCheckoutSaveError::MissingRevision)
        ));
    }
    assert_eq!(draft.step(), MixerCheckoutStep::Confirmation);
    assert_eq!(draft.mixer().name, "Sports Mix");
}

#[test]
fn save_command_appends_only_the_mixer_without_changing_any_target() {
    let mut draft = draft_for_save();
    draft.advance().unwrap();
    draft.advance().unwrap();
    draft.continue_without_probe().unwrap();
    let sources = saved_sources();
    let save = draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")).unwrap();
    let mut expected = sources.clone();
    expected.sources[1].mixers.push(draft.mixer().clone());
    assert_eq!(save.revision, "sources-r1");
    assert!(save.sources == expected, "only the reviewed Mixer may be appended; preserve all Sources and Targets");
    assert_eq!(sources.sources[1].mixers.len(), 1, "preparing the save cannot modify the loaded snapshot");
}

#[test]
fn existing_mixer_save_replaces_exactly_one_original_and_preserves_targets() {
    let mut draft = existing_draft();
    let mut edited = draft.mixer().clone();
    edited.enabled = !edited.enabled;
    draft.replace_mixer(edited.clone()).unwrap();
    confirm(&mut draft);

    let sources = saved_sources();
    let save = draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")).unwrap();
    assert_eq!(save.sources.sources[1].mixers, [edited]);
    assert_eq!(save.sources.sources[1].targets, sources.sources[1].targets);
}

#[test]
fn existing_mixer_save_rejects_stale_revision_without_changing_snapshot() {
    let mut draft = existing_draft();
    confirm(&mut draft);
    let sources = saved_sources();

    assert!(matches!(
        draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r2")),
        Err(MixerCheckoutSaveError::StaleRevision)
    ));
    assert_eq!(sources.sources[1].mixers[0].name, "Existing Mix");
}

#[test]
fn existing_mixer_save_rejects_renaming_and_does_not_mutate_snapshot() {
    let mut draft = existing_draft();
    let mut edited = draft.mixer().clone();
    edited.name = "Renamed Mix".to_owned();
    draft.replace_mixer(edited).unwrap();
    confirm(&mut draft);
    let sources = saved_sources();

    assert!(matches!(
        draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")),
        Err(MixerCheckoutSaveError::InvalidMixerName)
    ));
    assert_eq!(sources.sources[1].mixers[0].name, "Existing Mix");
}

#[test]
fn existing_mixer_save_fails_closed_when_original_is_missing_or_ambiguous() {
    let mut draft = existing_draft();
    confirm(&mut draft);
    let sources = saved_sources();
    let mut missing = sources.clone();
    missing.sources[1].mixers.clear();
    assert!(matches!(
        draft.prepare_save(&missing, 1, Some("sources-r1"), Some("sources-r1")),
        Err(MixerCheckoutSaveError::InvalidMixerName)
    ));
    let mut ambiguous = sources;
    let duplicate = ambiguous.sources[1].mixers[0].clone();
    ambiguous.sources[1].mixers.push(duplicate);
    assert!(matches!(
        draft.prepare_save(&ambiguous, 1, Some("sources-r1"), Some("sources-r1")),
        Err(MixerCheckoutSaveError::InvalidMixerName)
    ));
}

#[test]
fn save_command_accepts_a_candidate_from_a_connected_input_owned_by_another_source() {
    let mut draft = draft_on_source(["input-a", "input-c"]);
    draft.add_candidate(0, "input-a", "abc").unwrap();
    draft.add_candidate(0, "input-c", "xyz").unwrap();
    confirm(&mut draft);

    let sources = saved_sources();
    let save = draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")).unwrap();
    let mut expected = sources.clone();
    expected.sources[1].mixers.push(draft.mixer().clone());
    assert!(save.sources == expected, "a connected Input of another Source is saved with the Mixer");
    let stored_mixer = save.sources.sources[1].mixers.last().unwrap();
    assert_eq!(candidate_pairs(stored_mixer), [("input-a", "abc"), ("input-c", "xyz")], "candidate order is kept");
    assert!(stored_mixer.input_refs.is_empty(), "the checkout does not write canvas wires");
    assert_eq!(sources.sources[1].mixers.len(), 1, "preparing the save cannot modify the loaded snapshot");
}

#[test]
fn existing_mixer_save_keeps_saved_wires_and_targets_when_adding_a_foreign_candidate() {
    let sources = wired_sources();
    let original = sources.sources[1].mixers[0].clone();
    let mut draft = MixerCheckoutDraft::for_existing(
        Arc::from("1"),
        [Arc::from("input-a"), Arc::from("input-c")],
        original.clone(),
    );
    draft.add_candidate(0, "input-c", "xyz").unwrap();
    confirm(&mut draft);

    let save = draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")).unwrap();
    let stored_mixer = &save.sources.sources[1].mixers[0];
    assert_eq!(candidate_pairs(stored_mixer), [("input-a", "abc"), ("input-c", "xyz")]);
    assert_eq!(stored_mixer.input_refs, original.input_refs, "canvas wires are saved exactly as loaded");
    assert_eq!(stored_mixer.targets, original.targets);
    assert_eq!(save.sources.sources[1].mixers.len(), 1);
    assert_eq!(save.sources.sources[1].targets, sources.sources[1].targets);
    assert_eq!(save.sources.sources[0], sources.sources[0], "the Source of the foreign Input is untouched");
    assert_eq!(save.sources.inputs, sources.inputs);
    assert_eq!(candidate_pairs(&sources.sources[1].mixers[0]), [("input-a", "abc")]);
}

#[test]
fn prepare_save_rejects_a_connected_input_that_is_not_registered() {
    let mut draft = draft_on_source(["input-a", "ghost"]);
    draft.add_candidate(0, "input-a", "abc").unwrap();
    draft.add_candidate(0, "ghost", "g1").unwrap();
    confirm(&mut draft);

    let sources = saved_sources();
    assert!(matches!(
        draft.prepare_save(&sources, 1, Some("sources-r1"), Some("sources-r1")),
        Err(MixerCheckoutSaveError::InvalidSource)
    ));
    assert_eq!(sources.sources[1].mixers.len(), 1, "preparing the save cannot modify the loaded snapshot");
}

#[test]
fn unconnected_candidate_error_names_the_mixer_instead_of_the_source() {
    let error = MixerCheckoutError::UnknownInput { channel: 0, candidate: 1 }.to_string();
    assert!(error.contains("not from an Input connected to the Mixer"), "{error}");
}

#[test]
fn preserves_candidate_priority_by_stable_input_and_stream_pair() {
    let mut draft = ready_draft();
    let item = candidate("input-b", "abc");
    draft.add_candidate(0, &item.input_name, &item.input_stream_id).unwrap();

    let pairs: Vec<_> = draft.mixer().live[0]
        .candidates
        .iter()
        .map(|candidate| (candidate.input.as_ref(), candidate.stream_id.as_ref()))
        .collect();
    assert_eq!(pairs, [("input-a", "abc"), ("input-b", "abc")]);
    assert_eq!(draft.source_id(), "source-a");
}

#[test]
fn rejects_invalid_candidate_additions_without_changing_priority() {
    let mut draft = ready_draft();
    for (input, stream_id, expected) in [
        ("input-a", "abc", MixerCheckoutError::DuplicateCandidate { channel: 0, candidate: 1 }),
        ("input-b", "", MixerCheckoutError::MissingStreamId { channel: 0, candidate: 1 }),
        ("", "abc", MixerCheckoutError::UnknownInput { channel: 0, candidate: 1 }),
        ("input-c", "abc", MixerCheckoutError::UnknownInput { channel: 0, candidate: 1 }),
    ] {
        let item = candidate(input, stream_id);
        assert_eq!(draft.add_candidate(0, &item.input_name, &item.input_stream_id), Err(expected));
    }
    assert_eq!(draft.mixer().live[0].candidates.len(), 1);
    let item = candidate("input-b", "abc");
    assert_eq!(
        draft.add_candidate(1, &item.input_name, &item.input_stream_id),
        Err(MixerCheckoutError::UnknownChannel { channel: 1 })
    );
}

#[test]
fn channels_step_requires_a_named_channel_with_candidates() {
    let mut draft = draft();
    assert_eq!(draft.advance(), Err(MixerCheckoutError::MissingCandidates { channel: 0 }));
    let mut mixer = draft.mixer().clone();
    mixer.live[0].name = " ".to_owned();
    draft.replace_mixer(mixer).unwrap();
    assert_eq!(draft.advance(), Err(MixerCheckoutError::MissingChannelName { channel: 0 }));
    let mut mixer = draft.mixer().clone();
    mixer.live.clear();
    draft.replace_mixer(mixer).unwrap();
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Categories));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Test));
    assert_eq!(draft.continue_without_probe(), Ok(MixerCheckoutStep::Confirmation));
}

#[test]
fn edited_dto_cannot_bypass_candidate_validation() {
    let mut draft = ready_draft();
    for (input, stream_id, expected) in [
        ("input-c", "abc", MixerCheckoutError::UnknownInput { channel: 0, candidate: 1 }),
        ("input-b", " ", MixerCheckoutError::MissingStreamId { channel: 0, candidate: 1 }),
        ("input-a", "abc", MixerCheckoutError::DuplicateCandidate { channel: 0, candidate: 1 }),
    ] {
        let mut mixer = draft.mixer().clone();
        mixer.live[0].candidates = vec![
            MixerLiveCandidateDto { input: Arc::from("input-a"), stream_id: Arc::from("abc") },
            MixerLiveCandidateDto { input: Arc::from(input), stream_id: Arc::from(stream_id) },
        ];
        draft.replace_mixer(mixer).unwrap();
        assert_eq!(draft.advance(), Err(expected));
        assert_eq!(draft.step(), MixerCheckoutStep::Channels);
    }
}

#[test]
fn category_references_must_name_a_configured_channel() {
    let mut draft = ready_draft();
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Categories));
    let mut mixer = draft.mixer().clone();
    mixer.categories.push(MixerCategoryDto { name: "Favorites".to_owned(), channels: vec!["sports".to_owned()] });
    draft.replace_mixer(mixer).unwrap();
    assert_eq!(draft.advance(), Err(MixerCheckoutError::DanglingCategoryChannel { category: 0, reference: 0 }));
    assert_eq!(draft.step(), MixerCheckoutStep::Categories);
    let mut mixer = draft.mixer().clone();
    mixer.categories[0].channels[0] = "Sports".to_owned();
    draft.replace_mixer(mixer).unwrap();
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Test));
}

#[test]
fn only_explicit_continue_from_test_reaches_read_only_confirmation() {
    let mut draft = ready_draft();
    assert_eq!(draft.back(), None);
    assert_eq!(draft.continue_without_probe(), Err(MixerCheckoutError::NotAtTest));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Categories));
    assert_eq!(draft.continue_without_probe(), Err(MixerCheckoutError::NotAtTest));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Test));
    assert_eq!(draft.advance(), Err(MixerCheckoutError::ExplicitContinueRequired));
    assert_eq!(draft.continue_without_probe(), Ok(MixerCheckoutStep::Confirmation));

    let snapshot = draft.mixer().clone();
    assert_eq!(snapshot.categories, [] as [MixerCategoryDto; 0]);
    assert_eq!(draft.replace_mixer(MixerDto::default()), Err(MixerCheckoutError::ReadOnlyConfirmation));
    let item = candidate("input-b", "abc");
    assert_eq!(
        draft.add_candidate(0, &item.input_name, &item.input_stream_id),
        Err(MixerCheckoutError::ReadOnlyConfirmation)
    );
    assert_eq!(draft.advance(), Err(MixerCheckoutError::ReadOnlyConfirmation));
    assert_eq!(draft.mixer(), &snapshot);
}

#[test]
fn back_preserves_data_and_channel_edits_require_revisiting_test() {
    let mut draft = ready_draft();
    draft.advance().unwrap();
    let mut mixer = draft.mixer().clone();
    mixer.categories.push(MixerCategoryDto { name: "Favorites".to_owned(), channels: vec!["Sports".to_owned()] });
    draft.replace_mixer(mixer.clone()).unwrap();
    draft.advance().unwrap();
    draft.continue_without_probe().unwrap();

    assert_eq!(draft.back(), Some(MixerCheckoutStep::Test));
    assert_eq!(draft.back(), Some(MixerCheckoutStep::Categories));
    assert_eq!(draft.back(), Some(MixerCheckoutStep::Channels));
    assert_eq!(draft.mixer(), &mixer);
    draft.advance().unwrap();
    draft.advance().unwrap();

    let item = candidate("input-b", "abc");
    draft.add_candidate(0, &item.input_name, &item.input_stream_id).unwrap();
    assert_eq!(draft.step(), MixerCheckoutStep::Channels);
    assert_eq!(draft.continue_without_probe(), Err(MixerCheckoutError::NotAtTest));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Categories));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Test));
    assert_eq!(draft.advance(), Err(MixerCheckoutError::ExplicitContinueRequired));
    assert_eq!(draft.continue_without_probe(), Ok(MixerCheckoutStep::Confirmation));
}

#[test]
fn category_edits_from_test_require_revalidating_categories() {
    let mut draft = ready_draft();
    draft.advance().unwrap();
    draft.advance().unwrap();
    let mut mixer = draft.mixer().clone();
    mixer.categories.push(MixerCategoryDto { name: "Empty category".to_owned(), channels: vec![] });
    draft.replace_mixer(mixer).unwrap();
    assert_eq!(draft.step(), MixerCheckoutStep::Categories);
    assert_eq!(draft.continue_without_probe(), Err(MixerCheckoutError::NotAtTest));
    assert_eq!(draft.advance(), Ok(MixerCheckoutStep::Test));
}
