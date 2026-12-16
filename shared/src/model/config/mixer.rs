use crate::{
    defaults::{default_as_true, is_false, is_true},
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
    /// When set, an empty `input_refs` means disconnected instead of legacy implicit wiring.
    #[serde(default, skip_serializing_if = "is_false")]
    pub explicit_input_wiring: bool,
    /// Names of the Targets this Mixer feeds (Mixer -> Target wires from the Source Editor canvas).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    /// Obsolete experimental field, preserved when reading and saving older files.
    /// It does not create canvas wires or affect publication; only Targets own Outputs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<TargetOutputDto>,
}

/// Live mix of a Mixer Target. Its name, enabled flag, Inputs and Outputs are the Target's own.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MixerTargetDto {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live: Vec<MixerLiveChannelDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<MixerCategoryDto>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
pub struct MixerInputRefDto {
    pub source_key: String,
    #[serde(with = "arc_str_serde")]
    pub input_name: Arc<str>,
}

impl MixerDto {
    #[must_use]
    pub fn has_explicit_input_wiring(&self) -> bool { self.explicit_input_wiring || !self.input_refs.is_empty() }
}

impl Default for MixerDto {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: default_as_true(),
            live: Vec::new(),
            categories: Vec::new(),
            input_refs: Vec::new(),
            explicit_input_wiring: false,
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
    fn mixer_target_mix_round_trips_empty_and_configured() {
        let empty: MixerTargetDto = serde_saphyr::from_str("{}").unwrap();
        assert_eq!(empty, MixerTargetDto::default());
        assert_eq!(serde_json::to_value(&empty).unwrap(), serde_json::json!({}));

        let mixer: MixerTargetDto = serde_json::from_value(serde_json::json!({
            "live": [{"name": "Sports", "candidates": [{"input": "a", "stream_id": "1"}]}],
            "categories": [{"name": "Sports", "channels": ["Sports"]}]
        }))
        .unwrap();
        let reloaded: MixerTargetDto = serde_json::from_value(serde_json::to_value(&mixer).unwrap()).unwrap();
        assert_eq!(reloaded, mixer);
    }

    #[test]
    fn mixer_explicit_empty_inputs_round_trip_separately_from_legacy_wiring() {
        let legacy: MixerDto = serde_saphyr::from_str("name: Legacy\ninput_refs: []").unwrap();
        assert!(!legacy.has_explicit_input_wiring());

        let disconnected: MixerDto = serde_saphyr::from_str("name: Disconnected\nexplicit_input_wiring: true").unwrap();
        assert!(disconnected.has_explicit_input_wiring());
        assert_eq!(disconnected.input_refs, [] as [MixerInputRefDto; 0]);
        let reloaded: MixerDto = serde_saphyr::from_str(&serde_saphyr::to_string(&disconnected).unwrap()).unwrap();
        assert_eq!(reloaded, disconnected);
        assert!(reloaded.has_explicit_input_wiring());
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
