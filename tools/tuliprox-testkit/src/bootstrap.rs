use crate::{
    config::{
        is_confined_relative_path, BootstrapConfig, Channel, ExtraConfigFile, FixtureFailoverGroupsRuntime,
        PolicyContract,
    },
    TestkitError,
};
use std::{
    collections::HashMap,
    fmt::Write,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;
use tokio::process::{Child, Command};

const FIXTURE_PASSWORD: &str = "testkit-password";

/// The upstream account used when the fixture does not model a provider pool.
pub const ORIGIN_USERNAME: &str = "testkit-origin";
pub const ORIGIN_PASSWORD: &str = "fixture-origin-password";

#[derive(Default)]
pub struct FixtureInputPlan<'a> {
    /// Names of the separate Xtream inputs of a failover-group fixture; empty for the single
    /// generated input.
    pub failover_inputs: &'a [String],
    pub failover_runtime: Option<FixtureFailoverGroupsRuntime>,
    /// Expand the mock series episodes when a scenario plays one from M3U output.
    pub resolve_series: bool,
}

/// Files owned by one isolated run. They are written below a unique temporary
/// directory and must never refer to an operator's configuration or storage.
pub struct FixturePaths {
    _directory: TempDir,
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub source_file: PathBuf,
    pub api_proxy_file: PathBuf,
    pub web_root: PathBuf,
}

impl FixturePaths {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        run_id: &str,
        origin_address: SocketAddr,
        tuliprox_address: SocketAddr,
        policy: Option<&PolicyContract>,
        channels: &HashMap<String, Channel>,
        fixture_stream: &crate::config::FixtureStreamOptions,
        add_xtream_output: bool,
        input: &FixtureInputPlan<'_>,
    ) -> Result<Self, TestkitError> {
        let directory = tempfile::Builder::new().prefix("tuliprox-testkit-").tempdir()?;
        let root = directory.path().to_path_buf();
        let web_root = root.join("web");
        let storage_dir = root.join("storage");
        let backup_dir = root.join("backup");
        let history_dir = root.join("history");
        std::fs::create_dir_all(web_root.join("static/.well-known"))?;
        std::fs::create_dir_all(&storage_dir)?;
        std::fs::create_dir_all(&backup_dir)?;
        std::fs::create_dir_all(&history_dir)?;

        let config_file = root.join("config.yml");
        let source_file = root.join("source.yml");
        let api_proxy_file = root.join("api-proxy.yml");
        let mut config =
            render_config(tuliprox_address, &web_root, &storage_dir, &backup_dir, &history_dir, &root, policy)?;
        if let Some(mode) = fixture_stream.hls_startup_mode {
            let _ = writeln!(config,
                "  hls_cache:\n    cache_path: {}\n    max_concurrent_segment_fetches_per_session: 3\n    startup:\n      mode: {mode}",
                yaml_scalar(&root.join("hls-cache")));
            if let Some(strip) = fixture_stream.hls_startup_strip_segments {
                let _ = writeln!(config, "    strip:\n      mode: segments\n      value: {strip}");
            }
        }
        if let Some(block) = render_failover_groups(input.failover_runtime) {
            config.push_str(&block);
        }
        std::fs::write(&config_file, config)?;
        if policy.is_some_and(|p| p.player_api == Some(true)) {
            let admin_line = "admin:$argon2id$v=19$m=19456,t=2,p=1$TjNpMk1qWGMwcm5XMVNUV1BzUlZzSnFtYWFuSzJObVRINnBDVGFEdnpYejZSb3VXYmthdWYzd0ZHcG5kRWpNSQ$dt199nB/Vs2AG21XUHrNEJqCW4v11kaDt4mufXy0fWM:admin\n";
            std::fs::write(root.join("web-users.txt"), admin_line)?;
        }
        std::fs::write(
            &source_file,
            render_sources(run_id, origin_address, channels, policy, fixture_stream, add_xtream_output, input),
        )?;
        std::fs::write(&api_proxy_file, render_api_proxy(tuliprox_address, policy))?;

        let fixture = Self { _directory: directory, root, config_file, source_file, api_proxy_file, web_root };
        let mut hls = channels
            .values()
            .filter(|channel| channel.protocol == "hls")
            .map(|channel| channel.origin_marker)
            .collect::<Vec<_>>();
        hls.sort_unstable();
        hls.dedup();
        fixture.write_live_url_mapping(hls.into_iter().map(|marker| {
            // Keep Xtream credentials in the mapped URL path so alias selection can rewrite the account.
            (
                marker,
                r#"parts = @Url ~ "^(?P<base>https?://[^/]+)/live/(?P<account>[^/]+/[^/]+)/(?P<id>[0-9]+)[.]ts$"
@Url = concat(parts.base, "/live/", parts.account, "/", parts.id, ".m3u8")"#
                    .to_owned(),
            )
        }))?;
        Ok(fixture)
    }

    /// Map fixture live IDs to other transports or origin paths without using a playlist input.
    /// A process test can replace the default HLS mapping with its custom origin layout.
    pub fn write_live_url_mapping(&self, entries: impl IntoIterator<Item = (u32, String)>) -> Result<(), TestkitError> {
        let mut entries = entries.into_iter().peekable();
        if entries.peek().is_none() {
            return Ok(());
        }
        let mut mappings = String::from("mappings:\n  mapping:\n    - id: testkit-live\n      mapper:\n");
        for (marker, script) in entries {
            let _ =
                writeln!(mappings, "        - filter: Url ~ \"/live/[^/]+/[^/]+/{marker}[.]ts$\"\n          script: |");
            for line in script.lines() {
                let _ = writeln!(mappings, "            {line}");
            }
        }
        std::fs::write(self.root.join("mapping.yml"), mappings)?;
        let mut source = std::fs::read_to_string(&self.source_file)?;
        if !source.contains("        mapping: [testkit-live]\n") {
            source = source.replacen(
                "      - name: testkit\n",
                "      - name: testkit\n        mapping: [testkit-live]\n",
                1,
            );
            std::fs::write(&self.source_file, source)?;
        }
        Ok(())
    }
}

