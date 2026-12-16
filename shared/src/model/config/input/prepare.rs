use super::{ConfigInputAliasDto, ConfigInputDto, InputType};
use crate::{
    check_input_connections, check_input_credentials,
    error::TuliproxError,
    model::{PatternTemplate, Prepare},
    utils::{
        get_credentials_from_url_str, get_trimmed_string, parse_duration_seconds, parse_provider_scheme_url_parts,
        sanitize_sensitive_info, trim_last_slash, Internable, BATCH_SCHEME_PREFIX, PROVIDER_SCHEME_PREFIX,
    },
};
use std::{collections::HashSet, sync::Arc};

impl ConfigInputDto {
    /// Main URL and credentials left empty while aliases define the accounts: an inline batch. Like a `batch://`
    /// input, its first enabled alias becomes the main account at runtime.
    pub fn is_inline_batch(&self) -> bool {
        self.url.trim().is_empty()
            && self.username.as_deref().is_none_or(|value| value.trim().is_empty())
            && self.password.as_deref().is_none_or(|value| value.trim().is_empty())
            && (self.aliases.as_ref().is_some_and(|aliases| !aliases.is_empty())
                || (!self.accounts.is_empty()
                    && self.accounts.iter().all(|account| account.url.is_some() && account.name.is_some())))
    }

    fn prepare_account_lists(&mut self) -> Result<(), TuliproxError> {
        if self.mirror_urls().is_empty() && self.accounts.is_empty() && !self.primary_account_only {
            return Ok(());
        }
        let invalid = |message: &str| TuliproxError::ConfigInput(format!("{message} (input: {})", self.name));
        if !self.input_type.is_xtream() {
            return Err(invalid("URL aliases and accounts require an Xtream input"));
        }
        if self.aliases.as_ref().is_some_and(|aliases| !aliases.is_empty())
            || (self.input_type.is_batch() && (!self.is_inline_batch() || !self.mirror_urls().is_empty()))
        {
            return Err(invalid("URL aliases and accounts cannot be mixed with legacy aliases or a CSV batch"));
        }
        if self.url.is_empty() && !self.is_inline_batch() {
            return Err(invalid("a primary URL is mandatory"));
        }
        let base_url = |value: &str| {
            let url = url::Url::parse(value).ok()?;
            (matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none())
            .then(|| url.as_str().trim_end_matches('/').to_owned())
        };
        if let Some(super::AliasEndpointsDto::Mirrors(mirrors)) = &mut self.alias_endpoints {
            let mut urls = HashSet::new();
            if !mirrors.is_empty() {
                urls.insert(
                    base_url(&self.url).ok_or_else(|| invalid("URL aliases require an HTTP(S) primary base URL"))?,
                );
            }
            for mirror in mirrors {
                let normalized = base_url(mirror.trim()).ok_or_else(|| invalid("invalid HTTP(S) alias base URL"))?;
                if !urls.insert(normalized.clone()) {
                    return Err(invalid("duplicate alias base URL"));
                }
                *mirror = normalized;
            }
        }
        let mut shared_logins = HashSet::new();
        if let Some(username) = self.username.as_deref() {
            shared_logins.insert(username.trim().to_owned());
        }
        for account in &mut self.accounts {
            if account.username.trim().is_empty() || account.password.trim().is_empty() {
                return Err(invalid("each account requires both username and password"));
            }
            if let Some(url) = &mut account.url {
                *url = url.trim().to_owned();
                if url.is_empty() {
                    return Err(invalid("an account URL binding must not be empty"));
                }
            }
            if account.name.as_ref().is_some_and(|name| name.trim().is_empty()) {
                return Err(invalid("an explicit account name must not be empty"));
            }
            if account.url.is_none() && !shared_logins.insert(account.username.trim().to_owned()) {
                return Err(invalid("duplicate login among accounts sharing the input URLs"));
            }
        }
        Ok(())
    }

    pub(super) fn normalize_input_type_from_batch_url(&mut self) {
        let is_batch_url = self.url.trim().starts_with(BATCH_SCHEME_PREFIX) || self.is_inline_batch();
        self.input_type = match self.input_type {
            InputType::Xtream | InputType::XtreamBatch => {
                if is_batch_url {
                    InputType::XtreamBatch
                } else {
                    InputType::Xtream
                }
            }
            InputType::Emby => InputType::Emby,
            InputType::Jellyfin => InputType::Jellyfin,
        };
    }

