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
    rename_active(&mut state, "News");
    state
}

fn rename_active(state: &mut CheckoutState, name: &str) {
    let id = state.active_channel().unwrap().0;
    state.edit(Edit::RenameChannel(id, name.into())).unwrap();
}

fn add_origin(state: &mut CheckoutState, request: &CatalogRequest, stream_id: &str) {
    let id = state.active_channel().unwrap().0;
    state.edit(Edit::SetCandidate(id, request.generation, candidate(&request.input, stream_id), true)).unwrap();
}

fn select_row(state: &mut CheckoutState, sources: &[SourceChoice], input: &str, id: &str) -> CatalogRequest {
    let request = state.load_input(input, sources).unwrap();
    assert!(state.complete_catalog(&request, Ok(vec![row(input, id)])));
    request
}

#[test]
fn mixer_checkout_saves_an_empty_independent_draft_and_can_reopen_channels() {
    let mut state = CheckoutState::start_with_mixer(None, false, None, vec![]);
    state.edit(Edit::MixerName("Empty Mix".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Categories);
    assert_eq!(state.navigate(Navigation::Next).unwrap(), MixerCheckoutStep::Test);
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest).unwrap(), MixerCheckoutStep::Confirmation);
    assert_eq!(state.navigate(Navigation::Open(MixerCheckoutStep::Channels)).unwrap(), MixerCheckoutStep::Channels);
    assert_eq!(state.draft().unwrap().mixer().name, "Empty Mix");
    assert_eq!(
        state.navigate(Navigation::Open(MixerCheckoutStep::Confirmation)).unwrap(),
        MixerCheckoutStep::Confirmation
    );
}

#[test]
fn mixer_checkout_can_jump_to_test_but_cannot_confirm_an_unfinished_channel() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let request = select_row(&mut state, &sources, "input-a", "007");
    add_origin(&mut state, &request, "007");
    let complete_channel = state.active_channel().unwrap().0;
    state.edit(Edit::AddChannel).unwrap();
    let selected = candidate("input-a", "007");

    assert_eq!(state.navigate(Navigation::Open(MixerCheckoutStep::Test)), Ok(MixerCheckoutStep::Test));
    state.select_test_channel(complete_channel);
    assert_eq!(
        state.probe_status(&selected, Some("scope-r1"), &sources),
        ProbeStatus::Idle,
        "changing steps must not run a test"
    );
    let attempt =
        state.begin_probe(&selected, Some("scope-r1"), &sources).expect("the completed channel can be tested");
    assert_eq!(
        state.navigate(Navigation::Open(MixerCheckoutStep::Confirmation)),
        Err(CheckoutIssue::Draft(MixerCheckoutError::MissingChannelName { channel: 1 }))
    );
    assert_eq!(state.draft().unwrap().step(), MixerCheckoutStep::Channels);
    assert!(!state.complete_probe(&attempt, Ok(probe_metrics(false))), "late probe cannot change the new view");
}

#[test]
fn mixer_checkout_search_reaches_beyond_the_first_thousand_rows() {
    let mut state = with_channel(&fixture());
    let request = state.load_input("input-a", &fixture()).unwrap();
    let mut rows: Vec<_> = (0..1000).map(|i| row("input-a", &i.to_string())).collect();
    rows.push(UiPlaylistItem { title: "Late News".into(), ..row("input-a", "9999") });
    assert!(state.complete_catalog(&request, Ok(rows)));
    state.set_catalog_query("  LATE news ".into());
    let Catalog::Ready(matches) = &state.input_catalog("input-a").unwrap().catalog else { panic!("loaded catalog") };
    assert_eq!(matches.len(), 1);
    assert_eq!(matches.get(0).unwrap().pair.stream_id.as_ref(), "9999");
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
fn mixer_checkout_origin_toggles_target_the_rendered_channel_and_preserve_order() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let (news, _) = state.active_channel().unwrap();
    let first = select_row(&mut state, &sources, "input-a", "007");
    let second = select_row(&mut state, &sources, "input-b", "007");
    let local = candidate("input-a", "007");
    let fallback = candidate("input-b", "007");
    state.edit(Edit::SetCandidate(news, first.generation, local.clone(), true)).unwrap();
    state.edit(Edit::SetCandidate(news, second.generation, fallback.clone(), true)).unwrap();
    state.edit(Edit::SetCandidate(news, first.generation, local.clone(), true)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [local.clone(), fallback.clone()]);

    state.edit(Edit::AddChannel).unwrap();
    let (sports, _) = state.active_channel().unwrap();
    assert_ne!(news, sports);
    state.edit(Edit::SetCandidate(news, first.generation, local.clone(), false)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [] as [shared::model::MixerLiveCandidateDto; 0]);
    state.edit(Edit::SetCandidate(sports, first.generation, local.clone(), true)).unwrap();
    state.edit(Edit::SelectChannel(news)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [local, fallback]);
    state.edit(Edit::DeleteChannel(news)).unwrap();
    assert_eq!(state.active_channel().unwrap().0, sports);
    state.edit(Edit::SetCandidate(news, second.generation, candidate("input-b", "007"), true)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [candidate("input-a", "007")]);
}

