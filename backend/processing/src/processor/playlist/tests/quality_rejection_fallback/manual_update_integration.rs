use super::*;
use tuliprox_core::model::M3uTargetOutput;

#[tokio::test]
async fn manual_update_scope_change_before_processing_writes_no_target() {
    let temp = tempfile::tempdir().unwrap();
    let ctx = processing_context_with_events(temp.path(), CollectSink::default());
    let input = test_input("http://127.0.0.1:0", ConfigInputUpdateQualityDto::default(), 0, &[]);
    let mut target = xtream_target(false);
    let selected = Arc::make_mut(&mut target);
    selected.id = 20;
    selected.name = "selected".into();
    selected.output = vec![TargetOutput::M3u(M3uTargetOutput {
        filename: Some("selected.m3u".into()),
        include_type_in_url: false,
        mask_redirect_url: false,
        filter: None,
    })];
    install_source(&ctx, &input, &target);
    let mut changed = (*ctx.config.sources.load_full()).clone();
    Arc::make_mut(&mut changed.sources[0].targets[0]).id = 21;
    let expected = ctx.config.sources.load().playlist_update_scope();
    let run_id: PlaylistUpdateRunId = "stale-scope".into();
    exec_processing(
        ProcessingRun::for_run(
            run_id.clone(),
            ctx.client.clone(),
            ctx.config.clone(),
            Arc::new(ProcessTargets {
                enabled: true,
                inputs: vec![input.id],
                targets: vec![20],
                target_names: vec!["selected".into()],
            }),
            ctx.events.clone(),
        )
        .with_expected_scope(Some(expected))
        .with_manual_input_update(Some(InputUpdateRequest {
            input_id: input.id,
            action: InputUpdateAction::Provider(InputRefreshPolicy::NORMAL),
        }))
        .with_replace_target_contents(true)
        .with_update_guard(UpdateGuard::new())
        .with_bootstrap({
            let config = ctx.config.clone();
            let changed = Arc::new(changed);
            move || {
                config.sources.store(Arc::clone(&changed));
                std::future::ready(())
            }
        }),
    )
    .await;
    assert!(!temp.path().join("selected.m3u").exists());
    let events = ctx.events.0.lock().unwrap();
    assert!(matches!(events.as_slice(), [EventMessage::PlaylistUpdate(summary)]
        if summary.state == PlaylistUpdateState::Failure && summary.run_id.as_ref() == Some(&run_id)
            && summary.error.as_deref() == Some("Playlist update scope changed while the request was queued")));
}

#[tokio::test(start_paused = true)]
async fn replace_target_contents_deadline_releases_permit_after_prior_commit() {
    check_replacement_timeout(true).await;
}

async fn ordinary_update_fixture(root: &Path, target: &Arc<ConfigTarget>) -> PlaylistProcessingContext<CollectSink> {
    let ctx = processing_context_with_events(root, CollectSink::default());
    let input = test_input(
        "http://127.0.0.1:0",
        ConfigInputUpdateQualityDto::default(),
        3600,
        &[XtreamCluster::Video, XtreamCluster::Series],
    );
    let mut live = baseline_group_with_count(XtreamCluster::Live, 1, "Live", 100, 1);
    live.channels[0].header.name = "Current stream".into();
    live.channels[0].header.title = "Current stream".into();
    let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, vec![live]).await;
    assert!(error.is_none(), "{error:?}");
    seed_valid_cluster_cache(&ctx, &input).await;
    install_source(&ctx, &input, target);
    ctx
}

#[tokio::test]
async fn explicit_mixer_wire_feeds_an_existing_target_without_replacing_direct_input() {
    use shared::model::{MixerDto, MixerInputRefDto, MixerLiveCandidateDto, MixerLiveChannelDto};
    use tuliprox_core::model::ConfigMixer;

    let wired_feed = ConfigMixer::from(&MixerDto {
        name: "Remote Mix".into(),
        live: vec![MixerLiveChannelDto {
            name: "Mixed channel".into(),
            candidates: vec![
                // This Input is available to the Target, but is not wired to the Mixer.
                MixerLiveCandidateDto { input: "direct".into(), stream_id: "100".into() },
                MixerLiveCandidateDto { input: "remote".into(), stream_id: "200".into() },
            ],
        }],
        input_refs: vec![MixerInputRefDto { source_key: "remote-source".into(), input_name: "remote".into() }],
        targets: vec!["mixed".into(), "filtered".into()],
        ..Default::default()
    });
    assert_mixer_feed_reaches_wired_targets(wired_feed, false).await;
}

#[tokio::test]
async fn mixer_only_targets_read_the_saved_feed_without_fetching_the_provider() {
    use shared::model::{MixerDto, MixerInputRefDto, MixerLiveCandidateDto, MixerLiveChannelDto};
    use tuliprox_core::model::ConfigMixer;

    let wired_feed = ConfigMixer::from(&MixerDto {
        name: "Remote Mix".into(),
        live: vec![MixerLiveChannelDto {
            name: "Mixed channel".into(),
            candidates: vec![MixerLiveCandidateDto { input: "remote".into(), stream_id: "200".into() }],
        }],
        input_refs: vec![MixerInputRefDto { source_key: "remote-source".into(), input_name: "remote".into() }],
        targets: vec!["mixed".into(), "filtered".into()],
        ..Default::default()
    });
    assert_mixer_feed_reaches_wired_targets(wired_feed, true).await;
}

#[tokio::test]
async fn mixer_without_saved_wires_feeds_the_inputs_of_its_live_candidates() {
    use shared::model::{MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto};
    use tuliprox_core::model::ConfigMixer;

    // A Mixer saved by the checkout alone has no canvas wire yet.
    let checkout_only = ConfigMixer::from(&MixerDto {
        name: "Remote Mix".into(),
        live: vec![MixerLiveChannelDto {
            name: "Mixed channel".into(),
            candidates: vec![MixerLiveCandidateDto { input: "remote".into(), stream_id: "200".into() }],
        }],
        targets: vec!["mixed".into(), "filtered".into()],
        ..Default::default()
    });
    assert_mixer_feed_reaches_wired_targets(checkout_only, false).await;
}