fn render_failover_groups(runtime: Option<FixtureFailoverGroupsRuntime>) -> Option<String> {
    let runtime = runtime?;
    if runtime.stable_after_secs.is_none() && runtime.same_source_retries.is_none() {
        return None;
    }
    let mut block = String::from("failover_groups:\n  failover:\n");
    if let Some(stable) = runtime.stable_after_secs {
        let _ = writeln!(block, "    stable_after_secs: {stable}");
    }
    if let Some(retries) = runtime.same_source_retries {
        let _ = writeln!(block, "    same_source_retries: {retries}");
    }
    Some(block)
}

impl FixturePaths {
    /// Copies the scenario's extra config files into the isolated config directory, creating
    /// intermediate directories. Sources resolve against `source_root`, destinations against
    /// the run root, which also holds `config.yml`.
    pub fn copy_extra_config_files(&self, files: &[ExtraConfigFile], source_root: &Path) -> Result<(), TestkitError> {
        for file in files {
            if !is_confined_relative_path(&file.destination) {
                return Err(TestkitError::Configuration(format!(
                    "extra config file destination '{}' must stay inside the config directory",
                    file.destination
                )));
            }
            if !is_confined_relative_path(&file.source) {
                return Err(TestkitError::Configuration(format!(
                    "extra config file source '{}' must stay inside the scenario directory",
                    file.source
                )));
            }
            let destination = self.root.join(&file.destination);
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let source = source_root.join(&file.source);
            std::fs::copy(&source, &destination).map_err(|error| {
                TestkitError::Configuration(format!("cannot copy extra config file {}: {error}", source.display()))
            })?;
        }
        Ok(())
    }
}

#[must_use]
pub const fn fixture_password() -> &'static str { FIXTURE_PASSWORD }

fn render_config(
    tuliprox_address: SocketAddr,
    web_root: &Path,
    storage_dir: &Path,
    backup_dir: &Path,
    history_dir: &Path,
    root: &Path,
    policy: Option<&PolicyContract>,
) -> Result<String, TestkitError> {
    let user_access_control = policy.is_some_and(|contract| contract.user_access_control);
    let grace = policy.and_then(|contract| contract.grace.as_ref());
    let grace_millis = grace.map_or(0, |contract| contract.timeout_millis);
    let grace_hold = grace.is_none_or(|contract| matches!(contract.mode, crate::oracle::GraceMode::HoldStream));
    let player_api = policy.is_some_and(|p| p.player_api == Some(true));
    let user_ui_enabled = policy.and_then(|p| p.user_ui_enabled).unwrap_or(player_api);
    let web_auth_block = if player_api {
        format!(
            "  auth:\n    enabled: true\n    issuer: tuliprox\n    secret: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n    userfile: {}\n",
            yaml_scalar(&root.join("web-users.txt"))
        )
    } else {
        String::new()
    };
    let mut web_ui_block = format!("web_ui:\n  enabled: true\n  user_ui_enabled: {user_ui_enabled}\n");
    if let Some(player_api_enabled) = policy.and_then(|p| p.player_api_enabled) {
        let _ = writeln!(web_ui_block, "  player_api_enabled: {player_api_enabled}");
    }
    let mut config = format!(
        "api:\n  host: 127.0.0.1\n  port: {}\n  web_root: {}\nworking_dir: {}\nbackup_dir: {}\nmapping_path: {}\nuser_access_control: {user_access_control}\nupdate_on_boot: true\nlog:\n  log_level: debug\n{web_ui_block}{web_auth_block}reverse_proxy:\n  stream:\n    grace_period_millis: {grace_millis}\n    grace_period_hold_stream: {grace_hold}\n    shared_subscriber_idle_timeout_secs: 1\n",
        tuliprox_address.port(),
        yaml_scalar(web_root),
        yaml_scalar(storage_dir),
        yaml_scalar(backup_dir),
        yaml_scalar(&root.join("mapping.yml")),
    );
    if let Some(policy) = policy {
        if let Some(strategies) = &policy.admission_strategies {
            if strategies.is_empty() {
                config.push_str("    admission_strategies: []\n");
            } else {
                config.push_str("    admission_strategies:\n");
                for strategy in strategies {
                    let encoded = serde_json::to_string(strategy).map_err(|error| {
                        TestkitError::Configuration(format!("cannot render admission strategy: {error}"))
                    })?;
                    let _ = writeln!(config, "      - {}", encoded.trim_matches('\"'));
                }
            }
        }
        if let Some(ttl_ms) = policy.recent_eviction_reentry_ttl_ms {
            let _ = writeln!(config, "    recent_eviction_reentry_ttl_ms: {ttl_ms}");
        }
        if let Some(ttl_secs) = policy.hls_session_ttl_secs {
            let _ = writeln!(config, "    hls_session_ttl_secs: {ttl_secs}");
        }
        if let Some(ttl_secs) = policy.provider_affinity_ttl_secs {
            let _ = writeln!(config, "    provider_affinity_ttl_secs: {ttl_secs}");
        }
        if let Some(wrap) = policy.hls_wrap_media_playlist {
            let _ = writeln!(config, "    hls_wrap_media_playlist: {wrap}");
        }
    }
    let _ = writeln!(
        config,
        "  stream_history:\n    stream_history_enabled: true\n    stream_history_directory: {}\n  rewrite_secret: 0123456789abcdef0123456789abcdef",
        yaml_scalar(history_dir)
    );
    Ok(config)
}