#[test]
fn mixer_checkout_old_origin_controls_do_not_edit_another_channel() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let news = state.active_channel().unwrap().0;
    let request = select_row(&mut state, &sources, "input-a", "007");
    add_origin(&mut state, &request, "007");
    state.edit(Edit::AddChannel).unwrap();
    rename_active(&mut state, "Sports");

    state.edit(Edit::RemoveCandidate(news, candidate("input-a", "007"))).unwrap();
    state.edit(Edit::SelectChannel(news)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [candidate("input-a", "007")]);
}

#[test]
fn mixer_checkout_can_browse_beyond_the_sixtieth_result() {
    use super::super::catalog_rows::catalog_window;

    let sources = fixture();
    let mut state = with_channel(&sources);
    let request = state.load_input("input-a", &sources).unwrap();
    let items = (1..=1001).map(|id| row("input-a", &id.to_string())).collect();
    assert!(state.complete_catalog(&request, Ok(items)));
    let Catalog::Ready(matches) = &state.input_catalog("input-a").unwrap().catalog else { panic!("loaded catalog") };
    let matches = matches.clone();
    assert_eq!(matches.len(), 1001);
    for (offset, id) in [(60, "61"), (1000, "1001")] {
        let window = catalog_window(matches.len(), (offset as f64) * 40.0, 160.0, 40.0);
        assert!(window.mounted.contains(&offset));
        assert!(window.mounted.len() < 20, "only mount the viewport and its overscan");
        assert_eq!(matches.get(offset).unwrap().pair.stream_id.as_ref(), id);
        add_origin(&mut state, &request, id);
    }
    assert_eq!(
        state.active_channel().unwrap().1.candidates,
        [candidate("input-a", "61"), candidate("input-a", "1001")]
    );
    state.set_catalog_query("1001".into());
    let Catalog::Ready(matches) = &state.input_catalog("input-a").unwrap().catalog else { panic!("loaded catalog") };
    assert_eq!(matches.get(0).unwrap().pair.stream_id.as_ref(), "1001");
}

#[test]
fn mixer_checkout_opens_saved_catalogs_without_a_search_and_resumes_browsing() {
    let names = ["input-a", "input-b", "input-c", "input-d"].map(Arc::<str>::from);
    let mut state = CheckoutState::start_with_mixer(None, false, None, names.to_vec());
    assert!(state.queue_requested_catalogs(&names, |_| true).is_empty());
    state.open_catalogs();
    let requests = state.queue_requested_catalogs(&names, |_| true);
    assert_eq!(requests.len(), 4);
    assert_eq!(state.catalog_query(), "");
    assert!(state.queue_requested_catalogs(&names, |_| true).is_empty());
    state.navigate(Navigation::Open(MixerCheckoutStep::Test)).unwrap();
    assert!(!state.start_catalog_request(&requests[3]));
    state.navigate(Navigation::Open(MixerCheckoutStep::Channels)).unwrap();
    let reopened = state.queue_requested_catalogs(&names, |_| true);
    assert_eq!(reopened.len(), 1);
    assert_eq!(reopened[0].input.as_ref(), "input-d");
}