/// `feed` on the `remote` Source must reach the two wired Targets with or without a direct Input.
async fn assert_mixer_feed_reaches_wired_targets(feed: tuliprox_core::model::ConfigMixer, mixer_only: bool) {
    use tuliprox_repository::load_m3u_target_storage;

    let temp = tempfile::tempdir().unwrap();
    let ctx = processing_context(temp.path());
    let mut inputs = Vec::new();
    for (id, name, stream_id) in [(1, "direct", 100), (2, "remote", 200)] {
        let mut input = test_input(
            "http://127.0.0.1:0",
            ConfigInputUpdateQualityDto::default(),
            3600,
            &[XtreamCluster::Video, XtreamCluster::Series],
        );
        let configured = Arc::make_mut(&mut input);
        configured.id = id;
        configured.name = name.intern();
        let mut group = baseline_group_with_count(XtreamCluster::Live, 1, name, stream_id, 1);
        let header = &mut group.channels[0].header;
        header.input_name = Arc::clone(&input.name);
        header.gen_uuid();
        let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, vec![group]).await;
        assert!(error.is_none(), "could not seed {name}: {error:?}");
        seed_valid_cluster_cache(&ctx, &input).await;
        inputs.push(input);
    }

    let target = |id, name: &str| {
        let mut target = xtream_target(false);
        let dto = Arc::make_mut(&mut target);
        dto.id = id;
        dto.name = name.into();
        dto.output = vec![TargetOutput::M3u(M3uTargetOutput {
            filename: Some(format!("{name}.m3u")),
            include_type_in_url: false,
            mask_redirect_url: false,
            filter: None,
        })];
        target
    };
    let mixed = target(1, "mixed");
    let plain = target(2, "plain");
    let mut filtered = target(3, "filtered");
    Arc::make_mut(&mut filtered).filter = get_filter(r#"Name = "Mixed channel""#, None).expect("filter").into();
    let mut receiving = ConfigSource { inputs: vec!["direct".into()], targets: vec![mixed.clone(), filtered.clone()] };
    let mut sources = Vec::new();
    let mut mixers = Vec::new();
    if mixer_only {
        sources.push(ConfigSource { inputs: std::mem::take(&mut receiving.inputs), targets: vec![plain.clone()] });
        mixers.push(Vec::new());
    } else {
        receiving.targets.push(plain.clone());
    }
    sources.push(receiving);
    mixers.push(Vec::new());
    sources.push(ConfigSource { inputs: vec!["remote".into()], targets: Vec::new() });
    mixers.push(vec![feed]);
    ctx.config.sources.store(Arc::new(SourcesConfig {
        group_lookup: build_group_lookup(&inputs),
        inputs,
        sources,
        mixers,
        ..Default::default()
    }));

    let (_, errors) = process_sources(&ctx).await;
    assert!(errors.is_empty(), "fixture inputs and Targets should process: {errors:?}");
    let direct_item = ("direct-0", "direct", "100");
    let mixed_item = ("Mixed channel", "remote", "200");
    let mixed_items = if mixer_only { vec![mixed_item] } else { vec![mixed_item, direct_item] };
    let expected_outputs = [(&plain, vec![direct_item]), (&mixed, mixed_items), (&filtered, vec![mixed_item])];
    for (target, expected) in expected_outputs {
        let stored = load_m3u_target_storage(&ctx.config, target).await.unwrap();
        let mut items = stored
            .iter()
            .map(|(_, item)| (item.name.as_ref(), item.input_name.as_ref(), item.input_stream_id.as_ref()))
            .collect::<Vec<_>>();
        items.sort_unstable();
        assert_eq!(items, expected, "{} output", target.name);
    }
}

/// A Mixer Target (`targets[].mix`) consumes its Source Inputs and publishes one row per mix channel.
#[tokio::test]
async fn mixer_target_publishes_each_mix_channel_from_its_first_available_origin() {
    use shared::model::{MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto};
    use tuliprox_repository::load_m3u_target_storage;

    async fn published(
        config: &tuliprox_core::model::AppConfig,
        target: &ConfigTarget,
    ) -> Vec<(String, String, String)> {
        let mut rows: Vec<_> = load_m3u_target_storage(config, target)
            .await
            .unwrap()
            .iter()
            .map(|(_, item)| {
                (
                    item.name.as_ref().to_owned(),
                    item.input_name.as_ref().to_owned(),
                    item.input_stream_id.as_ref().to_owned(),
                )
            })
            .collect();
        rows.sort_unstable();
        rows
    }

    let temp = tempfile::tempdir().unwrap();
    let ctx = processing_context(temp.path());
    let mut inputs = Vec::new();
    for (id, name, stream_id) in [(1, "direct", 100), (2, "remote", 200)] {
        let mut input = test_input(
            "http://127.0.0.1:0",
            ConfigInputUpdateQualityDto::default(),
            3600,
            &[XtreamCluster::Video, XtreamCluster::Series],
        );
        let configured = Arc::make_mut(&mut input);
        configured.id = id;
        configured.name = name.intern();
        let mut group = baseline_group_with_count(XtreamCluster::Live, 1, name, stream_id, 1);
        let header = &mut group.channels[0].header;
        header.input_name = Arc::clone(&input.name);
        header.gen_uuid();
        let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, vec![group]).await;
        assert!(error.is_none(), "could not seed {name}: {error:?}");
        seed_valid_cluster_cache(&ctx, &input).await;
        inputs.push(input);
    }
    let candidate =
        |input: &str, stream_id: &str| MixerLiveCandidateDto { input: input.into(), stream_id: stream_id.into() };
    let channel =
        |name: &str, candidates: Vec<MixerLiveCandidateDto>| MixerLiveChannelDto { name: name.into(), candidates };
    let target = |id, name: &str| {
        let mut target = xtream_target(false);
        let dto = Arc::make_mut(&mut target);
        dto.id = id;
        dto.name = name.into();
        dto.output = vec![TargetOutput::M3u(M3uTargetOutput {
            filename: Some(format!("{name}.m3u")),
            include_type_in_url: false,
            mask_redirect_url: false,
            filter: None,
        })];
        target
    };
    let mixed = target(1, "mixed");
    let plain = target(2, "plain");
    ctx.config.sources.store(Arc::new(SourcesConfig {
        group_lookup: build_group_lookup(&inputs),
        inputs,
        sources: vec![
            ConfigSource { inputs: vec!["remote".into(), "direct".into()], targets: vec![mixed.clone()] },
            ConfigSource { inputs: vec!["direct".into()], targets: vec![plain.clone()] },
        ],
        target_mixes: std::collections::HashMap::from([(
            "mixed".to_owned(),
            MixerTargetDto {
                live: vec![
                    channel("Mixed channel", vec![candidate("direct", "100"), candidate("remote", "200")]),
                    // The first origin is missing, so the next configured origin supplies the channel.
                    channel("Fallback channel", vec![candidate("remote", "999"), candidate("remote", "200")]),
                ],
                ..Default::default()
            },
        )]),
        ..Default::default()
    }));

    let (_, errors) = process_sources(&ctx).await;
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        published(&ctx.config, &mixed).await,
        [
            ("Fallback channel".to_owned(), "remote".to_owned(), "200".to_owned()),
            ("Mixed channel".to_owned(), "direct".to_owned(), "100".to_owned()),
        ],
        "one row per mix channel, under the mix name and the first origin that has it"
    );
    assert_eq!(
        published(&ctx.config, &plain).await,
        [("direct-0".to_owned(), "direct".to_owned(), "100".to_owned())],
        "an ordinary Target beside the Mixer Target keeps its own row"
    );
}

// Select by the snapshot's Target identity, never by which Input it happens to share.
async fn update_saved_mixer_fixture(
    ctx: &PlaylistProcessingContext<shared::model::NoopSink>,
    input_id: u16,
    selected: Option<&ConfigTarget>,
) {
    let mut next = ctx.clone();
    next.processed_inputs = Arc::default();
    next.input_completions = Arc::default();
    if let Some(selected) = selected {
        next.user_targets = Arc::new(ProcessTargets {
            enabled: true,
            inputs: vec![input_id],
            targets: vec![selected.id],
            target_names: vec![selected.name.clone()],
        });
    }
    let (_, errors) = process_sources(&next).await;
    assert!(errors.is_empty(), "fixture Update must only use the saved Input: {errors:?}");
}

