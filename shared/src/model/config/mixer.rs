use crate::{
    defaults::{default_as_true, is_true},
    model::config::target::TargetOutputDto,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_refs: Vec<MixerInputRefDto>,
    /// Names of the Targets this Mixer feeds (Mixer -> Target wires from the Source Editor canvas).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// Obsolete experimental field, preserved when reading and saving older files.
    /// It does not create canvas wires or affect publication; only Targets own Outputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<TargetOutputDto>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct MixerInputRefDto {
    pub source_key: String,
    #[serde(with = "arc_str_serde")]
    pub input_name: Arc<str>,
}

impl Default for MixerDto {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: default_as_true(),
            live: Vec::new(),
            categories: Vec::new(),
            input_refs: Vec::new(),
            targets: Vec::new(),
            outputs: Vec::new(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_input_references_are_stable_and_legacy_configs_remain_compatible() {
        let legacy: MixerDto = serde_json::from_str(r#"{"name":"Legacy"}"#).unwrap();
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("input_refs").is_none());

        let mixer: MixerDto = serde_json::from_value(serde_json::json!({
            "name": "Cross-source",
            "input_refs": [
                {"source_key": "source-a-key", "input_name": "Servidor 1"},
                {"source_key": "source-b-key", "input_name": "NAX"}
            ]
        }))
        .expect("Mixer must deserialize stable Input references across Sources");
        let saved = serde_json::to_value(mixer).unwrap();
        assert_eq!(saved["input_refs"][0]["source_key"], "source-a-key");
        assert_eq!(saved["input_refs"][0]["input_name"], "Servidor 1");
        assert_eq!(saved["input_refs"][1]["source_key"], "source-b-key");
        assert_eq!(saved["input_refs"][1]["input_name"], "NAX");
    }

    #[test]
    fn mixer_targets_and_obsolete_output_settings_round_trip() {
        use crate::model::config::target::{M3uTargetOutputDto, TargetOutputDto};

        let legacy: MixerDto = serde_json::from_str(r#"{"name":"Legacy"}"#).unwrap();
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("targets").is_none());
        assert!(legacy_json.get("outputs").is_none());

        let mixer: MixerDto = serde_json::from_value(serde_json::json!({
            "name": "Sports Mix",
            "targets": ["tvonhdbr", "jellyf2"],
            "outputs": [{"type": "m3u", "filename": "mix.m3u"}]
        }))
        .expect("Mixer can still read older experimental output settings");
        let m3u =
            TargetOutputDto::M3u(M3uTargetOutputDto { filename: Some("mix.m3u".to_string()), ..Default::default() });
        assert_eq!(mixer.targets, ["tvonhdbr", "jellyf2"]);
        assert_eq!(mixer.outputs, [m3u]);
        let saved = serde_json::to_value(mixer).unwrap();
        assert_eq!(saved["targets"], serde_json::json!(["tvonhdbr", "jellyf2"]));
        assert_eq!(saved["outputs"][0]["type"], "m3u");
        assert_eq!(saved["outputs"][0]["filename"], "mix.m3u");
    }
}