#[test]
fn mixer_checkout_moves_priority_only_in_the_active_channel_and_reviews_it() {
    let names = ["input-a", "input-b", "input-c"].map(Arc::<str>::from);
    let mut state = CheckoutState::start_with_mixer(None, false, None, names.to_vec());
    state.edit(Edit::MixerName("World".into())).unwrap();
    state.edit(Edit::AddChannel).unwrap();
    rename_active(&mut state, "News");
    let news = state.active_channel().unwrap().0;
    let mut requests = Vec::new();
    for input in &names {
        let request = state.load_connected_catalog(input, true).unwrap();
        assert!(state.complete_catalog(&request, Ok(vec![row(input, "007")])));
        add_origin(&mut state, &request, "007");
        requests.push(request);
    }
    let [a, b, c] = names.each_ref().map(|input| candidate(input, "007"));
    assert_eq!(state.channel_position(), Some((1, 1)));
    assert_eq!(state.adjacent_channel(Direction::Previous), None);
    assert_eq!(state.adjacent_channel(Direction::Next), None);
    state.set_catalog_query("News".into());
    state.edit(Edit::MoveCandidate(news, a.clone(), Direction::Previous)).unwrap();
    state.edit(Edit::MoveCandidate(news, c.clone(), Direction::Next)).unwrap();
    state.edit(Edit::MoveCandidate(news, c.clone(), Direction::Previous)).unwrap();
    state.edit(Edit::MoveCandidate(news, c.clone(), Direction::Previous)).unwrap();
    assert_eq!(state.active_channel().unwrap().1.candidates, [c.clone(), a.clone(), b.clone()]);

    state.edit(Edit::AddChannel).unwrap();
    rename_active(&mut state, "Sports");
    let sports = state.active_channel().unwrap().0;
    add_origin(&mut state, &requests[0], "007");
    assert_eq!(state.channel_position(), Some((2, 2)));
    assert_eq!(state.adjacent_channel(Direction::Next), None);
    state.edit(Edit::MoveCandidate(news, c.clone(), Direction::Next)).unwrap();
    state.edit(Edit::SelectChannel(state.adjacent_channel(Direction::Previous).unwrap())).unwrap();
    assert_eq!(state.adjacent_channel(Direction::Next), Some(sports));
    assert_eq!(state.catalog_query(), "News");
    assert_eq!(state.active_channel().unwrap().1.candidates, [c.clone(), a.clone(), b.clone()]);
    state.edit(Edit::RemoveCandidate(news, a.clone())).unwrap();
    state.edit(Edit::MoveCandidate(news, a.clone(), Direction::Next)).unwrap();
    state.navigate(Navigation::Open(MixerCheckoutStep::Confirmation)).unwrap();
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates, [c, b]);
    assert_eq!(state.draft().unwrap().mixer().live[1].candidates, [a]);
}

#[test]
fn mixer_checkout_opens_the_name_editor_only_for_explicit_edits_or_name_errors() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let existing = state.active_channel().unwrap().0;
    state.edit(Edit::FinishChannelName(existing)).unwrap();
    assert_eq!(state.editing_channel_name(), None);
    state.edit(Edit::AddChannel).unwrap();
    let added = state.active_channel().unwrap().0;
    assert_eq!(state.editing_channel_name(), Some(added));
    state.edit(Edit::SelectChannel(existing)).unwrap();
    assert_eq!(state.editing_channel_name(), None);
    state.edit(Edit::BeginChannelName(existing)).unwrap();
    assert_eq!(state.editing_channel_name(), Some(existing));
    state.edit(Edit::FinishChannelName(existing)).unwrap();
    assert_eq!(state.editing_channel_name(), None);

    let request = select_row(&mut state, &sources, "input-a", "007");
    add_origin(&mut state, &request, "007");
    assert_eq!(
        state.navigate(Navigation::Open(MixerCheckoutStep::Confirmation)),
        Err(CheckoutIssue::Draft(MixerCheckoutError::MissingChannelName { channel: 1 }))
    );
    assert_eq!(state.editing_channel_name(), Some(added));
}