/// Updating a Mixer cannot publish to a different Target merely because it shares the Input.
#[tokio::test]
async fn mixer_target_selective_xtream_update_keeps_the_other_publication_intact() {
    use shared::model::{MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto};
    use tuliprox_repository::{
        build_input_storage_path, get_target_id_mapping_file, get_target_storage_path, xtream_get_file_path,
    };

    for (process_parallel, disk_based_processing, reverse_sources) in [(false, false, false), (true, true, true)] {
        let temp = tempfile::tempdir().unwrap();
        let ctx = processing_context(temp.path());
        let config = Config { process_parallel, disk_based_processing, ..(*ctx.config.config.load_full()).clone() };
        ctx.config.config.store(Arc::new(config));
        let input = test_input(
            "http://127.0.0.1:0",
            ConfigInputUpdateQualityDto::default(),
            3600,
            &[XtreamCluster::Video, XtreamCluster::Series],
        );
        let groups = vec![
            baseline_group_with_count(XtreamCluster::Live, 1, "Original news", 100, 1),
            baseline_group_with_count(XtreamCluster::Live, 2, "Original sports", 200, 1),
        ];
        let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, groups).await;
        assert!(error.is_none(), "could not seed the shared fixture Input: {error:?}");
        seed_valid_cluster_cache(&ctx, &input).await;

        let target = |id, name: &str| {
            let mut target = xtream_target(false);
            let inner = Arc::make_mut(&mut target);
            inner.id = id;
            inner.name = name.to_owned();
            target
        };
        let ordinary = target(17, "ordinary-fixture");
        let mixer = target(29, "mixer-fixture");
        let source = |target: &Arc<ConfigTarget>| ConfigSource {
            inputs: vec![input.name.clone()],
            targets: vec![Arc::clone(target)],
        };
        let mut sources = vec![source(&mixer), source(&ordinary)];
        if reverse_sources {
            sources.reverse();
        }
        let inputs = vec![Arc::clone(&input)];
        ctx.config.sources.store(Arc::new(SourcesConfig {
            group_lookup: build_group_lookup(&inputs),
            inputs,
            sources,
            target_mixes: HashMap::from([(mixer.name.clone(), MixerTargetDto::default())]),
            ..Default::default()
        }));

        let config = ctx.config.config.load_full();
        let publication_bytes = |target: &ConfigTarget| {
            let storage = xtream_get_storage_path(&config, &target.name).unwrap();
            let mapping = get_target_id_mapping_file(&get_target_storage_path(&config, &target.name).unwrap());
            [get_live_cat_collection_path(&storage), xtream_get_file_path(&storage, XtreamCluster::Live), mapping]
                .map(|path| std::fs::read(path).unwrap())
        };
        let input_storage = build_input_storage_path(&input.name, &config.storage_dir);
        let raw = || std::fs::read(xtream_get_file_path(&input_storage, XtreamCluster::Live)).unwrap();
        let original_input = raw();

        update_saved_mixer_fixture(&ctx, input.id, None).await;
        let original_ordinary = publication_bytes(&ordinary);
        let original_mixer = publication_bytes(&mixer);
        let mut changed = (*ctx.config.sources.load_full()).clone();
        changed.target_mixes.get_mut(&mixer.name).unwrap().live.push(MixerLiveChannelDto {
            name: "Final news".into(),
            candidates: vec![MixerLiveCandidateDto { input: input.name.clone(), stream_id: "100".into() }],
        });
        ctx.config.sources.store(Arc::new(changed));
        assert_eq!(publication_bytes(&mixer), original_mixer, "editing Sources alone does not publish");
        assert_eq!(publication_bytes(&ordinary), original_ordinary);

        update_saved_mixer_fixture(&ctx, input.id, Some(&mixer)).await;
        assert_eq!(
            publication_bytes(&ordinary),
            original_ordinary,
            "selective Mixer Update must not republish the ordinary Target"
        );
        assert_eq!(raw(), original_input, "publish only Target-owned rows, never projected rows in the shared Input");
        let projected = load_xtream_target_storage(&ctx.config, &mixer).await.unwrap();
        assert_eq!(projected.live.len(), 1);
        let (_, row) = projected.live.iter().next().unwrap();
        assert_eq!(row.name.as_ref(), "Final news");
        assert_eq!(row.input_name, input.name);
        assert_eq!(row.input_stream_id.as_ref(), "100");
        let categories: serde_json::Value = serde_json::from_slice(&publication_bytes(&mixer)[0]).unwrap();
        assert_eq!(categories[0]["category_name"], "Mixer", "the Xtream writer uses the projected item's group");
        assert_eq!(row.title.as_ref(), "Final news");
        assert_eq!(row.group.as_ref(), "Mixer");
        let updated_mixer = publication_bytes(&mixer);

        update_saved_mixer_fixture(&ctx, input.id, Some(&ordinary)).await;
        assert_eq!(publication_bytes(&mixer), updated_mixer, "ordinary Update must not replace the Mixer output");
        assert_eq!(raw(), original_input);
        let published = load_xtream_target_storage(&ctx.config, &ordinary).await.unwrap();
        let names: Vec<_> = published.live.iter().map(|(_, row)| (row.name.as_ref(), row.group.as_ref())).collect();
        assert_eq!(names, [("Original news-0", "Original news"), ("Original sports-0", "Original sports")]);
    }
}

/// A Mixer Target consumes only the Inputs of its own Source. A Mixer saved by the previous format that still
/// names the Mixer Target in `targets` must not add another Source's Input to it.
#[tokio::test]
async fn mixer_target_is_not_fed_by_a_mixer_saved_by_the_previous_format() {
    use shared::model::{MixerDto, MixerInputRefDto, MixerLiveCandidateDto, MixerLiveChannelDto, MixerTargetDto};
    use tuliprox_core::model::ConfigMixer;
    use tuliprox_repository::load_m3u_target_storage;

    let temp = tempfile::tempdir().unwrap();
    let ctx = processing_context(temp.path());
    let mut inputs = Vec::new();
    for (id, name, stream_id) in [(1, "direct", 100), (2, "remote", 200)] {
        let mut input = test_input(
            "http://127.0.0.1:0",
            ConfigInputUpdateQualityDto::default(),
            3600,
            &[XtreamCluster::Video, XtreamCluster::Series],
        );
        let configured = Arc::make_mut(&mut input);
        configured.id = id;
        configured.name = name.intern();
        let mut group = baseline_group_with_count(XtreamCluster::Live, 1, name, stream_id, 1);
        let header = &mut group.channels[0].header;
        header.input_name = Arc::clone(&input.name);
        header.gen_uuid();
        let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, vec![group]).await;
        assert!(error.is_none(), "could not seed {name}: {error:?}");
        seed_valid_cluster_cache(&ctx, &input).await;
        inputs.push(input);
    }
    let candidate =
        |input: &str, stream_id: &str| MixerLiveCandidateDto { input: input.into(), stream_id: stream_id.into() };
    let mut target = xtream_target(false);
    let configured = Arc::make_mut(&mut target);
    configured.id = 1;
    configured.name = "mixed".into();
    configured.output = vec![TargetOutput::M3u(M3uTargetOutput {
        filename: Some("mixed.m3u".into()),
        include_type_in_url: false,
        mask_redirect_url: false,
        filter: None,
    })];
    let mixed = target;
    ctx.config.sources.store(Arc::new(SourcesConfig {
        group_lookup: build_group_lookup(&inputs),
        inputs,
        sources: vec![
            ConfigSource { inputs: vec!["direct".into()], targets: vec![mixed.clone()] },
            ConfigSource { inputs: vec!["remote".into()], targets: Vec::new() },
        ],
        mixers: vec![
            Vec::new(),
            vec![ConfigMixer::from(&MixerDto {
                name: "Old Mix".into(),
                input_refs: vec![MixerInputRefDto { source_key: "remote".into(), input_name: "remote".into() }],
                targets: vec!["mixed".into()],
                ..Default::default()
            })],
        ],
        target_mixes: std::collections::HashMap::from([(
            "mixed".to_owned(),
            MixerTargetDto {
                // `remote` is the first choice, but it is not an Input of the Mixer Target's Source.
                live: vec![MixerLiveChannelDto {
                    name: "Mixed channel".into(),
                    candidates: vec![candidate("remote", "200"), candidate("direct", "100")],
                }],
                ..Default::default()
            },
        )]),
        ..Default::default()
    }));

    let (_, errors) = process_sources(&ctx).await;
    assert!(errors.is_empty(), "{errors:?}");
    let rows: Vec<_> = load_m3u_target_storage(&ctx.config, &mixed)
        .await
        .unwrap()
        .iter()
        .map(|(_, item)| (item.name.as_ref().to_owned(), item.input_name.as_ref().to_owned()))
        .collect();
    assert_eq!(
        rows,
        [("Mixed channel".to_owned(), "direct".to_owned())],
        "the previous-format Mixer must not bring another Source's Input to the Mixer Target"
    );
}

