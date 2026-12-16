//! Read-only Playlist Stats DTOs. Probe history is not playlist configuration or playback state.

/// Operator-facing primary address. Show the origin only: legacy paths can also contain credentials.
pub fn mixer_primary_address(configured_url: &str) -> Option<String> {
    let url = url::Url::parse(configured_url).ok()?;
    match url.scheme() {
        "http" | "https" => Some(url.origin().ascii_serialization()),
        "provider" => Some(format!("provider://{}", url.host_str()?)),
        _ => None,
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerStatusDto {
    pub target_id: u16,
    pub target_name: String,
    pub enabled: bool,
    /// Count from this Target's saved Live catalogue, if readable and supported.
    pub published_live_count: Option<usize>,
    pub channels: Vec<MixerChannelStatusDto>,
    pub servers: Vec<MixerServerStatusDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerChannelStatusDto {
    pub name: String,
    pub categories: Vec<String>,
    pub publication: MixerLivePublication,
    /// Exact origin of a matching row in the persisted Target catalogue, not the active provider.
    pub published_origin: Option<usize>,
    pub origins: Vec<MixerOriginStatusDto>,
    /// Zero-based index into `origins`; only a fresh Good or Acceptable sample is eligible.
    pub recommended_origin: Option<usize>,
    pub sustainable_origins: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerLivePublication {
    Published,
    NoMatchingRow,
    NoCatalog,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerOriginStatusDto {
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_url: Option<String>,
    pub stream_id: String,
    /// Provider is in maintenance; no recommendation is made from its cached sample.
    pub maintenance: bool,
    pub last_test: Option<MixerLastTestDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerLastTestDto {
    pub finished_at_ms: u64,
    /// Monotonic remaining lifetime at response construction. Zero means expired but still retained.
    pub valid_for_ms: u64,
    #[serde(flatten)]
    pub outcome: MixerTestStatusDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerTestStatusDto {
    Measurement(MixerStatusMeasurementDto),
    Failure(MixerStatusFailureDto),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerStatusMeasurementDto {
    pub sampled_at_ms: u64,
    pub throughput_bps: u64,
    pub required_bitrate_bps: Option<u64>,
    pub ttff_ms: u64,
    pub cached: bool,
    pub bitrate_estimated: bool,
    pub qos: Option<MixerStatusQos>,
    /// Recommendation order for fresh, sustainable candidates, starting at one.
    pub rank: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerStatusQos {
    Good,
    Acceptable,
    Insufficient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerStatusFailureDto {
    pub code: String,
    pub stage: Option<String>,
    pub upstream_status: Option<u16>,
    pub redirect_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MixerServerStatusDto {
    pub input: String,
    pub channels: usize,
    pub recommended_channels: usize,
    /// Channels with at least one fresh failed test on this Input.
    pub failed_channels: usize,
    /// Channels without a fresh outcome on this Input.
    pub untested_channels: usize,
}