#[test]
fn mixer_checkout_search_loads_all_four_inputs_without_fetching_per_keystroke() {
    let names = ["input-a", "input-b", "input-c", "input-d"].map(Arc::<str>::from);
    let mut state = CheckoutState::start_with_mixer(None, false, None, names.to_vec());
    state.set_catalog_query("Exclusive".into());
    let requests = state.queue_requested_catalogs(&names, |_| true);
    assert_eq!(requests.len(), 4);
    state.set_catalog_query("Exclusive news".into());
    assert!(state.queue_requested_catalogs(&names, |_| true).is_empty());
    let fourth = &requests[3];
    let mut item = row("input-d", "9000");
    item.title = "Exclusive News".into();
    assert!(state.complete_catalog(fourth, Ok(vec![item])));
    let Catalog::Ready(rows) = &state.input_catalog("input-d").unwrap().catalog else { panic!("loaded catalog") };
    assert_eq!(rows.get(0).unwrap().pair.input.as_ref(), "input-d");
    assert!(state.queue_requested_catalogs(&names, |_| true).is_empty());
    state.clear_input();
    assert!(
        !state.complete_catalog(&requests[0], Ok(vec![row("input-a", "1")])),
        "ignore replies from the prior scope"
    );
}

#[test]
fn mixer_checkout_resumes_unstarted_catalog_search_after_leaving_channels() {
    let names = ["input-a", "input-b", "input-c", "input-d"].map(Arc::<str>::from);
    let mut state = CheckoutState::start_with_mixer(None, false, None, names.to_vec());
    state.set_catalog_query("exclusive".into());
    let requests = state.queue_requested_catalogs(&names, |_| true);
    assert_eq!(requests.len(), 4);
    for request in &requests[..3] {
        assert!(state.start_catalog_request(request));
    }

    state.navigate(Navigation::Open(MixerCheckoutStep::Test)).unwrap();
    assert!(!state.start_catalog_request(&requests[3]));
    for request in &requests[..3] {
        assert!(state.complete_catalog(request, Ok(vec![])));
    }
    assert!(state.queue_requested_catalogs(&names, |_| true).is_empty());

    state.navigate(Navigation::Open(MixerCheckoutStep::Channels)).unwrap();
    assert_eq!(state.catalog_query(), "exclusive");
    let resumed = state.queue_requested_catalogs(&names, |_| true);
    assert_eq!(resumed.len(), 1, "resume the fourth card without reloading ready catalogs");
    assert_eq!(resumed[0].input.as_ref(), "input-d");
    assert!(!state.complete_catalog(&requests[3], Ok(vec![])));
    assert!(state.start_catalog_request(&resumed[0]));
    let item = UiPlaylistItem { title: "Exclusive News".into(), ..row("input-d", "9000") };
    assert!(state.complete_catalog(&resumed[0], Ok(vec![item])));
    let Catalog::Ready(rows) = &state.input_catalog("input-d").unwrap().catalog else { panic!("loaded catalog") };
    assert_eq!(rows.get(0).unwrap().pair.stream_id.as_ref(), "9000");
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
    rename_active(&mut state, "News");
    let request = select_row(&mut state, &sources, "other", "007");
    add_origin(&mut state, &request, "007");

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
    add_origin(&mut state, &request, "  Exact-01 ");
    let candidate = &state.draft().unwrap().mixer().live[0].candidates[0];
    assert_eq!((candidate.input.as_ref(), candidate.stream_id.as_ref()), ("input-a", "  Exact-01 "));
}

