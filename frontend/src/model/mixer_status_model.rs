use shared::model::{MixerChannelStatusDto, MixerServerStatusDto, MixerTestStatusDto};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixerChannelHealth {
    Sustainable,
    NoRecentTest,
    AllRecentTestsFailed,
    NoSustainableOrigin,
}

/// Keep backend order, but never recommend an observation past its server-set deadline.
pub(crate) fn row_status_at(channel: &MixerChannelStatusDto, age_ms: u64) -> (Option<usize>, usize) {
    let mut first = None;
    let mut count = 0;
    for (index, origin) in channel.origins.iter().enumerate() {
        if origin.maintenance {
            continue;
        }
        if let Some(test) = origin.last_test.as_ref().filter(|test| test.valid_for_ms > age_ms) {
            if let MixerTestStatusDto::Measurement(measurement) = &test.outcome {
                if let Some(rank) = measurement.rank {
                    count += 1;
                    if first.is_none_or(|(_, best_rank)| rank < best_rank) {
                        first = Some((index, rank));
                    }
                }
            }
        }
    }
    (first.map(|(index, _)| index), count)
}

pub(crate) fn mixer_channel_health(channel: &MixerChannelStatusDto, age_ms: u64) -> MixerChannelHealth {
    if row_status_at(channel, age_ms).0.is_some() {
        return MixerChannelHealth::Sustainable;
    }
    let mut tested = 0;
    let mut failed = 0;
    for test in
        channel.origins.iter().filter_map(|origin| origin.last_test.as_ref()).filter(|test| test.valid_for_ms > age_ms)
    {
        tested += 1;
        if matches!(test.outcome, MixerTestStatusDto::Failure(_)) {
            failed += 1;
        }
    }
    if tested == 0 {
        MixerChannelHealth::NoRecentTest
    } else if failed == channel.origins.len() {
        MixerChannelHealth::AllRecentTestsFailed
    } else {
        MixerChannelHealth::NoSustainableOrigin
    }
}

pub(crate) fn mixer_visible_rows(channels: &[MixerChannelStatusDto], query: &str) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let matches = |label: &str| label.to_lowercase().contains(&needle);
    channels
        .iter()
        .enumerate()
        .filter_map(|(index, channel)| {
            (needle.is_empty()
                || matches(&channel.name)
                || channel.categories.iter().any(|category| matches(category))
                || channel.origins.iter().any(|origin| matches(&origin.input)))
            .then_some(index)
        })
        .collect()
}

