use super::*;
use std::{collections::HashMap, sync::Arc};
use tuliprox_core::model::ConfigMixer;

fn mixer(name: &str, inputs: &[&str]) -> ConfigMixer {
    ConfigMixer {
        name: Arc::from(name),
        enabled: true,
        live: inputs
            .iter()
            .enumerate()
            .map(|(index, input)| shared::model::MixerLiveChannelDto {
                name: format!("Channel {index}"),
                candidates: vec![shared::model::MixerLiveCandidateDto {
                    input: Arc::from(*input),
                    stream_id: Arc::from(index.to_string()),
                }],
            })
            .collect(),
        categories: Vec::new(),
        input_refs: Vec::new(),
        explicit_input_wiring: false,
        targets: Vec::new(),
    }
}

#[test]
fn mixer_target_selects_only_its_candidate_inputs_while_plain_target_keeps_all_inputs() {
    let playlists = vec![Arc::from("provider-a"), Arc::from("provider-b"), Arc::from("provider-c")];
    let mixers = vec![mixer("sports", &["provider-b", "provider-a"])];
    let target_mixers = HashMap::from([("mixed-target".to_string(), Arc::from("sports"))]);

    let mixed = mixer_selected_input_names(&playlists, "mixed-target", &mixers, &target_mixers);
    let plain = mixer_selected_input_names(&playlists, "plain-target", &mixers, &target_mixers);

    assert_eq!(mixed, vec![Arc::from("provider-a"), Arc::from("provider-b")]);
    assert_eq!(plain, playlists);
}