#[test]
fn mixer_checkout_candidate_priority_keeps_the_same_id_from_distinct_inputs_in_add_order() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    for input in ["input-b", "input-a"] {
        let request = select_row(&mut state, &sources, input, "007");
        add_origin(&mut state, &request, "007");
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
    assert!(state.load_input("input-a", &sources).is_none(), "cached input does not trigger another load");
    add_origin(&mut state, &a, "same-id");
    add_origin(&mut state, &b, "same-id");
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

    state.select_source(Some(1), &sources);
    let current = state.load_input("input-a", &sources).unwrap();
    assert!(!state.complete_catalog(&first, Err(Error::RequestError)));
    assert!(matches!(state.input_catalog("input-a").unwrap().catalog, Catalog::Loading));
    assert!(state.complete_catalog(&current, Ok(vec![row("input-a", "current")])));
    state.edit(Edit::AddChannel).unwrap();
    add_origin(&mut state, &first, "current");
    add_origin(&mut state, &current, "stale");
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates, [] as [shared::model::MixerLiveCandidateDto; 0]);
    add_origin(&mut state, &current, "current");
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
    add_origin(&mut state, &request, "007");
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
    let id = state.active_channel().unwrap().0;
    assert_eq!(
        state.edit(Edit::DeleteChannel(id)),
        Err(CheckoutIssue::Draft(MixerCheckoutError::ReadOnlyConfirmation))
    );
    assert_eq!(state.draft().unwrap().mixer(), &reviewed);
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Test));
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Categories));
    assert_eq!(state.navigate(Navigation::Back), Ok(MixerCheckoutStep::Channels));
    rename_active(&mut state, "World News");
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
        add_origin(&mut state, &request, "007");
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
        qos: Some(crate::services::MixerProbeQos::Good),
        bitrate_estimated: false,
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
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Ready(probe_metrics(false)));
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
        assert!(!state.can_test_candidate(&selected, &sources));
        assert!(
            state.begin_probe(&selected, Some("scope-r1"), &sources).is_none(),
            "do not query a Source without the Input"
        );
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
    let next = state.begin_probe(&second, Some("scope-r1"), &sources).expect("a distinct source can run in parallel");
    assert!(state.complete_probe(&next, Ok(probe_metrics(false))), "completion order is independent");
    assert_eq!(state.probe_status(&first, Some("scope-r1"), &sources), ProbeStatus::Running);
    assert!(state.complete_probe(&failed, Err(MixerProbeFailure::Failed)));
    assert!(matches!(state.probe_status(&first, Some("scope-r1"), &sources), ProbeStatus::Failed(_)));
    let retry = state.begin_probe(&first, Some("scope-r1"), &sources).unwrap();
    assert!(!state.complete_probe(&failed, Ok(probe_metrics(false))), "previous attempt completed late");
    assert!(state.complete_probe(&retry, Ok(probe_metrics(true))));
    assert_eq!(state.probe_status(&first, Some("scope-r1"), &sources), ProbeStatus::Ready(probe_metrics(true)));
    assert_eq!(state.probe_status(&second, Some("scope-r1"), &sources), ProbeStatus::Ready(probe_metrics(false)));
}