/// Recompute displayed counts when time moves on, without inventing new classes or grades.
pub(crate) fn mixer_server_summary(channels: &[MixerChannelStatusDto], age_ms: u64) -> Vec<MixerServerStatusDto> {
    let mut servers = HashMap::<&str, MixerServerStatusDto>::new();
    for channel in channels {
        let winner = row_status_at(channel, age_ms).0.map(|index| channel.origins[index].input.as_str());
        let mut seen = HashMap::<&str, (bool, bool)>::new();
        for origin in &channel.origins {
            let (tested, failed) = seen.entry(&origin.input).or_default();
            if let Some(test) = origin.last_test.as_ref().filter(|test| test.valid_for_ms > age_ms) {
                *tested = true;
                *failed |= matches!(test.outcome, MixerTestStatusDto::Failure(_));
            }
        }
        for (input, (tested, failed)) in seen {
            let server = servers.entry(input).or_insert_with(|| MixerServerStatusDto {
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
    let mut result: Vec<_> = servers.into_values().collect();
    result.sort_by(|left, right| {
        right.recommended_channels.cmp(&left.recommended_channels).then_with(|| left.input.cmp(&right.input))
    });
    result
}

pub(crate) fn format_mbps(bps: u64) -> String {
    if (1..500).contains(&bps) {
        return "<0.001 Mbps".into();
    }
    let millimbps = (bps / 1000) + u64::from(bps % 1000 >= 500);
    let fraction = format!("{:03}", millimbps % 1000);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        format!("{} Mbps", millimbps / 1000)
    } else {
        format!("{}.{fraction} Mbps", millimbps / 1000)
    }
}

#[cfg(test)]
mod tests {
    use super::{format_mbps, mixer_channel_health, mixer_visible_rows, row_status_at, MixerChannelHealth};
    use shared::model::{
        MixerChannelStatusDto, MixerLastTestDto, MixerLivePublication, MixerOriginStatusDto, MixerStatusFailureDto,
        MixerStatusMeasurementDto, MixerStatusQos, MixerTestStatusDto,
    };

    fn measurement(rank: usize, valid_for_ms: u64) -> MixerLastTestDto {
        MixerLastTestDto {
            finished_at_ms: 0,
            valid_for_ms,
            outcome: MixerTestStatusDto::Measurement(MixerStatusMeasurementDto {
                sampled_at_ms: 0,
                throughput_bps: 4_259_000,
                required_bitrate_bps: Some(2_000_000),
                ttff_ms: 30,
                cached: false,
                bitrate_estimated: false,
                qos: Some(MixerStatusQos::Good),
                rank: Some(rank),
            }),
        }
    }

    fn channel(name: &str, tests: &[Option<MixerLastTestDto>]) -> MixerChannelStatusDto {
        MixerChannelStatusDto {
            name: name.to_owned(),
            categories: vec!["Local news".into()],
            publication: MixerLivePublication::NoCatalog,
            published_origin: None,
            origins: tests
                .iter()
                .cloned()
                .enumerate()
                .map(|(index, last_test)| MixerOriginStatusDto {
                    input: format!("Server {index}"),
                    primary_url: None,
                    stream_id: "007".into(),
                    maintenance: false,
                    last_test,
                })
                .collect(),
            recommended_origin: Some(0),
            sustainable_origins: tests.len(),
        }
    }

    #[test]
    fn mixer_status_recommendation_expires_and_uses_only_the_next_current_server_rank() {
        let row = channel("News", &[Some(measurement(1, 10)), Some(measurement(2, 50))]);
        assert_eq!(row_status_at(&row, 9), (Some(0), 2));
        assert_eq!(row_status_at(&row, 10), (Some(1), 1));
        assert_eq!(row_status_at(&row, 50), (None, 0));
        assert_eq!(mixer_channel_health(&row, 50), MixerChannelHealth::NoRecentTest);
    }

    #[test]
    fn mixer_status_distinguishes_failed_checks_from_an_untested_or_offline_channel() {
        let failed = MixerLastTestDto {
            finished_at_ms: 0,
            valid_for_ms: 60,
            outcome: MixerTestStatusDto::Failure(MixerStatusFailureDto {
                code: "mixer_probe_timeout".into(),
                stage: Some("http".into()),
                upstream_status: None,
                redirect_reason: None,
            }),
        };
        assert_eq!(
            mixer_channel_health(&channel("News", &[Some(failed.clone()), Some(failed.clone())]), 0),
            MixerChannelHealth::AllRecentTestsFailed
        );
        assert_eq!(
            mixer_channel_health(&channel("News", &[Some(failed), None]), 0),
            MixerChannelHealth::NoSustainableOrigin
        );
        assert_eq!(mixer_channel_health(&channel("News", &[None]), 0), MixerChannelHealth::NoRecentTest);
    }

    #[test]
    fn mixer_status_search_matches_names_categories_and_inputs_without_reordering() {
        let rows = [channel("News HD", &[None]), channel("Sports", &[None, None])];
        assert_eq!(mixer_visible_rows(&rows, " NEWS hd "), [0]);
        assert_eq!(mixer_visible_rows(&rows, "local news"), [0, 1]);
        assert_eq!(mixer_visible_rows(&rows, "server 1"), [1]);
        assert_eq!(mixer_visible_rows(&rows, ""), [0, 1]);
        assert_eq!(format_mbps(4_259_000), "4.259 Mbps");
    }
}
