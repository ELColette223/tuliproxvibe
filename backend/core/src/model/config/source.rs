use crate::model::{macros, ConfigInput, ConfigTarget, ProcessTargets};
use indexmap::IndexMap;
use parking_lot::RwLock;
use shared::{
    error::TuliproxError,
    model::{
        provider_saturation::build_group_lookup, ConfigProviderDto, ConfigSourceDto, DnsPrefer, DnsScheme, MixerDto,
        OnConnectErrorPolicy, OnResolveErrorPolicy, PatternTemplate, PlaylistUpdateInputDto, PlaylistUpdateScopeDto,
        PlaylistUpdateSourceDto, PlaylistUpdateTargetDto, ProviderUrlSelectionPolicy, SourcesConfigDto,
    },
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    net::IpAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::SystemTime,
};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderDnsConfig {
    pub enabled: bool,
    pub refresh_secs: u64,
    pub prefer: DnsPrefer,
    pub max_addrs: Option<usize>,
    pub schemes: Vec<DnsScheme>,
    pub keep_vhost: bool,
    pub overrides: HashMap<String, Vec<IpAddr>>,
    pub on_resolve_error: OnResolveErrorPolicy,
    pub on_connect_error: OnConnectErrorPolicy,
}

impl ProviderDnsConfig {
    pub fn supports_scheme(&self, scheme: &str) -> bool {
        if !self.enabled {
            return false;
        }
        match scheme.to_ascii_lowercase().as_str() {
            "http" => self.schemes.contains(&DnsScheme::Http),
            "https" => self.schemes.contains(&DnsScheme::Https),
            _ => false,
        }
    }
}

impl From<&shared::model::ProviderDnsDto> for ProviderDnsConfig {
    fn from(dto: &shared::model::ProviderDnsDto) -> Self {
        Self {
            enabled: dto.enabled,
            refresh_secs: dto.refresh_secs,
            prefer: dto.prefer,
            max_addrs: dto.max_addrs,
            schemes: dto
                .schemes
                .as_ref()
                .filter(|list| !list.is_empty())
                .cloned()
                .unwrap_or_else(|| vec![DnsScheme::Http, DnsScheme::Https]),
            keep_vhost: dto.keep_vhost,
            overrides: dto.overrides.clone().unwrap_or_default(),
            on_resolve_error: dto.on_resolve_error,
            on_connect_error: dto.on_connect_error,
        }
    }
}

#[derive(Debug, Default)]
pub struct ProviderDnsCacheEntry {
    pub ips: Vec<IpAddr>,
    pub rr_index: AtomicUsize,
    pub last_ok: Option<SystemTime>,
    pub last_err: Option<String>,
}

impl Clone for ProviderDnsCacheEntry {
    fn clone(&self) -> Self {
        Self {
            ips: self.ips.clone(),
            rr_index: AtomicUsize::new(self.rr_index.load(Ordering::Relaxed)),
            last_ok: self.last_ok,
            last_err: self.last_err.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct ProviderDnsCache {
    by_host: RwLock<HashMap<String, ProviderDnsCacheEntry>>,
}

impl ProviderDnsCache {
    pub fn preview_ip_from(&self, host: &str, ips: &[IpAddr]) -> Option<IpAddr> {
        if ips.is_empty() {
            return None;
        }
        let len = ips.len();
        let guard = self.by_host.read();
        let idx = guard.get(&host.to_ascii_lowercase()).map_or(0, |entry| entry.rr_index.load(Ordering::Relaxed) % len);
        Some(ips[idx])
    }

    pub fn select_ip_from(&self, host: &str, ips: &[IpAddr]) -> Option<IpAddr> {
        if ips.is_empty() {
            return None;
        }
        let len = ips.len();
        let mut guard = self.by_host.write();
        let entry = guard.entry(host.to_ascii_lowercase()).or_default();
        // `% len` guards against a stale index when the override list changed length.
        let idx = entry
            .rr_index
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |i| Some((i + 1) % len))
            .unwrap_or_else(|i| i)
            % len;
        Some(ips[idx])
    }

    pub fn select_cached_ip(&self, host: &str) -> Option<IpAddr> {
        let guard = self.by_host.read();
        let entry = guard.get(&host.to_ascii_lowercase())?;
        if entry.ips.is_empty() {
            return None;
        }
        let len = entry.ips.len();
        let idx = entry
            .rr_index
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |i| Some((i + 1) % len))
            .unwrap_or_else(|i| i)
            % len;
        Some(entry.ips[idx])
    }

    pub fn preview_cached_ip(&self, host: &str) -> Option<IpAddr> {
        let guard = self.by_host.read();
        let entry = guard.get(&host.to_ascii_lowercase())?;
        if entry.ips.is_empty() {
            return None;
        }
        let len = entry.ips.len();
        let idx = entry.rr_index.load(Ordering::Relaxed) % len;
        Some(entry.ips[idx])
    }

    pub fn store_resolved(&self, host: &str, ips: Vec<IpAddr>) {
        let mut guard = self.by_host.write();
        let entry = guard.entry(host.to_ascii_lowercase()).or_default();
        let new_len = ips.len();
        entry.ips = ips;
        if new_len == 0 {
            entry.rr_index.store(0, Ordering::Relaxed);
        } else {
            entry.rr_index.try_update(Ordering::Relaxed, Ordering::Relaxed, |i| Some(i % new_len)).ok();
        }
        entry.last_ok = Some(SystemTime::now());
        entry.last_err = None;
    }

    pub fn clear_resolved(&self, host: &str) {
        let mut guard = self.by_host.write();
        if let Some(entry) = guard.get_mut(&host.to_ascii_lowercase()) {
            entry.ips.clear();
            entry.rr_index.store(0, Ordering::Relaxed);
            entry.last_ok = None;
        }
    }

    pub fn mark_resolve_error(&self, host: &str, err: impl Into<String>) {
        let mut guard = self.by_host.write();
        let entry = guard.entry(host.to_ascii_lowercase()).or_default();
        entry.last_err = Some(err.into());
    }

    pub fn snapshot_resolved(&self) -> HashMap<String, Vec<IpAddr>> {
        let guard = self.by_host.read();
        guard
            .iter()
            .filter_map(|(host, entry)| (!entry.ips.is_empty()).then_some((host.clone(), entry.ips.clone())))
            .collect()
    }

    pub fn ip_count(&self, host: &str) -> usize {
        let guard = self.by_host.read();
        guard.get(&host.to_ascii_lowercase()).map_or(0, |entry| entry.ips.len())
    }
}

#[derive(Debug)]
pub struct ConfigProvider {
    pub name: Arc<str>,
    pub urls: Vec<Arc<str>>,
    pub provider_url_selection_policy: ProviderUrlSelectionPolicy,
    pub current_url_index: AtomicUsize,
    pub dns: Option<ProviderDnsConfig>,
    pub dns_cache: Arc<ProviderDnsCache>,
    /// An input's HTTP(S) mirror bases, not a global provider profile.
    pub transport_mirrors: bool,
}

impl Clone for ConfigProvider {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            urls: self.urls.clone(),
            provider_url_selection_policy: self.provider_url_selection_policy,
            current_url_index: AtomicUsize::new(self.current_url_index.load(Ordering::Relaxed)),
            dns: self.dns.clone(),
            dns_cache: Arc::clone(&self.dns_cache),
            transport_mirrors: self.transport_mirrors,
        }
    }
}

