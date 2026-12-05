/// Mixer source-test measurement. Throughput and required bitrate are both
/// expressed in bits per second; time to first byte is diagnostic only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerProbeMeasurement {
    pub throughput_bps: u64,
    pub required_bitrate_bps: Option<u64>,
    pub ttff_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerQosClass {
    Insufficient,
    Acceptable,
    Good,
}

impl MixerProbeMeasurement {
    #[must_use]
    pub fn classify(&self) -> MixerQosClass {
        let required = self.required_bitrate_bps.filter(|bitrate| *bitrate > 0).unwrap_or(u64::MAX);
        if self.throughput_bps < required {
            MixerQosClass::Insufficient
        } else if self.throughput_bps >= required.saturating_mul(2) {
            MixerQosClass::Good
        } else {
            MixerQosClass::Acceptable
        }
    }
}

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