#[test]
fn mixer_checkout_channel_test_queues_all_origins_deduplicates_and_survives_channel_switch() {
    let inputs = ["input-a", "input-b", "input-c", "input-d"].map(Arc::<str>::from);
    let origins = inputs.iter().map(|input| candidate(input, "007")).collect::<Vec<_>>();
    let sources = [SourceChoice { source_key: "owner".into(), inputs: inputs.to_vec(), mixers: vec![] }];
    let mut state = CheckoutState::start_with_mixer(
        Some(0),
        true,
        Some(MixerDto {
            name: "Mixed".into(),
            live: vec![
                MixerLiveChannelDto { name: "News".into(), candidates: origins.clone() },
                MixerLiveChannelDto {
                    name: "Sports".into(),
                    candidates: vec![origins[0].clone(), candidate("input-a", "008")],
                },
            ],
            ..Default::default()
        }),
        inputs.to_vec(),
    );
    let ids = state.channels().map(|(id, _)| id).collect::<Vec<_>>();
    let revision = Some("scope-r1");
    state.navigate(Navigation::Open(MixerCheckoutStep::Test)).unwrap();
    assert_eq!(state.test_channel_id(), Some(ids[0]));
    let first = state.queue_probes(ids[0], None, revision, &sources);
    assert_eq!(first.len(), 4);
    assert!(state.queue_probes(ids[0], None, revision, &sources).is_empty());
    for (entry, origin) in first.iter().zip(&origins) {
        assert_eq!(&entry.candidate, origin);
        assert_eq!(state.probe_status(origin, revision, &sources), ProbeStatus::Queued);
        assert!(state.start_probe(entry));
    }
    state.select_test_channel(ids[1]);
    assert_eq!(state.test_channel_id(), Some(ids[1]));
    assert_eq!(state.active_channel().unwrap().0, ids[0], "Test selection does not change the Channels editor");
    assert!(
        state.queue_probes(ids[0], None, revision, &sources).is_empty(),
        "a hidden retired action cannot queue a test"
    );
    let second = state.queue_probes(ids[1], None, revision, &sources);
    assert_eq!(second.len(), 1, "the same origin already running is shared, but another stream may start");
    assert_eq!(second[0].candidate, candidate("input-a", "008"));
    assert!(state.complete_probe(&first[3], Ok(probe_metrics(false))));
    assert!(state.complete_probe(&first[0], Err(MixerProbeFailure::Failed)));
    assert_eq!(state.probe_status(&origins[3], revision, &sources), ProbeStatus::Ready(probe_metrics(false)));
    assert_eq!(state.probe_status(&origins[1], revision, &sources), ProbeStatus::Running);
    assert_eq!(state.probe_status(&origins[3], Some("scope-r2"), &sources), ProbeStatus::Idle);
    state.navigate(Navigation::Back).unwrap();
    assert!(!state.start_probe(&second[0]), "queued work never starts after leaving Test");
    assert!(!state.complete_probe(&first[1], Ok(probe_metrics(false))));
    assert_eq!(state.draft().unwrap().mixer().live[0].candidates, origins, "testing must not change priority");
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
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Idle);
    let current = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert!(!state.complete_probe(&old, Ok(probe_metrics(true))));
    assert!(state.complete_probe(&current, Ok(probe_metrics(false))));
    assert_eq!(state.navigate(Navigation::ContinueWithoutTest), Ok(MixerCheckoutStep::Confirmation));
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Idle);
}

#[test]
fn mixer_checkout_probe_does_not_leave_running_state_after_auth_or_tab_session_invalidation() {
    let sources = fixture();
    let mut state = with_probe_candidates(&sources);
    state.navigate(Navigation::Next).unwrap();
    let selected = candidate("input-a", "007");
    let attempt = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Running);

    // The component invalidates attempts when its authenticated web token changes or disappears.
    state.clear_probes();
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Idle);
    assert!(!state.complete_probe(&attempt, Ok(probe_metrics(true))));
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Idle);

    let other = state.begin_probe(&selected, Some("scope-r1"), &sources).unwrap();
    assert!(state.complete_probe(&other, Ok(probe_metrics(false))));
    assert_eq!(state.probe_status(&selected, Some("scope-r1"), &sources), ProbeStatus::Ready(probe_metrics(false)));
}

#[test]
fn mixer_checkout_cannot_advance_with_ambiguous_names() {
    let sources = fixture();
    let mut state = with_channel(&sources);
    let request = select_row(&mut state, &sources, "input-a", "007");
    add_origin(&mut state, &request, "007");
    state.edit(Edit::MixerName("   ".into())).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::MissingMixerName));
    state.edit(Edit::MixerName("Local Mix".into())).unwrap();
    state.edit(Edit::AddChannel).unwrap();
    rename_active(&mut state, "News");
    add_origin(&mut state, &request, "007");
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::DuplicateChannelName(1)));
    let id = state.active_channel().unwrap().0;
    state.edit(Edit::DeleteChannel(id)).unwrap();
    state.navigate(Navigation::Next).unwrap();
    state.edit(Edit::AddCategory).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Err(CheckoutIssue::MissingCategoryName(0)));
    state.edit(Edit::RemoveCategory(0)).unwrap();
    assert_eq!(state.navigate(Navigation::Next), Ok(MixerCheckoutStep::Test));
}
