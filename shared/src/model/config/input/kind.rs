use strum_macros::{AsRefStr, Display, EnumIter, EnumString};

#[derive(
    Debug,
    Copy,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    PartialEq,
    Eq,
    Default,
    EnumIter,
    Display,
    EnumString,
    AsRefStr,
)]
#[strum(serialize_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum InputType {
    #[default]
    Xtream,
    XtreamBatch,
    Emby,
    Jellyfin,
}

impl InputType {
    pub fn is_xtream(&self) -> bool { matches!(self, Self::Xtream | Self::XtreamBatch) }
    pub fn uses_standard_input_url(&self) -> bool { self.is_xtream() }
    pub fn is_media_server(&self) -> bool { matches!(self, Self::Emby | Self::Jellyfin) }
    pub fn is_batch(&self) -> bool { matches!(self, Self::XtreamBatch) }

    /// Single source of truth for the categorical behavior of an input type.
    ///
    /// Adding a new [`InputType`] variant forces an arm here (the match is
    /// exhaustive), and every site that consumes [`InputCapabilities`] —
    /// persistence/load routing, probe requirements, the custom-provider
    /// endpoint gate — stays in sync automatically instead of relying on a
    /// parallel `match` somewhere else that is easy to forget.
    #[must_use]
    pub const fn capabilities(self) -> InputCapabilities {
        match self {
            Self::Xtream | Self::XtreamBatch => InputCapabilities {
                persistence: InputPersistence::Xtream,
                requires_provider_connection_for_probe: true,
                served_on_custom_provider_endpoint: true,
            },
            Self::Emby | Self::Jellyfin => InputCapabilities {
                persistence: InputPersistence::MediaServer,
                requires_provider_connection_for_probe: false,
                served_on_custom_provider_endpoint: false,
            },
        }
    }

    /// Persistence/load backend family for this input type.
    #[must_use]
    pub const fn persistence(self) -> InputPersistence { self.capabilities().persistence }
}

/// Storage/loading backend family an [`InputType`] maps onto.
///
/// Multiple input variants collapse onto the same persistence family (for
/// example every media-server variant shares the same on-disk format), so
/// persist/load routing can match on this instead of re-listing variants.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum InputPersistence {
    Xtream,
    MediaServer,
}

/// Categorical capabilities of an [`InputType`], declared once in
/// [`InputType::capabilities`].
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct InputCapabilities {
    /// Storage/loading backend family.
    pub persistence: InputPersistence,
    /// Whether generic stream probing must open a provider connection.
    pub requires_provider_connection_for_probe: bool,
    /// Whether the custom-provider HTTP endpoint can serve this input.
    pub served_on_custom_provider_endpoint: bool,
}

#[derive(
    Debug,
    Copy,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    EnumIter,
    PartialEq,
    Eq,
    Default,
    Display,
    EnumString,
    AsRefStr,
)]
#[strum(serialize_all = "UPPERCASE")]
#[serde(rename_all = "UPPERCASE")]
pub enum InputFetchMethod {
    #[default]
    GET,
    POST,
}

impl InputFetchMethod {
    pub fn is_default(value: &InputFetchMethod) -> bool { matches!(value, Self::GET) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::IntoEnumIterator;

    #[test]
    fn lists_only_supported_input_types() {
        let actual = InputType::iter().map(|kind| kind.to_string()).collect::<Vec<_>>();
        assert_eq!(actual, ["xtream", "xtream_batch", "emby", "jellyfin"]);
    }

    #[test]
    fn omitted_input_type_defaults_to_xtream() {
        let yaml: crate::model::ConfigInputDto =
            serde_saphyr::from_str("name: account\nurl: http://example.invalid/provider").unwrap();
        assert_eq!(yaml.input_type, InputType::Xtream);

        let json: crate::model::ConfigInputDto = serde_json::from_value(
            serde_json::json!({"name":"account", "url":"http://example.invalid/provider"}),
        )
        .unwrap();
        assert_eq!(json.input_type, InputType::Xtream);
    }

    #[test]
    fn rejects_unsupported_source_types_in_yaml_and_json() {
        for kind in ["m3u", "m3u_batch", "library", "stalker", "stalker_batch", "staged", "plex", "silo", "plugin"] {
            assert!(
                serde_saphyr::from_str::<crate::model::ConfigInputDto>(&format!("name: account\ntype: {kind}"))
                    .is_err(),
                "YAML accepted {kind}"
            );
            assert!(
                serde_json::from_value::<crate::model::ConfigInputDto>(
                    serde_json::json!({"name":"account", "type":kind})
                )
                .is_err(),
                "JSON accepted {kind}"
            );
        }
    }
}
