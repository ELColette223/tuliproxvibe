use super::PanelApiConfigDto;
use crate::{
    defaults::{default_as_true, is_true, is_zero_i16, is_zero_u16},
    model::{config::media_server_catalog::MediaServerInputConfigDto, EpgConfigDto},
    utils::{arc_str_serde, deserialize_timestamp, is_blank_optional_string, Internable},
};
use std::{collections::HashMap, sync::Arc};

#[macro_export]
macro_rules! apply_batch_aliases {
    ($source:expr, $batch_aliases:expr, $index:expr) => {{
        if $batch_aliases.is_empty() {
            $source.aliases = None;
            None
        } else {
            if let Some(aliases) = $source.aliases.as_mut() {
                let mut names = aliases.iter().map(|a| a.name.clone()).collect::<std::collections::HashSet<Arc<str>>>();
                names.insert($source.name.clone());

                for alias in $batch_aliases.into_iter() {
                    if !names.contains(&alias.name) {
                        aliases.push(alias)
                    }
                }
            } else {
                $source.aliases = Some($batch_aliases);
            }
            if let Some(index) = $index {
                let mut idx = index + 1;
                // set to the same id as the first alias, because the first alias is copied into this input
                $source.id = idx;
                if let Some(aliases) = $source.aliases.as_mut() {
                    for alias in aliases {
                        idx += 1;
                        alias.id = idx;
                    }
                }
                Some(idx)
            } else {
                None
            }
        }
    }};
}