fn render_sources(
    run_id: &str,
    origin_address: SocketAddr,
    channels: &HashMap<String, Channel>,
    policy: Option<&PolicyContract>,
    fixture_stream: &crate::config::FixtureStreamOptions,
    add_xtream_output: bool,
    input: &FixtureInputPlan<'_>,
) -> String {
    let mut markers = channels.values().map(|channel| channel.origin_marker).collect::<Vec<_>>();
    markers.sort_unstable();
    markers.dedup();
    if markers.is_empty() {
        markers.push(17);
    }
    let marker_comment = markers.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let provider_config = render_provider_input(origin_address, policy, input);
    let share_hls = fixture_stream.share_live_hls;
    let share_mpeg_ts = fixture_stream.share_live_mpeg_ts;
    let extra_output = if add_xtream_output || input.resolve_series { "          - type: xtream\n" } else { "" };
    let source_inputs = render_source_input_names(input);
    let failover_options =
        if input.failover_inputs.is_empty() { "" } else { "          failover_groups:\n            enabled: true\n" };
    format!(
        "inputs:\n{provider_config}sources:\n  - inputs:\n{source_inputs}    targets:\n      - name: testkit\n        output:\n          - type: m3u\n{extra_output}        options:\n          share_live_streams:\n            hls: {share_hls}\n            mpeg_ts: {share_mpeg_ts}\n{failover_options}# Origin markers for this fixture ({run_id}): {marker_comment}\n"
    )
}

fn render_source_input_names(input: &FixtureInputPlan<'_>) -> String {
    if input.failover_inputs.is_empty() {
        return "      - testkit-origin\n".to_owned();
    }
    input.failover_inputs.iter().fold(String::new(), |mut rendered, name| {
        let _ = writeln!(rendered, "      - {}", yaml_string(name));
        rendered
    })
}

fn render_provider_input(
    origin_address: SocketAddr,
    policy: Option<&PolicyContract>,
    input: &FixtureInputPlan<'_>,
) -> String {
    if !input.failover_inputs.is_empty() {
        return input.failover_inputs.iter().fold(String::new(), |mut rendered, name| {
            rendered.push_str(&render_xtream_input(name, name, origin_address));
            rendered.push_str("    options:\n      skip_vod: true\n      skip_series: true\n");
            rendered
        });
    }

    let accounts = policy.map(|contract| contract.provider_pool.as_slice()).unwrap_or_default();
    let mut rendered = render_xtream_input(
        "testkit-origin",
        accounts.first().map_or(ORIGIN_USERNAME, |account| &account.name),
        origin_address,
    );
    if input.resolve_series {
        rendered.push_str("    options:\n      resolve_series: true\n      resolve_background: false\n");
    }
    if let Some((root, aliases)) = accounts.split_first() {
        let _ = writeln!(rendered, "    max_connections: {}", root.max_connections);
        if let Some(priority) = root.priority {
            let _ = writeln!(rendered, "    priority: {priority}");
        }
        if !aliases.is_empty() {
            rendered.push_str("    aliases:\n");
            for alias in aliases {
                let name = yaml_string(&alias.name);
                // A distinct alias base lets the SUT map an alias playback URL back to the root
                // account when a retry returns to the first pool member.
                let _ = writeln!(
                    rendered,
                    "      - name: {name}\n        url: http://localhost:{}\n        username: {name}\n        password: {ORIGIN_PASSWORD}\n        max_connections: {}",
                    origin_address.port(),
                    alias.max_connections,
                );
                if let Some(priority) = alias.priority {
                    let _ = writeln!(rendered, "        priority: {priority}");
                }
            }
        }
    } else if let Some(limit) = policy.and_then(|contract| contract.provider_max_connections) {
        let _ = writeln!(rendered, "    max_connections: {limit}");
    }
    rendered
}

fn render_xtream_input(name: &str, username: &str, origin_address: SocketAddr) -> String {
    format!(
        "  - name: {}\n    type: xtream\n    url: http://{origin_address}\n    username: {}\n    password: {ORIGIN_PASSWORD}\n",
        yaml_string(name), yaml_string(username),
    )
}

