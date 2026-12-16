use crate::{
    model::{macros, ConfigInputUpdateQuality, ConfigProvider, EpgConfig, PanelApiConfig},
    utils::get_csv_file_path,
};
use chrono::Utc;
use log::warn;
use shared::{
    apply_flags, check_input_connections, check_input_credentials, concat_string, create_bitset,
    error::TuliproxError,
    foundation::Filter,
    model::{
        ConfigInputAliasDto, ConfigInputDto, ConfigInputOptionsDto, EpgConfigDto, EpgSourceTypeDto,
        FlussonicHlsCatchup, InputFetchMethod, InputType, MediaServerCatalogConfigDto, MediaServerInputConfigDto,
        MediaServerLibrarySelector, ProviderAccountIdentity,
    },
    utils::{
        get_credentials_from_url, is_non_blank_optional_string, parse_provider_scheme_url_parts,
        sanitize_sensitive_info, Internable, BATCH_SCHEME_PREFIX, PROVIDER_SCHEME_PREFIX,
    },
    write_if_some,
};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    path::PathBuf,
    sync::{Arc, LazyLock},
};
use tuliprox_media_server::{
    emby::{client::EmbyClientSettings, EmbyCatalogClient},
    jellyfin::JellyfinCatalogClient,
    AnyMediaServerCatalogClient, MediaServerError, MediaServerErrorKind, MediaServerHttpClient,
};
use url::Url;

create_bitset!(
    u32,
    ConfigInputFlags,
    SkipLive,
    SkipVod,
    SkipSeries,
    XtreamLiveStreamUsePrefix,
    XtreamLiveStreamWithoutExtension,
    DisableHlsStreaming,
    UserAgentStreamIndex,
    FlussonicHlsAudioTracks,
    ResolveTmdb,
    ResolveBackground,
    ResolveSeries,
    ResolveVod,
    ProbeSeries,
    ProbeVod,
    ProbeLive
);

#[derive(Debug, Clone)]
pub struct ConfigInputOptions {
    pub flags: ConfigInputFlagsSet,
    pub update_quality: ConfigInputUpdateQuality,
    pub flussonic_hls_catchup: FlussonicHlsCatchup,
    pub flussonic_hls_catchup_max_duration_secs: u32,
    pub resolve_delay: u16,
    pub probe_delay: u16,
    pub probe_live_interval_hours: u32,
    pub resolve_filter: Option<Filter>,
    pub probe_filter: Option<Filter>,
    /// Container extension published for movies and series episodes when neither the provider nor the
    /// stream URL states one. `None` means the built-in default applies. Applied at delivery, never
    /// persisted into a playlist item.
    pub default_container_extension: Option<String>,
}

macros::from_impl!(ConfigInputOptions);
impl ConfigInputOptions {
    #[inline]
    pub fn has_flag(&self, flag: ConfigInputFlags) -> bool { self.flags.contains(flag) }

    #[inline]
    pub fn has_any_flags(&self, flags: ConfigInputFlagsSet) -> bool { self.flags.contains_any(&flags) }

    #[inline]
    pub fn has_all_flags(&self, flags: ConfigInputFlagsSet) -> bool { self.flags.contains_all(&flags) }

    #[inline]
    pub fn defaults() -> &'static Self { &DEFAULT_CONFIG_INPUT_OPTIONS }
}
impl From<&ConfigInputOptionsDto> for ConfigInputOptions {
    fn from(dto: &ConfigInputOptionsDto) -> Self {
        let mut flags = ConfigInputFlagsSet::new();
        apply_flags!(
            dto, flags, ConfigInputFlags;
            (skip_live, SkipLive),
            (skip_vod, SkipVod),
            (skip_series, SkipSeries),
            (xtream_live_stream_use_prefix, XtreamLiveStreamUsePrefix),
            (xtream_live_stream_without_extension, XtreamLiveStreamWithoutExtension),
            (disable_hls_streaming, DisableHlsStreaming),
            (user_agent_stream_index, UserAgentStreamIndex),
            (flussonic_hls_audio_tracks, FlussonicHlsAudioTracks),
            (resolve_tmdb, ResolveTmdb),
            (resolve_background, ResolveBackground),
            (resolve_series, ResolveSeries),
            (resolve_vod, ResolveVod),
            (probe_series, ProbeSeries),
            (probe_vod, ProbeVod),
            (probe_live, ProbeLive),
        );

        Self {
            flags,
            update_quality: ConfigInputUpdateQuality::from(&dto.update_quality),
            flussonic_hls_catchup: dto.flussonic_hls_catchup,
            flussonic_hls_catchup_max_duration_secs: dto.flussonic_hls_catchup_max_duration_secs,
            resolve_delay: dto.resolve_delay,
            probe_delay: dto.probe_delay,
            probe_live_interval_hours: dto.probe_live_interval_hours,
            resolve_filter: dto.t_resolve_filter.clone(),
            probe_filter: dto.t_probe_filter.clone(),
            default_container_extension: dto.default_container_extension.clone(),
        }
    }
}

static DEFAULT_CONFIG_INPUT_OPTIONS: LazyLock<ConfigInputOptions> =
    LazyLock::new(|| ConfigInputOptions::from(&ConfigInputOptionsDto::default()));

#[derive(Debug, Clone)]
pub struct MediaServerInputConfig {
    pub libraries: Vec<MediaServerLibrarySelector>,
    pub catalog: MediaServerCatalogConfigDto,
    pub token: Option<String>,
    pub api_key: Option<String>,
    pub user_id: Option<String>,
}

impl ConfigInput {
    /// Configured `options.default_container_extension`, when the input publishes one.
    ///
    /// The value is applied while a playlist document is built and never stored, so it stays the
    /// single place where a missing VOD/series container is filled from configuration.
    #[inline]
    pub fn default_container_extension(&self) -> Option<&str> {
        self.options.as_ref()?.default_container_extension.as_deref()
    }

    /// Re-resolves declared XMLTV `auto` sources using the current account and alias data.
    pub fn refresh_auto_epg_sources(&mut self) -> Result<(), TuliproxError> {
        let Some(epg) = self.epg.as_ref() else {
            return Ok(());
        };
        let Some(sources) = epg.configured_sources.as_ref() else {
            return Ok(());
        };
        if !sources
            .iter()
            .any(|source| source.source_type == EpgSourceTypeDto::Xmltv && source.url.eq_ignore_ascii_case("auto"))
        {
            return Ok(());
        }
        let mut input = ConfigInputDto {
            name: Arc::clone(&self.name),
            input_type: self.input_type,
            url: self.url.clone(),
            username: self.username.clone(),
            password: self.password.clone(),
            aliases: self.aliases.as_ref().map(|aliases| {
                aliases
                    .iter()
                    .map(|alias| ConfigInputAliasDto {
                        id: alias.id,
                        name: Arc::clone(&alias.name),
                        url: alias.url.clone(),
                        username: alias.username.clone(),
                        password: alias.password.clone(),
                        priority: alias.priority,
                        max_connections: alias.max_connections,
                        exp_date: alias.exp_date,
                        enabled: alias.enabled,
                    })
                    .collect()
            }),
            epg: Some(EpgConfigDto { sources: Some(sources.clone()), ..Default::default() }),
            ..Default::default()
        };
        input.prepare_epg(true)?;
        if let (Some(epg), Some(prepared)) = (self.epg.as_mut(), input.epg) {
            epg.sources = prepared.t_sources.iter().map(crate::model::EpgSource::from).collect();
        }
        Ok(())
    }

