use super::*;
use shared::model::{ConfigInputDto, ConfigSourceDto, MixerInputRefDto};

fn fixture() -> Vec<SourceChoice> {
    let configured = |key: &str, names: &[&str]| ConfigSourceDto {
        source_key: key.to_owned(),
        inputs: names.iter().copied().map(Arc::from).collect(),
        targets: vec![],
        mixers: vec![],
    };
    source_choices(&SourcesConfigDto {
        inputs: ["input-a", "input-b", "other"]
            .map(|name| ConfigInputDto { name: Arc::from(name), ..Default::default() })
            .to_vec(),
        sources: vec![
            configured("owner", &["input-a", "input-b", "unregistered"]),
            configured("remote", &["input-a", "other"]),
        ],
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
    state.pick_candidate(&MixerLiveCandidateDto { input: Arc::from(input), stream_id: Arc::from(id) });
    request
}

#[test]
fn mixer_checkout_saves_an_empty_independent_draft_and_can_reopen_channels() {
    let mut state = CheckoutState::start_with_mixer(None, false, None, vec![]);
    state.edit(Edit::MixerName("Empty Mix".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Categories);
    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Test);
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest).unwrap(), MixerCheckoutStep::Confirmation);
    assert_eq!(state.navigate(Navigation::Reopen(MixerCheckoutStep::Channels)).unwrap(), MixerCheckoutStep::Channels);
    assert_eq!(state.draft().unwrap().mixer().name, "Empty Mix");
    assert!(state.navigate(Navigation::Reopen(MixerCheckoutStep::Confirmation)).is_err());
}

#[test]
fn mixer_checkout_search_reaches_beyond_the_first_thousand_rows() {
    let mut state = with_channel(&fixture());
    let request = state.load_input("input-a", &fixture()).unwrap();
    let mut rows: Vec<_> = (0..1000).map(|i| row("input-a", &i.to_string())).collect();
    rows.push(UiPlaylistItem { title: "Late News".into(), ..row("input-a", "9999") });
    assert!(state.complete_catalog(&request, Ok(rows)));
    let Catalog::Ready(rows) = &state.input_catalog("input-a").unwrap().catalog else { panic!("loaded catalog") };
    let matches = catalog_matches(rows, "  LATE news ", 32);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].pair.stream_id.as_ref(), "9999");
}

#[test]
fn mixer_checkout_new_definition_can_test_using_the_saved_input_source_key() {
    let sources = fixture();
    let selected = candidate("other", "007");
    let references = vec![MixerInputRefDto { source_key: "remote".into(), input_name: "other".into() }];
    let mut state = saved_probe_draft(None, &selected, references);
    assert!(state.can_test_candidate(&selected, &sources));
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(attempt.source_index, 1);
}

#[test]
fn mixer_checkout_unregistered_connected_input_is_empty_without_a_request() {
    let mut state = CheckoutState::start_with_mixer(None, false, None, vec![Arc::from("pending")]);
    assert!(state.load_input("pending", &fixture()).is_none());
    assert!(matches!(state.input_catalog("pending").unwrap().catalog, Catalog::Unsaved));
    assert!(state.load_input("input-a", &fixture()).is_none());
    assert!(state.input_catalog("input-a").is_none());
}

#[test]
fn canvas_mixer_checkout_loads_connected_input_from_another_source() {
    let sources = fixture();
    let initial = sources[0].mixers.first().cloned();
    let state = CheckoutState::start_with_mixer(Some(0), false, initial, vec![Arc::from("other")]);
    let mut state = state;

    assert!(state.draft().is_some());
    assert!(state.load_input("other", &sources).is_some(), "connected foreign Source input is a valid catalog column");
    assert!(state.load_input("input-a", &sources).is_none(), "unwired owner Source input is not offered");
}