fn render_api_proxy(tuliprox_address: SocketAddr, policy: Option<&PolicyContract>) -> String {
    let mut output = format!(
        "server:\n  - name: testkit\n    protocol: http\n    host: 127.0.0.1\n    port: \"{}\"\n    timezone: UTC\n    message: Tuliprox testkit\nuser:\n  - target: testkit\n    credentials:\n",
        tuliprox_address.port()
    );
    if let Some(policy) = policy {
        for (username, user) in &policy.users {
            let mut extra = String::new();
            if let Some(filter) = &user.filter {
                let _ = writeln!(extra, "        filter: {}", yaml_string(filter));
            }
            if let Some(ui_enabled) = user.ui_enabled {
                let _ = writeln!(extra, "        ui_enabled: {ui_enabled}");
            } else if policy.player_api == Some(true) {
                let _ = writeln!(extra, "        ui_enabled: true");
            }
            if let Some(features) = &user.player_features {
                let mut features_block = String::new();
                if let Some(v) = features.api_enabled {
                    let _ = writeln!(features_block, "          api_enabled: {v}");
                }
                if let Some(v) = features.source_switch {
                    let _ = writeln!(features_block, "          source_switch: {v}");
                }
                if let Some(v) = features.joinable_streams {
                    let _ = writeln!(features_block, "          joinable_streams: {v}");
                }
                if let Some(v) = features.free_shared_joins {
                    let _ = writeln!(features_block, "          free_shared_joins: {v}");
                }
                if let Some(v) = features.max_free_shared_joins {
                    let _ = writeln!(features_block, "          max_free_shared_joins: {v}");
                }
                if !features_block.is_empty() {
                    extra.push_str("        player_features:\n");
                    extra.push_str(&features_block);
                }
            }
            let _ = write!(
                output,
                "      - username: {}\n        password: {}\n        proxy: reverse\n        server: testkit\n        max_connections: {}\n        soft_connections: {}\n        status: Active\n{extra}",
                yaml_string(username),
                FIXTURE_PASSWORD,
                user.max_connections,
                user.soft_connections,
            );
        }
    }
    if !output.contains("      - username:") {
        output.push_str("      - username: testkit\n        password: testkit-password\n        proxy: reverse\n        server: testkit\n        status: Active\n");
    }
    output
}

fn yaml_scalar(path: &Path) -> String { yaml_string(&path.to_string_lossy()) }

fn yaml_string(value: &str) -> String { format!("'{}'", value.replace('\'', "''")) }

/// Owns only the SUT process launched for this run and waits for its explicit readiness endpoint.
pub struct IsolatedSut {
    child: Child,
}

/// Owns every process and every generated file used by one self-contained
/// Tuliprox scenario. The fixture never adopts an externally running process.
pub struct IsolatedFixture {
    pub paths: FixturePaths,
    pub base_url: String,
    pub origin_control_url: String,
    origin: Child,
    sut: IsolatedSut,
}

impl IsolatedFixture {
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        bootstrap: &BootstrapConfig,
        working_directory: &Path,
        testkit_binary: &Path,
        run_id: &str,
        origin_config: Option<&crate::config::OriginConfig>,
        policy: Option<&PolicyContract>,
        channels: &HashMap<String, Channel>,
        fixture_stream: &crate::config::FixtureStreamOptions,
        add_xtream_output: bool,
        input: &FixtureInputPlan<'_>,
    ) -> Result<Self, TestkitError> {
        const MAX_START_ATTEMPTS: usize = 5;
        let mut last_error = None;

        for attempt in 1..=MAX_START_ATTEMPTS {
            // Keep the scenario run id on every attempt: playback validation checks frames against
            // it, and a failed attempt already stopped its origin, so no stale frames can leak in.
            match Self::start_attempt(
                bootstrap,
                working_directory,
                testkit_binary,
                run_id,
                origin_config,
                policy,
                channels,
                fixture_stream,
                add_xtream_output,
                input,
            )
            .await
            {
                Ok(env) => {
                    if attempt > 1 {
                        eprintln!("Bootstrap succeeded on attempt {attempt}/{MAX_START_ATTEMPTS}");
                    }
                    return Ok(env);
                }
                Err(error) => {
                    eprintln!("Bootstrap start attempt {attempt}/{MAX_START_ATTEMPTS} failed: {error}; retrying with fresh ports...");
                    last_error = Some(error);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| TestkitError::Protocol("failed to bootstrap environment".to_owned())))
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_attempt(
        bootstrap: &BootstrapConfig,
        working_directory: &Path,
        testkit_binary: &Path,
        run_id: &str,
        origin_config: Option<&crate::config::OriginConfig>,
        policy: Option<&PolicyContract>,
        channels: &HashMap<String, Channel>,
        fixture_stream: &crate::config::FixtureStreamOptions,
        add_xtream_output: bool,
        input: &FixtureInputPlan<'_>,
    ) -> Result<Self, TestkitError> {
        let origin_address = reserve_loopback_address()?;
        let origin_control_address = reserve_loopback_address()?;
        let tuliprox_address = reserve_loopback_address()?;
        let paths = FixturePaths::create(
            run_id,
            origin_address,
            tuliprox_address,
            policy,
            channels,
            fixture_stream,
            add_xtream_output,
            input,
        )?;
        paths.copy_extra_config_files(&bootstrap.extra_config_files, working_directory)?;
        let markers = fixture_markers(channels);
        let mut origin_cmd = Command::new(testkit_binary);
        origin_cmd
            .arg("origin")
            .arg("--listen")
            .arg(origin_address.to_string())
            .arg("--control-listen")
            .arg(origin_control_address.to_string())
            .arg("--run-id")
            .arg(run_id)
            .arg("--markers")
            .arg(markers);
        let mut hls_markers = channels
            .values()
            .filter(|channel| channel.protocol == "hls")
            .map(|channel| channel.origin_marker)
            .collect::<Vec<_>>();
        hls_markers.sort_unstable();
        hls_markers.dedup();
        if !hls_markers.is_empty() {
            origin_cmd.arg("--hls-markers").arg(hls_markers.iter().map(u32::to_string).collect::<Vec<_>>().join(","));
        }
        if let Some(origin_cfg) = origin_config {
            if let Some(profile) = &origin_cfg.hls_profile {
                origin_cmd.arg("--hls-profile").arg(
                    serde_json::to_string(profile).map_err(|error| TestkitError::Configuration(error.to_string()))?,
                );
            }
            if let Some(limit) = origin_cfg.account_limit {
                origin_cmd.arg("--account-limit").arg(limit.to_string());
            }
            if let Some(latency_ms) = origin_cfg.connect_latency_ms {
                origin_cmd.arg("--connect-latency-ms").arg(latency_ms.to_string());
            }
            if let Some(mode) = origin_cfg.limit_mode {
                let mode_str = match mode {
                    crate::origin_transport::OriginLimitMode::ObserveOnly => "observe_only",
                    crate::origin_transport::OriginLimitMode::RejectNew => "reject_new",
                    crate::origin_transport::OriginLimitMode::EvictOldest => "evict_oldest",
                };
                origin_cmd.arg("--limit-mode").arg(mode_str);
            }
        }
        if let Some(primary) = input.failover_inputs.first() {
            origin_cmd.arg("--primary-member").arg(primary);
        }
        let mut origin = origin_cmd.current_dir(working_directory).spawn()?;
        let origin_health = format!("http://{origin_control_address}/health");
        if let Err(error) = wait_for_http_ready(&mut origin, &origin_health, Duration::from_secs(10)).await {
            let _ = stop_child(&mut origin).await;
            return Err(error);
        }
        let base_url = format!("http://{tuliprox_address}");
        let rendered = render_bootstrap(bootstrap, &paths, &base_url)?;
        let sut = match IsolatedSut::start(&rendered, working_directory).await {
            Ok(sut) => sut,
            Err(error) => {
                let _ = stop_child(&mut origin).await;
                return Err(error);
            }
        };
        let origin_control_url = format!("http://{origin_control_address}");
        Ok(Self { paths, base_url, origin_control_url, origin, sut })
    }

    pub async fn stop(mut self) -> Result<(), TestkitError> {
        let sut_result = self.sut.stop().await;
        let origin_result = stop_child(&mut self.origin).await;
        match (sut_result, origin_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(sut_error), Err(origin_error)) => Err(TestkitError::Protocol(format!(
                "Tuliprox cleanup failed ({sut_error}); origin cleanup failed ({origin_error})"
            ))),
        }
    }
}