macros::from_impl!(ConfigProvider);
impl From<&ConfigProviderDto> for ConfigProvider {
    fn from(dto: &ConfigProviderDto) -> Self {
        let dns_cfg = dto.dns.as_ref().map(ProviderDnsConfig::from);
        let dns_cache = Arc::new(ProviderDnsCache::default());
        Self {
            name: dto.name.clone(),
            urls: dto.urls.clone(),
            provider_url_selection_policy: dto.provider_url_selection_policy,
            current_url_index: AtomicUsize::new(0),
            dns: dns_cfg,
            dns_cache,
            transport_mirrors: false,
        }
    }
}

impl ConfigProvider {
    pub fn for_transport_mirrors(name: Arc<str>, primary: &str, mirrors: &[String]) -> Option<Arc<Self>> {
        if mirrors.is_empty() {
            return None;
        }
        let urls = std::iter::once(primary).chain(mirrors.iter().map(String::as_str)).map(Arc::from).collect();
        Some(Arc::new(Self {
            name,
            urls,
            provider_url_selection_policy: ProviderUrlSelectionPolicy::RestartFromFirst,
            current_url_index: AtomicUsize::new(0),
            dns: None,
            dns_cache: Arc::default(),
            transport_mirrors: true,
        }))
    }

    /// Match a configured HTTP base on parsed origin and a complete path segment.
    pub fn mirror_request_url(&self, request: &url::Url, to_index: usize) -> Option<url::Url> {
        if !self.transport_mirrors || !matches!(request.scheme(), "http" | "https") {
            return None;
        }
        let suffix = self
            .urls
            .iter()
            .filter_map(|base| {
                let base = url::Url::parse(base).ok()?;
                if request.origin() != base.origin() {
                    return None;
                }
                let path = base.path().trim_end_matches('/');
                let suffix = request.path().strip_prefix(path)?;
                (suffix.is_empty() || suffix.starts_with('/')).then_some((path.len(), suffix))
            })
            .max_by_key(|(path_len, _)| *path_len)?
            .1;
        let mut target = url::Url::parse(self.urls.get(to_index)?).ok()?;
        let path = format!("{}{suffix}", target.path().trim_end_matches('/'));
        target.set_path(&path);
        target.set_query(request.query());
        Some(target)
    }

    /// Gets the current URL from the provider
    pub fn get_current_url(&self) -> Option<&Arc<str>> {
        let len = self.urls.len();
        if len == 0 {
            return None;
        }
        let index = self.current_url_index.load(Ordering::Relaxed) % len;
        self.urls.get(index)
    }

    /// Resets the current URL index to 0
    pub fn reset_index(&self) { self.current_url_index.store(0, Ordering::Relaxed); }

    /// Gets the current URL index
    #[inline]
    pub fn get_current_index(&self) -> usize {
        let len = self.urls.len();
        if len == 0 {
            0
        } else {
            self.current_url_index.load(Ordering::Relaxed) % len
        }
    }

    /// Sets the preferred URL index for future requests.
    pub fn set_current_index(&self, index: usize) {
        let normalized = if self.urls.is_empty() { 0 } else { index % self.urls.len() };
        self.current_url_index.store(normalized, Ordering::Relaxed);
    }

    pub const fn provider_url_selection_policy(&self) -> ProviderUrlSelectionPolicy {
        self.provider_url_selection_policy
    }