    pub(super) fn prepare_media_server_input(&mut self) -> Result<(), TuliproxError> {
        if !self.input_type.is_media_server() {
            return Ok(());
        }

        let trimmed_url = self.url.trim();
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
        if self.provider.as_ref().is_some_and(|provider| !provider.is_empty()) {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input does not support provider failover definitions (input: {})",
                self.name
            )));
        }
        let Some(media_server) = self.media_server.as_mut() else {
            return Err(TuliproxError::ConfigInput(format!(
                "media_server configuration is mandatory for input type {} (input: {})",
                self.input_type, self.name
            )));
        };
        media_server.prepare(&self.name)?;
        if media_server.libraries.is_empty() {
            return Err(TuliproxError::ConfigInput(format!(
                "media-server input requires at least one selected library (input: {})",
                self.name
            )));
        }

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

    pub fn prepare(
        &mut self,
        index: u16,
        _include_computed: bool,
        provider_names: &HashSet<String>,
        templates: Option<&[PatternTemplate]>,
    ) -> Result<u16, TuliproxError> {
        crate::model::validate_managed_channel_refs(&self.managed_channels).map_err(TuliproxError::ConfigInput)?;
        self.name = self.name.trim().intern();
        if self.name.is_empty() {
            return Err(TuliproxError::ConfigInput("name for input is mandatory".to_string()));
        }

        if self.sequential_group == Some(0) {
            return Err(TuliproxError::ConfigInput(format!(
                "sequential_group must be greater than zero (input: {})",
                self.name
            )));
        }
        if let Some(duration_str) = &self.cache_duration {
            self.cache_duration_seconds = self.parse_duration(duration_str)?;
        } else {
            self.cache_duration_seconds = 0;
        }

        self.url = self.url.trim().to_string();
        self.normalize_input_type_from_batch_url();
        self.prepare_account_lists()?;
        if let Some(options) = self.options.as_ref() {
            if options.disable_hls_streaming && !self.input_type.is_xtream() {
                return Err(TuliproxError::ConfigInput(format!(
                    "`disable_hls_streaming` is supported only for Xtream inputs (input: {})",
                    self.name
                )));
            }
        }
        if let Some(media_server) = self.media_server.as_mut() {
            media_server.normalize();
        }
        if self.enabled {
            self.prepare_media_server_input()?;
        }
        if self.url.starts_with(PROVIDER_SCHEME_PREFIX) && self.input_type.is_batch() {
            return Err(TuliproxError::ConfigInput(format!(
                "input type {} does not support provider:// URLs for batch definitions; use batch:// URL (input: {})",
                self.input_type, self.name
            )));
        }

        // An inline batch has no main account of its own; its aliases are validated one by one.
        if !self.is_inline_batch() {
            check_input_credentials!(self, self.input_type, true, false);
        }
        check_input_connections!(self, self.input_type, false);
        self.persist = get_trimmed_string(self.persist.as_deref());
        check_provider_scheme_url!(self.url, provider_names);
        self.playback_provider = get_trimmed_string(self.playback_provider.as_deref());
        if let Some(name) = self.playback_provider.as_deref() {
            if !provider_names.contains(name) {
                return Err(TuliproxError::ConfigInput(format!(
                    "playback_provider '{name}' is not defined (input: {})",
                    self.name
                )));
            }
        }

        let mut current_index = index + 1;
        self.id = current_index;
        if let Some(aliases) = self.aliases.as_mut() {
            let input_type = &self.input_type;
            for alias in aliases {
                current_index = alias.prepare(current_index, input_type)?;
                check_provider_scheme_url!(alias.url.as_str(), provider_names);
            }
        }

        if !self.accounts.is_empty() {
            for mut account in self.additional_accounts().skip(self.aliases.as_ref().map_or(0, Vec::len)) {
                current_index = account.prepare(current_index, &self.input_type)?;
                check_provider_scheme_url!(account.url.as_str(), provider_names);
            }
        }

        if let Some(panel_api) = self.panel_api.as_mut() {
            panel_api.prepare(&self.name)?;
        }

        // Validate provider:// URLs in EPG sources
        if let Some(epg) = self.epg.as_ref() {
            if let Some(sources) = epg.sources.as_ref() {
                for epg_source in sources {
                    let url = epg_source.url.trim();
                    check_provider_scheme_url!(url, provider_names);
                }
            }
        }

        // Prepare filter options
        if let Some(options) = self.options.as_mut() {
            options.prepare(templates)?;
        }

        Ok(current_index)
    }

    pub(super) fn parse_duration(&self, duration_str: &str) -> Result<u64, TuliproxError> {
        match parse_duration_seconds(duration_str, false) {
            Some(seconds) => Ok(seconds),
            None => Err(TuliproxError::ConfigInput(format!(
                "Invalid cache_duration format in '{}': {}",
                self.name, duration_str
            ))),
        }
    }

    // Neue ausgelagerte Methode für die URL-Generierung
    pub(super) fn generate_auto_epg_url(&self) -> Result<String, String> {
        let get_creds = || {
            if self.username.is_some() && self.password.is_some() {
                return (self.username.clone(), self.password.clone(), Some(self.url.clone()));
            }

            let (u, p, r) = self
                .additional_accounts()
                .find(|account| account.enabled)
                .map_or((None, None, None), |account| (account.username, account.password, Some(account.url)));

            if u.is_some() && p.is_some() && r.is_some() {
                return (u, p, r);
            }

            let (u, p) = get_credentials_from_url_str(&self.url);
            if u.is_some() && p.is_some() {
                return (u, p, Some(self.url.clone()));
            }

            self.aliases.as_ref().and_then(|aliases| aliases.iter().find(|a| a.enabled)).map_or(
                (None, None, None),
                |alias| {
                    let (u, p) = get_credentials_from_url_str(alias.url.as_str());
                    (u, p, Some(alias.url.clone()))
                },
            )
        };

        let (username, password, base_url) = get_creds();

        if username.is_none() || password.is_none() || base_url.is_none() {
            Err(format!("auto_epg is enabled for input {}, but no credentials could be extracted", self.name))
        } else if let Some(base) = base_url {
            let clean_base = base.split('?').next().unwrap_or(&base);

            let provider_epg_url = format!(
                "{}/xmltv.php?username={}&password={}",
                trim_last_slash(clean_base),
                username.unwrap_or_default(),
                password.unwrap_or_default()
            );
            Ok(provider_epg_url)
        } else {
            Err(format!(
                "auto_epg is enabled for input {}, but url could not be parsed {}",
                self.name,
                sanitize_sensitive_info(&self.url)
            ))
        }
    }

    pub fn prepare_epg(&mut self, include_computed: bool) -> Result<(), TuliproxError> {
        if let Some(mut epg) = self.epg.take() {
            epg.prepare(|| self.generate_auto_epg_url(), include_computed)?;
            epg.t_sources = {
                let mut seen_sources = HashSet::new();
                epg.t_sources.drain(..).filter(|src| seen_sources.insert(src.source_identity())).collect()
            };
            self.epg = Some(epg);
        }
        Ok(())
    }

    pub fn prepare_batch(
        &mut self,
        batch_aliases: Vec<ConfigInputAliasDto>,
        index: u16,
    ) -> Result<Option<u16>, TuliproxError> {
        let idx = apply_batch_aliases!(self, batch_aliases, Some(index));
        Ok(idx)
    }

    pub fn prepare_type(&mut self) -> Result<(), TuliproxError> {
        self.url = self.url.trim().to_string();
        self.normalize_input_type_from_batch_url();
        if self.url.starts_with(PROVIDER_SCHEME_PREFIX) && self.input_type.is_batch() {
            return Err(TuliproxError::ConfigInput(format!(
                "input type {} does not support provider:// URLs for batch definitions; use batch:// URL",
                self.input_type
            )));
        }
        Ok(())
    }

    pub fn upsert_alias(&mut self, mut alias: ConfigInputAliasDto) -> Result<(), TuliproxError> {
        check_input_credentials!(alias, self.input_type, true, true);
        check_input_connections!(alias, self.input_type, true);
        let aliases = self.aliases.get_or_insert_with(Vec::new);
        if let Some(existing) = aliases.iter_mut().find(|a| a.id == alias.id) {
            *existing = alias;
        } else {
            aliases.push(alias);
        }
        Ok(())
    }

    pub fn update_account_expiration_date(
        &mut self,
        account_name: &str,
        exp_date: i64,
        disable: bool,
    ) -> Result<bool, TuliproxError> {
        if self.name.as_ref() == account_name {
            let changed = self.exp_date != Some(exp_date) || disable && !self.account_disabled;
            self.exp_date = Some(exp_date);
            self.account_disabled |= disable;
            return Ok(changed);
        }
        let (expiration, enabled) = if let Some(alias) = self
            .aliases
            .as_mut()
            .and_then(|aliases| aliases.iter_mut().find(|alias| alias.name.as_ref() == account_name))
        {
            (&mut alias.exp_date, &mut alias.enabled)
        } else {
            return Err(TuliproxError::ConfigInput(format!("No input or alias found for account '{account_name}'")));
        };
        let changed = *expiration != Some(exp_date) || disable && *enabled;
        *expiration = Some(exp_date);
        if disable {
            *enabled = false;
        }
        Ok(changed)
    }
}