    /// The `media_server` block of this input, or a discovery error naming `provider`.
    fn media_server_config(&self, provider: &'static str) -> Result<&MediaServerInputConfig, MediaServerError> {
        self.media_server.as_ref().ok_or_else(|| {
            MediaServerError::new(MediaServerErrorKind::MediaServerDiscoveryFailed)
                .provider(provider)
                .detail("media-server input is missing media_server configuration")
        })
    }

    /// The subset of this input an Emby/Jellyfin catalog client actually needs: server credentials from
    /// the `media_server` block, login credentials from the input's own `username`/`password`.
    pub fn emby_client_settings(&self, media_server: &MediaServerInputConfig) -> EmbyClientSettings {
        EmbyClientSettings {
            token: media_server.token.clone(),
            api_key: media_server.api_key.clone(),
            user_id: media_server.user_id.clone(),
            username: self.username.clone(),
            password: self.password.clone(),
            include_media_sources: media_server.catalog.include_media_sources,
            libraries: media_server.libraries.clone(),
        }
    }

    /// Builds the catalog client for whichever media-server kind this input is.
    pub fn media_server_catalog_client(
        &self,
        http: MediaServerHttpClient,
    ) -> Result<AnyMediaServerCatalogClient, MediaServerError> {
        match self.input_type {
            InputType::Emby => {
                let settings = self.emby_client_settings(self.media_server_config("emby")?);
                Ok(AnyMediaServerCatalogClient::Emby(EmbyCatalogClient::new(
                    self.name.clone(),
                    self.url.as_str(),
                    &settings,
                    http,
                )?))
            }
            InputType::Jellyfin => {
                let settings = self.emby_client_settings(self.media_server_config("jellyfin")?);
                Ok(AnyMediaServerCatalogClient::Jellyfin(JellyfinCatalogClient::new(
                    self.name.clone(),
                    self.url.as_str(),
                    &settings,
                    http,
                )?))
            }
            _ => Err(MediaServerError::new(MediaServerErrorKind::MediaServerDiscoveryFailed)
                .detail("input is not a media-server input")),
        }
    }
}

impl From<&MediaServerInputConfigDto> for MediaServerInputConfig {
    fn from(dto: &MediaServerInputConfigDto) -> Self {
        let mut normalized = dto.clone();
        normalized.normalize();
        Self {
            libraries: normalized.libraries,
            catalog: normalized.catalog,
            token: normalized.token,
            api_key: normalized.api_key,
            user_id: normalized.user_id,
        }
    }
}

impl MediaServerInputConfig {
    pub fn has_any_emby_jellyfin_auth(&self) -> bool {
        is_non_blank_optional_string(&self.token) || is_non_blank_optional_string(&self.api_key)
    }
}

pub struct InputUserInfo {
    pub base_url: String,
    pub username: String,
    pub password: String,
}