    pub fn get_dns_config(&self) -> Option<&ProviderDnsConfig> { self.dns.as_ref() }

    pub fn dns_enabled_for_scheme(&self, scheme: &str) -> bool {
        self.dns.as_ref().is_some_and(|cfg| cfg.supports_scheme(scheme))
    }

    pub fn select_ip_for_host(&self, host: &str) -> Option<IpAddr> {
        let dns = self.dns.as_ref()?;
        let normalized = host.trim().to_ascii_lowercase();
        if let Some(ips) = dns.overrides.get(&normalized) {
            return self.dns_cache.select_ip_from(&normalized, ips);
        }
        self.dns_cache.select_cached_ip(&normalized)
    }

    pub fn preview_ip_for_host(&self, host: &str) -> Option<IpAddr> {
        let dns = self.dns.as_ref()?;
        let normalized = host.trim().to_ascii_lowercase();
        if let Some(ips) = dns.overrides.get(&normalized) {
            return self.dns_cache.preview_ip_from(&normalized, ips);
        }
        self.dns_cache.preview_cached_ip(&normalized)
    }

    pub fn ip_count_for_host(&self, host: &str) -> usize {
        let Some(dns) = self.dns.as_ref() else {
            return 0;
        };
        let normalized = host.trim().to_ascii_lowercase();
        if let Some(ips) = dns.overrides.get(&normalized) {
            return ips.len();
        }
        self.dns_cache.ip_count(&normalized)
    }

    pub fn hostnames_from_urls(&self) -> Vec<String> {
        let mut hostnames = Vec::new();
        let mut seen = HashSet::new();
        for raw in &self.urls {
            let raw = raw.as_ref();
            let candidate = if raw.contains("://") { raw.to_string() } else { format!("http://{raw}") };
            let Ok(parsed) = Url::parse(&candidate) else {
                continue;
            };
            let Some(host) = parsed.host_str() else {
                continue;
            };
            if host.parse::<IpAddr>().is_ok() {
                continue;
            }
            let normalized = host.to_ascii_lowercase();
            if seen.insert(normalized.clone()) {
                hostnames.push(normalized);
            }
        }
        hostnames
    }

    pub fn store_resolved(&self, host: &str, ips: Vec<IpAddr>) { self.dns_cache.store_resolved(host, ips); }

    pub fn clear_resolved(&self, host: &str) { self.dns_cache.clear_resolved(host); }

    pub fn mark_resolve_error(&self, host: &str, err: impl Into<String>) {
        self.dns_cache.mark_resolve_error(host, err);
    }

    pub fn snapshot_resolved(&self) -> HashMap<String, Vec<IpAddr>> { self.dns_cache.snapshot_resolved() }

    pub fn snapshot_resolved_ordered(&self) -> IndexMap<String, Vec<IpAddr>> {
        let mut remaining = self.snapshot_resolved();
        if remaining.is_empty() {
            return IndexMap::new();
        }

        let mut ordered = IndexMap::new();
        for host in self.hostnames_from_urls() {
            if let Some(ips) = remaining.remove(&host) {
                ordered.insert(host, ips);
            }
        }

        let mut extras: Vec<_> = remaining.into_iter().collect();
        extras.sort_by(|left, right| left.0.cmp(&right.0));
        for (host, ips) in extras {
            ordered.insert(host, ips);
        }
        ordered
    }

    /// Rotates to next URL, checking if a full cycle has been completed.
    /// Returns None if we've cycled back to the `start_index`, indicating all URLs were tried.
    ///
    /// Use this method when you need to try all URLs exactly once before failing.
    /// Call `get_current_index()` at the start of a failover session to get the `start_index`.
    pub fn rotate_to_next_url_with_cycle_check(&self, start_index: usize) -> Option<&Arc<str>> {
        let len = self.urls.len();
        if len == 0 {
            return None;
        }

        let previous = self
            .current_url_index
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                let next = (current + 1) % len;
                // If we've cycled back to start, we've tried all URLs.
                (next != start_index).then_some(next)
            })
            .ok()?;
        let next = (previous + 1) % len;
        self.urls.get(next)
    }
}

#[derive(Debug, Clone)]
pub struct ConfigMixer {
    pub name: Arc<str>,
    pub enabled: bool,
    pub live: Vec<shared::model::MixerLiveChannelDto>,
    pub categories: Vec<shared::model::MixerCategoryDto>,
    /// Qualified input wires from the canvas, in configuration order.
    pub input_refs: Vec<shared::model::MixerInputRefDto>,
    /// An empty wire list does not fall back to legacy candidates when explicitly configured.
    pub explicit_input_wiring: bool,
    /// Target destinations from the canvas, independent of the legacy Target binding.
    pub targets: Vec<String>,
}

impl ConfigMixer {
    /// An enabled canvas feed can only reach its configured destinations.
    pub fn feeds_target(&self, target_name: &str) -> bool {
        self.enabled && self.targets.iter().any(|name| name == target_name)
    }

    /// Explicit wire order, falling back to the candidate Inputs of older Mixers.
    pub fn feed_input_names(&self) -> Vec<Arc<str>> {
        if self.input_refs.is_empty() && !self.explicit_input_wiring {
            self.live
                .iter()
                .flat_map(|channel| &channel.candidates)
                .map(|candidate| Arc::clone(&candidate.input))
                .collect()
        } else {
            self.input_refs.iter().map(|reference| Arc::clone(&reference.input_name)).collect()
        }
    }
}