fn reserve_loopback_address() -> Result<SocketAddr, TestkitError> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    drop(listener);
    Ok(address)
}

fn fixture_markers(channels: &HashMap<String, Channel>) -> String {
    let mut markers = channels.values().map(|channel| channel.origin_marker).collect::<Vec<_>>();
    markers.sort_unstable();
    markers.dedup();
    if markers.is_empty() {
        markers.push(17);
    }
    markers.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

fn render_bootstrap(
    bootstrap: &BootstrapConfig,
    paths: &FixturePaths,
    base_url: &str,
) -> Result<BootstrapConfig, TestkitError> {
    let render = |value: &str| {
        value
            .replace("{config_file}", &paths.config_file.to_string_lossy())
            .replace("{source_file}", &paths.source_file.to_string_lossy())
            .replace("{api_proxy_file}", &paths.api_proxy_file.to_string_lossy())
            .replace("{run_directory}", &paths.root.to_string_lossy())
            .replace("{base_url}", base_url)
    };
    let command = resolve_environment_command(&render(&bootstrap.command))?;
    Ok(BootstrapConfig {
        command,
        arguments: bootstrap.arguments.iter().map(|argument| render(argument)).collect(),
        readiness_url: render(&bootstrap.readiness_url),
        readiness_timeout_millis: bootstrap.readiness_timeout_millis,
        extra_config_files: bootstrap.extra_config_files.clone(),
    })
}

fn resolve_environment_command(command: &str) -> Result<String, TestkitError> {
    let Some(variable) = command.strip_prefix("${env:").and_then(|value| value.strip_suffix('}')) else {
        return Ok(command.to_owned());
    };
    std::env::var(variable).map_err(|_| {
        TestkitError::Configuration(format!("bootstrap command environment variable {variable} is not set"))
    })
}

async fn wait_for_http_ready(child: &mut Child, readiness_url: &str, timeout: Duration) -> Result<(), TestkitError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let client = reqwest::Client::new();
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(TestkitError::Protocol(format!("fixture process exited before readiness: {status}")));
        }
        if client.get(readiness_url).send().await.is_ok_and(|response| response.status().is_success()) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(TestkitError::Protocol(format!("fixture process did not become ready at {readiness_url}")));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn stop_child(child: &mut Child) -> Result<(), TestkitError> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    child.start_kill()?;
    tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| TestkitError::Protocol("fixture process did not exit during cleanup".to_owned()))??;
    Ok(())
}

impl IsolatedSut {
    pub async fn start(config: &BootstrapConfig, working_directory: &Path) -> Result<Self, TestkitError> {
        if config.command.trim().is_empty() || config.readiness_url.trim().is_empty() {
            return Err(TestkitError::Configuration("bootstrap command and readiness URL are required".to_owned()));
        }
        let mut command = Command::new(&config.command);
        command.args(&config.arguments).current_dir(working_directory);
        Self::start_command(
            command,
            &config.readiness_url,
            Duration::from_millis(config.readiness_timeout_millis.max(1)),
        )
        .await
    }

