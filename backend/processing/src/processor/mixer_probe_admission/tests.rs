use super::{MixerProbeAdmission, MixerProbeAdmissionError};
use arc_swap::ArcSwap;
use shared::model::{CapacityTier, ConfigPaths, InputType, ReverseProxyConfigDto, StreamConfigDto};
use std::{
    cell::Cell,
    io::ErrorKind,
    net::{SocketAddr, TcpListener},
    sync::Arc,
};
use tuliprox_core::model::{
    AppConfig, Config, ConfigInput, ConfigInputAlias, MediaToolCapabilities, ReverseProxyConfig, SourcesConfig,
};
use tuliprox_session::{ActiveProviderManager, ConnectionKind, EventManager, ManagedProviderHandle};

thread_local! {
    // Capture only this test thread; other real manager fixtures can run in parallel.
    static CREDENTIAL_LOGGED: Cell<Option<bool>> = const { Cell::new(None) };
}

struct CredentialLogCheck;

impl log::Log for CredentialLogCheck {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool { CREDENTIAL_LOGGED.get().is_some() }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let message = record.args().to_string();
            if ["fixture-root-user", "fixture-root-password"].iter().any(|credential| message.contains(credential)) {
                CREDENTIAL_LOGGED.set(Some(true));
            }
        }
    }

    fn flush(&self) {}
}

fn input() -> ConfigInput {
    ConfigInput {
        id: 1,
        name: "mixer-probe-root".into(),
        url: "http://mixer-root.invalid".into(),
        username: Some("fixture-root-user".into()),
        password: Some("fixture-root-password".into()),
        input_type: InputType::Xtream,
        enabled: true,
        max_connections: 1,
        ..ConfigInput::default()
    }
}

fn input_with_alias() -> ConfigInput {
    ConfigInput {
        aliases: Some(vec![ConfigInputAlias {
            id: 2,
            name: "mixer-probe-alias".into(),
            url: "http://mixer-alias.invalid".into(),
            username: Some("fixture-alias-user".into()),
            password: Some("fixture-alias-password".into()),
            enabled: true,
            max_connections: 1,
            priority: 1,
            exp_date: None,
        }]),
        ..input()
    }
}

fn manager(input: &ConfigInput) -> Arc<ActiveProviderManager> {
    let dto = ReverseProxyConfigDto {
        stream: Some(StreamConfigDto { grace_period_millis: 2_000, ..StreamConfigDto::default() }),
        ..ReverseProxyConfigDto::default()
    };
    let config = Config { reverse_proxy: Some(ReverseProxyConfig::from(&dto)), ..Config::default() };
    let sources = SourcesConfig { inputs: vec![Arc::new(input.clone())], ..SourcesConfig::default() };
    let app = AppConfig {
        config: Arc::new(ArcSwap::from_pointee(config)),
        sources: Arc::new(ArcSwap::from_pointee(sources)),
        hdhomerun: Arc::default(),
        plugins: Arc::default(),
        api_proxy: Arc::default(),
        file_locks: Arc::default(),
        paths: Arc::new(ArcSwap::from_pointee(ConfigPaths {
            home_path: String::new(),
            config_path: String::new(),
            storage_path: String::new(),
            config_file_path: String::new(),
            sources_file_path: String::new(),
            mapping_file_path: None,
            mapping_files_used: None,
            template_file_path: None,
            template_files_used: None,
            failover_file_path: None,
            api_proxy_file_path: String::new(),
            custom_stream_response_path: None,
        })),
        custom_stream_response: Arc::default(),
        access_token_secret: [0; 32],
        encrypt_secret: [0; 16],
        media_tools: Arc::new(MediaToolCapabilities::new()),
        failover: Arc::default(),
    };
    Arc::new(ActiveProviderManager::new(&app, &Arc::new(EventManager::new())))
}

fn hold(
    manager: &Arc<ActiveProviderManager>,
    input: &ConfigInput,
    port: u16,
    kind: ConnectionKind,
) -> ManagedProviderHandle {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let handle = manager
        .try_acquire_connection_no_preempt(&input.name, false, &addr, 0, kind, None)
        .expect("fixture should have a free slot");
    ManagedProviderHandle::new(Arc::clone(manager), handle)
}

#[test]
fn holds_one_root_slot_until_drop_without_connecting() {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).expect("loopback listener");
    listener.set_nonblocking(true).expect("nonblocking listener");
    let input = ConfigInput { url: format!("http://{}", listener.local_addr().expect("listener address")), ..input() };
    let manager = manager(&input);

    let admission = MixerProbeAdmission::acquire(&manager, &input).expect("root should be admitted");
    assert_eq!(admission.provider().name.as_ref(), "mixer-probe-root");
    assert_eq!(admission.provider().account_identity(), input.account_identity());
    assert_eq!(manager.get_provider_connections_count(), 1);
    drop(admission);
    assert_eq!(manager.get_provider_connections_count(), 0);
    assert!(
        matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock),
        "expected zero provider connections"
    );
}

#[test]
fn does_not_log_account_credentials_at_debug_level() {
    static LOGGER: CredentialLogCheck = CredentialLogCheck;
    log::set_logger(&LOGGER).expect("test logger should install");
    log::set_max_level(log::LevelFilter::Debug);
    CREDENTIAL_LOGGED.set(Some(false));

    let input = input();
    let manager = manager(&input);
    let admission = MixerProbeAdmission::acquire(&manager, &input);
    drop(admission.expect("root should be admitted"));

    let credential_logged = CREDENTIAL_LOGGED.replace(None);
    log::set_max_level(log::LevelFilter::Off);
    assert_eq!(credential_logged, Some(false), "provider credentials must not be logged");
}

