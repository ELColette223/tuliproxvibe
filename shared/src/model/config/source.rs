use crate::{
    error::TuliproxError,
    foundation::prepare_templates,
    model::{
        config::target::ConfigTargetDto, ConfigInputDto, ConfigProviderDto, HdHomeRunDeviceOverview, MixerDto,
        PatternTemplate,
    },
    utils::{arc_str_vec_serde, generate_random_string, is_sanitize_sensitive_info_enabled, Internable},
};
use log::warn;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy)]
struct CredentialOwner<'a> {
    kind: &'static str,
    name: &'a str,
    url: &'a str,
}

fn sensitive_url_for_log(url: &str, sanitize: bool) -> &str {
    if sanitize {
        "***"
    } else {
        url
    }
}

fn duplicate_credentials_warning(
    current: CredentialOwner<'_>,
    previous: CredentialOwner<'_>,
    sanitize: bool,
) -> String {
    let current_url = sensitive_url_for_log(current.url, sanitize);
    if current.url == previous.url {
        format!(
            "The {} '{}' uses the same URL and credentials as the {} '{}' (URL: '{current_url}', username: '***', password: '***'). Tuliprox tracks provider connection limits separately for each input or alias, so the provider's actual connection limit may be exceeded. Reuse the existing provider account definition across multiple targets instead of defining it twice.",
            current.kind, current.name, previous.kind, previous.name
        )
    } else {
        let previous_url = sensitive_url_for_log(previous.url, sanitize);
        format!(
            "The {} '{}' uses the same credentials as the {} '{}', but their URLs differ (URLs: '{current_url}' and '{previous_url}', username: '***', password: '***'). Tuliprox cannot determine whether both URLs point to the same provider account. If they do, connection limits are tracked separately for each input or alias, so the provider's actual connection limit may be exceeded.",
            current.kind, current.name, previous.kind, previous.name
        )
    }
}

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConfigSourceDto {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_key: String,
    #[serde(with = "arc_str_vec_serde")]
    pub inputs: Vec<Arc<str>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mixers: Vec<MixerDto>,
    pub targets: Vec<ConfigTargetDto>,
}

impl ConfigSourceDto {
    fn prepare(&mut self) {
        if self.source_key.is_empty() {
            self.source_key = generate_random_string(32);
        }
        for input in &mut self.inputs {
            *input = input.trim().intern();
        }
    }
}

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourcesConfigDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub templates: Option<Vec<PatternTemplate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Vec<ConfigProviderDto>>,
    pub inputs: Vec<ConfigInputDto>,
    pub sources: Vec<ConfigSourceDto>,
}

impl SourcesConfigDto {
    pub fn prepare(
        &mut self,
        include_computed: bool,
        hdhr_config: Option<&HdHomeRunDeviceOverview>,
        prepared_templates: Option<&[PatternTemplate]>,
    ) -> Result<(), TuliproxError> {
        let local_prepared_templates =
            if prepared_templates.is_none() { self.prepare_local_templates()? } else { None };
        let templates_to_use = prepared_templates.or(local_prepared_templates.as_deref());
        let provider_names = self.prepare_providers()?;
        self.prepare_sources(include_computed, hdhr_config, &provider_names, templates_to_use)?;
        self.check_unique_target_names()?;
        self.prepare_mixer_targets()?;
        self.validate_source_routes()
    }

    fn validate_source_routes(&self) -> Result<(), TuliproxError> {
        let mixer_destinations: HashSet<&str> = self
            .sources
            .iter()
            .flat_map(|source| &source.mixers)
            .flat_map(|mixer| mixer.targets.iter().map(String::as_str))
            .collect();
        for (index, source) in self.sources.iter().enumerate().filter(|(_, source)| source.inputs.is_empty()) {
            if source.targets.is_empty() && source.mixers.is_empty() {
                return Err(TuliproxError::ConfigSource(format!(
                    "At least one input should be defined at source: {index}"
                )));
            }
            for target in &source.targets {
                // A Mixer Target may be configured before its Inputs are connected.
                if target.mix.is_some() {
                    continue;
                }
                // Legacy Mixer bindings consume only the Source's own Inputs, never a canvas feed.
                if target.mixer.is_some() || !mixer_destinations.contains(target.name.as_str()) {
                    return Err(TuliproxError::ConfigSource(format!(
                        "Target '{}' at source {index} needs an Input or a Mixer connection",
                        target.name
                    )));
                }
            }
        }
        Ok(())
    }