    /// Starts a run-owned command with caller-selected output handling and the usual readiness/cleanup contract.
    pub async fn start_command(
        mut command: Command,
        readiness_url: &str,
        readiness_timeout: Duration,
    ) -> Result<Self, TestkitError> {
        let child = command.kill_on_drop(true).spawn()?;
        let mut sut = Self { child };
        if let Err(startup_error) = sut.wait_ready(readiness_url, readiness_timeout).await {
            if let Err(cleanup_error) = sut.stop().await {
                return Err(TestkitError::Protocol(format!(
                    "isolated Tuliprox startup failed ({startup_error}) and cleanup failed ({cleanup_error})"
                )));
            }
            return Err(startup_error);
        }
        Ok(sut)
    }

    async fn wait_ready(&mut self, readiness_url: &str, timeout: Duration) -> Result<(), TestkitError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let client = reqwest::Client::new();
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Err(TestkitError::Protocol(format!(
                    "isolated Tuliprox process exited before readiness: {status}"
                )));
            }
            if let Ok(response) = client.get(readiness_url).send().await {
                if response.status().is_success() {
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(TestkitError::Protocol("isolated Tuliprox process did not become ready".to_owned()));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn stop(mut self) -> Result<(), TestkitError> {
        if self.child.try_wait()?.is_none() {
            self.child.start_kill()?;
            self.child.wait().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn early_process_exit_does_not_wait_for_the_readiness_deadline() {
        #[cfg(windows)]
        let (command, arguments) = ("cmd", vec!["/C".to_owned(), "exit 1".to_owned()]);
        #[cfg(not(windows))]
        let (command, arguments) = ("false", Vec::new());
        let config = BootstrapConfig {
            command: command.to_owned(),
            arguments,
            readiness_url: "http://127.0.0.1:1/ready".to_owned(),
            readiness_timeout_millis: 5_000,
            extra_config_files: Vec::new(),
        };
        let started_at = tokio::time::Instant::now();
        let result = IsolatedSut::start(&config, Path::new("/tmp")).await;
        assert!(matches!(result, Err(TestkitError::Protocol(message)) if message.contains("exited before readiness")));
        assert!(started_at.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn fixture_files_are_run_scoped_and_contain_no_operator_paths() -> Result<(), TestkitError> {
        let policy = PolicyContract {
            user_access_control: true,
            users: HashMap::from([(
                "fixture-user".to_owned(),
                crate::config::UserPolicy {
                    max_connections: 1,
                    soft_connections: 0,
                    filter: None,
                    ui_enabled: None,
                    player_features: None,
                },
            )]),
            admission_strategies: Some(vec![crate::oracle::AdmissionStrategy::EvictUserSameIpLatest]),
            hls_session_ttl_secs: Some(2),
            provider_affinity_ttl_secs: Some(6),
            hls_wrap_media_playlist: Some(false),
            ..Default::default()
        };
        let channels = HashMap::from([(
            "fixture-channel".to_owned(),
            Channel { origin_marker: 17, protocol: "xtream_ts".to_owned() },
        )]);
        let fixture = FixturePaths::create(
            "fixture-run",
            "127.0.0.1:9910".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            "127.0.0.1:8901".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            Some(&policy),
            &channels,
            &crate::config::FixtureStreamOptions::default(),
            false,
            &FixtureInputPlan::default(),
        )?;
        let config = std::fs::read_to_string(&fixture.config_file)?;
        let source = std::fs::read_to_string(&fixture.source_file)?;
        let api_proxy = std::fs::read_to_string(&fixture.api_proxy_file)?;

        assert!(config.contains(fixture.root.to_string_lossy().as_ref()));
        assert!(config.contains("    hls_session_ttl_secs: 2\n"), "{config}");
        assert!(config.contains("    provider_affinity_ttl_secs: 6\n"), "{config}");
        assert!(config.contains("    hls_wrap_media_playlist: false\n"), "{config}");
        assert!(source.contains("fixture-run"));
        assert!(api_proxy.contains("fixture-user"));
        let expected_paths = [
            fixture.root.join("web"),
            fixture.root.join("storage"),
            fixture.root.join("backup"),
            fixture.root.join("history"),
        ];
        for expected in &expected_paths {
            assert!(
                expected.starts_with(&fixture.root),
                "fixture path {} must stay under the fixture root {}",
                expected.display(),
                fixture.root.display()
            );
            assert!(
                config.contains(expected.to_string_lossy().as_ref()),
                "rendered config must reference fixture path {}",
                expected.display()
            );
        }
        Ok(())
    }

    fn xtream_input() -> FixtureInputPlan<'static> { FixtureInputPlan::default() }

    #[test]
    fn live_url_mapping_writes_a_target_mapping_without_a_playlist_input() -> Result<(), TestkitError> {
        let paths = fixture_paths_for_tests()?;
        paths.write_live_url_mapping([(17, "@Url = \"http://origin/hls/17/index.m3u8\"".to_owned())])?;

        let mapping = std::fs::read_to_string(paths.root.join("mapping.yml"))?;
        assert!(mapping.contains("id: testkit-live"), "{mapping}");
        assert!(mapping.contains("filter: Url ~ \"/live/[^/]+/[^/]+/17[.]ts$\""), "{mapping}");
        assert!(mapping.contains("@Url = \"http://origin/hls/17/index.m3u8\""), "{mapping}");
        let source = std::fs::read_to_string(&paths.source_file)?;
        assert!(source.contains("      - name: testkit\n        mapping: [testkit-live]\n"), "{source}");
        Ok(())
    }

    #[test]
    fn render_sources_with_mpeg_ts_sharing_disabled() {
        let opts = crate::config::FixtureStreamOptions {
            share_live_hls: true,
            share_live_mpeg_ts: false,
            ..crate::config::FixtureStreamOptions::default()
        };
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            None,
            &opts,
            false,
            &xtream_input(),
        );
        assert!(source.contains("mpeg_ts: false"));
        assert!(source.contains("hls: true"));
        assert!(source.contains("\n    type: xtream\n"), "fixture must ingest through Xtream");
        assert!(!source.contains("\n          - type: xtream\n"), "Xtream output was not requested");
    }

    #[test]
    fn render_sources_includes_xtream_output_when_requested() {
        let opts = crate::config::FixtureStreamOptions::default();
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            None,
            &opts,
            true,
            &xtream_input(),
        );
        assert!(source.contains("\n          - type: m3u\n"), "M3U output is always available for discovery");
        assert!(source.contains("\n          - type: xtream\n"), "Xtream output was requested");
    }

    #[test]
    fn render_sources_omits_xtream_output_by_default() {
        let opts = crate::config::FixtureStreamOptions::default();
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            None,
            &opts,
            false,
            &xtream_input(),
        );
        assert!(source.contains("\n    type: xtream\n"), "fixture must ingest through Xtream");
        assert!(!source.contains("\n          - type: xtream\n"), "Xtream output was not requested");
        assert!(source.contains("mpeg_ts: true"));
    }

    fn fixture_paths_for_tests() -> Result<FixturePaths, TestkitError> {
        FixturePaths::create(
            "extra-files-run",
            "127.0.0.1:9910".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            "127.0.0.1:8901".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            None,
            &HashMap::new(),
            &crate::config::FixtureStreamOptions::default(),
            false,
            &xtream_input(),
        )
    }

    #[test]
    fn bootstrap_copies_extra_config_files() -> Result<(), TestkitError> {
        let source_root = tempfile::tempdir()?;
        std::fs::create_dir_all(source_root.path().join("fixtures"))?;
        std::fs::write(source_root.path().join("fixtures/override.yml"), "version: 1\ntargets: []\n")?;
        let paths = fixture_paths_for_tests()?;
        let files = [ExtraConfigFile {
            source: "fixtures/override.yml".to_owned(),
            destination: "failover.d/testkit.yml".to_owned(),
        }];

        paths.copy_extra_config_files(&files, source_root.path())?;

        let copied = std::fs::read_to_string(paths.root.join("failover.d/testkit.yml"))?;
        assert_eq!(copied, "version: 1\ntargets: []\n");
        Ok(())
    }

    #[test]
    fn fixture_paths_renders_failover_groups_runtime_config() -> Result<(), TestkitError> {
        let plan = FixtureInputPlan {
            failover_inputs: &["input-a".to_owned(), "input-b".to_owned()],
            failover_runtime: Some(FixtureFailoverGroupsRuntime {
                stable_after_secs: Some(3),
                same_source_retries: Some(1),
            }),
            ..Default::default()
        };
        let paths = FixturePaths::create(
            "failover-runtime-run",
            "127.0.0.1:9910".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            "127.0.0.1:8901".parse::<SocketAddr>().map_err(|error| TestkitError::Configuration(error.to_string()))?,
            None,
            &HashMap::new(),
            &crate::config::FixtureStreamOptions::default(),
            false,
            &plan,
        )?;
        let content = std::fs::read_to_string(&paths.config_file)?;
        assert!(content.contains("failover_groups:\n  failover:\n    stable_after_secs: 3\n    same_source_retries: 1"));
        Ok(())
    }

    #[test]
    fn extra_config_files_cannot_leave_the_config_directory() -> Result<(), TestkitError> {
        let source_root = tempfile::tempdir()?;
        std::fs::write(source_root.path().join("override.yml"), "version: 1\n")?;
        let paths = fixture_paths_for_tests()?;
        for destination in ["../escape.yml", "/tmp/escape.yml", ""] {
            let files = [ExtraConfigFile { source: "override.yml".to_owned(), destination: destination.to_owned() }];
            assert!(
                paths.copy_extra_config_files(&files, source_root.path()).is_err(),
                "destination {destination:?} must be rejected"
            );
        }
        Ok(())
    }

    #[test]
    fn extra_config_file_sources_cannot_leave_the_scenario_directory() -> Result<(), TestkitError> {
        let source_root = tempfile::tempdir()?;
        let paths = fixture_paths_for_tests()?;
        for source in ["../escape.yml", "/etc/hostname", ""] {
            let files = [ExtraConfigFile { source: source.to_owned(), destination: "failover.d/a.yml".to_owned() }];
            assert!(
                paths.copy_extra_config_files(&files, source_root.path()).is_err(),
                "source {source:?} must be rejected"
            );
        }
        Ok(())
    }

    #[test]
    fn missing_extra_config_file_source_is_a_configuration_error() -> Result<(), TestkitError> {
        let source_root = tempfile::tempdir()?;
        let paths = fixture_paths_for_tests()?;
        let files = [ExtraConfigFile { source: "absent.yml".to_owned(), destination: "failover.d/a.yml".to_owned() }];
        assert!(matches!(
            paths.copy_extra_config_files(&files, source_root.path()),
            Err(TestkitError::Configuration(message)) if message.contains("absent.yml")
        ));
        Ok(())
    }

    #[test]
    fn failover_inputs_render_one_member_account_input_each_and_enable_the_target() {
        let names = ["input-a".to_owned(), "input-b".to_owned()];
        let plan = FixtureInputPlan { failover_inputs: &names, ..Default::default() };
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            None,
            &crate::config::FixtureStreamOptions::default(),
            false,
            &plan,
        );

        assert!(source.contains("  - name: 'input-a'\n    type: xtream\n"), "{source}");
        assert!(source.contains("username: 'input-a'"), "{source}");
        assert!(source.contains("username: 'input-b'"), "{source}");
        assert!(source.contains("  - inputs:\n      - 'input-a'\n      - 'input-b'\n    targets:"), "{source}");
        assert!(source.contains("failover_groups:\n            enabled: true\n"), "{source}");
        assert!(!source.contains("testkit-origin"), "{source}");
    }

    #[test]
    fn provider_pool_alias_uses_its_own_origin_base() {
        let policy = PolicyContract {
            provider_pool: vec![
                crate::config::ProviderPoolAccount { name: "account-a".to_owned(), max_connections: 1, priority: None },
                crate::config::ProviderPoolAccount { name: "account-b".to_owned(), max_connections: 1, priority: None },
            ],
            ..Default::default()
        };
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            Some(&policy),
            &crate::config::FixtureStreamOptions::default(),
            false,
            &FixtureInputPlan::default(),
        );

        assert!(source.contains("    url: http://127.0.0.1:9910\n    username: 'account-a'"), "{source}");
        assert!(
            source.contains("        url: http://localhost:9910\n        username: 'account-b'"),
            "a distinct alias base is what lets the SUT map an alias URL back to the root account: {source}"
        );
    }

    #[test]
    fn render_config_points_at_the_fixture_mapping_file() -> Result<(), TestkitError> {
        let root = Path::new("/tmp/testkit-run");
        let cfg = render_config(SocketAddr::from(([127, 0, 0, 1], 8901)), root, root, root, root, root, None)?;
        let mapping = root.join("mapping.yml");
        assert!(cfg.contains(&format!("mapping_path: '{}'\n", mapping.to_string_lossy())), "{cfg}");
        Ok(())
    }

    #[test]
    fn single_input_fixture_keeps_failover_groups_off() {
        let source = render_sources(
            "run",
            "127.0.0.1:9910".parse().unwrap(),
            &HashMap::new(),
            None,
            &crate::config::FixtureStreamOptions::default(),
            false,
            &xtream_input(),
        );
        assert!(source.contains("      - testkit-origin\n"), "{source}");
        assert!(!source.contains("failover_groups"), "{source}");
    }

    #[test]
    fn render_config_user_ui_enabled_override() -> Result<(), TestkitError> {
        let dummy_addr = SocketAddr::from(([127, 0, 0, 1], 8901));
        let path = Path::new("/tmp");

        let mut policy = PolicyContract { player_api: Some(true), ..Default::default() };
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(cfg.contains("web_ui:\n  enabled: true\n  user_ui_enabled: true\n"));

        policy.user_ui_enabled = Some(false);
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(cfg.contains("web_ui:\n  enabled: true\n  user_ui_enabled: false\n"));

        policy.player_api = None;
        policy.user_ui_enabled = Some(true);
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(cfg.contains("web_ui:\n  enabled: true\n  user_ui_enabled: true\n"));
        Ok(())
    }

    #[test]
    fn render_config_player_api_enabled_present_only_when_set() -> Result<(), TestkitError> {
        let dummy_addr = SocketAddr::from(([127, 0, 0, 1], 8901));
        let path = Path::new("/tmp");

        let mut policy = PolicyContract { player_api: Some(true), ..Default::default() };
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(!cfg.contains("player_api_enabled"));

        policy.player_api_enabled = Some(true);
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(cfg.contains("web_ui:\n  enabled: true\n  user_ui_enabled: true\n  player_api_enabled: true\n"));

        policy.player_api_enabled = Some(false);
        let cfg = render_config(dummy_addr, path, path, path, path, path, Some(&policy))?;
        assert!(cfg.contains("web_ui:\n  enabled: true\n  user_ui_enabled: true\n  player_api_enabled: false\n"));
        Ok(())
    }

    #[test]
    fn render_api_proxy_renders_api_enabled_and_valid_yaml() -> Result<(), TestkitError> {
        let dummy_addr = SocketAddr::from(([127, 0, 0, 1], 8901));
        let policy = PolicyContract {
            users: HashMap::from([(
                "viewer".to_owned(),
                crate::config::UserPolicy {
                    max_connections: 1,
                    soft_connections: 0,
                    filter: None,
                    ui_enabled: Some(false),
                    player_features: Some(crate::config::UserPlayerFeatures {
                        api_enabled: Some(true),
                        ..Default::default()
                    }),
                },
            )]),
            player_api: Some(true),
            ..Default::default()
        };
        let proxy = render_api_proxy(dummy_addr, Some(&policy));
        assert!(proxy.contains("        ui_enabled: false\n"));
        assert!(proxy.contains("        player_features:\n          api_enabled: true\n"));
        let _: serde_json::Value =
            serde_saphyr::from_str(&proxy).map_err(|e| TestkitError::Configuration(e.to_string()))?;
        Ok(())
    }
}
