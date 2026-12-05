#[cfg(test)]
mod tests {
    use super::{MixerProbeMeasurement, MixerQosClass};

    #[test]
    fn probe_classification_prioritizes_throughput_over_latency() {
        let insufficient =
            MixerProbeMeasurement { throughput_bps: 100_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 25 };
        let acceptable =
            MixerProbeMeasurement { throughput_bps: 3_000_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 1_000 };
        let good =
            MixerProbeMeasurement { throughput_bps: 6_000_000, required_bitrate_bps: Some(3_000_000), ttff_ms: 1_000 };

        assert_eq!(insufficient.classify(), MixerQosClass::Insufficient);
        assert_eq!(acceptable.classify(), MixerQosClass::Acceptable);
        assert_eq!(good.classify(), MixerQosClass::Good);
    }
}