impl From<&MixerDto> for ConfigMixer {
    fn from(dto: &MixerDto) -> Self {
        Self {
            name: Arc::from(dto.name.as_str()),
            enabled: dto.enabled,
            live: dto.live.clone(),
            categories: dto.categories.clone(),
            input_refs: dto.input_refs.clone(),
            explicit_input_wiring: dto.explicit_input_wiring,
            targets: dto.targets.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigSource {
    pub inputs: Vec<Arc<str>>,
    pub targets: Vec<Arc<ConfigTarget>>,
}

impl ConfigSource {
    // Determines whether this source should be processed for the given user targets.
    //
    // Returns `true` if:
    // - `user_targets.enabled` is false (no CLI `-t` filter active) AND source has any targets, OR
    // - `user_targets.enabled` is true AND at least one target in this source matches an ID in `user_targets.targets`
    //
    // Returns `false` otherwise.
    pub fn should_process_for_user_targets(&self, user_targets: &ProcessTargets) -> bool {
        // Process if:
        // - User targets not enabled (no CLI/target filters) AND source has any targets
        // - OR user targets enabled AND source matches at least one user target
        (!user_targets.enabled && !self.targets.is_empty())
            || (user_targets.enabled && self.targets.iter().any(|t| user_targets.targets.contains(&t.id)))
    }
}

impl From<&ConfigSourceDto> for ConfigSource {
    fn from(dto: &ConfigSourceDto) -> Self {
        Self {
            inputs: dto.inputs.clone(),
            targets: dto.targets.iter().map(|c| Arc::new(ConfigTarget::from(c))).collect(),
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct SourcesConfig {
    pub batch_files: Vec<PathBuf>,
    pub templates: Option<Vec<PatternTemplate>>,
    pub provider: Vec<Arc<ConfigProvider>>,
    pub inputs: Vec<Arc<ConfigInput>>,
    pub sources: Vec<ConfigSource>,
    /// Mixer definitions in source order, parallel to `sources`.
    pub mixers: Vec<Vec<ConfigMixer>>,
    /// Explicit Mixer chosen by a target name. Targets are globally unique after source preparation.
    pub target_mixers: HashMap<String, Arc<str>>,
    /// Live mix of each Mixer Target (`targets[].mix`), by Target name.
    pub target_mixes: HashMap<String, shared::model::MixerTargetDto>,
    /// Member name (input or alias) mapped to its main input name. Derived
    /// from `inputs` when the config is loaded; rebuild it after changing `inputs`.
    pub group_lookup: HashMap<Arc<str>, Arc<str>>,
}

macros::try_from_impl!(SourcesConfig);
impl TryFrom<&SourcesConfigDto> for SourcesConfig {
    type Error = TuliproxError;
    fn try_from(dto: &SourcesConfigDto) -> Result<Self, TuliproxError> {
        let mut inputs = Vec::<ConfigInput>::new();
        let mut batch_files = Vec::<PathBuf>::new();
        let mut input_names = HashSet::new();
        let provider: Vec<_> = dto
            .provider
            .as_ref()
            .map(|list| list.iter().map(ConfigProvider::from).map(Arc::new).collect())
            .unwrap_or_default();

        for input_dto in &dto.inputs {
            let mut input = ConfigInput::from(input_dto);
            // Prepare input
            if let Some(path) = input.prepare(&provider)? {
                batch_files.push(path);
            }
            input_names.insert(input.name.clone());
            inputs.push(input);
        }

        check_unique_member_names(&inputs)?;

        let inputs: Vec<Arc<ConfigInput>> = inputs.into_iter().map(Arc::new).collect();
        let group_lookup = build_group_lookup(&inputs);

        let mut sources = Vec::new();
        let mut mixers = Vec::new();
        let mut legacy_bindings = HashMap::new();
        let mut mixes_by_target = HashMap::new();
        for source_dto in &dto.sources {
            // Validate that all input references exist
            for input_name in &source_dto.inputs {
                if !input_names.contains(input_name) {
                    return Err(TuliproxError::ConfigSource(format!("Source references unknown input: {input_name}")));
                }
            }
            for target in &source_dto.targets {
                if let Some(mixer) = target.mixer.as_deref() {
                    legacy_bindings.insert(target.name.clone(), Arc::from(mixer));
                }
                if let Some(mix) = &target.mix {
                    mixes_by_target.insert(target.name.clone(), mix.clone());
                }
            }
            mixers.push(source_dto.mixers.iter().map(ConfigMixer::from).collect());
            sources.push(ConfigSource::from(source_dto));
        }

        Ok(Self {
            batch_files,
            templates: dto.templates.clone(),
            provider,
            inputs,
            sources,
            mixers,
            target_mixers: legacy_bindings,
            target_mixes: mixes_by_target,
            group_lookup,
        })
    }
}

/// Rejects duplicate input and alias names.
///
/// Input names and alias names share one namespace: both name a member in `group_lookup`, and that map
/// decides which input a member belongs to. A duplicate would silently resolve to whichever member was
/// inserted last, so a request would run against another input's playlist, credentials, and limits.
/// Such a configuration is a load error, and it must be reported while the sources are read - a reload
/// that returns an error leaves the running configuration in place.
fn check_unique_member_names(inputs: &[ConfigInput]) -> Result<(), TuliproxError> {
    let mut seen: HashMap<&str, &str> = HashMap::with_capacity(inputs.len());
    for input in inputs {
        if seen.insert(input.name.as_ref(), "input").is_some() {
            return Err(TuliproxError::ConfigSource(format!("input names should be unique: {}", input.name)));
        }
    }
    for input in inputs {
        for alias in input.aliases.iter().flatten() {
            if let Some(owner) = seen.get(alias.name.as_ref()) {
                return Err(TuliproxError::ConfigSource(format!(
                    "input alias names should be unique: '{}' of input '{}' already names an {owner}",
                    alias.name, input.name
                )));
            }
            seen.insert(alias.name.as_ref(), "alias");
        }
    }
    Ok(())
}

impl SourcesConfig {
    /// Identity used to resolve an ID-scoped update against the loaded sources.
    #[must_use]
    pub fn playlist_update_scope(&self) -> PlaylistUpdateScopeDto {
        let inputs = self
            .inputs
            .iter()
            .map(|input| PlaylistUpdateInputDto {
                id: input.id,
                name: input.name.to_string(),
                input_type: input.playlist_update_input_type(),
                enabled: input.enabled,
            })
            .collect();
        let sources = self
            .sources
            .iter()
            .map(|source| PlaylistUpdateSourceDto {
                inputs: source.inputs.iter().map(ToString::to_string).collect(),
                targets: source
                    .targets
                    .iter()
                    .map(|target| PlaylistUpdateTargetDto {
                        id: target.id,
                        name: target.name.clone(),
                        enabled: target.enabled,
                        xtream_only: target.is_xtream_only(),
                    })
                    .collect(),
            })
            .collect();
        PlaylistUpdateScopeDto { inputs, sources }
    }

    pub fn get_source_at(&self, idx: usize) -> Option<&ConfigSource> { self.sources.get(idx) }

    pub fn get_target_by_id(&self, target_id: u16) -> Option<Arc<ConfigTarget>> {
        for source in &self.sources {
            for target in &source.targets {
                if target.id == target_id {
                    return Some(Arc::clone(target));
                }
            }
        }
        None
    }

    /// The target called `name`; `SourcesConfigDto::prepare` rejects duplicate target names across sources.
    pub fn get_target_by_name(&self, name: &str) -> Option<&Arc<ConfigTarget>> {
        self.sources.iter().flat_map(|source| &source.targets).find(|target| target.name == name)
    }

    /// The Live mix of the Mixer Target called `name`; `None` for an ordinary Target.
    pub fn mixer_target(&self, name: &str) -> Option<&shared::model::MixerTargetDto> { self.target_mixes.get(name) }

    /// Whether `id_or_name` refers to `target`: matches by target name first,
    /// otherwise if no target has `id_or_name` as its name, matches by numeric target id.
    #[must_use]
    pub fn target_ref_is(&self, target: &ConfigTarget, id_or_name: &str) -> bool {
        if id_or_name == target.name {
            true
        } else if self.get_target_by_name(id_or_name).is_some() {
            false
        } else {
            id_or_name.parse::<u16>() == Ok(target.id)
        }
    }

    pub fn get_source_inputs_by_target_by_name(&self, target_name: &str) -> Option<Vec<Arc<str>>> {
        for source in &self.sources {
            for target in &source.targets {
                if target.name == target_name {
                    return Some(source.inputs.clone());
                }
            }
        }
        None
    }

    /// Returns the targets that were specified as parameters.
    /// If invalid targets are found, the program will be terminated.
    /// The return value has `enabled` set to true, if selective targets should be processed, otherwise false.
    ///
    /// * `target_args` the program parameters given with `-target` parameter.
    /// * `sources` configured sources in config file
    ///
    pub fn validate_targets(&self, target_args: Option<&Vec<String>>) -> Result<ProcessTargets, TuliproxError> {
        let mut enabled = true;
        let inputs: Vec<u16> = self.inputs.iter().map(|i| i.id).collect();
        let mut targets: Vec<u16> = vec![];
        let mut target_names: Vec<String> = vec![];
        if let Some(user_targets) = target_args {
            let mut check_targets: HashMap<String, u16> = user_targets.iter().map(|t| (t.to_lowercase(), 0)).collect();
            for source in &self.sources {
                for target in &source.targets {
                    for user_target in user_targets {
                        let key = user_target.to_lowercase();
                        if target.name.eq_ignore_ascii_case(key.as_str()) {
                            targets.push(target.id);
                            target_names.push(target.name.clone());
                            if let Some(value) = check_targets.get(key.as_str()) {
                                check_targets.insert(key, value + 1);
                            }
                        }
                    }
                }
            }

            let missing_targets: Vec<String> =
                check_targets.iter().filter(|&(_, v)| *v == 0).map(|(k, _)| k.clone()).collect();
            if !missing_targets.is_empty() {
                return Err(TuliproxError::ConfigSource(format!("No target found for {}", missing_targets.join(", "))));
            }
            // let processing_targets: Vec<String> = check_targets.iter().filter(|&(_, v)| *v != 0).map(|(k, _)| k.to_string()).collect();
            // info!("Processing targets {}", processing_targets.join(", "));
        } else {
            enabled = false;
        }

        Ok(ProcessTargets { enabled, inputs, targets, target_names })
    }

    pub fn get_unique_target_names(&self) -> HashSet<Cow<'_, str>> {
        let mut seen_names = HashSet::new();
        for source in &self.sources {
            for target in &source.targets {
                // check the target name is unique
                let target_name = Cow::Borrowed(target.name.as_str());
                seen_names.insert(target_name);
            }
        }
        seen_names
    }

    pub fn get_input_files(&self) -> HashSet<PathBuf> {
        let mut file_names = HashSet::new();
        for file in &self.batch_files {
            file_names.insert(file.clone());
        }
        file_names
    }

    pub fn get_input_by_name(&self, name: &Arc<str>) -> Option<&Arc<ConfigInput>> {
        self.inputs.iter().find(|i| &i.name == name)
    }

    pub fn get_provider_by_name(&self, name: &str) -> Option<&Arc<ConfigProvider>> {
        self.provider.iter().find(|p| p.name.as_ref() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigMixer, ConfigProvider, SourcesConfig};
    use shared::model::{
        ConfigInputAliasDto, ConfigInputDto, ConfigProviderDto, ConfigSourceDto, ConfigTargetDto, MixerCategoryDto,
        MixerDto, MixerLiveCandidateDto, MixerLiveChannelDto, ProviderUrlSelectionPolicy, SourcesConfigDto,
    };
    use std::{net::IpAddr, sync::Arc};

    fn sources_dto() -> SourcesConfigDto {
        SourcesConfigDto {
            templates: None,
            provider: None,
            inputs: vec![ConfigInputDto {
                name: "first-input".into(),
                url: "https://provider.example".to_string(),
                username: Some("fixture".to_string()),
                password: Some("fixture".to_string()),
                ..ConfigInputDto::default()
            }],
            sources: Vec::new(),
        }
    }

    #[test]
    fn source_runtime_keeps_its_mixer_contract() {
        let mut dto = sources_dto();
        dto.sources = vec![ConfigSourceDto {
            source_key: String::new(),
            inputs: vec!["first-input".into()],
            mixers: vec![MixerDto {
                name: "Sports Mix".to_string(),
                enabled: true,
                live: vec![MixerLiveChannelDto {
                    name: "Sports".to_string(),
                    candidates: vec![MixerLiveCandidateDto { input: "first-input".into(), stream_id: "100".into() }],
                }],
                categories: vec![MixerCategoryDto { name: "Sports".to_string(), channels: vec!["Sports".to_string()] }],
                ..Default::default()
            }],
            targets: vec![ConfigTargetDto {
                name: "target".to_string(),
                mixer: Some("Sports Mix".to_string()),
                ..Default::default()
            }],
        }];

        let sources = SourcesConfig::try_from(&dto).expect("sources load");
        let mixer = &sources.mixers[0][0];
        assert_eq!(mixer.name.as_ref(), "Sports Mix");
        assert_eq!(mixer.live[0].candidates[0].stream_id.as_ref(), "100");
        assert_eq!(sources.target_mixers.get("target").map(AsRef::as_ref), Some("Sports Mix"));
    }

    #[test]
    fn mixer_disconnected_at_runtime_does_not_reuse_old_candidate_inputs() {
        let mut dto: MixerDto = serde_json::from_value(serde_json::json!({
            "name": "News",
            "live": [{"name": "News", "candidates": [{"input": "old", "stream_id": "1"}]}],
            "targets": ["TV"]
        }))
        .unwrap();
        assert_eq!(ConfigMixer::from(&dto).feed_input_names(), [Arc::<str>::from("old")]);
        dto.explicit_input_wiring = true;
        assert_eq!(ConfigMixer::from(&dto).feed_input_names(), [] as [std::sync::Arc<str>; 0]);
    }

    #[test]
    fn source_runtime_exposes_the_mix_of_a_mixer_target() {
        let mut dto = sources_dto();
        dto.sources = vec![
            ConfigSourceDto {
                source_key: "mixed".into(),
                inputs: vec!["first-input".into()],
                mixers: Vec::new(),
                targets: vec![ConfigTargetDto {
                    name: "Mixer TV".into(),
                    mix: Some(shared::model::MixerTargetDto::default()),
                    ..Default::default()
                }],
            },
            ConfigSourceDto {
                source_key: "plain".into(),
                inputs: vec!["first-input".into()],
                mixers: Vec::new(),
                targets: vec![ConfigTargetDto { name: "Plain TV".into(), ..Default::default() }],
            },
        ];

        let sources = SourcesConfig::try_from(&dto).expect("sources load");
        assert_eq!(sources.mixer_target("Mixer TV"), Some(&shared::model::MixerTargetDto::default()));
        assert!(sources.mixer_target("Plain TV").is_none());
        assert!(sources.target_mixers.is_empty(), "a Mixer Target is not a legacy binding");
    }

    #[test]
    fn source_runtime_keeps_mixer_canvas_wires_separate_from_legacy_target_bindings() {
        use shared::model::{M3uTargetOutputDto, MixerInputRefDto, TargetOutputDto};

        let mut dto = sources_dto();
        dto.inputs.push(ConfigInputDto {
            name: "second-input".into(),
            url: "https://second.example".into(),
            username: Some("other-fixture".into()),
            password: Some("fixture".into()),
            ..ConfigInputDto::default()
        });
        let target = |name: &str| ConfigTargetDto {
            name: name.to_owned(),
            output: vec![TargetOutputDto::M3u(M3uTargetOutputDto::default())],
            ..Default::default()
        };
        let input_ref = |key: &str, name: &str| MixerInputRefDto { source_key: key.into(), input_name: name.into() };
        dto.sources = vec![
            ConfigSourceDto {
                source_key: "source-a".into(),
                inputs: vec!["first-input".into()],
                mixers: vec![MixerDto {
                    name: "Sports Mix".into(),
                    input_refs: vec![input_ref("source-b", "second-input"), input_ref("source-a", "first-input")],
                    targets: vec!["Remote TV".into(), "Local TV".into()],
                    ..Default::default()
                }],
                targets: vec![target("Local TV")],
            },
            ConfigSourceDto {
                source_key: "source-b".into(),
                inputs: vec!["second-input".into()],
                mixers: vec![MixerDto {
                    name: "Second Mix".into(),
                    input_refs: vec![input_ref("source-b", "second-input")],
                    targets: vec!["Remote TV".into()],
                    ..Default::default()
                }],
                targets: vec![target("Remote TV")],
            },
        ];
        dto.prepare(false, None, None).expect("cross-Source Mixer wires should be valid");
        let sources = SourcesConfig::try_from(&dto).expect("sources load");

        for (index, source) in dto.sources.iter().enumerate() {
            assert_eq!(sources.mixers[index][0].input_refs, source.mixers[0].input_refs);
            assert_eq!(sources.mixers[index][0].targets, source.mixers[0].targets);
            assert_eq!(sources.sources[index].inputs, source.inputs);
            assert_eq!(sources.sources[index].targets[0].id, source.targets[0].id);
        }
        assert!(sources.target_mixers.is_empty(), "canvas wires must not create legacy Target bindings");
    }

    #[test]
    fn get_target_by_name_finds_targets_of_every_source() {
        let mut dto = sources_dto();
        let target = |id: u16, name: &str| ConfigTargetDto { id, name: name.to_string(), ..ConfigTargetDto::default() };
        dto.sources = vec![
            ConfigSourceDto {
                source_key: String::new(),
                inputs: vec!["first-input".into()],
                mixers: Vec::new(),
                targets: vec![target(1, "Main TV")],
            },
            ConfigSourceDto {
                source_key: String::new(),
                inputs: vec!["first-input".into()],
                mixers: Vec::new(),
                targets: vec![target(2, "Kids"), target(3, "Sport")],
            },
        ];
        let sources = SourcesConfig::try_from(&dto).expect("sources load");

        assert_eq!(sources.get_target_by_name("Main TV").map(|found| found.id), Some(1));
        assert_eq!(sources.get_target_by_name("Sport").map(|found| found.id), Some(3));
        assert!(sources.get_target_by_name("sport").is_none());
        assert!(sources.get_target_by_name("Unknown").is_none());
    }

    /// A duplicate member name silently resolves to whichever entry was inserted last, so a request
    /// would run against another input.
    #[test]
    fn duplicate_input_names_fail_the_config_load() {
        let mut dto = sources_dto();
        dto.inputs.push(ConfigInputDto {
            name: "first-input".into(),
            url: "https://other.example".to_string(),
            username: Some("fixture".to_string()),
            password: Some("fixture".to_string()),
            ..ConfigInputDto::default()
        });

        let error = SourcesConfig::try_from(&dto).expect_err("duplicate input name must be rejected");

        assert!(error.to_string().contains("input names should be unique"), "{error}");
    }

    #[test]
    fn duplicate_alias_names_fail_the_config_load() {
        let mut dto = sources_dto();
        dto.inputs[0].aliases = Some(vec![ConfigInputAliasDto {
            name: "shared-alias".into(),
            url: "https://provider.example/alias.m3u".to_string(),
            ..ConfigInputAliasDto::default()
        }]);
        dto.inputs.push(ConfigInputDto {
            name: "second-input".into(),
            url: "https://second.example".to_string(),
            username: Some("fixture".to_string()),
            password: Some("fixture".to_string()),
            aliases: Some(vec![ConfigInputAliasDto {
                name: "shared-alias".into(),
                url: "https://second.example/alias.m3u".to_string(),
                ..ConfigInputAliasDto::default()
            }]),
            ..ConfigInputDto::default()
        });

        let error = SourcesConfig::try_from(&dto).expect_err("duplicate alias name must be rejected");

        assert!(error.to_string().contains("input alias names should be unique"), "{error}");
    }

    #[test]
    fn an_alias_name_colliding_with_an_input_name_fails_the_config_load() {
        let mut dto = sources_dto();
        dto.inputs.push(ConfigInputDto {
            name: "second-input".into(),
            url: "https://second.example".to_string(),
            username: Some("fixture".to_string()),
            password: Some("fixture".to_string()),
            aliases: Some(vec![ConfigInputAliasDto {
                name: "first-input".into(),
                url: "https://second.example/alias.m3u".to_string(),
                ..ConfigInputAliasDto::default()
            }]),
            ..ConfigInputDto::default()
        });

        let error = SourcesConfig::try_from(&dto).expect_err("alias shadowing an input name must be rejected");

        assert!(error.to_string().contains("already names an input"), "{error}");
    }

    #[test]
    fn distinct_member_names_load() {
        let mut dto = sources_dto();
        dto.inputs.push(ConfigInputDto {
            name: "second-input".into(),
            url: "https://second.example".to_string(),
            username: Some("fixture".to_string()),
            password: Some("fixture".to_string()),
            aliases: Some(vec![ConfigInputAliasDto {
                name: "second-alias".into(),
                url: "https://second.example/alias.m3u".to_string(),
                ..ConfigInputAliasDto::default()
            }]),
            ..ConfigInputDto::default()
        });

        let sources = SourcesConfig::try_from(&dto).expect("distinct member names must load");

        assert_eq!(sources.inputs.len(), 2);
        assert!(sources.group_lookup.contains_key("first-input"));
        assert!(sources.group_lookup.contains_key("second-input"));
    }

    #[test]
    fn hostnames_from_urls_preserve_definition_order() {
        let provider = ConfigProvider::from(&ConfigProviderDto {
            name: "p1".into(),
            urls: vec![
                "http://cdn-b.example.net".into(),
                "https://cdn-a.example.net/live".into(),
                "http://cdn-b.example.net/redundant".into(),
                "http://203.0.113.10".into(),
            ],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::default(),
            dns: None,
        });

        assert_eq!(
            provider.hostnames_from_urls(),
            vec!["cdn-b.example.net".to_string(), "cdn-a.example.net".to_string()]
        );
    }

    #[test]
    fn snapshot_resolved_ordered_matches_url_order_and_stable_extras() {
        let provider = ConfigProvider::from(&ConfigProviderDto {
            name: "p1".into(),
            urls: vec![
                "http://cdn-a.example.net".into(),
                "http://cdn-b.example.net".into(),
                "http://cdn-c.example.net".into(),
            ],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::default(),
            dns: None,
        });

        provider
            .store_resolved("cdn-c.example.net", vec!["203.0.113.30".parse::<IpAddr>().expect("ip parse should work")]);
        provider
            .store_resolved("cdn-a.example.net", vec!["203.0.113.10".parse::<IpAddr>().expect("ip parse should work")]);
        provider.store_resolved(
            "extra-b.example.net",
            vec!["203.0.113.50".parse::<IpAddr>().expect("ip parse should work")],
        );
        provider.store_resolved(
            "extra-a.example.net",
            vec!["203.0.113.40".parse::<IpAddr>().expect("ip parse should work")],
        );

        let ordered = provider.snapshot_resolved_ordered();
        let keys: Vec<_> = ordered.keys().cloned().collect();
        assert_eq!(
            keys,
            vec![
                "cdn-a.example.net".to_string(),
                "cdn-c.example.net".to_string(),
                "extra-a.example.net".to_string(),
                "extra-b.example.net".to_string(),
            ]
        );
    }

    #[test]
    fn transport_mirrors_preserve_request_suffix_and_reject_foreign_bases() {
        let profile = ConfigProvider::for_transport_mirrors(
            "root".into(),
            "https://main.example.invalid/panel",
            &["https://backup.example.invalid:8443/base".to_owned()],
        )
        .expect("two authorized endpoints");
        let primary = url::Url::parse("https://main.example.invalid/panel/live/a%20b/fixture/1.ts?token=sample")
            .expect("primary request");
        let backup = profile.mirror_request_url(&primary, 1).expect("backup request");
        assert_eq!(backup.as_str(), "https://backup.example.invalid:8443/base/live/a%20b/fixture/1.ts?token=sample");
        assert_eq!(profile.mirror_request_url(&backup, 0), Some(primary));
        for foreign in [
            "https://main.example.invalid/panel-foreign/live/1.ts",
            "https://main.example.invalid.evil.invalid/panel/live/1.ts",
        ] {
            let url = url::Url::parse(foreign).expect("foreign request");
            assert_eq!(profile.mirror_request_url(&url, 1), None);
        }
    }

    #[test]
    fn provider_preserves_url_selection_policy_from_dto() {
        let provider = ConfigProvider::from(&ConfigProviderDto {
            name: "p1".into(),
            urls: vec!["http://primary.example.net".into(), "http://backup.example.net".into()],
            provider_url_selection_policy: ProviderUrlSelectionPolicy::RestartFromFirst,
            dns: None,
        });

        assert_eq!(provider.provider_url_selection_policy(), ProviderUrlSelectionPolicy::RestartFromFirst);
    }

    #[test]
    fn target_ref_is_resolution_semantics() {
        let mut dto = sources_dto();
        let target = |id: u16, name: &str| ConfigTargetDto { id, name: name.to_string(), ..ConfigTargetDto::default() };
        dto.sources = vec![ConfigSourceDto {
            source_key: String::new(),
            inputs: vec!["first-input".into()],
            mixers: Vec::new(),
            targets: vec![target(1, "target-a"), target(2, "target-b"), target(3, "2"), target(42, "target-d")],
        }];
        let sources = SourcesConfig::try_from(&dto).expect("sources load");
        let target_b = sources.get_target_by_name("target-b").expect("target-b exists");
        let target_d = sources.get_target_by_name("target-d").expect("target-d exists");

        // 1. Name match
        assert!(sources.target_ref_is(target_b, "target-b"));

        // 2. Other name
        assert!(!sources.target_ref_is(target_b, "target-a"));

        // 3. Numeric id match
        assert!(sources.target_ref_is(target_d, "42"));

        // 4. Numeric id of another target
        assert!(!sources.target_ref_is(target_d, "1"));

        // 5. Numeric string that is also a name of another target
        // "2" is the unique name of target id 3; target_b has id 2, but name takes precedence
        assert!(!sources.target_ref_is(target_b, "2"));

        // 6. Garbage
        assert!(!sources.target_ref_is(target_d, "not-a-valid-target-id-or-name"));
    }
}