impl InputUserInfo {
    pub fn new(input_type: InputType, username: Option<&str>, password: Option<&str>, input_url: &str) -> Option<Self> {
        if input_type == InputType::Xtream {
            if let (Some(username), Some(password)) = (username, password) {
                return Some(Self {
                    base_url: input_url.to_string(),
                    username: username.to_owned(),
                    password: password.to_owned(),
                });
            }
        } else if let Ok(url) = Url::parse(input_url) {
            let base_url = url.origin().ascii_serialization();
            let (username, password) = get_credentials_from_url(&url);
            if username.is_some() || password.is_some() {
                if let (Some(username), Some(password)) = (username.as_ref(), password.as_ref()) {
                    return Some(Self { base_url, username: username.to_owned(), password: password.to_owned() });
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct ConfigInputAlias {
    pub id: u16,
    pub name: Arc<str>,
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub priority: i16,
    pub max_connections: u16,
    pub exp_date: Option<i64>,
    pub enabled: bool,
}

macros::from_impl!(ConfigInputAlias);
impl ConfigInputAlias {
    pub fn account_identity(&self) -> ProviderAccountIdentity {
        ProviderAccountIdentity::new(&self.url, self.username.as_deref(), self.password.as_deref())
    }
}

impl From<&ConfigInputAliasDto> for ConfigInputAlias {
    fn from(dto: &ConfigInputAliasDto) -> Self {
        Self {
            id: dto.id,
            name: dto.name.clone(),
            url: dto.url.clone(),
            username: dto.username.clone(),
            password: dto.password.clone(),
            priority: dto.priority,
            max_connections: dto.max_connections,
            exp_date: dto.exp_date,
            enabled: dto.enabled,
        }
    }
}

#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // Input enablement, account binding and batch origin are independent.
pub struct ConfigInput {
    pub id: u16,
    pub name: Arc<str>,
    pub input_type: InputType,
    pub headers: HashMap<String, String>,
    pub url: String,
    pub epg: Option<EpgConfig>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub persist: Option<String>,
    pub enabled: bool,
    pub account_disabled: bool,
    pub sequential_group: Option<u32>,
    pub options: Option<ConfigInputOptions>,
    pub media_server: Option<MediaServerInputConfig>,
    pub aliases: Option<Vec<ConfigInputAlias>>,
    pub mirror_urls: Arc<[String]>,
    pub primary_account_only: bool,
    pub mirror_account_names: Vec<Arc<str>>,
    pub dynamic_account_names: Vec<Arc<str>>,
    pub priority: i16,
    pub max_connections: u16,
    pub method: InputFetchMethod,
    pub exp_date: Option<i64>,
    pub t_batch_url: Option<String>,
    /// A configured batch without a CSV, after conversion to its download type.
    pub inline_batch: bool,
    pub panel_api: Option<PanelApiConfig>,
    pub cache_duration_seconds: u64,
    pub provider_configs: Option<Vec<Arc<ConfigProvider>>>,
    pub playback_provider: Option<String>,
    pub managed_channels: Vec<shared::model::PluginRef>,
}

impl ConfigInput {
    #[must_use]
    pub fn playlist_update_input_type(&self) -> InputType {
        match (self.input_type, self.inline_batch || self.t_batch_url.is_some()) {
            (InputType::Xtream, true) => InputType::XtreamBatch,
            (kind, _) => kind,
        }
    }

    fn resolve_provider_config(
        url: &str,
        provider_configs: &[Arc<ConfigProvider>],
    ) -> Result<Arc<ConfigProvider>, TuliproxError> {
        let (host, _path) = parse_provider_scheme_url_parts(url).map_err(|err| {
            TuliproxError::ConfigInput(format!(
                "Malformed provider URL {}: {}",
                sanitize_sensitive_info(url),
                sanitize_sensitive_info(&err.to_string())
            ))
        })?;

        provider_configs.iter().find(|p| p.name.as_ref() == host).cloned().ok_or_else(|| {
            TuliproxError::ConfigInput(format!(
                "Failed to resolve provider config for {}",
                sanitize_sensitive_info(url)
            ))
        })
    }

    fn prepare_aliases(
        &mut self,
        provider_configs: &[Arc<ConfigProvider>],
        used_provider_configs: &mut Vec<Arc<ConfigProvider>>,
    ) -> Result<(), TuliproxError> {
        if let Some(aliases) = &mut self.aliases {
            for alias in aliases {
                if is_input_expired(alias.exp_date) {
                    warn!(
                        "Account {} expired for provider: {}",
                        alias.username.as_ref().map_or("?", |s| s.as_str()),
                        alias.name
                    );
                    alias.enabled = false;
                }

                if alias.url.starts_with(PROVIDER_SCHEME_PREFIX) {
                    let provider_cfg = Self::resolve_provider_config(&alias.url, provider_configs)?;
                    if !used_provider_configs.iter().any(|p| p.name == provider_cfg.name) {
                        used_provider_configs.push(provider_cfg);
                    }
                }
            }
        }

        Ok(())
    }

    fn apply_expiration(&mut self) {
        if is_input_expired(self.exp_date) {
            warn!("Account {} expired for provider: {}", self.username.as_ref().map_or("?", |s| s.as_str()), self.name);
            // Expiry stays derived from `exp_date`, so a fetched renewal unblocks without reload.
            if !self.aliases.iter().flatten().any(|alias| alias.enabled && !is_input_expired(alias.exp_date)) {
                self.enabled = false;
            }
        }
    }

    #[inline]
    pub fn get_download_input_type(&self) -> InputType { self.input_type }

    #[inline]
    pub fn has_flag(&self, flag: ConfigInputFlags) -> bool { self.has_flag_or(flag, false) }

    #[inline]
    /// Returns `default` when `self.options` is `None`; unlike `has_flag`, which returns
    /// `false` for missing options. For `ConfigInput::default()` without `prepare()`, use
    /// this `_or` variant when an explicit fallback is required.
    pub fn has_flag_or(&self, flag: ConfigInputFlags, default: bool) -> bool {
        self.options.as_ref().map_or(default, |o| o.has_flag(flag))
    }

    #[inline]
    pub fn has_any_flags(&self, flags: ConfigInputFlagsSet) -> bool { self.has_any_flags_or(flags, false) }

    #[inline]
    /// Returns `default` when `self.options` is `None`; unlike `has_any_flags`, which returns
    /// `false` for missing options. For `ConfigInput::default()` without `prepare()`, use
    /// this `_or` variant when an explicit fallback is required.
    pub fn has_any_flags_or(&self, flags: ConfigInputFlagsSet, default: bool) -> bool {
        self.options.as_ref().map_or(default, |o| o.has_any_flags(flags))
    }

    #[inline]
    pub fn has_all_flags(&self, flags: ConfigInputFlagsSet) -> bool { self.has_all_flags_or(flags, false) }

    #[inline]
    /// Returns `default` when `self.options` is `None`; unlike `has_all_flags`, which returns
    /// `false` for missing options. For `ConfigInput::default()` without `prepare()`,
    /// prefer this `_or` variant when an explicit fallback is required.
    pub fn has_all_flags_or(&self, flags: ConfigInputFlagsSet, default: bool) -> bool {
        self.options.as_ref().map_or(default, |o| o.has_all_flags(flags))
    }

    fn validate_media_server_commons(&self, trimmed_url: &str) -> Result<(), TuliproxError> {
        if trimmed_url.starts_with(BATCH_SCHEME_PREFIX) || trimmed_url.starts_with(PROVIDER_SCHEME_PREFIX) {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support batch:// or provider:// URLs (input: {})",
                self.name
            )));
        }
        if self.aliases.as_ref().is_some_and(|aliases| !aliases.is_empty()) {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support aliases (input: {})",
                self.name
            )));
        }
        if self.epg.is_some() {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support EPG configuration (input: {})",
                self.name
            )));
        }
        if self.panel_api.is_some() {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support panel_api configuration (input: {})",
                self.name
            )));
        }
        // Keep in sync with shared ConfigInputDto::prepare_media_server_input
        if self.provider_configs.as_ref().is_some_and(|providers| !providers.is_empty()) {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support provider failover definitions (input: {})",
                self.name
            )));
        }
        Ok(())
    }

    fn validate_media_server_specific(
        &self,
        trimmed_url: &str,
        media_server: &MediaServerInputConfig,
    ) -> Result<(), TuliproxError> {
        if trimmed_url.is_empty() {
            return Err(TuliproxError::ConfigInput(format!(
                "url is mandatory for input type {} (input: {})",
                self.input_type, self.name
            )));
        }
        let has_login = self.username.as_ref().is_some_and(|u| !u.trim().is_empty())
            && self.password.as_ref().is_some_and(|p| !p.trim().is_empty());
        if !media_server.has_any_emby_jellyfin_auth() && !has_login {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input type {} requires media_server token/api_key or username/password bootstrap credentials (input: {})",
                self.input_type, self.name
            )));
        }
        Ok(())
    }

    fn prepare_media_server_input(&self) -> Result<(), TuliproxError> {
        if !self.input_type.is_media_server() {
            return Ok(());
        }

        let trimmed_url = self.url.trim();
        self.validate_media_server_commons(trimmed_url)?;
        let Some(media_server) = self.media_server.as_ref() else {
            return Err(TuliproxError::ConfigInput(format!(
                "media_server configuration is mandatory for input type {} (input: {})",
                self.input_type, self.name
            )));
        };
        if media_server.libraries.is_empty() {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input requires at least one selected library (input: {})",
                self.name
            )));
        }
        if media_server.libraries.iter().any(MediaServerLibrarySelector::is_empty) {
            return Err(TuliproxError::ConfigInput(format!(
                "media_server library selectors must not be empty (input: {})",
                self.name
            )));
        }
        if media_server.catalog.page_size == 0 {
            return Err(TuliproxError::ConfigInput(format!(
                "media server catalog page_size must be greater than zero (input: {})",
                self.name
            )));
        }
        self.validate_media_server_specific(trimmed_url, media_server)?;

        Ok(())
    }

    /// No main URL or credentials, only aliases: the first enabled alias becomes the main account.
    fn is_inline_batch(&self) -> bool {
        self.url.trim().is_empty()
            && self.username.as_deref().is_none_or(|value| value.trim().is_empty())
            && self.password.as_deref().is_none_or(|value| value.trim().is_empty())
            && self.aliases.as_ref().is_some_and(|aliases| !aliases.is_empty())
    }

    pub fn prepare(&mut self, provider_configs: &[Arc<ConfigProvider>]) -> Result<Option<PathBuf>, TuliproxError> {
        // Defensive fallback: From<&ConfigInputDto> for ConfigInput sets options, but ConfigInput can
        // still be built via Default::default(), batch/internal/test paths, so prepare() normalizes
        // missing options with ConfigInputOptions::defaults().
        if self.options.is_none() {
            self.options = Some(ConfigInputOptions::defaults().clone());
        }

        // For batch definitions, validate root URL/credentials before alias promotion in prepare_batch().
        // An inline batch (no main URL, aliases only) has no root account to validate.
        if self.enabled && self.input_type.is_batch() && !self.is_inline_batch() {
            check_input_credentials!(self, self.input_type, false, false);
            check_input_connections!(self, self.input_type, false);
        }

        let mut used_provider_configs: Vec<Arc<ConfigProvider>> = vec![];
        let batch_file_path = self.prepare_batch();
        self.name = self.name.trim().intern();

        if self.enabled {
            self.prepare_media_server_input()?;
        }

        if self.url.starts_with(PROVIDER_SCHEME_PREFIX) {
            let provider_cfg = Self::resolve_provider_config(&self.url, provider_configs)?;
            used_provider_configs.push(provider_cfg);
        }

        if let Some(name) = self.playback_provider.as_deref() {
            let provider_cfg = provider_configs.iter().find(|p| p.name.as_ref() == name).cloned().ok_or_else(|| {
                TuliproxError::ConfigInput(format!("playback_provider '{name}' is not defined (input: {})", self.name))
            })?;
            if !used_provider_configs.iter().any(|p| p.name == provider_cfg.name) {
                used_provider_configs.push(provider_cfg);
            }
        }

        if self.enabled {
            check_input_credentials!(self, self.input_type, false, false);
            check_input_connections!(self, self.input_type, false);
            self.apply_expiration();
            self.prepare_aliases(provider_configs, &mut used_provider_configs)?;

            if !used_provider_configs.is_empty() {
                self.provider_configs = Some(used_provider_configs);
            }

            if let Some(panel_api) = &mut self.panel_api {
                panel_api.prepare()?;
            }
        }
        Ok(batch_file_path)
    }

    pub fn get_user_info(&self) -> Option<InputUserInfo> {
        InputUserInfo::new(self.input_type, self.username.as_deref(), self.password.as_deref(), &self.url)
    }

    pub fn get_matched_config_by_url<'a>(
        &'a self,
        url: &str,
    ) -> Option<(&'a str, Option<&'a String>, Option<&'a String>)> {
        if url.starts_with(&self.url) {
            return Some((&self.url, self.username.as_ref(), self.password.as_ref()));
        }

        if let Some(aliases) = &self.aliases {
            for alias in aliases {
                if url.starts_with(&alias.url) {
                    return Some((&alias.url, alias.username.as_ref(), alias.password.as_ref()));
                }
            }
        }
        None
    }

    fn prepare_batch(&mut self) -> Option<PathBuf> {
        if self.input_type.is_batch() {
            // Only a `batch://` CSV owns its accounts; an inline batch keeps them in the source file.
            self.t_batch_url = self.url.starts_with(BATCH_SCHEME_PREFIX).then(|| self.url.clone());
            self.inline_batch = self.t_batch_url.is_none();
            let file_path = self.t_batch_url.as_deref().and_then(|url| get_csv_file_path(url).ok());
            if self.enabled {
                if let Some(aliases) = self.aliases.as_mut() {
                    if !aliases.is_empty() {
                        for alias in aliases.iter_mut() {
                            if is_input_expired(alias.exp_date) {
                                alias.enabled = false;
                                warn!(
                                    "Alias-Account {} expired for provider: {}",
                                    alias.username.as_ref().map_or("?", |s| s.as_str()),
                                    alias.name
                                );
                            }
                        }

                        if let Some(index) = aliases.iter().position(|alias| alias.enabled) {
                            let mut first = aliases.remove(index);
                            self.id = first.id;
                            self.username = first.username.take();
                            self.password = first.password.take();
                            self.url = first.url.trim().to_string();
                            self.max_connections = first.max_connections;
                            self.priority = first.priority;
                            self.enabled = first.enabled;
                            self.exp_date = first.exp_date;
                            if self.name.is_empty() {
                                self.name.clone_from(&first.name);
                            }
                        } else {
                            self.enabled = false;
                        }
                    }
                }
            }

            self.input_type = InputType::Xtream;
            file_path
        } else {
            None
        }
    }

    /// Only accounts without an explicit endpoint binding can use the input's mirrors.
    pub fn account_mirror_urls(&self, name: &str) -> &[String] {
        if (name == self.name.as_ref() && !self.primary_account_only)
            || self.mirror_account_names.iter().any(|account| account.as_ref() == name)
        {
            &self.mirror_urls
        } else {
            &[]
        }
    }

    pub fn transport_mirrors_for_account(&self, name: &str, request_url: &Url) -> Option<Arc<ConfigProvider>> {
        let profile =
            ConfigProvider::for_transport_mirrors(Arc::clone(&self.name), &self.url, self.account_mirror_urls(name))?;
        profile.mirror_request_url(request_url, 0)?;
        Some(profile)
    }

    pub fn as_input(&self, alias: &ConfigInputAlias) -> ConfigInput {
        ConfigInput {
            id: alias.id,
            name: alias.name.clone(),
            input_type: self.input_type,
            headers: self.headers.clone(),
            url: alias.url.clone(),
            epg: self.epg.clone(),
            username: alias.username.clone(),
            password: alias.password.clone(),
            persist: self.persist.clone(),
            playback_provider: self.playback_provider.clone(),
            enabled: self.enabled,
            account_disabled: !alias.enabled,
            sequential_group: self.sequential_group,
            options: self.options.clone(),
            media_server: self.media_server.clone(),
            aliases: None,
            mirror_urls: if self.mirror_account_names.contains(&alias.name) {
                Arc::clone(&self.mirror_urls)
            } else {
                Arc::default()
            },
            primary_account_only: false,
            mirror_account_names: Vec::new(),
            dynamic_account_names: Vec::new(),
            priority: alias.priority,
            max_connections: alias.max_connections,
            method: self.method,
            exp_date: None,
            t_batch_url: None,
            inline_batch: false,
            panel_api: self.panel_api.clone(),
            cache_duration_seconds: self.cache_duration_seconds,
            provider_configs: self.provider_configs.clone(),
            managed_channels: Vec::new(),
        }
    }

    pub fn account_identity(&self) -> ProviderAccountIdentity {
        ProviderAccountIdentity::new(&self.url, self.username.as_deref(), self.password.as_deref())
    }

    /// Account used for playlist downloads: the root, or the first usable alias
    /// when the root is excluded or expired.
    pub fn playlist_account(&self) -> Option<Cow<'_, ConfigInput>> { self.playlist_accounts().next() }

    /// Accounts usable for playlist downloads, in the order they are tried: the root unless it is excluded or
    /// expired, then every enabled alias that has not expired.
    pub fn playlist_accounts(&self) -> impl Iterator<Item = Cow<'_, ConfigInput>> {
        let root = (!self.account_disabled && !is_input_expired(self.exp_date)).then_some(Cow::Borrowed(self));
        let aliases = self
            .aliases
            .iter()
            .flatten()
            .filter(|alias| alias.enabled && !is_input_expired(alias.exp_date))
            .map(|alias| Cow::Owned(self.as_input(alias)));
        root.into_iter().chain(aliases)
    }

    /// The alias with the given name, enabled or not.
    pub fn alias_by_name(&self, name: &str) -> Option<&ConfigInputAlias> {
        self.aliases.iter().flatten().find(|alias| alias.name.as_ref() == name)
    }

    pub fn has_enabled_aliases(&self) -> bool {
        self.aliases.as_ref().is_some_and(|aliases| aliases.iter().any(|a| a.enabled))
    }

    pub fn get_enabled_aliases(&self) -> Option<Vec<&ConfigInputAlias>> {
        self.aliases.as_ref().and_then(|aliases| {
            let result: Vec<_> = aliases.iter().filter(|alias| alias.enabled).collect();
            if result.is_empty() {
                None
            } else {
                Some(result)
            }
        })
    }

    pub fn resolve_url<'a>(&self, url: &'a str) -> Result<Cow<'a, str>, TuliproxError> {
        if !url.starts_with(PROVIDER_SCHEME_PREFIX) {
            return Ok(Cow::Borrowed(url));
        }

        let (host, _path) = parse_provider_scheme_url_parts(url)?;

        let provider_config = self
            .provider_configs
            .as_ref()
            .and_then(|configs| configs.iter().find(|p| p.name.as_ref() == host))
            .cloned();

        if let Some(provider) = provider_config {
            let (_, resolved) = resolve_provider_scheme_url_with_provider(url, Some(provider))?;
            Ok(resolved)
        } else {
            Err(TuliproxError::ConfigInput(format!(
                "Provider config for '{}' not found in input '{}'",
                host, self.name
            )))
        }
    }

    pub fn resolve(&self) -> Result<Cow<'_, str>, TuliproxError> { self.resolve_url(&self.url) }

    pub fn get_resolve_provider(&self, url: &str) -> Option<Arc<ConfigProvider>> {
        if !url.starts_with(PROVIDER_SCHEME_PREFIX) {
            return None;
        }
        if let Some(provider) = self.provider_configs.as_ref() {
            if let Ok((host, _path)) = parse_provider_scheme_url_parts(url) {
                return provider.iter().find(|pc| pc.name.as_ref() == host).cloned();
            }
        }
        None
    }
}