#[test]
fn canvas_mixer_checkout_reviews_a_foreign_source_candidate_up_to_confirmation() {
    let sources = fixture();
    let mut state = CheckoutState::start_with_mixer(Some(0), false, None, vec![Arc::from("other")]);
    state.edit(Edit::MixerName("Local Mix".into())).unwrap();
    state.edit(Edit::AddChannel).unwrap();
    state.edit(Edit::ChannelName(0, "News".into())).unwrap();
    let request = select_row(&mut state, &sources, "other", "007");
    state.edit(Edit::AddCandidate(0, request.generation)).unwrap();

    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Categories);
    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Test);
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest).unwrap(), MixerCheckoutStep::Confirmation);
    let added = &state.draft().unwrap().mixer().live[0].candidates[0];
    assert_eq!((added.input.as_ref(), added.stream_id.as_ref()), ("other", "007"));
}

#[test]
fn mixer_checkout_catalog_accepts_only_exact_live_rows_of_the_selected_registered_input() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    for input in ["other", "unregistered", "Input-A", "input-a "] {
        assert!(state.load_input(input, &sources).is_none());
    }
    let request = state.load_input("input-a", &sources).unwrap();
    assert!(matches!(state.input_catalog("input-a").unwrap().catalog, Catalog::Loading));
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
    let Catalog::Ready(rows) = &state.input_catalog("input-a").unwrap().catalog else {
        panic!("expected catalog rows")
    };
    assert_eq!(rows.len(), 1);
    state.pick_candidate(&MixerLiveCandidateDto { input: Arc::from("input-a"), stream_id: Arc::from("  Exact-01 ") });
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
fn mixer_checkout_keeps_each_input_catalog_and_exact_pick_when_switching_columns() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let a = select_row(&mut state, &sources, "input-a", "same-id");
    let b = select_row(&mut state, &sources, "input-b", "same-id");
    assert_eq!(state.picked_pair().unwrap().input.as_ref(), "input-b");
    assert!(state.load_input("input-a", &sources).is_none(), "cached input does not trigger another load");
    assert_eq!(state.active_catalog().unwrap().picked.as_ref().unwrap().input.as_ref(), "input-a");
    assert_eq!(state.picked_pair().unwrap().stream_id.as_ref(), "same-id");
    state.edit(Edit::AddCandidate(0, a.generation)).unwrap();
    state.load_input("input-b", &sources);
    state.edit(Edit::AddCandidate(0, b.generation)).unwrap();
    let candidates = &state.draft().unwrap().mixer().live[0].candidates;
    assert_eq!(candidates.iter().map(|candidate| candidate.input.as_ref()).collect::<Vec<_>>(), ["input-a", "input-b"]);
}

#[test]
fn mixer_checkout_rejects_old_input_and_source_responses_even_when_reselecting_the_same_input() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let first = state.load_input("input-a", &sources).unwrap();
    let second = state.load_input("input-b", &sources).unwrap();
    assert!(
        state.load_input("input-a", &sources).is_none(),
        "input-a remains loading while another column is selected"
    );
    assert!(
        state.complete_catalog(&first, Ok(vec![row("input-a", "late-a")])),
        "each input load completes independently"
    );
    assert!(matches!(state.input_catalog("input-a").unwrap().catalog, Catalog::Ready(_)));
    assert!(state.complete_catalog(&second, Err(Error::RequestError)));
    assert!(matches!(state.input_catalog("input-b").unwrap().catalog, Catalog::Failed));
    let retry = state.load_input("input-b", &sources).unwrap();
    assert!(state.complete_catalog(&retry, Ok(vec![])));
    let Catalog::Ready(rows) = &state.input_catalog("input-b").unwrap().catalog else {
        panic!("empty success is not a failed load")
    };
    assert_eq!(rows.len(), 0);
    let cached = state.load_input("input-a", &sources);
    assert!(cached.is_none(), "ready input is not fetched again");
    assert_eq!(state.active_input.as_deref(), Some("input-a"));

    state.select_source(Some(1), &sources);
    let current = state.load_input("input-a", &sources).unwrap();
    assert!(!state.complete_catalog(&first, Err(Error::RequestError)));
    assert!(matches!(state.input_catalog("input-a").unwrap().catalog, Catalog::Loading));
    assert!(state.complete_catalog(&current, Ok(vec![row("input-a", "current")])));
    state.pick_candidate(&MixerLiveCandidateDto { input: Arc::from("input-a"), stream_id: Arc::from("current") });
    state.edit(Edit::AddChannel).unwrap();
    state.edit(Edit::AddCandidate(0, first.generation)).unwrap();
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates, [] as [MixerLiveCandidateDto; 0]);
    state.pick_candidate(&MixerLiveCandidateDto { input: Arc::from("input-a"), stream_id: Arc::from("stale") });
    assert_eq!(state.picked_pair().unwrap().stream_id.as_ref(), "current");
    state.edit(Edit::AddCandidate(0, current.generation)).unwrap();
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates[0].stream_id.as_ref(), "current");
    state.select_source(None, &sources);
    assert!(!state.complete_catalog(&current, Ok(vec![row("input-a", "late-source")])));
    assert!(state.input_catalog("input-a").is_none());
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