#[tokio::test]
async fn wired_mixer_movie_card_uses_saved_input_priority_not_cache_load_order() {
    use shared::model::{MixerDto, MixerInputRefDto, StreamProperties, VideoStreamProperties};
    use tuliprox_core::model::ConfigMixer;

    let temp = tempfile::tempdir().unwrap();
    let ctx = processing_context(temp.path());
    let mut inputs = Vec::new();
    for (id, name, title, stream_id) in
        [(1, "direct", "Direct film", 100), (2, "alpha", "Alternate title", 200), (3, "zeta", "Preferred title", 300)]
    {
        let mut input = test_input(
            "http://127.0.0.1:0",
            ConfigInputUpdateQualityDto::default(),
            3600,
            &[XtreamCluster::Live, XtreamCluster::Series],
        );
        let configured = Arc::make_mut(&mut input);
        configured.id = id;
        configured.name = name.intern();
        let mut group = baseline_group_with_count(XtreamCluster::Video, id.into(), title, stream_id, 1);
        let header = &mut group.channels[0].header;
        header.input_name = Arc::clone(&input.name);
        header.additional_properties =
            Some(StreamProperties::Video(Box::new(VideoStreamProperties { tmdb: Some(42), ..Default::default() })));
        header.gen_uuid();
        let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &input, vec![group]).await;
        assert!(error.is_none(), "could not seed {name}: {error:?}");
        seed_valid_cluster_cache(&ctx, &input).await;
        inputs.push(input);
    }

    let destination = xtream_target(false);
    let feed = ConfigMixer::from(&MixerDto {
        name: "Movie Mix".into(),
        input_refs: ["zeta", "alpha"]
            .map(|name| MixerInputRefDto { source_key: format!("{name}-source"), input_name: name.into() })
            .to_vec(),
        targets: vec![destination.name.clone()],
        ..Default::default()
    });
    ctx.config.sources.store(Arc::new(SourcesConfig {
        group_lookup: build_group_lookup(&inputs),
        inputs,
        sources: vec![
            ConfigSource { inputs: vec!["direct".into()], targets: vec![Arc::clone(&destination)] },
            ConfigSource { inputs: vec!["alpha".into()], targets: Vec::new() },
            ConfigSource { inputs: vec!["zeta".into()], targets: Vec::new() },
        ],
        mixers: vec![Vec::new(), vec![feed], Vec::new()],
        ..Default::default()
    }));

    let (_, errors) = process_sources(&ctx).await;
    assert!(errors.is_empty(), "fixture Inputs and Target should process: {errors:?}");
    let stored = load_xtream_target_storage(&ctx.config, &destination).await.unwrap();
    let mut movies: Vec<_> = stored
        .vod
        .iter()
        .map(|(_, item)| (item.name.as_ref(), item.input_name.as_ref(), item.input_stream_id.as_ref()))
        .collect();
    movies.sort_unstable();
    assert_eq!(movies, [("Direct film-0", "direct", "100"), ("Preferred title-0", "zeta", "300")]);
}

async fn seed_wired_series(
    config: &Arc<AppConfig>,
    id: u16,
    input_name: &str,
    title: &str,
    episodes: &[(u32, u32)],
) -> Arc<ConfigInput> {
    use shared::model::StreamProperties;

    let mut input = test_input(
        "http://127.0.0.1:0",
        ConfigInputUpdateQualityDto::default(),
        3600,
        &[XtreamCluster::Live, XtreamCluster::Video],
    );
    let configured = Arc::make_mut(&mut input);
    configured.id = id;
    configured.name = input_name.intern();
    let mut group = baseline_group_with_count(XtreamCluster::Series, id.into(), title, u32::from(id) * 100, 1);
    let header = &mut group.channels[0].header;
    header.input_name = Arc::clone(&input.name);
    header.name = title.intern();
    header.title = Arc::clone(&header.name);
    header.additional_properties = Some(StreamProperties::Series(Box::new(SeriesStreamProperties {
        name: Arc::clone(&header.name),
        tmdb: Some(42),
        details: Some(SeriesStreamDetailProperties {
            year: None,
            seasons: None,
            episodes: Some(
                episodes
                    .iter()
                    .map(|&(provider_id, number)| SeriesStreamDetailEpisodeProperties {
                        id: provider_id,
                        season: 1,
                        episode_num: number,
                        title: format!("Episode {number}").into(),
                        container_extension: "mp4".into(),
                        ..Default::default()
                    })
                    .collect(),
            ),
        }),
        ..Default::default()
    })));
    header.gen_uuid();
    let (_, error) = tuliprox_repository::persist_input_playlist(config, &input, vec![group]).await;
    assert!(error.is_none(), "could not seed {input_name}: {error:?}");
    input
}

#[tokio::test]
async fn wired_mixer_series_card_lists_union_with_distinct_target_episode_ids() {
    assert_wired_mixer_series_publication(None, None, &[(1, "alpha", "101"), (2, "zeta", "202"), (3, "zeta", "101")])
        .await;
}