macros::from_impl!(ConfigInput);
impl From<&ConfigInputDto> for ConfigInput {
    fn from(dto: &ConfigInputDto) -> Self {
        let options =
            dto.options.as_ref().map_or_else(|| ConfigInputOptions::defaults().clone(), ConfigInputOptions::from);

        Self {
            id: dto.id,
            name: dto.name.clone(),
            input_type: dto.input_type,
            headers: dto.headers.clone(),
            url: dto.url.clone(),
            epg: dto.epg.as_ref().map(EpgConfig::from),
            username: dto.username.clone(),
            password: dto.password.clone(),
            persist: dto.persist.clone(),
            enabled: dto.enabled,
            account_disabled: dto.account_disabled,
            sequential_group: dto.sequential_group,
            options: Some(options),
            media_server: dto.media_server.as_ref().map(MediaServerInputConfig::from),
            aliases: (dto.aliases.is_some() || !dto.accounts.is_empty())
                .then(|| dto.additional_accounts().map(|account| ConfigInputAlias::from(&account)).collect()),
            mirror_urls: Arc::from(dto.mirror_urls()),
            primary_account_only: dto.primary_account_only,
            mirror_account_names: dto
                .additional_accounts()
                .skip(dto.aliases.as_ref().map_or(0, Vec::len))
                .zip(&dto.accounts)
                .filter_map(|(projected, account)| account.url.is_none().then_some(projected.name))
                .collect(),
            dynamic_account_names: dto
                .additional_accounts()
                .skip(dto.aliases.as_ref().map_or(0, Vec::len))
                .zip(&dto.accounts)
                .filter_map(|(projected, account)| account.max_connections.is_none().then_some(projected.name))
                .collect(),
            priority: dto.priority,
            max_connections: dto.max_connections,
            method: dto.method,
            exp_date: dto.exp_date,
            t_batch_url: None,
            inline_batch: false,
            panel_api: dto.panel_api.as_ref().map(PanelApiConfig::from),
            cache_duration_seconds: dto.cache_duration_seconds,
            provider_configs: None,
            playback_provider: dto.playback_provider.clone(),
            managed_channels: dto.managed_channels.clone(),
        }
    }
}