fn with_probe_candidates(sources: &[SourceChoice]) -> CheckoutState {
    let mut state = with_channel(sources);
    for input in ["input-a", "input-b"] {
        let request = select_row(&mut state, sources, input, "007");
        state.edit(Edit::AddCandidate(0, request.generation)).unwrap();
    }
    state.navigate(Navigation::Next).unwrap();
    state
}

fn candidate(input: &str, stream_id: &str) -> MixerLiveCandidateDto {
    MixerLiveCandidateDto { input: Arc::from(input), stream_id: Arc::from(stream_id) }
}

fn probe_metrics(cached: bool) -> MixerProbeMetrics {
    MixerProbeMetrics {
        cached,
        measured_at_ms: 1_700_000_000_000,
        throughput_bps: 8_000_000,
        ttff_ms: 45,
        required_bitrate_bps: Some(128_000),
    }
}

#[test]
fn mixer_checkout_probe_uses_exact_saved_candidate_and_scope_revision() {
    let sources = fixture();
    let mut state = with_probe_candidates(&sources);
    let selected = candidate("input-b", "007");
    assert!(state.begin_probe(&selected, Some("scope-r1"), &sources).is_none(), "not running on Categories");
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
    assert!(state.begin_probe(&selected, None, &sources).is_none(), "missing scope revision");
    assert!(state.begin_probe(&candidate("input-b", "7"), Some("scope-r1"), &sources).is_none(), "ID is exact");
    assert!(state.begin_probe(&candidate("other", "007"), Some("scope-r1"), &sources).is_none(), "not in the draft");
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(attempt.source_index, 0);
    assert_eq!(attempt.candidate.input.as_ref(), "input-b");
    assert_eq!(attempt.candidate.stream_id.as_ref(), "007");
    assert_eq!(attempt.revision, "scope-r1");
}

fn saved_probe_draft(
    source_index: Option<usize>,
    selected: &MixerLiveCandidateDto,
    input_refs: Vec<MixerInputRefDto>,
) -> CheckoutState {
    let mixer = MixerDto {
        name: "Connected Mixer".into(),
        input_refs,
        live: vec![MixerLiveChannelDto { name: "News".into(), candidates: vec![selected.clone()] }],
        ..Default::default()
    };
    let mut state = CheckoutState::start_with_mixer(source_index, true, Some(mixer), vec![selected.input.clone()]);
    state.navigate(Navigation::Next).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
    state
}

#[test]
fn mixer_checkout_probes_a_wired_foreign_candidate_in_its_source() {
    let sources = fixture();
    let selected = candidate("other", "007");
    let wires = vec![MixerInputRefDto { source_key: "remote".into(), input_name: "other".into() }];
    let mut state = saved_probe_draft(Some(0), &selected, wires);
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(attempt.source_index, 1, "measure the provider from the Input's saved Source wire");
    assert_eq!(state.source, Some(0), "probing does not move the Mixer to the Input's Source");
    assert_eq!(attempt.candidate, selected);
    assert_eq!(attempt.revision, "scope-r1");
    assert!(state.complete_probe(&attempt, Ok(probe_metrics(false))));
    assert_eq!(state.probe_status(&selected), ProbeStatus::Ready(probe_metrics(false)));
}