#[tokio::test]
async fn wired_mixer_series_card_hides_episodes_excluded_by_xtream_output_filter() {
    assert_wired_mixer_series_publication(
        None,
        Some(r#"Title != "Episode 2""#),
        &[(1, "alpha", "101"), (3, "zeta", "101")],
    )
    .await;
}

#[tokio::test]
async fn wired_mixer_series_keeps_preferred_card_when_its_episodes_are_filtered() {
    // The Target keeps both series cards but filters every episode from the preferred Input.
    assert_wired_mixer_series_publication(
        Some(r#"NOT (Name = "Preferred show" AND (Title = "Episode 2" OR Title = "Episode 3"))"#),
        None,
        &[(1, "alpha", "101"), (2, "alpha", "102")],
    )
    .await;
}

async fn assert_wired_mixer_series_publication(
    target_filter: Option<&str>,
    output_filter: Option<&str>,
    expected: &[(u32, &str, &str)],
) {
    use shared::model::{MixerDto, MixerInputRefDto, StreamProperties};
    use tuliprox_core::model::ConfigMixer;
    use tuliprox_repository::{get_target_id_mapping_file, get_target_storage_path, BPlusTreeQuery, VirtualIdRecord};

    let temp = tempfile::tempdir().unwrap();
    let mut destination = xtream_target(false);
    if let Some(filter) = target_filter {
        Arc::make_mut(&mut destination).filter = get_filter(filter, None).expect("Target filter").into();
    }
    if let Some(filter) = output_filter {
        let TargetOutput::Xtream(output) = &mut Arc::make_mut(&mut destination).output[0] else {
            panic!("Xtream test output");
        };
        output.filter = Some(get_filter(filter, None).expect("output filter"));
    }
    let ctx = ordinary_update_fixture(temp.path(), &destination).await;
    let direct = Arc::clone(&ctx.config.sources.load().inputs[0]);
    // Provider episode IDs are not globally unique: 101 names E01 on alpha and E03 on zeta.
    let alpha = seed_wired_series(&ctx.config, 2, "alpha", "Alternate show", &[(101, 1), (102, 2)]).await;
    let zeta = seed_wired_series(&ctx.config, 3, "zeta", "Preferred show", &[(202, 2), (101, 3)]).await;
    let inputs = vec![direct, alpha, zeta];
    let feed = ConfigMixer::from(&MixerDto {
        name: "Series Mix".into(),
        input_refs: ["zeta", "alpha"]
            .map(|name| MixerInputRefDto { source_key: format!("{name}-source"), input_name: name.into() })
            .to_vec(),
        targets: vec![destination.name.clone()],
        ..Default::default()
    });
    ctx.config.sources.store(Arc::new(SourcesConfig {
        group_lookup: build_group_lookup(&inputs),
        sources: vec![
            ConfigSource { inputs: vec![Arc::clone(&inputs[0].name)], targets: vec![Arc::clone(&destination)] },
            ConfigSource { inputs: vec!["alpha".into()], targets: Vec::new() },
            ConfigSource { inputs: vec!["zeta".into()], targets: Vec::new() },
        ],
        inputs,
        mixers: vec![Vec::new(), vec![feed], Vec::new()],
        ..Default::default()
    }));

    let (_, errors) = process_sources(&ctx).await;
    assert!(errors.is_empty(), "fixture Inputs and Target should process: {errors:?}");
    let stored = load_xtream_target_storage(&ctx.config, &destination).await.unwrap();
    let mut cards = stored.series.iter().filter(|(_, item)| item.item_type == PlaylistItemType::SeriesInfo);
    let (_, card) = cards.next().expect("the merged series must have a card");
    assert!(cards.next().is_none(), "one card for the shared series TMDB ID");
    let storage = PlaylistStorageState::new();
    let card = xtream_get_item_for_stream_id(
        card.virtual_id.get(),
        &ctx.config,
        &storage,
        &destination,
        Some(XtreamCluster::Series),
    )
    .await
    .expect("full series card");
    let Some(StreamProperties::Series(series)) = &card.additional_properties else { panic!("missing series metadata") };
    let episodes = series.details.as_ref().and_then(|details| details.episodes.as_ref()).expect("published episodes");
    assert_eq!(
        episodes.iter().map(|episode| (episode.season, episode.episode_num)).collect::<Vec<_>>(),
        expected.iter().map(|(number, _, _)| (1, *number)).collect::<Vec<_>>()
    );
    assert_eq!(card.name.as_ref(), "Preferred show");
    assert_eq!(card.input_name.as_ref(), "zeta");

    let target_path = get_target_storage_path(&ctx.config.config.load(), &destination.name).expect("Target storage");
    let mapping_path = get_target_id_mapping_file(&target_path);
    let mut mapping = BPlusTreeQuery::<u32, VirtualIdRecord>::try_new(&mapping_path)
        .unwrap_or_else(|error| panic!("cannot read Target ID mapping {}: {error}", mapping_path.display()));
    let mut seen_ids = HashSet::new();
    for (episode, &(_, origin, stream_id)) in episodes.iter().zip(expected) {
        assert!(episode.id > 0 && seen_ids.insert(episode.id), "every episode has its own nonzero Target ID");
        let row = stored.series.query(&episode.id).expect("published episode ID must resolve");
        assert_eq!(row.item_type, PlaylistItemType::Series);
        assert_eq!((row.input_name.as_ref(), row.input_stream_id.as_ref()), (origin, stream_id));
        let Some(StreamProperties::Episode(properties)) = &row.additional_properties else {
            panic!("missing episode properties");
        };
        assert_eq!((properties.season, properties.episode), (episode.season, episode.episode_num));
        let record = mapping.query_zero_copy(&episode.id).unwrap().expect("episode ID mapping");
        assert_eq!(record.parent_virtual_id, card.virtual_id);
    }
    assert_eq!(stored.series.len(), 1 + expected.len(), "one card and only its published episodes");
}

#[tokio::test]
async fn unreadable_mixer_feed_blocks_replacement_like_a_failed_input() {
    assert_missing_mixer_feed_preserves_publication(false).await;
}

#[tokio::test]
async fn mixer_only_target_keeps_its_publication_without_a_saved_playlist() {
    assert_missing_mixer_feed_preserves_publication(true).await;
}

#[tokio::test]
async fn mixer_target_replacement_cannot_use_the_feed_of_an_ordinary_sibling() {
    use shared::model::{MixerDto, MixerInputRefDto, MixerTargetDto};
    use tuliprox_core::model::ConfigMixer;

    let temp = tempfile::tempdir().unwrap();
    let mut ctx = processing_context(temp.path());
    ctx.replace_target_contents = true;
    let mut remote = test_input("http://127.0.0.1:0", ConfigInputUpdateQualityDto::default(), 3600, &[]);
    Arc::make_mut(&mut remote).name = "remote".intern();
    let mut group = baseline_group_with_count(XtreamCluster::Live, 1, "Legacy", 100, 1);
    group.channels[0].header.input_name = remote.name.clone();
    group.channels[0].header.gen_uuid();
    let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &remote, vec![group]).await;
    assert!(error.is_none(), "{error:?}");

    let mixed = xtream_target(true);
    let sibling = Arc::new(ConfigTarget { id: 2, name: "legacy-sibling".into(), ..mixed.as_ref().clone() });
    let cache = Arc::new(PlaylistStorageState::new());
    ctx.playlist_state = Some(cache.clone());
    seed_xtream_target(&ctx, &mixed, &cache).await;
    ctx.config.sources.store(Arc::new(SourcesConfig {
        inputs: vec![Arc::clone(&remote)],
        sources: vec![
            ConfigSource { inputs: vec![], targets: vec![Arc::clone(&mixed), Arc::clone(&sibling)] },
            ConfigSource { inputs: vec![remote.name.clone()], targets: vec![] },
        ],
        mixers: vec![
            vec![],
            vec![ConfigMixer::from(&MixerDto {
                name: "Legacy feed".into(),
                input_refs: vec![MixerInputRefDto {
                    source_key: "remote-source".into(),
                    input_name: remote.name.clone(),
                }],
                targets: vec![sibling.name.clone()],
                ..Default::default()
            })],
        ],
        target_mixes: HashMap::from([(mixed.name.clone(), MixerTargetDto::default())]),
        ..Default::default()
    }));
    let config = Arc::clone(&ctx.config);
    let (_, stats, errors) = process_source(0, Arc::new(ctx)).await;
    assert!(errors.iter().any(|error| error.message().contains("no usable inputs")), "{errors:?}");
    assert_eq!(stats.iter().map(|target| target.success).collect::<Vec<_>>(), [false, true]);
    assert_target_counts(&config, &mixed, [2, 2, 2]).await;
    assert_target_counts(&config, &sibling, [1, 0, 0]).await;
}

async fn assert_missing_mixer_feed_preserves_publication(mixer_only: bool) {
    use shared::model::{MixerDto, MixerInputRefDto, MixerLiveCandidateDto, MixerLiveChannelDto};
    use tuliprox_core::model::ConfigMixer;

    let temp = tempfile::tempdir().unwrap();
    let mut ctx = processing_context(temp.path());
    ctx.replace_target_contents = true;
    let direct = test_input(
        "http://127.0.0.1:0",
        ConfigInputUpdateQualityDto::default(),
        3600,
        &[XtreamCluster::Video, XtreamCluster::Series],
    );
    let mut remote = direct.clone();
    let configured = Arc::make_mut(&mut remote);
    configured.id = 2;
    configured.name = "remote".intern();
    let group = baseline_group_with_count(XtreamCluster::Live, 1, "direct", 100, 1);
    let (_, error) = tuliprox_repository::persist_input_playlist(&ctx.config, &direct, vec![group]).await;
    assert!(error.is_none(), "could not seed the direct Input: {error:?}");
    seed_valid_cluster_cache(&ctx, &direct).await;

    let destination = xtream_target(true);
    let cache = Arc::new(PlaylistStorageState::new());
    ctx.playlist_state = Some(cache.clone());
    seed_xtream_target(&ctx, &destination, &cache).await;
    install_source(&ctx, &direct, &destination);
    let mut sources = (*ctx.config.sources.load_full()).clone();
    if mixer_only {
        sources.sources[0].inputs.clear();
    }
    sources.inputs.push(remote.clone());
    sources.sources.push(ConfigSource { inputs: vec![remote.name.clone()], targets: Vec::new() });
    sources.mixers = vec![
        Vec::new(),
        vec![ConfigMixer::from(&MixerDto {
            name: "Remote Mix".into(),
            live: vec![MixerLiveChannelDto {
                name: "Mixed channel".into(),
                candidates: vec![MixerLiveCandidateDto { input: remote.name.clone(), stream_id: "200".into() }],
            }],
            input_refs: vec![MixerInputRefDto { source_key: "remote-source".into(), input_name: remote.name.clone() }],
            targets: vec![destination.name.clone()],
            ..Default::default()
        })],
    ];
    // No playlist has been persisted for the Mixer's Input.
    ctx.config.sources.store(Arc::new(sources));
    let config = Arc::clone(&ctx.config);
    let (_, stats, errors) = process_source(0, Arc::new(ctx)).await;
    assert_eq!(stats.len(), 1);
    assert!(!stats[0].success, "replacement must not drop the missing feed's content");
    let explains_failure = errors.iter().any(|error| {
        let message = error.message();
        message.contains(&destination.name) && message.contains("remote")
    });
    assert!(explains_failure, "{errors:?}");
    assert_target_counts(&config, &destination, [2, 2, 2]).await;
}

#[tokio::test(start_paused = true)]
async fn ordinary_update_timeout_drains_the_m3u_cache_publication() {
    use tuliprox_repository::{get_target_id_mapping_file, get_target_storage_path, load_m3u_target_storage};

    let directory = tempfile::tempdir().unwrap();
    let mut target = xtream_target(true);
    Arc::make_mut(&mut target).output = vec![TargetOutput::M3u(M3uTargetOutput {
        filename: Some("published.m3u".into()),
        include_type_in_url: false,
        mask_redirect_url: false,
        filter: None,
    })];
    let ctx = ordinary_update_fixture(directory.path(), &target).await;
    let state = Arc::new(PlaylistStorageState::new());
    let cache_reader = state.data.read().await;
    let guard = UpdateGuard::new();
    let run = ProcessingRun::for_run(
        "ordinary-publication-timeout".into(),
        ctx.client.clone(),
        ctx.config.clone(),
        ctx.user_targets.clone(),
        ctx.events.clone(),
    )
    .with_playlist_state(state.clone())
    .with_update_guard(guard.clone());
    let mut worker = tokio::spawn(exec_processing(run));
    let started = std::time::Instant::now();
    while state.failover_group_generation(&target.name) == 0 {
        assert!(
            !worker.is_finished() && started.elapsed() < Duration::from_secs(20),
            "ordinary writer must reach cache publication"
        );
        tokio::task::yield_now().await;
    }
    assert!(std::fs::read_to_string(directory.path().join("published.m3u")).unwrap().contains("Current stream"));
    assert!(cache_reader.get(&target.name).is_none());
    let target_path = get_target_storage_path(&ctx.config.config.load(), &target.name).unwrap();
    let mapping = get_target_id_mapping_file(&target_path);
    assert!(ctx.config.file_locks.try_write_lock(&mapping).await.is_err());

    tokio::time::advance(Duration::from_secs(3601)).await;
    assert!(tokio::time::timeout(Duration::from_millis(10), &mut worker).await.is_err());
    assert!(guard.try_playlist().is_none());
    assert!(ctx.config.file_locks.try_write_lock(&mapping).await.is_err());
    drop(cache_reader);
    worker.await.unwrap();
    assert!(guard.try_playlist().is_some());
    assert!(ctx.config.file_locks.try_write_lock(&mapping).await.is_ok());
    let on_disk = load_m3u_target_storage(&ctx.config, &target).await.unwrap();
    let cache = state.data.read().await;
    let stored = cache.get(&target.name).unwrap();
    assert_eq!(stored.m3u.as_ref().unwrap().len(), on_disk.len());
    assert_eq!(on_disk.len(), 1);
    assert_eq!(stored.id_mapping.as_ref().unwrap().len(), 1);
    assert!(ctx.events.0.lock().unwrap().iter().any(
        |event| matches!(event, EventMessage::PlaylistUpdate(summary) if summary.state == PlaylistUpdateState::Failure)
    ));
}

#[tokio::test(start_paused = true)]
async fn ordinary_update_timeout_cancels_the_initial_xtream_output_lock_wait() {
    use tuliprox_repository::{
        get_target_id_mapping_file, get_target_storage_path, xtream_category_view_lock_path, xtream_get_file_path,
    };

    let directory = tempfile::tempdir().unwrap();
    let target = xtream_target(true);
    let ctx = ordinary_update_fixture(directory.path(), &target).await;
    let config = ctx.config.config.load_full();
    let storage = xtream_get_storage_path(&config, &target.name).unwrap();
    let category_lock = xtream_category_view_lock_path(&storage);
    let mapping = get_target_id_mapping_file(&get_target_storage_path(&config, &target.name).unwrap());
    let locks = &ctx.config.file_locks;
    let reader = locks.read_lock(&category_lock).await;
    let state = Arc::new(PlaylistStorageState::new());
    let guard = UpdateGuard::new();
    let run = ProcessingRun::for_run(
        "ordinary-blocked-output".into(),
        ctx.client.clone(),
        ctx.config.clone(),
        ctx.user_targets.clone(),
        ctx.events.clone(),
    )
    .with_playlist_state(state.clone())
    .with_update_guard(guard.clone());
    let worker = tokio::spawn(exec_processing(run));
    let started = std::time::Instant::now();
    loop {
        // An additional reader queues behind the writer once it requests the view lock.
        let probe = locks.read_lock(&category_lock);
        tokio::pin!(probe);
        if futures::poll!(probe).is_pending() {
            break;
        }
        assert!(!worker.is_finished() && started.elapsed() < Duration::from_secs(20));
        tokio::task::yield_now().await;
    }
    assert!(locks.try_write_lock(&mapping).await.is_err());
    tokio::time::advance(Duration::from_secs(3601)).await;
    tokio::time::timeout(Duration::from_secs(1), worker).await.expect("initial lock wait must cancel").unwrap();
    assert!(guard.try_playlist().is_some());
    assert!(locks.try_write_lock(&mapping).await.is_ok());
    drop(reader);
    assert!(!xtream_get_file_path(&storage, XtreamCluster::Live).exists());
    assert_eq!(state.failover_group_generation(&target.name), 0);
    assert!(state.data.read().await.get(&target.name).is_none());
}

#[derive(Clone)]
struct PausedOutputPlugin {
    entered: Arc<tokio::sync::Semaphore>,
    resume: Arc<tokio::sync::Semaphore>,
}

impl PluginHost for PausedOutputPlugin {
    async fn render_output(
        &self,
        _plugin: &str,
        _ctx: &HookCtx<'_>,
        request: &shared::model::PluginOutputRequest<'_>,
        _items: &[&PlaylistItem],
    ) -> Result<(), String> {
        self.entered.add_permits(1);
        self.resume.acquire().await.unwrap().forget();
        tokio::fs::write(request.path, b"plugin output").await.map_err(|error| error.to_string())
    }
}

#[tokio::test(start_paused = true)]
async fn ordinary_update_timeout_drains_plugin_publication() {
    use tuliprox_core::model::PluginTargetOutput;
    use tuliprox_repository::{get_target_id_mapping_file, get_target_storage_path};

    let directory = tempfile::tempdir().unwrap();
    let mut target = xtream_target(false);
    Arc::make_mut(&mut target).output = vec![TargetOutput::Plugin(PluginTargetOutput {
        plugin: "fixture".into(),
        format: None,
        filename: Some("streams.txt".into()),
        plugin_config: serde_json::Map::new(),
        filter: None,
    })];
    let ctx = ordinary_update_fixture(directory.path(), &target).await;
    let target_path = get_target_storage_path(&ctx.config.config.load(), &target.name).unwrap();
    let mapping = get_target_id_mapping_file(&target_path);
    let guard = UpdateGuard::new();
    let plugin = PausedOutputPlugin {
        entered: Arc::new(tokio::sync::Semaphore::new(0)),
        resume: Arc::new(tokio::sync::Semaphore::new(0)),
    };
    let run = ProcessingRun::for_run(
        "ordinary-plugin-timeout".into(),
        ctx.client.clone(),
        ctx.config.clone(),
        ctx.user_targets.clone(),
        ctx.events.clone(),
    )
    .with_plugins(plugin.clone())
    .with_update_guard(guard.clone());
    let mut worker = tokio::spawn(exec_processing(run));
    let started = std::time::Instant::now();
    while plugin.entered.try_acquire().is_err() {
        assert!(!worker.is_finished() && started.elapsed() < Duration::from_secs(20));
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(3601)).await;
    assert!(tokio::time::timeout(Duration::from_millis(10), &mut worker).await.is_err());
    assert!(guard.try_playlist().is_none());
    assert!(ctx.config.file_locks.try_write_lock(&mapping).await.is_err());
    plugin.resume.add_permits(1);
    worker.await.unwrap();
    assert!(guard.try_playlist().is_some());
    assert_eq!(std::fs::read(target_path.join("streams.txt")).unwrap(), b"plugin output");
}

#[tokio::test(start_paused = true)]
async fn replace_target_contents_deadline_fails_without_a_publication() { check_replacement_timeout(false).await; }

async fn check_replacement_timeout(publish_first: bool) {
    use tuliprox_repository::{get_target_id_mapping_file, get_target_storage_path, xtream_category_view_lock_path};

    let temp = tempfile::tempdir().unwrap();
    let server = TestXtreamServer::start([2, 2, 2]);
    let ctx = processing_context_with_events(temp.path(), CollectSink::default());
    let mut config = (*ctx.config.config.load_full()).clone();
    config.process_parallel = false;
    ctx.config.config.store(Arc::new(config));
    let input = test_input(&server.base_url, ConfigInputUpdateQualityDto::default(), 3600, &[]);
    let mut alpha = xtream_target(true);
    Arc::make_mut(&mut alpha).filter = get_filter("Type = live", None).unwrap().into();
    let named_target = |name: &str, id| Arc::new(ConfigTarget { name: name.to_owned(), id, ..alpha.as_ref().clone() });
    let beta = named_target("waiting-target", 2);
    let gamma = named_target("later-target", 3);
    let unselected = named_target("unselected-target", 4);
    let cache = Arc::new(PlaylistStorageState::new());
    seed_baseline(&ctx, &input).await;
    seed_valid_cluster_cache(&ctx, &input).await;
    for target in [&alpha, &beta, &gamma, &unselected] {
        seed_xtream_target(&ctx, target, &cache).await;
    }
    install_source(&ctx, &input, &alpha);
    let mut sources = (*ctx.config.sources.load_full()).clone();
    sources.sources.push(ConfigSource {
        inputs: vec![input.name.clone()],
        targets: vec![beta.clone(), gamma.clone(), unselected.clone()],
    });
    let scope = sources.playlist_update_scope();
    let revision = scope.revision();
    ctx.config.sources.store(Arc::new(sources));

    let config = ctx.config.config.load_full();
    let storage = xtream_get_storage_path(&config, &beta.name).unwrap();
    let mapping = get_target_id_mapping_file(&get_target_storage_path(&config, &beta.name).unwrap());
    let locks = &ctx.config.file_locks;
    let blocked = locks.read_lock(&xtream_category_view_lock_path(&storage)).await;
    let guard = UpdateGuard::new();
    let run = |run_id: PlaylistUpdateRunId, selected: &[&Arc<ConfigTarget>]| {
        ProcessingRun::for_run(
            run_id,
            ctx.client.clone(),
            ctx.config.clone(),
            Arc::new(ProcessTargets {
                enabled: true,
                inputs: vec![input.id],
                targets: selected.iter().map(|target| target.id).collect(),
                target_names: selected.iter().map(|target| target.name.clone()).collect(),
            }),
            ctx.events.clone(),
        )
        .with_expected_scope(Some(scope.clone()))
        .with_playlist_state(cache.clone())
        .with_replace_target_contents(true)
        .with_update_guard(guard.clone())
    };
    let run_id: PlaylistUpdateRunId = "replacement-timeout".into();
    let selected: &[&Arc<ConfigTarget>] = if publish_first { &[&alpha, &beta, &gamma] } else { &[&beta] };
    let worker = tokio::spawn(exec_processing(run(run_id.clone(), selected)));

    let started = std::time::Instant::now();
    while locks.try_write_lock(&mapping).await.is_ok() {
        assert!(
            !worker.is_finished() && started.elapsed() < Duration::from_secs(30),
            "waiting target must enter staging"
        );
        tokio::task::yield_now().await;
    }
    assert!(guard.try_playlist().is_none());
    assert_target_counts(&ctx.config, &alpha, if publish_first { [2, 0, 0] } else { [2, 2, 2] }).await;
    tokio::time::advance(Duration::from_secs(3601)).await;
    tokio::time::timeout(Duration::from_secs(1), worker).await.expect("blocked target must be cancelled").unwrap();
    assert!(guard.try_playlist().is_some(), "terminal run must release the global playlist permit");
    drop(blocked);
    for target in [&beta, &gamma, &unselected] {
        assert_target_counts(&ctx.config, target, [2, 2, 2]).await;
    }

    let events = std::mem::take(&mut *ctx.events.0.lock().unwrap());
    assert_replacement_timeout_events(
        &events,
        &run_id,
        input.id,
        &revision,
        publish_first.then_some(alpha.name.as_str()),
    );

    let retry_id: PlaylistUpdateRunId = "replacement-retry".into();
    exec_processing(run(retry_id.clone(), &[&beta])).await;
    assert_target_counts(&ctx.config, &beta, [2, 0, 0]).await;
    assert!(ctx.events.0.lock().unwrap().iter().any(|event| matches!(event, EventMessage::PlaylistUpdate(summary)
        if summary.run_id.as_ref() == Some(&retry_id) && summary.state == PlaylistUpdateState::Success
            && summary.processed_targets().eq([beta.name.as_str()]))));
    assert!(server.finish().is_empty(), "valid cache should not make upstream requests");
}

fn assert_replacement_timeout_events(
    events: &[EventMessage],
    run_id: &PlaylistUpdateRunId,
    input_id: u16,
    revision: &str,
    expected_published: Option<&str>,
) {
    let summaries: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EventMessage::PlaylistUpdate(summary) => Some(summary),
            _ => None,
        })
        .collect();
    let expected_state =
        if expected_published.is_some() { PlaylistUpdateState::Partial } else { PlaylistUpdateState::Failure };
    assert!(matches!(summaries.as_slice(), [summary]
        if summary.state == expected_state && summary.run_id.as_ref() == Some(run_id)
            && summary.processed_targets().eq(expected_published)
            && summary.error.as_deref() == Some("Playlist processing timed out after 3600 secs")));
    let reasons: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            EventMessage::PlaylistUpdateProgress(progress) if progress.failure_reason.is_some() => Some(progress),
            _ => None,
        })
        .collect();
    let timed_out_targets =
        if expected_published.is_some() { "'waiting-target', 'later-target'" } else { "'waiting-target'" };
    let timeout = format!(
        "Target replacement did not finish for {timed_out_targets}: Playlist processing timed out after 3600 secs"
    );
    assert!(matches!(reasons.as_slice(), [progress]
    if progress.run_id.as_ref() == Some(run_id)
        && progress.execution_order == summaries[0].execution_order
        && progress.scope_revision.as_deref() == Some(revision)
        && progress.input_id == Some(input_id)
        && progress.failure_reason.as_deref() == Some(timeout.as_str())));
    assert!(matches!(events.last(), Some(EventMessage::PlaylistUpdate(_))));
}

