/// Mixer source-test measurement. Throughput and required bitrate are both
/// expressed in bits per second; time to first byte is diagnostic only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerProbeMeasurement {
    pub throughput_bps: u64,
    pub required_bitrate_bps: Option<u64>,
    pub ttff_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixerProbeResult {
    pub measurement: MixerProbeMeasurement,
    pub bytes_sampled: u64,
    pub redirects_followed: u16,
    pub measured_at_ms: u64,
}

#[derive(Debug, Default)]
pub struct MixerProbeCache {
    results: std::collections::HashMap<(String, String, String), MixerProbeResult>,
}

impl MixerProbeCache {
    pub fn insert(&mut self, input: &str, stream_id: &str, profile: &str, result: MixerProbeResult) {
        self.results.insert((input.to_string(), stream_id.to_string(), profile.to_string()), result);
    }

    #[must_use]
    pub fn get_fresh(
        &self,
        input: &str,
        stream_id: &str,
        profile: &str,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Option<&MixerProbeResult> {
        let result = self.results.get(&(input.to_string(), stream_id.to_string(), profile.to_string()))?;
        (now_ms.saturating_sub(result.measured_at_ms) <= ttl_ms).then_some(result)
    }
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
    use super::{MixerProbeCache, MixerProbeMeasurement, MixerProbeResult, MixerQosClass};

    #[test]
    fn probe_cache_uses_a_fresh_result_for_the_same_candidate_and_profile() {
        let mut cache = MixerProbeCache::default();
        let result = MixerProbeResult {
            measurement: MixerProbeMeasurement {
                throughput_bps: 6_000_000,
                required_bitrate_bps: Some(3_000_000),
                ttff_ms: 50,
            },
            bytes_sampled: 1_500_000,
            redirects_followed: 1,
            measured_at_ms: 1_000,
        };
        cache.insert("provider-a", "100", "live", result.clone());

        assert_eq!(cache.get_fresh("provider-a", "100", "live", 1_500, 1_000), Some(&result));
        assert_eq!(cache.get_fresh("provider-a", "100", "live", 2_001, 1_000), None);
        assert_eq!(cache.get_fresh("provider-a", "200", "live", 1_500, 1_000), None);
    }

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