#[test]
fn carries_the_allocation_cancellation_token() {
    let input = input();
    let manager = manager(&input);
    let admission = MixerProbeAdmission::acquire(&manager, &input).expect("root should be admitted");
    assert!(!admission.cancel_token().is_cancelled());
    manager.shutdown();
    assert!(admission.cancel_token().is_cancelled());
}

#[test]
fn returns_the_actual_alias_and_its_fingerprint_when_the_root_is_full() {
    let input = input_with_alias();
    let manager = manager(&input);
    let _root = hold(&manager, &input, 1, ConnectionKind::Normal);
    let expected = input.alias_by_name("mixer-probe-alias").expect("fixture alias").account_identity();

    let admission = MixerProbeAdmission::acquire(&manager, &input).expect("free alias should be admitted");
    assert_eq!(admission.provider().name.as_ref(), "mixer-probe-alias");
    assert_eq!(admission.provider().account_identity(), expected);
    assert_eq!(manager.get_provider_connections_count(), 2);
    drop(admission);
    assert_eq!(manager.get_provider_connections_count(), 1);
}

#[test]
fn full_lineup_does_not_take_grace_or_preempt_a_soft_allocation() {
    let input = input_with_alias();
    let manager = manager(&input);
    let root = hold(&manager, &input, 1, ConnectionKind::Normal);
    let alias = hold(&manager, &input, 2, ConnectionKind::Soft);
    assert_eq!(manager.capacity_probe(&input.name, 127, ConnectionKind::Normal, None, &[]), CapacityTier::Grace);

    assert!(matches!(MixerProbeAdmission::acquire(&manager, &input), Err(MixerProbeAdmissionError::Unavailable)));
    assert!(!root.handle().and_then(|handle| handle.cancel_token.as_ref()).expect("root token").is_cancelled());
    assert!(!alias.handle().and_then(|handle| handle.cancel_token.as_ref()).expect("alias token").is_cancelled());
    assert_eq!(manager.get_provider_connections_count(), 2);
}

#[test]
fn rejects_rotated_root_credentials_and_releases_the_slot() {
    let input = input();
    let manager = manager(&input);
    let stale = ConfigInput { password: Some("fixture-stale-password".into()), ..input.clone() };

    assert!(matches!(MixerProbeAdmission::acquire(&manager, &stale), Err(MixerProbeAdmissionError::ProviderMismatch)));
    assert_eq!(manager.get_provider_connections_count(), 0);
    assert!(MixerProbeAdmission::acquire(&manager, &input).is_ok());
}

#[test]
fn rejects_a_removed_alias_even_if_its_fingerprint_matches_the_root() {
    let mut input = input_with_alias();
    let alias = &mut input.aliases.as_mut().expect("fixture aliases")[0];
    alias.url.clone_from(&input.url);
    alias.username.clone_from(&input.username);
    alias.password.clone_from(&input.password);
    let manager = manager(&input);
    let _root = hold(&manager, &input, 1, ConnectionKind::Normal);
    let without_alias = ConfigInput { aliases: None, ..input.clone() };

    assert!(matches!(
        MixerProbeAdmission::acquire(&manager, &without_alias),
        Err(MixerProbeAdmissionError::ProviderMismatch)
    ));
    assert_eq!(manager.get_provider_connections_count(), 1);
    assert!(MixerProbeAdmission::acquire(&manager, &input).is_ok());
}

#[test]
fn rejects_an_unusable_alias_in_the_snapshot_and_releases_the_slot() {
    let input = input_with_alias();
    let manager = manager(&input);
    let _root = hold(&manager, &input, 1, ConnectionKind::Normal);
    let mut disabled = input.clone();
    disabled.aliases.as_mut().expect("fixture aliases")[0].enabled = false;
    let mut expired = input.clone();
    expired.aliases.as_mut().expect("fixture aliases")[0].exp_date = Some(0);

    for snapshot in [disabled, expired] {
        assert!(matches!(
            MixerProbeAdmission::acquire(&manager, &snapshot),
            Err(MixerProbeAdmissionError::ProviderMismatch)
        ));
        assert_eq!(manager.get_provider_connections_count(), 1);
    }
}

#[test]
fn rejects_a_disabled_input_even_with_an_eligible_alias() {
    let input = input_with_alias();
    let manager = manager(&input);
    let disabled = ConfigInput { enabled: false, ..input };

    assert!(matches!(
        MixerProbeAdmission::acquire(&manager, &disabled),
        Err(MixerProbeAdmissionError::IneligibleInput)
    ));
    assert_eq!(manager.get_provider_connections_count(), 0);
}

#[test]
fn rejects_an_input_with_no_usable_account() {
    let input = input();
    let manager = manager(&input);
    let excluded = ConfigInput { account_disabled: true, ..input.clone() };
    let expired = ConfigInput { exp_date: Some(0), ..input };

    for snapshot in [excluded, expired] {
        assert!(matches!(
            MixerProbeAdmission::acquire(&manager, &snapshot),
            Err(MixerProbeAdmissionError::IneligibleInput)
        ));
        assert_eq!(manager.get_provider_connections_count(), 0);
    }
}
