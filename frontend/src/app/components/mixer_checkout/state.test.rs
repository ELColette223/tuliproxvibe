use super::*;
use shared::model::{ConfigInputDto, ConfigSourceDto};

fn fixture() -> Vec<SourceChoice> {
    let configured = |names: &[&str]| ConfigSourceDto {
        inputs: names.iter().copied().map(Arc::from).collect(),
        mixers: vec![],
        targets: vec![],
    };
    source_choices(&SourcesConfigDto {
        inputs: ["input-a", "input-b", "other"]
            .map(|name| ConfigInputDto { name: Arc::from(name), ..Default::default() })
            .to_vec(),
        sources: vec![configured(&["input-a", "input-b", "unregistered"]), configured(&["input-a", "other"])],
        ..Default::default()
    })
}

fn row(input: &str, id: &str) -> UiPlaylistItem {
    UiPlaylistItem {
        virtual_id: 73,
        provider_id: Arc::from("provider-not-stable"),
        input_name: Arc::from(input),
        input_stream_id: Arc::from(id),
        title: Arc::from("Displayed channel"),
        item_type: PlaylistItemType::Live,
        xtream_cluster: XtreamCluster::Live,
        ..Default::default()
    }
}

fn with_channel(sources: &[SourceChoice]) -> CheckoutState {
    let mut state = CheckoutState::default();
    state.select_source(Some(0), sources);
    state.edit(Edit::MixerName("Local Mix".into())).unwrap();
    state.edit(Edit::AddChannel).unwrap();
    state.edit(Edit::ChannelName(0, "News".into())).unwrap();
    state
}

fn select_row(state: &mut CheckoutState, sources: &[SourceChoice], input: &str, id: &str) -> CatalogRequest {
    let request = state.load_input(input, sources).unwrap();
    assert!(state.complete_catalog(&request, Ok(vec![row(input, id)])));
    state.pick_candidate(request.generation, 0);
    request
}

#[test]
fn mixer_checkout_catalog_accepts_only_exact_live_rows_of_the_selected_registered_input() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    for input in ["other", "unregistered", "Input-A", "input-a "] {
        assert!(state.load_input(input, &sources).is_none());
    }
    let request = state.load_input("input-a", &sources).unwrap();
    assert!(matches!(state.catalog, Catalog::Loading));
    assert!(state.complete_catalog(
        &request,
        Ok(vec![
            row("other", "wrong-source"),
            row("input-b", "wrong-input"),
            row("Input-A", "wrong-case"),
            row("input-a", ""),
            row("input-a", " \t"),
            UiPlaylistItem { item_type: PlaylistItemType::Catchup, ..row("input-a", "catchup") },
            UiPlaylistItem { item_type: PlaylistItemType::LiveHls, ..row("input-a", "hls") },
            UiPlaylistItem { xtream_cluster: XtreamCluster::Video, ..row("input-a", "wrong-cluster") },
            row("input-a", "  Exact-01 "),
            row("input-a", "  Exact-01 "),
        ]),
    ));
    let Catalog::Ready(rows) = &state.catalog else { panic!("expected catalog rows") };
    assert_eq!(rows.len(), 1);
    state.pick_candidate(request.generation, 0);
    state.edit(Edit::AddCandidate(0, request.generation)).unwrap();
    let candidate = &state.draft().unwrap().mixer().live[0].candidates[0];
    assert_eq!((candidate.input.as_ref(), candidate.stream_id.as_ref()), ("input-a", "  Exact-01 "));
}

#[test]
fn mixer_checkout_candidate_priority_keeps_the_same_id_from_distinct_inputs_in_add_order() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    for input in ["input-b", "input-a"] {
        let request = select_row(&mut state, &sources, input, "007");
        state.edit(Edit::AddCandidate(0, request.generation)).unwrap();
    }
    let pairs: Vec<_> = state.draft().unwrap().mixer().live[0]
        .candidates
        .iter()
        .map(|entry| (entry.input.as_ref(), entry.stream_id.as_ref()))
        .collect();
    assert_eq!(pairs, [("input-b", "007"), ("input-a", "007")]);
}