    fn prepare_providers(&mut self) -> Result<HashSet<String>, TuliproxError> {
        let mut names = HashSet::new();
        if let Some(providers) = &mut self.provider {
            for provider in providers {
                provider.prepare()?;
                if names.contains(provider.name.as_ref()) {
                    return Err(TuliproxError::ConfigSource(format!(
                        "Provider names should be unique: {}",
                        provider.name
                    )));
                }
                names.insert(provider.name.to_string());
            }
        }
        Ok(names)
    }

    fn prepare_sources(
        &mut self,
        include_computed: bool,
        hdhr_config: Option<&HdHomeRunDeviceOverview>,
        provider_names: &HashSet<String>,
        prepared_templates: Option<&[PatternTemplate]>,
    ) -> Result<(), TuliproxError> {
        // prepare sources and set id's
        let mut input_index: u16 = 0;
        let mut target_index: u16 = 1;
        let mut input_credentials = HashMap::new();
        // Prepare global inputs
        for input in &mut self.inputs {
            input_index = input.prepare(input_index, include_computed, provider_names, prepared_templates)?;
            if let (Some(username), Some(password)) = (input.username.as_ref(), input.password.as_ref()) {
                let key = (username.as_str(), password.as_str());
                let current = CredentialOwner { kind: "input", name: input.name.as_ref(), url: input.url.as_str() };
                if let Some(previous) = input_credentials.get(&key) {
                    warn!(
                        "{}",
                        duplicate_credentials_warning(current, *previous, is_sanitize_sensitive_info_enabled())
                    );
                } else {
                    input_credentials.insert(key, current);
                }
            }

            if let Some(aliases) = &input.aliases {
                for alias in aliases {
                    if let (Some(username), Some(password)) = (alias.username.as_ref(), alias.password.as_ref()) {
                        let key = (username.as_str(), password.as_str());
                        let current =
                            CredentialOwner { kind: "input alias", name: alias.name.as_ref(), url: alias.url.as_str() };
                        if let Some(previous) = input_credentials.get(&key) {
                            warn!(
                                "{}",
                                duplicate_credentials_warning(current, *previous, is_sanitize_sensitive_info_enabled())
                            );
                        } else {
                            input_credentials.insert(key, current);
                        }
                    }
                }
            }
        }

        for source in &mut self.sources {
            source.prepare();

            // Validate referenced inputs
            for name in &source.inputs {
                if !self.inputs.iter().any(|i| &i.name == name) {
                    return Err(TuliproxError::ConfigSource(format!("Source references unknown input: '{name}'")));
                }
            }
            if let Some(mixer_target) = source.targets.iter().find(|target| target.mix.is_some()) {
                for name in &source.inputs {
                    if self.inputs.iter().any(|input| input.name == *name && !input.input_type.is_xtream()) {
                        return Err(TuliproxError::ConfigSource(format!(
                            "Mixer Target '{}' accepts only Xtream inputs, but '{}' is not one",
                            mixer_target.name, name
                        )));
                    }
                }
            }

            for target in &mut source.targets {
                target.prepare(target_index, prepared_templates, hdhr_config)?;
                target_index += 1;
            }
        }
        let source_keys: HashSet<&str> = self.sources.iter().map(|source| source.source_key.as_str()).collect();
        if source_keys.len() != self.sources.len() {
            return Err(TuliproxError::ConfigSource("Source keys must be unique".to_owned()));
        }
        for source in &self.sources {
            for mixer in &source.mixers {
                for input_ref in &mixer.input_refs {
                    let referenced_source =
                        self.sources.iter().find(|candidate| candidate.source_key == input_ref.source_key);
                    let input = self.inputs.iter().find(|input| input.name == input_ref.input_name);
                    if input.is_none()
                        || !referenced_source.is_some_and(|source| source.inputs.contains(&input_ref.input_name))
                    {
                        return Err(TuliproxError::ConfigSource(format!(
                            "Mixer input reference '{}' does not resolve to a registered Input in Source key '{}'",
                            input_ref.input_name, input_ref.source_key
                        )));
                    }
                    if input.is_some_and(|input| !input.input_type.is_xtream()) {
                        return Err(TuliproxError::ConfigSource(format!(
                            "Mixer input reference '{}' must refer to an Xtream Input",
                            input_ref.input_name
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn prepare_local_templates(&self) -> Result<Option<Vec<PatternTemplate>>, TuliproxError> {
        self.templates
            .as_ref()
            .map(|templates| {
                let mut cloned_templates = templates.clone();
                prepare_templates(&mut cloned_templates)
            })
            .transpose()
    }

    fn check_unique_target_names(&self) -> Result<(), TuliproxError> {
        let mut seen_names = HashSet::new();
        for source in &self.sources {
            for target in &source.targets {
                // check the target name is unique
                let target_name = target.name.as_str();
                if seen_names.contains(target_name) {
                    return Err(TuliproxError::ConfigSource(format!("target names should be unique: {target_name}")));
                }
                seen_names.insert(target_name);
            }
        }
        Ok(())
    }

    fn prepare_mixer_targets(&mut self) -> Result<(), TuliproxError> {
        let mut target_names = HashSet::<&str>::new();
        let mut mixers = Vec::new();
        for source in &mut self.sources {
            target_names.extend(source.targets.iter().map(|target| target.name.as_str()));
            mixers.extend(&mut source.mixers);
        }
        for mixer in mixers {
            for target in &mut mixer.targets {
                let name = target.trim();
                if !target_names.contains(name) {
                    return Err(TuliproxError::ConfigSource(format!(
                        "Mixer '{}' references unknown Target '{name}'",
                        mixer.name
                    )));
                }
                if name.len() != target.len() {
                    *target = name.to_owned();
                }
            }
        }
        Ok(())
    }

    pub fn get_input(&self, name: &Arc<str>) -> Option<&ConfigInputDto> { self.inputs.iter().find(|i| &i.name == name) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{ConfigRenameDto, ConfigTargetDto, InputType, ItemField, M3uTargetOutputDto, TargetOutputDto},
        utils::Internable,
    };

    #[test]
    fn source_keys_are_created_for_legacy_sources_and_survive_prepare_and_reload() {
        let mut sources: SourcesConfigDto = serde_saphyr::from_str(
            r"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: fixture-user
    password: fixture-password
sources:
  - inputs: [provider-a]
    targets: [{name: target, output: [{type: xtream}]}]
",
        )
        .expect("legacy Source should parse without a key");
        sources.prepare(false, None, None).expect("legacy Source should prepare");
        let key = sources.sources[0].source_key.clone();
        assert!(!key.is_empty(), "prepared Source needs stable identity");

        let serialized = serde_saphyr::to_string(&sources).expect("Source key should serialize");
        let mut reloaded: SourcesConfigDto = serde_saphyr::from_str(&serialized).expect("Source key should reload");
        reloaded.prepare(false, None, None).expect("reloaded Source should prepare");
        assert_eq!(reloaded.sources[0].source_key, key, "prepare must not rotate a persisted Source key");
    }

    #[test]
    fn mixer_input_refs_must_resolve_to_a_registered_input_owned_by_the_named_source() {
        let mut sources: SourcesConfigDto = serde_saphyr::from_str(
            r"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: fixture-user
    password: fixture-password
sources:
  - inputs: [provider-a]
    mixers:
      - name: Cross-source
        input_refs:
          - source_key: source-does-not-exist
            input_name: provider-a
    targets: [{name: target, output: [{type: xtream}]}]
",
        )
        .expect("Mixer reference fixture should parse");
        let error = sources.prepare(false, None, None).expect_err("stale Source reference must fail closed");
        assert!(error.to_string().contains("Mixer input reference"), "unexpected error: {error}");
    }

    #[test]
    fn mixer_target_wires_must_reference_existing_targets_across_sources() {
        let mut sources: SourcesConfigDto = serde_saphyr::from_str(
            r"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: fixture-user
    password: fixture-password
sources:
  - inputs: [provider-a]
    targets: [{name: Local TV, output: [{type: xtream}]}]
    mixers: [{name: Sports Mix, targets: [Local TV, ' Remote TV ']}]
  - inputs: [provider-a]
    targets: [{name: Remote TV, output: [{type: m3u}]}]
    mixers: [{name: Second Mix, targets: [Remote TV]}]
",
        )
        .unwrap();
        sources.prepare(false, None, None).expect("Mixers can feed multiple Targets and share a destination");
        assert!(sources.sources.iter().flat_map(|source| &source.targets).all(|target| target.mixer.is_none()));
        let target_refs = sources.sources[0].mixers[0].targets.clone();

        sources.sources[0].mixers[0].targets.push("Missing TV".to_owned());
        let error = sources.prepare(false, None, None).expect_err("a Mixer wire cannot point to a missing Target");
        assert!(error.to_string().contains("Mixer 'Sports Mix' references unknown Target 'Missing TV'"), "{error}");
        assert_eq!(target_refs, ["Local TV", "Remote TV"], "trim wire endpoints the same way as Target names");
    }

    fn mixer_only_target_sources() -> SourcesConfigDto {
        serde_saphyr::from_str(
            r"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: fixture-user
    password: fixture-password
sources:
  - source_key: ingress
    inputs: [provider-a]
    targets: []
  - source_key: mix
    inputs: []
    mixers:
      - name: Sports Mix
        input_refs: [{source_key: ingress, input_name: provider-a}]
        targets: [Sports TV]
    targets: []
  - source_key: publication
    inputs: []
    targets: [{name: Sports TV, output: [{type: xtream}]}]
",
        )
        .unwrap()
    }

    #[test]
    fn mixer_only_target_prepares_without_a_direct_input() {
        let mut sources = mixer_only_target_sources();
        sources.prepare(false, None, None).expect("the Mixer wire supplies the Target");
        assert_eq!(sources.sources[2].inputs, [] as [std::sync::Arc<str>; 0]);
        assert!(sources.sources[2].targets[0].mixer.is_none());
    }

    #[test]
    fn mixer_only_target_still_requires_an_output() {
        let mut sources = mixer_only_target_sources();
        sources.sources[2].targets[0].output.clear();
        let error = sources.prepare(false, None, None).expect_err("Output must be configured");
        assert_eq!(error.kind(), crate::error::ErrorKind::ConfigTarget, "{error}");
        assert!(error.to_string().contains("Missing output format for Sports TV"), "{error}");
    }

    #[test]
    fn mixer_only_target_does_not_supply_unwired_targets_in_the_same_source() {
        let mut sources = mixer_only_target_sources();
        let mut unwired = sources.sources[2].targets[0].clone();
        unwired.name = "Unwired TV".to_owned();
        sources.sources[2].targets.push(unwired);
        let error = sources.prepare(false, None, None).expect_err("a sibling Target has no path");
        assert_eq!(error.kind(), crate::error::ErrorKind::ConfigSource, "{error}");
    }

    #[test]
    fn mixer_only_target_requires_xtream_for_explicit_input_wires() {
        let mut sources = mixer_only_target_sources();
        sources.inputs[0].input_type = InputType::Jellyfin;
        sources.inputs[0].enabled = false;
        let error = sources.prepare(false, None, None).expect_err("a media-server Input cannot feed the Mixer");
        assert!(error.to_string().contains("Mixer input reference 'provider-a' must refer to an Xtream Input"));
    }

    #[test]
    fn mixer_without_inputs_prepares_as_a_saved_definition() {
        let mut sources: SourcesConfigDto =
            serde_saphyr::from_str("inputs: []\nsources: [{inputs: [], targets: [], mixers: [{name: Empty Mix}]}]")
                .unwrap();
        sources.prepare(false, None, None).expect("a named Mixer can be configured before adding Inputs");
        assert_eq!(sources.sources[0].inputs, [] as [std::sync::Arc<str>; 0]);
        assert_eq!(sources.sources[0].mixers[0].input_refs, [] as [crate::model::MixerInputRefDto; 0]);
    }

    fn mixer_target_sources() -> SourcesConfigDto {
        serde_saphyr::from_str(
            r"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: fixture-user
    password: fixture-password
sources:
  - inputs: [provider-a]
    targets:
      - name: Sports TV
        mix:
          live:
            - name: Sports
              candidates: [{input: provider-a, stream_id: '100'}]
          categories: [{name: Sports, channels: [Sports]}]
        output: [{type: xtream}]
",
        )
        .unwrap()
    }

    #[test]
    fn mixer_target_is_a_target_that_carries_its_mix() {
        let mut sources = mixer_target_sources();
        sources.prepare(false, None, None).expect("a Mixer Target is an ordinary Target with a mix");
        let target = &sources.sources[0].targets[0];
        assert!(target.mixer.is_none(), "the Mixer Target does not use the legacy binding");
        assert_eq!(target.mix.as_ref().unwrap().live[0].name, "Sports");
        let reloaded: SourcesConfigDto = serde_saphyr::from_str(&serde_saphyr::to_string(&sources).unwrap()).unwrap();
        assert_eq!(reloaded, sources, "the mix survives a save and reload");
    }

    #[test]
    fn ordinary_target_without_a_mix_is_unchanged() {
        let sources: SourcesConfigDto = serde_saphyr::from_str(
            "inputs: [{name: provider-a, type: xtream, url: 'https://provider.example'}]\n\
             sources: [{inputs: [provider-a], targets: [{name: TV, output: [{type: m3u}]}]}]",
        )
        .unwrap();
        assert!(sources.sources[0].targets[0].mix.is_none());
        let yaml = serde_saphyr::to_string(&sources).unwrap();
        assert!(!yaml.contains("mix"), "an ordinary Target never writes a mix key: {yaml}");
    }

    #[test]
    fn mixer_target_without_inputs_can_be_saved_before_wiring() {
        let mut sources: SourcesConfigDto = serde_saphyr::from_str(
            "inputs: []\nsources: [{inputs: [], targets: [{name: New Mix, mix: {}, output: [{type: m3u}]}]}]",
        )
        .unwrap();
        sources.prepare(false, None, None).expect("the mix is configured before Inputs are connected");
        let target = &sources.sources[0].targets[0];
        assert!(target.mix.is_some(), "an empty mix still marks the Mixer Target");
        let yaml = serde_saphyr::to_string(target).unwrap();
        assert!(yaml.contains("mix: {}"), "{yaml}");
    }

    #[test]
    fn mixer_target_still_requires_an_output_and_xtream_inputs() {
        let mut sources = mixer_target_sources();
        sources.sources[0].targets[0].output.clear();
        let error = sources.prepare(false, None, None).expect_err("Output must be configured");
        assert!(error.to_string().contains("Missing output format for Sports TV"), "{error}");

        let mut sources = mixer_target_sources();
        sources.inputs[0].input_type = InputType::Jellyfin;
        sources.inputs[0].enabled = false;
        let error = sources.prepare(false, None, None).expect_err("a media-server Input cannot feed a Mixer Target");
        assert!(
            error
                .to_string()
                .contains("Mixer Target 'Sports TV' accepts only Xtream inputs, but 'provider-a' is not one"),
            "{error}"
        );
    }

    #[test]
    fn mixer_target_rejects_the_legacy_binding() {
        let mut sources = mixer_target_sources();
        sources.sources[0].targets[0].mixer = Some("Old Mix".to_owned());
        let error = sources.prepare(false, None, None).expect_err("two Mixer modes are ambiguous");
        assert!(error.to_string().contains("cannot combine 'mix' with the legacy 'mixer' selection"), "{error}");
    }

    #[test]
    fn mixer_source_yaml_round_trips_without_replacing_target_output() {
        let yaml = r#"
inputs:
  - name: provider-a
    type: xtream
    url: https://provider.example
    username: user
    password: pass
sources:
  - inputs: [provider-a]
    mixers:
      - name: Sports Mix
        enabled: true
        live:
          - name: Sports
            candidates:
              - input: provider-a
                stream_id: "100"
        categories:
          - name: Sports
            channels: [Sports]
    targets:
      - name: target
        mixer: Sports Mix
        output:
          - type: xtream
"#;
        let parsed: SourcesConfigDto = serde_saphyr::from_str(yaml).expect("mixer source should parse");
        let candidate = &parsed.sources[0].mixers[0].live[0].candidates[0];
        assert_eq!(candidate.input.as_ref(), "provider-a");
        assert_eq!(candidate.stream_id.as_ref(), "100");
        assert_eq!(parsed.sources[0].targets[0].mixer.as_deref(), Some("Sports Mix"));
        let serialized = serde_saphyr::to_string(&parsed).expect("mixer source should serialize");
        assert!(serialized.contains("type: xtream"));
        let reparsed: SourcesConfigDto = serde_saphyr::from_str(&serialized).expect("serialized source should parse");
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn legacy_source_yaml_without_update_quality_round_trips_with_disabled_defaults() {
        let yaml = r"
inputs:
  - name: legacy-provider
    type: xtream
    url: https://provider.example
    username: user
    password: password
    options:
      skip_vod: true
sources: []
";

        let parsed: SourcesConfigDto = serde_saphyr::from_str(yaml).expect("legacy source config should parse");
        let options = parsed.inputs[0].options.as_ref().expect("legacy options should be present");
        assert!(options.update_quality.is_disabled());

        let serialized = serde_saphyr::to_string(&parsed).expect("legacy source config should serialize");
        assert!(!serialized.contains("update_quality"));
        let reparsed: SourcesConfigDto =
            serde_saphyr::from_str(&serialized).expect("serialized legacy source config should parse");
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn plugin_config_round_trips_through_source_yaml_with_its_types() {
        let yaml = r#"
inputs:
  - name: provider
    type: xtream
    url: https://provider.example
    username: user
    password: pass
sources:
  - inputs: [provider]
    targets:
      - name: t
        output:
          - type: plugin
            plugin: csv-writer
            plugin_config:
              delimiter: ";"
              header: false
              limit: 5
              groups: [News]
"#;

        let parsed: SourcesConfigDto = serde_saphyr::from_str(yaml).expect("plugin config should parse");
        let TargetOutputDto::Plugin(output) = &parsed.sources[0].targets[0].output[0] else {
            panic!("a plugin output");
        };
        assert_eq!(output.plugin_config["header"], serde_json::json!(false));
        assert_eq!(output.plugin_config["limit"], serde_json::json!(5));
        assert_eq!(output.plugin_config["groups"], serde_json::json!(["News"]));

        let serialized = serde_saphyr::to_string(&parsed).expect("plugin config should serialize");
        let reparsed: SourcesConfigDto = serde_saphyr::from_str(&serialized).expect("and parse again");
        assert_eq!(reparsed, parsed);
        assert!(serialized.contains("limit: 5"), "the value keeps its type: {serialized}");
    }

    #[test]
    fn source_yaml_round_trip_preserves_all_update_quality_thresholds() {
        let yaml = r"
inputs:
  - name: guarded-provider
    type: xtream
    url: https://provider.example
    username: user
    password: password
    options:
      update_quality:
        live: 90
        vod: 95
        series: 100
sources: []
";

        let parsed: SourcesConfigDto = serde_saphyr::from_str(yaml).expect("guarded source config should parse");
        let quality = parsed.inputs[0]
            .options
            .as_ref()
            .map(|options| options.update_quality)
            .expect("update quality should be present");
        assert_eq!((quality.live, quality.vod, quality.series), (90, 95, 100));

        let serialized = serde_saphyr::to_string(&parsed).expect("guarded source config should serialize");
        let reparsed: SourcesConfigDto =
            serde_saphyr::from_str(&serialized).expect("serialized guarded source config should parse");
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn duplicate_credentials_warning_identifies_same_url_account() {
        let previous = CredentialOwner { kind: "input", name: "primary", url: "provider://example" };
        let current = CredentialOwner { kind: "input", name: "duplicate", url: "provider://example" };

        let warning = duplicate_credentials_warning(current, previous, false);

        assert!(warning.contains("same URL and credentials"), "Warning: {warning}");
        assert!(warning.contains("'duplicate'"), "Warning: {warning}");
        assert!(warning.contains("'primary'"), "Warning: {warning}");
        assert!(warning.contains("tracks provider connection limits separately"), "Warning: {warning}");
        assert!(warning.contains("provider://example"), "Warning: {warning}");
        assert!(warning.contains("username: '***', password: '***'"), "Warning: {warning}");
    }

    #[test]
    fn duplicate_credentials_warning_explains_ambiguous_different_urls() {
        let previous = CredentialOwner { kind: "input", name: "primary", url: "https://one.example" };
        let current = CredentialOwner { kind: "input alias", name: "possible-duplicate", url: "https://two.example" };

        let warning = duplicate_credentials_warning(current, previous, false);

        assert!(warning.contains("same credentials"), "Warning: {warning}");
        assert!(warning.contains("URLs differ"), "Warning: {warning}");
        assert!(warning.contains("cannot determine whether both URLs point to the same provider account"));
        assert!(warning.contains("connection limits are tracked separately"), "Warning: {warning}");
        assert!(warning.contains("https://one.example"), "Warning: {warning}");
        assert!(warning.contains("https://two.example"), "Warning: {warning}");
        assert!(warning.contains("username: '***', password: '***'"), "Warning: {warning}");
    }

    #[test]
    fn duplicate_credentials_warning_masks_urls_when_sanitizing_logs() {
        let previous = CredentialOwner { kind: "input", name: "primary", url: "provider://one" };
        let current = CredentialOwner { kind: "input", name: "possible-duplicate", url: "provider://two" };

        let warning = duplicate_credentials_warning(current, previous, true);

        assert!(warning.contains("URLs: '***' and '***'"), "Warning: {warning}");
        assert!(warning.contains("username: '***', password: '***'"), "Warning: {warning}");
        assert!(!warning.contains("provider://"), "Warning must not expose either URL: {warning}");
    }

    #[test]
    fn duplicate_default_target_names_are_rejected() {
        let sources = SourcesConfigDto {
            sources: vec![
                ConfigSourceDto {
                    source_key: String::new(),
                    inputs: vec!["input-a".intern()],
                    mixers: Vec::new(),
                    targets: vec![ConfigTargetDto { name: "default".to_string(), ..Default::default() }],
                },
                ConfigSourceDto {
                    source_key: String::new(),
                    inputs: vec!["input-b".intern()],
                    mixers: Vec::new(),
                    targets: vec![ConfigTargetDto { name: "default".to_string(), ..Default::default() }],
                },
            ],
            ..Default::default()
        };

        assert!(sources.check_unique_target_names().is_err());
    }

    #[test]
    fn input_and_target_may_share_a_name() {
        let sources = SourcesConfigDto {
            inputs: vec![ConfigInputDto { name: "shared-name".intern(), ..Default::default() }],
            sources: vec![ConfigSourceDto {
                source_key: String::new(),
                inputs: vec!["shared-name".intern()],
                mixers: Vec::new(),
                targets: vec![ConfigTargetDto { name: "shared-name".to_string(), ..Default::default() }],
            }],
            ..Default::default()
        };

        assert!(sources.check_unique_target_names().is_ok());
    }

    #[test]
    fn prepare_keeps_template_placeholders_in_sources() {
        let templates = vec![
            PatternTemplate {
                name: "BASE".to_string(),
                value: crate::model::TemplateValue::Single(r#"Group ~ "US""#.to_string()),
                placeholder: String::new(),
            },
            PatternTemplate {
                name: "FILTER_NAME".to_string(),
                value: crate::model::TemplateValue::Single("!BASE! AND Type = live".to_string()),
                placeholder: String::new(),
            },
        ];

        let mut sources = SourcesConfigDto {
            templates: Some(templates.clone()),
            inputs: vec![ConfigInputDto {
                name: "input_1".intern(),
                input_type: InputType::Xtream,
                url: "https://provider.example".to_string(),
                username: Some("user".to_string()),
                password: Some("pass".to_string()),
                ..Default::default()
            }],
            sources: vec![ConfigSourceDto {
                source_key: String::new(),
                inputs: vec!["input_1".intern()],
                mixers: Vec::new(),
                targets: vec![ConfigTargetDto {
                    name: "target_1".to_string(),
                    filter: "!FILTER_NAME!".into(),
                    output: vec![TargetOutputDto::M3u(M3uTargetOutputDto::default())],
                    rename: Some(vec![ConfigRenameDto {
                        field: ItemField::Name,
                        pattern: "!BASE!".to_string(),
                        new_name: "Renamed".to_string(),
                        t_pattern: None,
                    }]),
                    ..Default::default()
                }],
            }],
            ..Default::default()
        };

        let original_templates = sources.templates.clone();
        let original_filter = sources.sources[0].targets[0].filter.clone();
        let original_rename_pattern =
            sources.sources[0].targets[0].rename.as_ref().expect("rename should exist")[0].pattern.clone();

        sources.prepare(false, None, None).expect("sources prepare should succeed");

        assert_eq!(sources.templates, original_templates);
        assert_eq!(sources.sources[0].targets[0].filter, original_filter);
        assert_eq!(
            sources.sources[0].targets[0].rename.as_ref().expect("rename should exist after prepare")[0].pattern,
            original_rename_pattern
        );
    }
}