impl fmt::Display for ConfigInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConfigInput: {{")?;
        write!(f, "  id: {}", self.id)?;
        write!(f, ", name: {}", self.name)?;
        write!(f, ", input_type: {:?}", self.input_type)?;
        write!(f, ", url: {}", self.url)?;
        write!(f, ", enabled: {}", self.enabled)?;
        write!(f, ", priority: {}", self.priority)?;
        write!(f, ", max_connections: {}", self.max_connections)?;
        write!(f, ", method: {:?}", self.method)?;

        // headers, epg etc. unchanged

        write_if_some!(f, self,
            ", username: " => username,
            ", password: " => password,
            ", persist: " => persist
        );
        write!(f, " }}")?;

        Ok(())
    }
}

pub fn is_input_expired(exp_date: Option<i64>) -> bool {
    let now = Utc::now().timestamp();
    u64::try_from(now).map_or_else(|_| exp_date.is_some(), |now| is_input_expired_at(exp_date, now))
}

pub fn is_input_expired_at(exp_date: Option<i64>, now: u64) -> bool {
    exp_date.is_some_and(|timestamp| u64::try_from(timestamp).map_or(true, |timestamp| timestamp <= now))
}

/// Resolves a custom "provider://" URL using a pre-provided provider configuration.
/// If the URL does not use the custom scheme, it returns the original URL.
pub fn resolve_provider_scheme_url_with_provider(
    stream_url: &str,
    provider_config: Option<Arc<ConfigProvider>>,
) -> Result<(Option<Arc<ConfigProvider>>, Cow<'_, str>), TuliproxError> {
    resolve_provider_scheme_url_with_provider_index(stream_url, provider_config, 0)
}

pub fn resolve_provider_scheme_url_with_provider_index(
    stream_url: &str,
    provider_config: Option<Arc<ConfigProvider>>,
    provider_url_index: usize,
) -> Result<(Option<Arc<ConfigProvider>>, Cow<'_, str>), TuliproxError> {
    if !stream_url.starts_with(PROVIDER_SCHEME_PREFIX) {
        return Ok((None, Cow::Borrowed(stream_url)));
    }

    let (_host, path_and_query) = parse_provider_scheme_url_parts(stream_url)?;

    let provider = provider_config.ok_or_else(|| {
        TuliproxError::ConfigInput(format!(
            "Provider config missing for resolution of: '{}'",
            sanitize_sensitive_info(stream_url)
        ))
    })?;

    let final_url = assemble_provider_url_at_index(&provider, path_and_query, provider_url_index)?;
    Ok((Some(provider), Cow::Owned(final_url)))
}