#[macro_export]
macro_rules! check_provider_scheme_url {
    ($url:expr, $provider_names:expr) => {
        if $url.starts_with(PROVIDER_SCHEME_PREFIX) {
            let (host, _path) = match parse_provider_scheme_url_parts(&$url) {
                Ok(parts) => parts,
                Err(err) => {
                    return Err(TuliproxError::ConfigInput(format!(
                        "Malformed provider URL {}: {}",
                        sanitize_sensitive_info(&$url),
                        sanitize_sensitive_info(&err.to_string())
                    )));
                }
            };
            if !$provider_names.contains(host) {
                return Err(TuliproxError::ConfigInput(format!("Provider name {host} is not defined")));
            }
        }
    };
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct ConfigInputDto {
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub id: u16,
    #[serde(with = "arc_str_serde")]
    pub name: Arc<str>,
    #[serde(default, rename = "type")]
    pub input_type: InputType,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epg: Option<EpgConfigDto>,
    #[serde(default, skip_serializing_if = "is_blank_optional_string")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "is_blank_optional_string")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "is_blank_optional_string")]
    pub persist: Option<String>,
    #[serde(default = "default_as_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Excludes the root account while keeping enabled aliases available.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequential_group: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<ConfigInputOptionsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_server: Option<MediaServerInputConfigDto>,
    #[serde(default, skip_serializing_if = "is_blank_optional_string")]
    pub cache_duration: Option<String>,
    #[serde(skip)]
    pub cache_duration_seconds: u64,
    /// Legacy YAML objects and hydrated CSV rows; neither is a list of mirrors.
    #[serde(skip)]
    pub aliases: Option<Vec<ConfigInputAliasDto>>,
    #[serde(default, rename = "aliases", skip_serializing_if = "Option::is_none")]
    pub alias_endpoints: Option<AliasEndpointsDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<ConfigInputAccountDto>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary_account_only: bool,
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub priority: i16,
    #[serde(default)]
    pub max_connections: u16,
    #[serde(default, skip_serializing_if = "InputFetchMethod::is_default")]
    pub method: InputFetchMethod,
    #[serde(default, deserialize_with = "deserialize_timestamp", skip_serializing_if = "Option::is_none")]
    pub exp_date: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_api: Option<PanelApiConfigDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Vec<ConfigProviderDto>>,
    /// Name of a global `provider` profile bound to this input for `provider://` playback URLs
    /// produced by mappings, when neither the input nor an alias URL uses `provider://`.
    #[serde(default, skip_serializing_if = "is_blank_optional_string")]
    pub playback_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_channels: Vec<crate::model::PluginRef>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(untagged)]
pub enum AliasEndpointsDto {
    Legacy(Vec<ConfigInputAliasDto>),
    Mirrors(Vec<String>),
}

impl serde::Serialize for ConfigInputDto {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(aliases) = &self.aliases {
            if self.alias_endpoints.is_none() {
                let mut wire = self.clone();
                wire.alias_endpoints = Some(AliasEndpointsDto::Legacy(aliases.clone()));
                return ConfigInputDto::serialize(&wire, serializer);
            }
        }
        ConfigInputDto::serialize(self, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for ConfigInputDto {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut input = ConfigInputDto::deserialize(deserializer)?;
        match input.alias_endpoints.take() {
            Some(AliasEndpointsDto::Legacy(aliases)) => input.aliases = Some(aliases),
            mirrors => input.alias_endpoints = mirrors,
        }
        Ok(input)
    }
}

impl Default for ConfigInputDto {
    fn default() -> Self {
        ConfigInputDto {
            id: 0,
            name: "".intern(),
            input_type: InputType::default(),
            headers: HashMap::new(),
            url: String::new(),
            epg: None,
            username: None,
            password: None,
            persist: None,
            enabled: default_as_true(),
            account_disabled: false,
            sequential_group: None,
            options: None,
            media_server: None,
            cache_duration: None,
            cache_duration_seconds: 0,
            aliases: None,
            alias_endpoints: None,
            accounts: Vec::new(),
            primary_account_only: false,
            priority: 0,
            max_connections: 0,
            method: InputFetchMethod::default(),
            exp_date: None,
            panel_api: None,
            provider: None,
            playback_provider: None,
            managed_channels: Vec::new(),
        }
    }
}

impl ConfigInputDto {
    pub fn mirror_urls(&self) -> &[String] {
        match &self.alias_endpoints {
            Some(AliasEndpointsDto::Mirrors(urls)) => urls,
            _ => &[],
        }
    }

    /// Compatibility view for the existing Xtream account pool. Mirrors never create pool members.
    pub fn additional_accounts(&self) -> impl Iterator<Item = ConfigInputAliasDto> + '_ {
        let first_id = self.aliases.iter().flatten().last().map_or(self.id, |alias| alias.id);
        self.aliases.iter().flatten().cloned().chain(self.accounts.iter().enumerate().map(move |(index, account)| {
            let id = u16::try_from(index + 1).ok().and_then(|offset| first_id.checked_add(offset)).unwrap_or_default();
            let name = account.name.as_deref().map_or_else(
                || {
                    let fingerprint = blake3::hash(account.username.as_bytes());
                    format!("{}:account:{fingerprint}", self.name).intern()
                },
                |name| name.trim().intern(),
            );
            ConfigInputAliasDto {
                id,
                name,
                url: account.url.clone().unwrap_or_else(|| self.url.clone()),
                username: Some(account.username.clone()),
                password: Some(account.password.clone()),
                priority: account.priority,
                max_connections: account.max_connections.unwrap_or(1),
                exp_date: account.exp_date,
                enabled: account.enabled,
            }
        }))
    }

    /// Convert on editor save, never while loading or patching the original file.
    pub fn migrate_legacy_accounts(&mut self) {
        let Some(aliases) = self.aliases.take() else { return };
        if aliases.is_empty() {
            return;
        }
        if !self.url.trim().is_empty() {
            self.primary_account_only = true;
        }
        self.accounts.extend(aliases.into_iter().map(|alias| ConfigInputAccountDto {
            username: alias.username.unwrap_or_default(),
            password: alias.password.unwrap_or_default(),
            max_connections: Some(alias.max_connections),
            url: Some(alias.url),
            name: Some(alias.name.to_string()),
            priority: alias.priority,
            exp_date: alias.exp_date,
            enabled: alias.enabled,
        }));
    }

    pub fn new_with_type(input_type: InputType) -> Self {
        Self {
            input_type,
            media_server: input_type.is_media_server().then(MediaServerInputConfigDto::default),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests;

mod aliases;
mod kind;
mod options;
mod prepare;
mod provider;
pub use aliases::{ConfigInputAccountDto, ConfigInputAliasDto};
pub use kind::{InputCapabilities, InputFetchMethod, InputPersistence, InputType};
pub use options::{default_flussonic_hls_catchup_max_duration_secs, ConfigInputOptionsDto, FlussonicHlsCatchup};
pub use provider::{
    default_provider_dns_refresh_secs, is_default_dns_prefer, is_default_on_connect_error, is_default_on_resolve_error,
    is_default_provider_dns_refresh_secs, is_default_provider_url_selection_policy, ConfigProviderDto, DnsPrefer,
    DnsScheme, OnConnectErrorPolicy, OnResolveErrorPolicy, ProviderDnsDto, ProviderUrlSelectionPolicy,
};