#[tokio::test]
async fn replace_target_contents_reports_a_publication_error_with_its_original_reason() {
    let temp = tempfile::tempdir().unwrap();
    let server = TestXtreamServer::start([2, 2, 2]);
    let ctx = processing_context_with_events(temp.path(), CollectSink::default());
    let input = test_input(&server.base_url, ConfigInputUpdateQualityDto::default(), 3600, &[]);
    let target = xtream_target(true);
    let cache = Arc::new(PlaylistStorageState::new());
    seed_baseline(&ctx, &input).await;
    seed_valid_cluster_cache(&ctx, &input).await;
    seed_xtream_target(&ctx, &target, &cache).await;
    install_source(&ctx, &input, &target);
    let storage = xtream_get_storage_path(&ctx.config.config.load(), &target.name).unwrap();
    let categories = get_vod_cat_collection_path(&storage);
    let original = tokio::fs::read(&categories).await.unwrap();
    tokio::fs::remove_file(&categories).await.unwrap();
    tokio::fs::create_dir(&categories).await.unwrap();

    let run_id: PlaylistUpdateRunId = "publication-error".into();
    let scope = ctx.config.sources.load().playlist_update_scope();
    exec_processing(
        ProcessingRun::for_run(
            run_id.clone(),
            ctx.client.clone(),
            ctx.config.clone(),
            Arc::new(ProcessTargets {
                enabled: true,
                inputs: vec![input.id],
                targets: vec![target.id],
                target_names: vec![target.name.clone()],
            }),
            ctx.events.clone(),
        )
        .with_expected_scope(Some(scope))
        .with_playlist_state(cache)
        .with_replace_target_contents(true),
    )
    .await;

    tokio::fs::remove_dir(&categories).await.unwrap();
    tokio::fs::write(&categories, original).await.unwrap();
    assert_target_counts(&ctx.config, &target, [2, 2, 2]).await;
    assert_eq!(server.finish(), Vec::<String>::new());
    let events = ctx.events.0.lock().unwrap();
    assert!(events.iter().any(|event| matches!(event, EventMessage::PlaylistUpdate(summary)
        if summary.run_id.as_ref() == Some(&run_id) && summary.state == PlaylistUpdateState::Failure
            && summary.processed_targets().next().is_none())));
    assert!(events.iter().any(|event| matches!(event, EventMessage::PlaylistUpdateProgress(progress)
        if progress.run_id.as_ref() == Some(&run_id) && progress.target == target.name
            && progress.failure_reason.as_deref().is_some_and(|reason| reason.contains("Target artifact is not a file")))));
}

