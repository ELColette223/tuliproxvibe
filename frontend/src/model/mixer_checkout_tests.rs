use super::mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep};
use shared::model::{MixerCategoryDto, MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto, UiPlaylistItem};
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
    assert_eq!(draft.advance(), Err(MixerCheckoutError::MissingChannels));
    assert_eq!(draft.step(), MixerCheckoutStep::Channels);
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
