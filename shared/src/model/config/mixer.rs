use crate::{
    defaults::{default_as_true, is_true},
    utils::arc_str_serde,
};
use std::sync::Arc;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixerDto {
    pub name: String,
    #[serde(default = "default_as_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live: Vec<MixerLiveChannelDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<MixerCategoryDto>,
}

impl Default for MixerDto {
    fn default() -> Self {
        Self { name: String::new(), enabled: default_as_true(), live: Vec::new(), categories: Vec::new() }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixerLiveChannelDto {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<MixerLiveCandidateDto>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixerLiveCandidateDto {
    #[serde(with = "arc_str_serde")]
    pub input: Arc<str>,
    #[serde(with = "arc_str_serde")]
    pub stream_id: Arc<str>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixerCategoryDto {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
}