fn assemble_provider_url_at_index(
    provider: &ConfigProvider,
    path_and_query: &str,
    provider_url_index: usize,
) -> Result<String, TuliproxError> {
    let base = provider
        .urls
        .get(provider_url_index)
        .or_else(|| provider.urls.first())
        .ok_or_else(|| TuliproxError::ConfigInput(format!("Provider '{}' has no URLs available", provider.name)))?;

    // Add http:// scheme if no scheme is present
    let base_with_scheme = if base.contains("://") { base.to_string() } else { concat_string!("http://", base) };

    let mut final_url = base_with_scheme.trim_end_matches('/').to_string();
    if !path_and_query.is_empty() {
        final_url.push_str(path_and_query);
    }
    Ok(final_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ConfigProvider;
    use shared::model::{
        ConfigInputUpdateQualityDto, ConfigProviderDto, MediaServerInputConfigDto, MediaServerLibrarySelector,
        ProviderUrlSelectionPolicy, XtreamCluster,
    };
    use std::{borrow::Cow, sync::Arc};

    fn media_server_config_with_library() -> MediaServerInputConfig {
        MediaServerInputConfig::from(&MediaServerInputConfigDto {
            libraries: vec![MediaServerLibrarySelector::Name("Movies".to_string())],
            ..MediaServerInputConfigDto::default()
        })
    }

    fn media_server_input(
        input_type: InputType,
        url: &str,
        media_server: Option<MediaServerInputConfig>,
    ) -> ConfigInput {
        ConfigInput {
            name: "ms".into(),
            input_type,
            url: url.to_string(),
            media_server,
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn media_server_catalog_client_builds_each_kind() {
        let http = || MediaServerHttpClient::new(reqwest::Client::new());
        let with = |token: Option<&str>, api_key: Option<&str>| {
            Some(MediaServerInputConfig {
                token: token.map(str::to_string),
                api_key: api_key.map(str::to_string),
                ..media_server_config_with_library()
            })
        };

        let emby = media_server_input(InputType::Emby, "http://emby.example.invalid:8096", with(Some("t"), None));
        assert!(matches!(emby.media_server_catalog_client(http()), Ok(AnyMediaServerCatalogClient::Emby(_))));

        let jellyfin =
            media_server_input(InputType::Jellyfin, "http://jf.example.invalid:8096", with(None, Some("key")));
        assert!(matches!(jellyfin.media_server_catalog_client(http()), Ok(AnyMediaServerCatalogClient::Jellyfin(_))));
    }

    #[test]
    fn media_server_catalog_client_rejects_non_media_server_input() {
        let input = media_server_input(InputType::Xtream, "http://example.invalid/list.m3u", None);

        let err = input
            .media_server_catalog_client(MediaServerHttpClient::new(reqwest::Client::new()))
            .err()
            .expect("Xtream input must be rejected");

        assert_eq!(err.kind, MediaServerErrorKind::MediaServerDiscoveryFailed);
        assert!(err.to_string().contains("input is not a media-server input"), "{err}");
    }

    #[test]
    fn media_server_catalog_client_requires_media_server_block() {
        for (input_type, provider) in [(InputType::Emby, "emby"), (InputType::Jellyfin, "jellyfin")] {
            let input = media_server_input(input_type, "http://ms.example.invalid", None);

            let err = input
                .media_server_catalog_client(MediaServerHttpClient::new(reqwest::Client::new()))
                .err()
                .expect("missing media_server block must be rejected");

            assert_eq!(err.kind, MediaServerErrorKind::MediaServerDiscoveryFailed);
            assert_eq!(err.provider, Some(provider));
            assert!(err.to_string().contains("media-server input is missing media_server configuration"), "{err}");
        }
    }

    #[test]
    fn emby_client_settings_copies_login_credentials_and_media_source_flag() {
        let media_server = MediaServerInputConfig {
            token: Some("token".to_string()),
            api_key: Some("api-key".to_string()),
            user_id: Some("user-id".to_string()),
            ..media_server_config_with_library()
        };
        let mut input = media_server_input(InputType::Emby, "http://emby.example.invalid", Some(media_server.clone()));
        input.username = Some("login".to_string());
        input.password = Some("secret".to_string());

        let settings = input.emby_client_settings(&media_server);

        assert_eq!(settings.token.as_deref(), Some("token"));
        assert_eq!(settings.api_key.as_deref(), Some("api-key"));
        assert_eq!(settings.user_id.as_deref(), Some("user-id"));
        assert_eq!(settings.username.as_deref(), Some("login"));
        assert_eq!(settings.password.as_deref(), Some("secret"));
        assert_eq!(settings.libraries, media_server.libraries);
        assert!(settings.include_media_sources);

        let mut no_sources = media_server;
        no_sources.catalog.include_media_sources = false;
        assert!(!input.emby_client_settings(&no_sources).include_media_sources);
    }

    #[test]
    fn input_options_conversion_sets_disable_hls_streaming_flag() {
        let dto = ConfigInputOptionsDto {
            disable_hls_streaming: true,
            update_quality: ConfigInputUpdateQualityDto { live: 95, vod: 90, series: 85 },
            ..ConfigInputOptionsDto::default()
        };

        let options = ConfigInputOptions::from(&dto);

        assert!(options.has_flag(ConfigInputFlags::DisableHlsStreaming));
        assert_eq!(options.update_quality.threshold(XtreamCluster::Live), 95);
        assert_eq!(options.update_quality.threshold(XtreamCluster::Video), 90);
        assert_eq!(options.update_quality.threshold(XtreamCluster::Series), 85);
    }

    fn quality_options_dto() -> ConfigInputOptionsDto {
        ConfigInputOptionsDto {
            update_quality: ConfigInputUpdateQualityDto { live: 95, vod: 90, series: 85 },
            ..ConfigInputOptionsDto::default()
        }
    }

    fn assert_update_quality_is_preserved(input: &ConfigInput) {
        let options = input.options.as_ref().expect("runtime input options");
        assert_eq!(options.update_quality.threshold(XtreamCluster::Live), 95);
        assert_eq!(options.update_quality.threshold(XtreamCluster::Video), 90);
        assert_eq!(options.update_quality.threshold(XtreamCluster::Series), 85);
    }

    #[test]
    fn alias_conversion_inherits_update_quality() {
        let dto = ConfigInputDto {
            input_type: InputType::Xtream,
            options: Some(quality_options_dto()),
            aliases: Some(vec![ConfigInputAliasDto {
                name: "alias".into(),
                url: "https://alias.example.invalid".to_string(),
                ..ConfigInputAliasDto::default()
            }]),
            ..ConfigInputDto::default()
        };
        let input = ConfigInput::from(&dto);
        let alias = input.aliases.as_ref().and_then(|aliases| aliases.first()).expect("runtime alias");

        let alias_input = input.as_input(alias);

        assert_update_quality_is_preserved(&alias_input);
    }

    #[test]
    fn batch_conversion_preserves_update_quality_when_promoting_alias() {
        let mut input = ConfigInput::from(&ConfigInputDto {
            input_type: InputType::XtreamBatch,
            url: "batch:///tmp/aliases.csv".to_string(),
            enabled: true,
            options: Some(quality_options_dto()),
            aliases: Some(vec![ConfigInputAliasDto {
                name: "alias".into(),
                url: "https://alias.example.invalid".to_string(),
                username: Some("user".to_string()),
                password: Some("password".to_string()),
                enabled: true,
                ..ConfigInputAliasDto::default()
            }]),
            ..ConfigInputDto::default()
        });

        let _ = input.prepare_batch();

        assert_eq!(input.input_type, InputType::Xtream);
        assert_update_quality_is_preserved(&input);
    }

    #[test]
    fn input_options_conversion_sets_user_agent_stream_index_flag() {
        let dto = ConfigInputOptionsDto { user_agent_stream_index: true, ..ConfigInputOptionsDto::default() };

        let options = ConfigInputOptions::from(&dto);

        assert!(options.has_flag(ConfigInputFlags::UserAgentStreamIndex));
    }

    #[test]
    fn input_options_conversion_sets_flussonic_hls_audio_tracks_flag() {
        let dto = ConfigInputOptionsDto { flussonic_hls_audio_tracks: true, ..ConfigInputOptionsDto::default() };

        assert!(ConfigInputOptions::from(&dto).has_flag(ConfigInputFlags::FlussonicHlsAudioTracks));
        assert!(!ConfigInputOptions::defaults().has_flag(ConfigInputFlags::FlussonicHlsAudioTracks));
    }

    #[test]
    fn media_server_runtime_mapping_preserves_safe_defaults() {
        let dto = ConfigInputDto {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            url: "https://media.example.invalid".to_string(),
            media_server: Some(MediaServerInputConfigDto {
                token: Some(" token ".to_string()),
                api_key: Some(" api-key ".to_string()),
                user_id: Some(" user ".to_string()),
                ..MediaServerInputConfigDto {
                    libraries: vec![MediaServerLibrarySelector::Name(" Movies ".to_string())],
                    ..MediaServerInputConfigDto::default()
                }
            }),
            ..ConfigInputDto::default()
        };

        let input = ConfigInput::from(&dto);
        let media_server = input.media_server.expect("media_server config should map to runtime");

        assert_eq!(media_server.libraries, vec![MediaServerLibrarySelector::Name("Movies".to_string())]);
        assert_eq!(media_server.catalog.page_size, 100);
        assert_eq!(media_server.token.as_deref(), Some("token"));
        assert_eq!(media_server.api_key.as_deref(), Some("api-key"));
        assert_eq!(media_server.user_id.as_deref(), Some("user"));
    }

    #[test]
    fn prepare_rejects_emby_media_server_without_input_url() {
        let mut input = ConfigInput {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            media_server: Some(MediaServerInputConfig {
                token: Some("token".to_string()),
                ..media_server_config_with_library()
            }),
            enabled: true,
            ..Default::default()
        };

        let err = input.prepare(&[]).expect_err("emby media_server input should require a direct server URL");
        assert!(err.to_string().contains("url is mandatory for input type emby"));
    }

    #[test]
    fn prepare_rejects_blank_media_server_credentials() {
        let mut emby = ConfigInput {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            url: "https://media.example.invalid".to_string(),
            media_server: Some(MediaServerInputConfig {
                token: Some("   ".to_string()),
                api_key: Some(String::new()),
                ..media_server_config_with_library()
            }),
            enabled: true,
            ..Default::default()
        };
        let err = emby.prepare(&[]).expect_err("blank token/api_key should be rejected");
        assert!(err.to_string().contains("requires media_server token/api_key"));
    }

    #[test]
    fn prepare_rejects_blank_media_server_library_selector() {
        let mut input = ConfigInput {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            url: "https://media.example.invalid".to_string(),
            media_server: Some(MediaServerInputConfig {
                token: Some("token".to_string()),
                libraries: vec![MediaServerLibrarySelector::Name("   ".to_string())],
                ..media_server_config_with_library()
            }),
            enabled: true,
            ..Default::default()
        };

        let err = input.prepare(&[]).expect_err("blank library selector should be rejected");
        assert!(err.to_string().contains("media_server library selectors must not be empty"));
    }

    #[test]
    fn prepare_accepts_media_server_max_connections_as_stream_limit() {
        let mut input = ConfigInput {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            url: "https://media.example.invalid".to_string(),
            media_server: Some(MediaServerInputConfig {
                token: Some("token".to_string()),
                ..media_server_config_with_library()
            }),
            max_connections: 1,
            enabled: true,
            ..Default::default()
        };

        input.prepare(&[]).expect("media_server inputs reuse max_connections stream-limit semantics");
    }

    #[test]
    fn prepare_rejects_media_server_provider_url() {
        let mut input = ConfigInput {
            name: "emby_media_server".into(),
            input_type: InputType::Emby,
            url: " provider://media-server ".to_string(),
            media_server: Some(MediaServerInputConfig {
                token: Some("token".to_string()),
                ..media_server_config_with_library()
            }),
            enabled: true,
            ..Default::default()
        };

        let err = input.prepare(&[]).expect_err("media_server provider URLs should be rejected");
        assert!(err.to_string().contains("does not support batch:// or provider://"));
    }

    #[test]
    fn test_resolve_url_normal() {
        let input = ConfigInput { url: "http://example.com/stream".to_string(), ..Default::default() };
        let resolved = input.resolve_url("http://example.com/stream").unwrap();
        assert_eq!(resolved, "http://example.com/stream");
        assert!(matches!(resolved, Cow::Borrowed(_)));
    }

    #[test]
    fn test_resolve_url_provider() {
        let provider = ConfigProvider::from(&ConfigProviderDto {
            name: "myprovider".into(),
            urls: vec!["http://provider.com".into()],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::ResumeLastWorking,
            dns: None,
        });
        let input = ConfigInput {
            name: "test_input".into(),
            provider_configs: Some(vec![Arc::new(provider)]),
            ..Default::default()
        };

        let resolved = input.resolve_url("provider://myprovider/stream").unwrap();
        assert_eq!(resolved, "http://provider.com/stream");
        assert!(matches!(resolved, Cow::Owned(_)));
    }

    #[test]
    fn test_resolve_url_provider_stream_path_requires_provider_name() {
        let provider = ConfigProvider::from(&ConfigProviderDto {
            name: "myprovider".into(),
            urls: vec!["http://provider.com".into()],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::ResumeLastWorking,
            dns: None,
        });
        let input = ConfigInput {
            name: "test_input".into(),
            provider_configs: Some(vec![Arc::new(provider)]),
            ..Default::default()
        };

        let err = input.resolve_url("provider://live/user/pass/813294.ts").unwrap_err();

        assert!(err.to_string().contains("Provider config for 'live' not found"));
    }

    #[test]
    fn test_resolve_provider_scheme_url_starts_from_first_url_for_new_resolution() {
        let provider = Arc::new(ConfigProvider::from(&ConfigProviderDto {
            name: "myprovider".into(),
            urls: vec!["http://provider-a.example".into(), "http://provider-b.example".into()],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::ResumeLastWorking,
            dns: None,
        }));
        let _ = provider.rotate_to_next_url_with_cycle_check(0);
        assert_eq!(provider.get_current_index(), 1);

        let (_provider, resolved) =
            resolve_provider_scheme_url_with_provider("provider://myprovider/stream", Some(Arc::clone(&provider)))
                .expect("provider url should resolve");

        assert_eq!(resolved, "http://provider-a.example/stream");
    }

    #[test]
    fn test_resolve_url_provider_missing() {
        let input = ConfigInput { name: "test_input".into(), provider_configs: Some(vec![]), ..Default::default() };

        let err = input.resolve_url("provider://myprovider/stream").unwrap_err();
        assert!(err.to_string().contains("Provider config for 'myprovider' not found"));
    }

    #[test]
    fn test_resolve_default() {
        let input = ConfigInput { url: "http://example.com/stream".to_string(), ..Default::default() };
        let resolved = input.resolve().unwrap();
        assert_eq!(resolved, "http://example.com/stream");
    }

    #[test]
    fn test_prepare_fails_on_malformed_provider_url_in_main_input() {
        let mut input = ConfigInput {
            name: "test_input".into(),
            input_type: InputType::Xtream,
            url: "provider:///bad".to_string(),
            enabled: false,
            ..Default::default()
        };

        let err = input.prepare(&[]).unwrap_err();
        assert!(err.to_string().contains("Malformed provider URL"));
    }

    #[test]
    fn test_prepare_binds_playback_provider_for_non_provider_url_input() {
        let provider = Arc::new(ConfigProvider::from(&ConfigProviderDto {
            name: "cdn".into(),
            urls: vec!["http://cdn.example.com".into()],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::ResumeLastWorking,
            dns: None,
        }));
        let mut input = ConfigInput {
            name: "test_input".into(),
            input_type: InputType::Xtream,
            url: "http://playlist.example.com".to_string(),
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            enabled: true,
            playback_provider: Some("cdn".to_string()),
            ..Default::default()
        };

        input.prepare(&[Arc::clone(&provider)]).unwrap();

        let resolved = input.resolve_url("provider://cdn/ChannelA/mono.m3u8").unwrap();
        assert_eq!(resolved, "http://cdn.example.com/ChannelA/mono.m3u8");
        assert!(input.get_resolve_provider("provider://cdn/x").is_some());
    }

    #[test]
    fn test_prepare_fails_on_unknown_playback_provider() {
        let mut input = ConfigInput {
            name: "test_input".into(),
            input_type: InputType::Xtream,
            url: "http://playlist.example.com".to_string(),
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            enabled: true,
            playback_provider: Some("cdn".to_string()),
            ..Default::default()
        };

        let err = input.prepare(&[]).unwrap_err();
        assert!(err.to_string().contains("playback_provider 'cdn' is not defined"));
    }

    #[test]
    fn test_prepare_fails_on_malformed_provider_url_in_alias() {
        let mut input = ConfigInput {
            name: "test_input".into(),
            input_type: InputType::Xtream,
            url: "http://example.com".to_string(),
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            enabled: true,
            aliases: Some(vec![ConfigInputAlias {
                id: 1,
                name: "alias".into(),
                url: "provider:///bad".to_string(),
                username: None,
                password: None,
                priority: 0,
                max_connections: 0,
                exp_date: None,
                enabled: true,
            }]),
            ..Default::default()
        };

        let err = input.prepare(&[]).unwrap_err();
        assert!(err.to_string().contains("Malformed provider URL"));
    }

    #[test]
    fn playlist_account_falls_back_to_first_usable_alias() {
        let alias = |id, name: &str, enabled| ConfigInputAlias {
            id,
            name: name.into(),
            url: format!("http://{name}.example.com/playlist.m3u"),
            username: None,
            password: None,
            priority: 0,
            max_connections: 0,
            exp_date: None,
            enabled,
        };
        let mut input = ConfigInput {
            name: "root".into(),
            input_type: InputType::Xtream,
            url: "http://example.com".to_string(),
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            enabled: true,
            aliases: Some(vec![alias(1, "disabled", false), alias(2, "usable", true)]),
            ..Default::default()
        };
        assert!(matches!(input.playlist_account(), Some(Cow::Borrowed(_))));
        input.exp_date = Some(1);
        assert_eq!(input.playlist_account().map(|account| account.name.to_string()).as_deref(), Some("usable"));
        input.exp_date = None;
        input.account_disabled = true;
        input.aliases = Some(vec![alias(1, "disabled", false)]);
        assert!(input.playlist_account().is_none());
    }

    #[test]
    fn playlist_accounts_list_the_root_then_every_usable_alias_in_order() {
        let alias = |id, name: &str, enabled, exp_date| ConfigInputAlias {
            id,
            name: name.into(),
            url: format!("http://{name}.example.com"),
            username: None,
            password: None,
            priority: 0,
            max_connections: 0,
            exp_date,
            enabled,
        };
        let mut input = ConfigInput {
            name: "root".into(),
            input_type: InputType::Xtream,
            url: "http://example.com".to_string(),
            enabled: true,
            aliases: Some(vec![
                alias(1, "first", true, None),
                alias(2, "disabled", false, None),
                alias(3, "expired", true, Some(1)),
                alias(4, "second", true, None),
            ]),
            ..Default::default()
        };
        let names =
            |input: &ConfigInput| input.playlist_accounts().map(|account| account.name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&input), ["root", "first", "second"]);
        input.account_disabled = true;
        assert_eq!(names(&input), ["first", "second"]);
        input.account_disabled = false;
        input.exp_date = Some(1);
        assert_eq!(names(&input), ["first", "second"]);
    }

    #[test]
    fn expired_root_with_aliases_is_not_persistently_disabled() -> Result<(), TuliproxError> {
        let mut input = ConfigInput {
            name: "root".into(),
            input_type: InputType::Xtream,
            url: "http://example.com".to_string(),
            username: Some("user".to_string()),
            password: Some("pass".to_string()),
            enabled: true,
            exp_date: Some(1),
            aliases: Some(vec![ConfigInputAlias {
                id: 1,
                name: "alias".into(),
                url: "http://alias.example.com/playlist.m3u".to_string(),
                username: None,
                password: None,
                priority: 0,
                max_connections: 0,
                exp_date: None,
                enabled: true,
            }]),
            ..Default::default()
        };

        input.prepare(&[])?;
        assert!(input.enabled);
        assert!(!input.account_disabled);
        Ok(())
    }

    #[test]
    fn expired_root_requires_a_usable_alias() {
        for (enabled, exp_date, usable) in
            [(true, Some(1), false), (false, None, false), (true, None, true), (true, Some(i64::MAX), true)]
        {
            let mut input = ConfigInput {
                enabled: true,
                exp_date: Some(1),
                url: "http://example.com".to_string(),
                username: Some("user".to_string()),
                password: Some("pass".to_string()),
                aliases: Some(vec![ConfigInputAlias {
                    id: 1,
                    name: Arc::from("alias"),
                    url: "http://alias.example".to_string(),
                    username: None,
                    password: None,
                    priority: 0,
                    max_connections: 0,
                    exp_date,
                    enabled,
                }]),
                ..ConfigInput::default()
            };
            input.apply_expiration();
            assert_eq!(input.enabled, usable);
            assert!(!input.account_disabled);
        }
    }

    #[test]
    fn test_get_download_input_type_returns_input_type() {
        let input = ConfigInput { input_type: InputType::Xtream, ..Default::default() };
        assert_eq!(input.get_download_input_type(), InputType::Xtream);
    }

    #[test]
    fn test_prepare_inline_xtream_batch_promotes_first_alias() {
        let mut input = ConfigInput {
            name: "xtream_batch_missing_root_url".into(),
            input_type: InputType::XtreamBatch,
            url: String::new(),
            enabled: true,
            aliases: Some(vec![ConfigInputAlias {
                id: 1,
                name: "alias".into(),
                url: "http://alias.example".to_string(),
                username: Some("alias_user".to_string()),
                password: Some("alias_pass".to_string()),
                priority: 0,
                max_connections: 0,
                exp_date: None,
                enabled: true,
            }]),
            ..Default::default()
        };

        // No main URL or credentials: an inline batch whose first enabled alias becomes the main account.
        let batch_file = input.prepare(&[]).expect("an inline batch prepares from its aliases");
        assert!(batch_file.is_none());
        assert!(input.t_batch_url.is_none(), "inline batch accounts live in the source file, not in a CSV");
        assert_eq!(input.playlist_update_input_type(), InputType::XtreamBatch);
        assert_eq!(input.url, "http://alias.example");
        assert_eq!(input.username.as_deref(), Some("alias_user"));
        assert_eq!(input.password.as_deref(), Some("alias_pass"));
    }

    #[test]
    fn test_prepare_xtream_batch_requires_root_credentials_for_non_batch_url() {
        let mut input = ConfigInput {
            name: "xtream_batch_missing_root_creds".into(),
            input_type: InputType::XtreamBatch,
            url: "http://root.example".to_string(),
            enabled: true,
            aliases: Some(vec![ConfigInputAlias {
                id: 1,
                name: "alias".into(),
                url: "http://alias.example".to_string(),
                username: Some("alias_user".to_string()),
                password: Some("alias_pass".to_string()),
                priority: 0,
                max_connections: 0,
                exp_date: None,
                enabled: true,
            }]),
            ..Default::default()
        };

        let err = input.prepare(&[]).expect_err("prepare must require root credentials for non-batch xtream-batch URL");
        assert!(err.to_string().contains("xtream-batch without batch:// URL"), "Error: {err}");
        assert!(err.to_string().contains("xtream_batch_missing_root_creds"), "Error: {err}");
    }

    #[test]
    fn test_prepare_xtream_batch_rejects_root_credentials_for_batch_url() {
        let mut input = ConfigInput {
            name: "xtream_batch_root_creds_not_allowed".into(),
            input_type: InputType::XtreamBatch,
            url: "batch:///tmp/aliases.csv".to_string(),
            username: Some("root_user".to_string()),
            password: Some("root_pass".to_string()),
            enabled: true,
            ..Default::default()
        };

        let err = input.prepare(&[]).expect_err("prepare must reject root credentials for batch:// xtream-batch URL");
        assert!(err.to_string().contains("with batch:// URL should not define username or password"), "Error: {err}");
        assert!(err.to_string().contains("xtream_batch_root_creds_not_allowed"), "Error: {err}");
    }
}