#[test]
fn mixer_checkout_does_not_redirect_a_probe_when_the_owner_lists_the_input() {
    let sources = fixture();
    let selected = candidate("input-a", "007");
    let wires = vec![MixerInputRefDto { source_key: "remote".into(), input_name: "input-a".into() }];
    let mut state = saved_probe_draft(Some(0), &selected, wires);
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(attempt.source_index, 0, "keep the existing measurement scope when the owner lists the Input");
}

#[test]
fn mixer_checkout_does_not_infer_a_probe_source_without_a_resolving_wire() {
    let sources = fixture();
    let selected = candidate("other", "007");
    for wires in [
        vec![],
        vec![MixerInputRefDto { source_key: "deleted".into(), input_name: "other".into() }],
        vec![MixerInputRefDto { source_key: "owner".into(), input_name: "other".into() }],
        vec![MixerInputRefDto { source_key: "remote".into(), input_name: "input-a".into() }],
    ] {
        let mut state = saved_probe_draft(Some(0), &selected, wires);
        let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
        assert_eq!(attempt.source_index, 0, "keep the Source-local request rather than searching by name");
    }
}

#[test]
fn mixer_checkout_probe_retries_without_overwriting_a_different_inputs_result() {
    let sources = fixture();
    let mut state = with_probe_candidates(&sources);
    state.navigate(Navigation::Next).unwrap();
    let first = candidate("input-a", "007");
    let second = candidate("input-b", "007");
    let failed = state.begin_probe(&first, Some("scope-r1"), &sources).unwrap();
    assert!(state.begin_probe(&first, Some("scope-r1"), &sources).is_none(), "duplicate click while pending");
    assert!(state.begin_probe(&second, Some("scope-r1"), &sources).is_none(), "no automatic parallel requests");
    assert!(state.complete_probe(&failed, Err(Error::RequestError)));
    assert!(matches!(state.probe_status(&first), ProbeStatus::Failed(_)));
    let retry = state.begin_probe(&first, Some("scope-r1"), &sources).unwrap();
    assert!(!state.complete_probe(&failed, Ok(probe_metrics(false))), "previous attempt completed late");
    assert!(state.complete_probe(&retry, Ok(probe_metrics(true))));
    let next = state.begin_probe(&second, Some("scope-r1"), &sources).unwrap();
    assert!(state.complete_probe(&next, Ok(probe_metrics(false))));
    assert_eq!(state.probe_status(&first), ProbeStatus::Ready(probe_metrics(true)));
    assert_eq!(state.probe_status(&second), ProbeStatus::Ready(probe_metrics(false)));
}

#[test]
fn mixer_checkout_probe_drops_results_when_leaving_test() {
    let sources = fixture();
    let mut state = with_probe_candidates(&sources);
    state.navigate(Navigation::Next).unwrap();
    let selected = candidate("input-a", "007");
    let old = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Categories));
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
    assert_eq!(state.probe_status(&selected), ProbeStatus::Idle);
    let current = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert!(!state.complete_probe(&old, Ok(probe_metrics(true))));
    assert!(state.complete_probe(&current, Ok(probe_metrics(false))));
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest), Ok(MixerCheckoutStep::Confirmation));
    assert_eq!(state.probe_status(&selected), ProbeStatus::Idle);
}

#[test]
fn mixer_checkout_probe_does_not_leave_running_state_after_auth_or_tab_session_invalidation() {
    let sources = fixture();
    let mut state = with_probe_candidates(&sources);
    state.navigate(Navigation::Next).unwrap();
    let selected = candidate("input-a", "007");
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert!(state.probe_running());

    // The component invalidates attempts when its authenticated web token changes or disappears.
    state.clear_probes();
    assert!(!state.probe_running());
    assert_eq!(state.probe_status(&selected), ProbeStatus::Idle);
    assert!(!state.complete_probe(&attempt, Ok(probe_metrics(true))));
    assert_eq!(state.probe_status(&selected), ProbeStatus::Idle);

    let other = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert!(state.complete_probe(&other, Ok(probe_metrics(false))));
    assert_eq!(state.probe_status(&selected), ProbeStatus::Ready(probe_metrics(false)));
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