#[test]
fn mixer_checkout_rejects_old_input_and_source_responses_even_when_reselecting_the_same_input() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let first = state.load_input("input-a", &sources).unwrap();
    let second = state.load_input("input-b", &sources).unwrap();
    assert!(!state.complete_catalog(&first, Ok(vec![row("input-a", "late-a")])));
    assert!(matches!(state.catalog, Catalog::Loading));
    assert!(state.complete_catalog(&second, Err(Error::RequestError)));
    assert!(matches!(state.catalog, Catalog::Failed));
    let retry = state.load_input("input-b", &sources).unwrap();
    assert!(state.complete_catalog(&retry, Ok(vec![])));
    let Catalog::Ready(rows) = &state.catalog else { panic!("empty success is not a failed load") };
    assert_eq!(rows.len(), 0);

    state.select_source(Some(1), &sources);
    let current = state.load_input("input-a", &sources).unwrap();
    assert!(!state.complete_catalog(&first, Err(Error::RequestError)));
    assert!(matches!(state.catalog, Catalog::Loading));
    assert!(state.complete_catalog(&current, Ok(vec![row("input-a", "current")])));
    state.pick_candidate(current.generation, 0);
    state.edit(Edit::AddChannel).unwrap();
    state.edit(Edit::AddCandidate(0, first.generation)).unwrap();
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates, [] as [MixerLiveCandidateDto; 0]);
    state.pick_candidate(first.generation, 9);
    state.edit(Edit::AddCandidate(0, current.generation)).unwrap();
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates[0].stream_id.as_ref(), "current");
    state.select_source(None, &sources);
    assert!(!state.complete_catalog(&current, Ok(vec![row("input-a", "late-source")])));
    assert!(matches!(state.catalog, Catalog::Idle));
    assert!(state.draft().is_none());
}

#[test]
fn mixer_checkout_requires_explicit_review_and_preserves_draft_through_rename_repair() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let request = select_row(&mut state, &sources, "input-a", "007");
    state.edit(Edit::AddCandidate(0, request.generation)).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Categories));
    state.edit(Edit::AddCategory).unwrap();
    state.edit(Edit::CategoryName(0, "Favorites".into())).unwrap();
    state.edit(Edit::AssignChannel(0, "News".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
    assert_eq!(
        state.navigate(Navigation::Next),
        Err(CheckoutIssue::Draft(MixerCheckoutError::ExplicitContinueRequired))
    );
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest), Ok(MixerCheckoutStep::Confirmation));
    let reviewed = state.draft().unwrap().mixer().clone();
    assert_eq!(state.edit(Edit::RemoveChannel(0)), Err(CheckoutIssue::Draft(MixerCheckoutError::ReadOnlyConfirmation)));
    assert_eq!(state.draft().unwrap().mixer(), &reviewed);
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Test));
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Categories));
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Channels));
    state.edit(Edit::ChannelName(0, "World News".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Categories));
    assert_eq!(state.draft().unwrap().mixer().categories[0].channels, ["News"]);
    assert_eq!(
        state.navigate(Navigation::Next),
        Err(CheckoutIssue::Draft(MixerCheckoutError::DanglingCategoryChannel { category: 0, reference: 0 }))
    );
    state.edit(Edit::RemoveAssignment(0, 0)).unwrap();
    state.edit(Edit::AssignChannel(0, "World News".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest), Ok(MixerCheckoutStep::Confirmation));
    let mixer = state.draft().unwrap().mixer();
    assert_eq!(mixer.categories[0].channels, ["World News"]);
    assert_eq!(mixer.live[0].candidates, reviewed.live[0].candidates);
}

#[test]
fn mixer_checkout_cannot_advance_with_ambiguous_names() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let request = select_row(&mut state, &sources, "input-a", "007");
    state.edit(Edit::AddCandidate(0, request.generation)).unwrap();
    state.edit(Edit::MixerName("   ".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::MissingMixerName));
    state.edit(Edit::MixerName("Local Mix".into())).unwrap();
    state.edit(Edit::AddChannel).unwrap();
    state.edit(Edit::ChannelName(1, "News".into())).unwrap();
    state.edit(Edit::AddCandidate(1, request.generation)).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::DuplicateChannelName(1)));
    state.edit(Edit::RemoveChannel(1)).unwrap();
    state.navigate(Navigation::Next).unwrap();
    state.edit(Edit::AddCategory).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::MissingCategoryName(0)));
    state.edit(Edit::RemoveCategory(0)).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
}
