//! Bandwidth-first quality-of-service ranking for one live mix, independent of delivery.

use crate::{MixerProbeMeasurement, MixerQosClass};

/// Every candidate appears once, identified by its original index.
#[derive(Debug, PartialEq, Eq)]
pub struct MixerQosRanking {
    /// Classified candidates ordered Good, Acceptable, then Insufficient, with ties in input order.
    pub ranked: Vec<(usize, MixerQosClass)>,
    /// Candidates without a measurement or positive required bitrate, in input order.
    pub unclassified: Vec<usize>,
}

/// Rank fresh measurements in declared candidate order using [`MixerProbeMeasurement::classify_known`].
///
/// The caller must pass `None` for missing, expired, or failed measurements. Time to first
/// payload does not affect rank. This function does not select a candidate for delivery.
#[must_use]
pub fn rank_mixer_candidates(samples: &[Option<MixerProbeMeasurement>]) -> MixerQosRanking {
    let mut result = MixerQosRanking { ranked: Vec::new(), unclassified: Vec::new() };
    for (index, sample) in samples.iter().enumerate() {
        if let Some(class) = sample.and_then(|measurement| measurement.classify_known()) {
            result.ranked.push((index, class));
        } else {
            result.unclassified.push(index);
        }
    }
    result.ranked.sort_by_key(|&(_, class)| match class {
        MixerQosClass::Good => 0,
        MixerQosClass::Acceptable => 1,
        MixerQosClass::Insufficient => 2,
    });
    result
}

#[cfg(test)]
mod tests {
    use super::{rank_mixer_candidates, MixerQosRanking};
    use crate::{
        MixerProbeMeasurement,
        MixerQosClass::{Acceptable, Good, Insufficient},
    };

    fn measurement(throughput_bps: u64, required_bitrate_bps: Option<u64>, ttff_ms: u64) -> MixerProbeMeasurement {
        MixerProbeMeasurement { throughput_bps, required_bitrate_bps, ttff_ms }
    }

    #[test]
    fn mixer_qos_exact_thresholds_and_unknown_bitrate_are_shared_with_the_api() {
        for (bandwidth, expected) in [(999, Insufficient), (1000, Acceptable), (1999, Acceptable), (2000, Good)] {
            assert_eq!(measurement(bandwidth, Some(1000), 7).classify_known(), Some(expected));
        }
        assert_eq!(measurement(u64::MAX, Some(u64::MAX), 1).classify_known(), Some(Acceptable));
        assert_eq!(measurement(u64::MAX, None, 1).classify_known(), None);
        assert_eq!(measurement(1, Some(0), 1).classify_known(), None);
    }

    #[test]
    fn mixer_qos_ranking_prefers_sustainable_bandwidth_over_fast_ttff() {
        let samples =
            [Some(measurement(1_000_000, Some(3_000_000), 5)), Some(measurement(3_000_000, Some(3_000_000), 800))];

        let result = rank_mixer_candidates(&samples);
        assert_eq!(result.ranked, [(1, Acceptable), (0, Insufficient)]);
        assert_eq!(result.unclassified, [] as [usize; 0]);
    }

    #[test]
    fn mixer_qos_ranking_prefers_good_over_acceptable() {
        let samples =
            [Some(measurement(8_000_000, Some(6_000_000), 5)), Some(measurement(6_000_000, Some(3_000_000), 800))];

        assert_eq!(rank_mixer_candidates(&samples).ranked, [(1, Good), (0, Acceptable)]);
    }

    #[test]
    fn mixer_qos_ranking_preserves_declared_order_within_a_class() {
        let samples = [
            Some(measurement(7_000_000, Some(3_000_000), 400)),
            Some(measurement(3_000_000, Some(3_000_000), 5)),
            Some(measurement(6_000_000, Some(3_000_000), 900)),
            Some(measurement(8_000_000, Some(3_000_000), 5)),
        ];

        assert_eq!(rank_mixer_candidates(&samples).ranked, [(0, Good), (2, Good), (3, Good), (1, Acceptable)]);
    }

    #[test]
    fn mixer_qos_ranking_separates_unclassified_in_declared_order() {
        let samples = [
            None,
            Some(measurement(1_000_000, Some(3_000_000), 5)),
            Some(measurement(u64::MAX, None, 800)),
            Some(measurement(6_000_000, Some(3_000_000), 400)),
            Some(measurement(6_000_000, Some(0), 5)),
            None,
            Some(measurement(3_000_000, Some(3_000_000), 400)),
        ];

        let result = rank_mixer_candidates(&samples);
        assert_eq!(result.unclassified, [0, 2, 4, 5]);
        assert_eq!(result.ranked, [(3, Good), (6, Acceptable), (1, Insufficient)]);
    }

    #[test]
    fn mixer_qos_ranking_retains_all_insufficient_candidates() {
        let samples = [Some(measurement(2_000_000, Some(3_000_000), 100)), Some(measurement(0, Some(3_000_000), 5))];

        let result = rank_mixer_candidates(&samples);
        assert_eq!(result.ranked, [(0, Insufficient), (1, Insufficient)]);
        assert_eq!(result.unclassified, [] as [usize; 0]);
    }

    #[test]
    fn mixer_qos_ranking_has_no_candidates_for_empty_input() {
        assert_eq!(rank_mixer_candidates(&[]), MixerQosRanking { ranked: Vec::new(), unclassified: Vec::new() });
    }
}