#[tokio::test]
async fn replace_target_contents_delivers_a_parallel_failure_before_the_timeout_terminal() {
    use crate::processor::playlist::target::{record_target_replacement_failure, report_target_replacement_details};

    let temp = tempfile::tempdir().unwrap();
    let mut ctx = processing_context_with_events(temp.path(), CollectSink::default());
    let input = test_input("http://127.0.0.1:1", ConfigInputUpdateQualityDto::default(), 0, &[]);
    let target = xtream_target(false);
    let targets: Vec<_> = ["A", "B", "C"]
        .into_iter()
        .zip(1..)
        .map(|(name, id)| Arc::new(ConfigTarget { name: name.into(), id, ..(*target).clone() }))
        .collect();
    ctx.config.sources.store(Arc::new(SourcesConfig {
        inputs: vec![input.clone()],
        sources: vec![ConfigSource { inputs: vec![input.name.clone()], targets }],
        ..SourcesConfig::default()
    }));
    ctx.publication_deadline =
        Some(Arc::new(TargetReplacementDeadline::new(tokio::time::Instant::now() + Duration::from_secs(1))));
    let ctx = Arc::new(ctx);
    let (recorded, failure_ready) = tokio::sync::oneshot::channel();
    let (resume, released) = tokio::sync::oneshot::channel();
    let worker = tokio::spawn({
        let ctx = ctx.clone();
        async move {
            record_target_replacement_failure(&ctx, "B", std::iter::once(input.id), "Target artifact is not a file");
            recorded.send(()).unwrap();
            released.await.unwrap();
        }
    });
    failure_ready.await.unwrap();
    assert_eq!(ctx.events.0.lock().unwrap().len(), 0, "the finalizer only records the outcome");
    report_target_replacement_details(&ctx, Some((&["A".into()], "Playlist processing timed out")));
    let mut summary =
        PlaylistUpdateSummary::for_run(ctx.run_id.clone(), ctx.execution_order, PlaylistUpdateState::Partial);
    summary.stats = vec![SourceStats { inputs: Vec::new(), targets: vec![TargetStats::success("A")] }];
    ctx.events.emit(EventMessage::PlaylistUpdate(summary));
    resume.send(()).unwrap();
    worker.await.unwrap();

    let events = ctx.events.0.lock().unwrap();
    assert!(matches!(events.as_slice(), [
        EventMessage::PlaylistUpdateProgress(failure),
        EventMessage::PlaylistUpdateProgress(timeout),
        EventMessage::PlaylistUpdate(summary),
    ] if failure.target == "B" && timeout.target == "C"
        && failure.failure_reason.as_deref() == Some("Target 'B' replacement failed: Target artifact is not a file")
        && timeout.failure_reason.as_deref() == Some("Target replacement did not finish for 'C': Playlist processing timed out")
        && summary.state == PlaylistUpdateState::Partial && summary.processed_targets().eq(["A"])));
}
