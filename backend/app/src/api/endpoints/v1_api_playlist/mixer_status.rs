use crate::api::model::{AppState, MixerProbeObservation, MixerProbeOutcome};
use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    Json,
};
use futures::StreamExt;
use shared::{
    error::TuliproxError,
    model::{
        MixerChannelStatusDto, MixerLastTestDto, MixerLivePublication, MixerOriginStatusDto, MixerServerStatusDto,
        MixerStatusDto, MixerStatusFailureDto, MixerStatusMeasurementDto, MixerStatusQos, MixerTargetDto,
        MixerTestStatusDto, TargetType, XtreamCluster,
    },
};
use std::{collections::HashMap, sync::Arc};
use tokio::{sync::Semaphore, time::Instant};
use tuliprox_core::{mixer_qos_ranking::rank_mixer_candidates, model::ConfigTarget, MixerQosClass};
use tuliprox_repository::{
    get_target_storage_path, try_iter_saved_m3u_target, try_iter_saved_xtream_target, LockedReceiverStream,
};

static CATALOG_SCAN_SLOTS: Semaphore = Semaphore::const_new(2);
type MixerStatusResponse = ([(header::HeaderName, &'static str); 1], Json<MixerStatusDto>);

pub(super) async fn playlist_mixer_status(
    State(state): State<Arc<AppState>>,
    Path(target_id): Path<u16>,
    headers: HeaderMap,
) -> Result<MixerStatusResponse, StatusCode> {
    if !headers.contains_key(header::IF_MATCH) {
        return Err(StatusCode::PRECONDITION_REQUIRED);
    }
    let sources = state.playlist_sources_for_request(&headers)?;
    let (source_index, target) = {
        let mut matching = sources.sources.iter().enumerate().flat_map(|(index, source)| {
            source.targets.iter().filter(move |target| target.id == target_id).map(move |target| (index, target))
        });
        matching.next().filter(|_| matching.next().is_none()).ok_or(StatusCode::NOT_FOUND)?
    };
    let mix = sources.mixer_target(&target.name).ok_or(StatusCode::NOT_FOUND)?;
    let _scan = CATALOG_SCAN_SLOTS.try_acquire().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (catalog, names) = saved_catalog(&state, &sources, target, mix).await;
    if !Arc::ptr_eq(&sources, &state.app_config.sources.load_full()) {
        return Err(StatusCode::PRECONDITION_FAILED);
    }

    let now = Instant::now();
    let (channels, servers) =
        channel_statuses(&state, &sources, source_index, mix, target.enabled, catalog, &names, now);
    if !Arc::ptr_eq(&sources, &state.app_config.sources.load_full()) {
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    let status = MixerStatusDto {
        target_id,
        target_name: target.name.clone(),
        enabled: target.enabled,
        published_live_count: match catalog {
            Catalog::Available(count) => Some(count),
            _ => None,
        },
        channels,
        servers,
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(status)))
}

#[allow(clippy::too_many_arguments)]
fn channel_statuses(
    state: &AppState,
    sources: &Arc<tuliprox_core::model::SourcesConfig>,
    source_index: usize,
    mix: &MixerTargetDto,
    enabled: bool,
    catalog: Catalog,
    names: &SavedRows<'_>,
    now: Instant,
) -> (Vec<MixerChannelStatusDto>, Vec<MixerServerStatusDto>) {
    let mut channels = Vec::with_capacity(mix.live.len());
    let mut servers = HashMap::new();
    let mut categories = HashMap::<&str, Vec<String>>::new();
    for category in &mix.categories {
        for channel in &category.channels {
            categories.entry(channel).or_default().push(category.name.clone());
        }
    }
    for channel in &mix.live {
        let observations = state.mixer_measurements.observations(sources, source_index, &channel.candidates);
        let maintenance: Vec<_> =
            channel.candidates.iter().map(|candidate| state.maintenance.is_in_maintenance(&candidate.input)).collect();
        let samples: Vec<_> = observations
            .iter()
            .zip(&maintenance)
            .map(
                |(test, blocked)| {
                    if *blocked || !enabled {
                        None
                    } else {
                        test.and_then(|test| test.fresh_sample(now))
                    }
                },
            )
            .collect();
        let mut ranks = vec![None; observations.len()];
        let mut recommended = None;
        let mut sustainable = 0;
        for (index, class) in rank_mixer_candidates(&samples).ranked {
            if matches!(class, MixerQosClass::Good | MixerQosClass::Acceptable) {
                recommended.get_or_insert(index);
                sustainable += 1;
                ranks[index] = Some(sustainable);
            }
        }
        let origins: Vec<_> = channel
            .candidates
            .iter()
            .zip(observations)
            .zip(maintenance)
            .zip(ranks)
            .map(|(((candidate, observation), maintenance), rank)| MixerOriginStatusDto {
                input: candidate.input.to_string(),
                primary_url: sources
                    .get_input_by_name(&candidate.input)
                    .and_then(|input| shared::model::mixer_primary_address(&input.url)),
                stream_id: candidate.stream_id.to_string(),
                maintenance,
                last_test: observation.map(|observation| test_status(observation, now, rank)),
            })
            .collect();
        summarize_channel(&mut servers, &origins, recommended);
        let published_origin = names.get(channel.name.as_str()).and_then(|row| row.as_ref()).and_then(|row| {
            channel.candidates.iter().position(|candidate| candidate.input == row.0 && candidate.stream_id == row.1)
        });
        let publication = match catalog {
            Catalog::Available(_) if published_origin.is_some() => MixerLivePublication::Published,
            Catalog::Available(_) => MixerLivePublication::NoMatchingRow,
            Catalog::Missing => MixerLivePublication::NoCatalog,
            Catalog::Unavailable => MixerLivePublication::Unavailable,
        };
        channels.push(MixerChannelStatusDto {
            name: channel.name.clone(),
            categories: categories.get(channel.name.as_str()).cloned().unwrap_or_default(),
            publication,
            published_origin,
            origins,
            recommended_origin: recommended,
            sustainable_origins: sustainable,
        });
    }
    let mut servers: Vec<_> = servers.into_values().collect();
    servers.sort_by(|left, right| {
        right.recommended_channels.cmp(&left.recommended_channels).then_with(|| left.input.cmp(&right.input))
    });
    (channels, servers)
}

fn test_status(observation: MixerProbeObservation, now: Instant, rank: Option<usize>) -> MixerLastTestDto {
    let valid_for_ms = u64::try_from(observation.remaining_validity(now).as_millis()).unwrap_or(u64::MAX);
    let outcome = match observation.outcome {
        MixerProbeOutcome::Measured { sample, measured_at_ms, cached, bitrate_estimated, .. } => {
            MixerTestStatusDto::Measurement(MixerStatusMeasurementDto {
                sampled_at_ms: measured_at_ms,
                throughput_bps: sample.throughput_bps,
                required_bitrate_bps: sample.required_bitrate_bps,
                ttff_ms: sample.ttff_ms,
                cached,
                bitrate_estimated,
                qos: sample.classify_known().map(|class| match class {
                    MixerQosClass::Good => MixerStatusQos::Good,
                    MixerQosClass::Acceptable => MixerStatusQos::Acceptable,
                    MixerQosClass::Insufficient => MixerStatusQos::Insufficient,
                }),
                rank,
            })
        }
        MixerProbeOutcome::Failed(failure) => MixerTestStatusDto::Failure(MixerStatusFailureDto {
            code: failure.code.into(),
            stage: failure.stage.map(str::to_owned),
            upstream_status: failure.upstream_status,
            redirect_reason: failure.redirect_reason.map(str::to_owned),
        }),
    };
    MixerLastTestDto { finished_at_ms: observation.finished_at_ms, valid_for_ms, outcome }
}

fn summarize_channel(
    servers: &mut HashMap<String, MixerServerStatusDto>,
    origins: &[MixerOriginStatusDto],
    recommended: Option<usize>,
) {
    let mut per_input = HashMap::<&str, (bool, bool)>::new();
    for origin in origins {
        let (tested, failed) = per_input.entry(&origin.input).or_default();
        if let Some(last) = origin.last_test.as_ref().filter(|last| last.valid_for_ms > 0) {
            *tested = true;
            *failed |= matches!(last.outcome, MixerTestStatusDto::Failure(_));
        }
    }
    let winner = recommended.and_then(|index| origins.get(index)).map(|origin| origin.input.as_str());
    for (input, (tested, failed)) in per_input {
        let server = servers.entry(input.to_owned()).or_insert_with(|| MixerServerStatusDto {
            input: input.to_owned(),
            channels: 0,
            recommended_channels: 0,
            failed_channels: 0,
            untested_channels: 0,
        });
        server.channels += 1;
        server.recommended_channels += usize::from(winner == Some(input));
        server.failed_channels += usize::from(failed);
        server.untested_channels += usize::from(!tested);
    }
}

#[derive(Clone, Copy)]
enum Catalog {
    Available(usize),
    Missing,
    Unavailable,
}

type SavedRows<'a> = HashMap<&'a str, Option<(Arc<str>, Arc<str>)>>;

async fn saved_catalog<'a>(
    state: &AppState,
    sources: &tuliprox_core::model::SourcesConfig,
    target: &ConfigTarget,
    mix: &'a MixerTargetDto,
) -> (Catalog, SavedRows<'a>) {
    let config = state.app_config.config.load_full();
    let Some(path) = get_target_storage_path(&config, &target.name) else {
        return (Catalog::Unavailable, HashMap::new());
    };
    // Do not attribute a shared on-disk namespace (for example "A B" and "A_B") to this Mixer.
    if sources.sources.iter().flat_map(|source| &source.targets).any(|other| {
        other.id != target.id
            && get_target_storage_path(&config, &other.name).is_some_and(|other_path| {
                other_path == path
                    || (cfg!(windows) && other_path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()))
            })
    }) {
        return (Catalog::Unavailable, HashMap::new());
    }
    let mut rows = HashMap::new();
    let catalog = if target.has_output(TargetType::Xtream) {
        scan_catalog(
            try_iter_saved_xtream_target(&state.app_config, target, XtreamCluster::Live).await,
            mix,
            &mut rows,
            |item| item.item_type.is_live().then_some((item.name, item.input_name, item.input_stream_id)),
        )
        .await
    } else if target.has_output(TargetType::M3u) {
        scan_catalog(
            try_iter_saved_m3u_target(&state.app_config, target, Some(XtreamCluster::Live)).await,
            mix,
            &mut rows,
            |item| item.item_type.is_live().then_some((item.name, item.input_name, item.input_stream_id)),
        )
        .await
    } else {
        Catalog::Unavailable
    };
    if matches!(catalog, Catalog::Unavailable) {
        rows.clear();
    }
    (catalog, rows)
}

async fn scan_catalog<'a, T>(
    stream: std::io::Result<Option<LockedReceiverStream<Result<T, TuliproxError>>>>,
    mix: &'a MixerTargetDto,
    rows: &mut SavedRows<'a>,
    fields: impl Fn(T) -> Option<(Arc<str>, Arc<str>, Arc<str>)>,
) -> Catalog {
    let mut stream = match stream {
        Ok(Some(stream)) => stream,
        Ok(None) => return Catalog::Missing,
        Err(_) => return Catalog::Unavailable,
    };
    let configured: std::collections::HashSet<_> = mix.live.iter().map(|channel| channel.name.as_str()).collect();
    let mut count = 0;
    while let Some(item) = stream.next().await {
        let Ok(item) = item else { return Catalog::Unavailable };
        let Some((name, input, stream_id)) = fields(item) else { continue };
        count += 1;
        if let Some(name) = configured.get(name.as_ref()) {
            rows.entry(*name).and_modify(|row| *row = None).or_insert(Some((input, stream_id)));
        }
    }
    if stream.skipped_records() == 0 {
        Catalog::Available(count)
    } else {
        Catalog::Unavailable
    }
}
