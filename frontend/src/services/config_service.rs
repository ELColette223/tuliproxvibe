use crate::{
    error::Error,
    model::WebConfig,
    services::{
        get_base_href, request_get, request_get_meta, request_post, request_post_meta, request_put_meta, AuthService,
        Encoding, EventService,
    },
};
use futures::lock::Mutex;
use futures_signals::signal::{Mutable, SignalExt};
use log::error;
use shared::{
    foundation::{get_filter, prepare_templates, MapperScript},
    model::{
        permission::Permission, ApiProxyConfigDto, AppConfigDto, ConfigDto, ConfigInputDto, IpCheckDto, PlansConfigDto,
        SourcesConfigDto, TargetOutputDto, XtreamLoginInfo, XtreamLoginRequest,
    },
    utils::{
        concat_path, concat_path_leading_slash, HEADER_CONFIG_API_PROXY_REVISION, HEADER_CONFIG_MAIN_REVISION,
        HEADER_CONFIG_SOURCES_REVISION, HEADER_IF_MATCH, HEADER_PLAYLIST_SCOPE_REVISION,
    },
};
use std::{cell::RefCell, fmt, future::Future, rc::Rc};

#[derive(Default, Debug, Clone)]
struct ConfigRevisions {
    main: Option<String>,
    sources: Option<String>,
    playlist_scope: Option<String>,
    api_proxy: Option<String>,
}

#[derive(Clone, serde::Serialize)]
pub struct SetupWebUserCredentialDto {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for SetupWebUserCredentialDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupWebUserCredentialDto").field("username", &self.username).field("password", &"***").finish()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SetupCompleteRequestDto {
    pub app_config: AppConfigDto,
    pub web_users: Vec<SetupWebUserCredentialDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct MixerProbeMetrics {
    pub cached: bool,
    pub measured_at_ms: u64,
    pub throughput_bps: u64,
    pub ttff_ms: u64,
    pub required_bitrate_bps: Option<u64>,
    #[serde(default)]
    pub qos: Option<MixerProbeQos>,
    #[serde(default)]
    pub bitrate_estimated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MixerProbeQos {
    Insufficient,
    Acceptable,
    Good,
}

/// Translate a typed diagnostic without displaying raw upstream or gateway bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MixerProbeFailure {
    StaleScope,
    Forbidden,
    MissingCandidate,
    Busy,
    Unavailable,
    Timeout,
    RedirectRejected(Option<MixerProbeRedirectReason>),
    UpstreamRequest,
    UpstreamStatus(u16),
    IncompleteSample,
    Metadata,
    MetadataTimeout,
    MetadataRedirectRejected(Option<MixerProbeRedirectReason>),
    MetadataUpstreamRequest,
    MetadataUpstreamStatus(u16),
    MetadataIncompleteSample,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MixerProbeRedirectReason {
    LimitOrLoop,
    InvalidLocation,
    DestinationPolicy,
}

#[derive(serde::Deserialize)]
struct MixerProbeErrorBody {
    error: String,
    stage: Option<String>,
    upstream_status: Option<u16>,
    redirect_reason: Option<String>,
}

fn decode_mixer_probe(status: u16, body: &str) -> Result<MixerProbeMetrics, MixerProbeFailure> {
    use MixerProbeFailure as Failure;
    match status {
        200 => return serde_json::from_str(body).map_err(|_| Failure::Failed),
        401 | 403 => return Err(Failure::Forbidden),
        404 => return Err(Failure::MissingCandidate),
        412 | 428 => return Err(Failure::StaleScope),
        429 => return Err(Failure::Busy),
        _ => {}
    }
    let body = serde_json::from_str::<MixerProbeErrorBody>(body).ok();
    let reason = body.as_ref().map(|body| body.error.as_str());
    let metadata = body.as_ref().and_then(|body| body.stage.as_deref()) == Some("metadata");
    let upstream = body.as_ref().and_then(|body| body.upstream_status.filter(|code| (100..=599).contains(code)));
    let redirect_reason = match body.as_ref().and_then(|body| body.redirect_reason.as_deref()) {
        Some("limit_or_loop") => Some(MixerProbeRedirectReason::LimitOrLoop),
        Some("invalid_location") => Some(MixerProbeRedirectReason::InvalidLocation),
        Some("destination_policy") => Some(MixerProbeRedirectReason::DestinationPolicy),
        _ => None,
    };
    Err(match (status, reason, metadata) {
        (503, Some("mixer_probe_cancelled"), _) => Failure::Cancelled,
        (503, _, _) => Failure::Unavailable,
        (504, Some("mixer_probe_timeout"), true) => Failure::MetadataTimeout,
        (504, _, _) => Failure::Timeout,
        (502, Some("mixer_probe_redirect_rejected"), true) => Failure::MetadataRedirectRejected(redirect_reason),
        (502, Some("mixer_probe_redirect_rejected"), false) => Failure::RedirectRejected(redirect_reason),
        (502, Some("mixer_probe_upstream_status"), true) => {
            upstream.map_or(Failure::MetadataUpstreamRequest, Failure::MetadataUpstreamStatus)
        }
        (502, Some("mixer_probe_upstream_status"), false) => {
            upstream.map_or(Failure::UpstreamRequest, Failure::UpstreamStatus)
        }
        (502, Some("mixer_probe_upstream_request"), true) => Failure::MetadataUpstreamRequest,
        (502, Some("mixer_probe_upstream_request"), false) => Failure::UpstreamRequest,
        (502, Some("mixer_probe_incomplete_sample"), true) => Failure::MetadataIncompleteSample,
        (502, Some("mixer_probe_incomplete_sample"), false) => Failure::IncompleteSample,
        (502, Some("mixer_probe_ffprobe"), _) => Failure::Metadata,
        _ => Failure::Failed,
    })
}

#[cfg(test)]
mod mixer_probe_response_tests {
    use super::*;

    #[test]
    fn mixer_probe_metadata_status_retains_stage_and_original_code() {
        assert_eq!(
            decode_mixer_probe(
                502,
                r#"{"error":"mixer_probe_upstream_status","stage":"metadata","upstream_status":404}"#
            ),
            Err(MixerProbeFailure::MetadataUpstreamStatus(404))
        );
        assert_eq!(decode_mixer_probe(404, ""), Err(MixerProbeFailure::MissingCandidate));
        assert_eq!(
            decode_mixer_probe(502, r#"{"error":"mixer_probe_redirect_rejected","stage":"metadata"}"#),
            Err(MixerProbeFailure::MetadataRedirectRejected(None))
        );
        assert_eq!(
            decode_mixer_probe(
                502,
                r#"{"error":"mixer_probe_redirect_rejected","stage":"http","redirect_reason":"limit_or_loop"}"#,
            ),
            Err(MixerProbeFailure::RedirectRejected(Some(MixerProbeRedirectReason::LimitOrLoop)))
        );
        assert_eq!(
            decode_mixer_probe(
                502,
                r#"{"error":"mixer_probe_redirect_rejected","stage":"http","redirect_reason":"private upstream string"}"#,
            ),
            Err(MixerProbeFailure::RedirectRejected(None))
        );
    }

    #[test]
    fn mixer_probe_response_decodes_stage_and_status_without_upstream_text() {
        assert_eq!(
            decode_mixer_probe(502, r#"{"error":"mixer_probe_upstream_status","stage":"http","upstream_status":403}"#),
            Err(MixerProbeFailure::UpstreamStatus(403))
        );
        assert_eq!(
            decode_mixer_probe(504, r#"{"error":"mixer_probe_timeout","stage":"metadata"}"#),
            Err(MixerProbeFailure::MetadataTimeout)
        );
        assert_eq!(decode_mixer_probe(502, r#"{"error":"private upstream body"}"#), Err(MixerProbeFailure::Failed));
        assert_eq!(decode_mixer_probe(429, ""), Err(MixerProbeFailure::Busy));
        assert_eq!(decode_mixer_probe(412, ""), Err(MixerProbeFailure::StaleScope));
    }
}

#[derive(Debug, serde::Serialize)]
struct MixerProbeRequest<'a> {
    source_index: usize,
    input: &'a str,
    stream_id: &'a str,
}

pub struct ConfigService {
    pub ui_config: Rc<WebConfig>,
    auth: Rc<AuthService>,
    pub server_config: RefCell<Option<Rc<AppConfigDto>>>,
    pub api_proxy_config: RefCell<Option<Rc<ApiProxyConfigDto>>>,
    revisions: RefCell<ConfigRevisions>,
    config_channel: Mutable<Option<Rc<AppConfigDto>>>,
    api_proxy_config_channel: Mutable<Option<Rc<ApiProxyConfigDto>>>,
    fetch_lock: Mutex<()>,
    config_path: String,
    api_proxy_config_path: String,
    plans_config_path: String,
    sources_path: String,
    ip_check_path: String,
    batch_input_content_path: String,
    xtream_login_info_path: String,
    geoip_path: String,
    setup_complete_path: String,
    event_service: Rc<EventService>,
}

impl ConfigService {
    pub fn new(config: &WebConfig, auth: Rc<AuthService>, event_service: Rc<EventService>) -> Self {
        let base_href = get_base_href();
        let config_path = concat_path_leading_slash(&base_href, "api/v1/config");
        let api = |endpoint: &str| concat_path_leading_slash(&base_href, &format!("api/v1/{endpoint}"));
        let api_config = |endpoint: &str| concat_path_leading_slash(&config_path, endpoint);
        Self {
            ui_config: Rc::new(config.clone()),
            auth,
            server_config: RefCell::new(None),
            api_proxy_config: RefCell::new(None),
            revisions: RefCell::new(ConfigRevisions::default()),
            config_channel: Mutable::new(None),
            api_proxy_config_channel: Mutable::new(None),
            fetch_lock: Mutex::new(()),
            config_path: config_path.clone(),
            api_proxy_config_path: api_config("apiproxy"),
            plans_config_path: api_config("plans"),
            sources_path: api_config("sources"),
            batch_input_content_path: api_config("batchContent"),
            xtream_login_info_path: api_config("xtream/login-info"),
            ip_check_path: api("ipinfo"),
            geoip_path: api("geoip/update"),
            setup_complete_path: api("setup/complete"),
            event_service,
        }
    }

    pub async fn config_subscribe<F, U>(&self, callback: &mut F)
    where
        U: Future<Output = ()>,
        F: FnMut(Option<Rc<AppConfigDto>>) -> U,
    {
        let fut = self.config_channel.signal_cloned().for_each(callback);
        fut.await;
    }

    pub async fn api_proxy_config_subscribe<F, U>(&self, callback: &mut F)
    where
        U: Future<Output = ()>,
        F: FnMut(Option<Rc<ApiProxyConfigDto>>) -> U,
    {
        let fut = self.api_proxy_config_channel.signal_cloned().for_each(callback);
        fut.await;
    }

    pub async fn get_server_config(&self) -> (Option<Rc<AppConfigDto>>, Option<Rc<ApiProxyConfigDto>>) {
        self.fetch_server_config().await;
        (self.server_config.borrow().clone(), self.api_proxy_config.borrow().clone())
    }

    async fn fetch_server_config(&self) {
        let _fetch = self.fetch_lock.lock().await;

        let can_read_config = self.auth.has_any_permissions(
            Permission::ConfigRead
                | Permission::SourceRead
                | Permission::UserRead
                | Permission::UserWrite
                | Permission::PlaylistRead
                | Permission::PlaylistWrite,
        );
        let can_read_api_proxy =
            self.auth.has_any_permissions(Permission::ConfigRead | Permission::UserRead | Permission::UserWrite);
        let config_response = if can_read_config {
            Some(
                request_get_meta::<AppConfigDto>(
                    &self.config_path,
                    None,
                    None,
                    &[
                        HEADER_CONFIG_MAIN_REVISION,
                        HEADER_CONFIG_SOURCES_REVISION,
                        HEADER_CONFIG_API_PROXY_REVISION,
                        HEADER_PLAYLIST_SCOPE_REVISION,
                    ],
                )
                .await,
            )
        } else {
            None
        };
        let api_proxy_response = if can_read_api_proxy {
            Some(
                request_get_meta::<ApiProxyConfigDto>(
                    &self.api_proxy_config_path,
                    None,
                    None,
                    &[HEADER_CONFIG_API_PROXY_REVISION],
                )
                .await,
            )
        } else {
            None
        };

        let mut revisions = self.revisions.borrow().clone();
        let config_result = match config_response {
            Some(Ok(response)) => {
                revisions.main = response.headers.get(HEADER_CONFIG_MAIN_REVISION).cloned();
                if let Some(rev) = response.headers.get(HEADER_CONFIG_API_PROXY_REVISION) {
                    revisions.api_proxy = Some(rev.clone());
                }
                if let Some(mut app_config) = response.body {
                    revisions.sources = response.headers.get(HEADER_CONFIG_SOURCES_REVISION).cloned();
                    revisions.playlist_scope = response.headers.get(HEADER_PLAYLIST_SCOPE_REVISION).cloned();
                    let templates = {
                        if let Some(template_definition) = app_config.templates.as_mut() {
                            match prepare_templates(&mut template_definition.templates) {
                                Ok(prepared) => Some(prepared),
                                Err(err) => {
                                    error!("Failed to prepare global templates: {err}");
                                    if let Some(templ) = app_config.sources.templates.as_mut() {
                                        match prepare_templates(templ) {
                                            Ok(prepared) => Some(prepared),
                                            Err(fallback_err) => {
                                                error!(
                                                    "Failed to prepare fallback source inline templates: {fallback_err}"
                                                );
                                                None
                                            }
                                        }
                                    } else {
                                        None
                                    }
                                }
                            }
                        } else if let Some(templ) = app_config.sources.templates.as_mut() {
                            match prepare_templates(templ) {
                                Ok(prepared) => Some(prepared),
                                Err(err) => {
                                    error!("Failed to prepare source inline templates: {err}");
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    };

                    for source in &mut app_config.sources.sources {
                        for target in &mut source.targets {
                            let prepared_templates = templates.as_deref();
                            target.filter.t_processing = target.filter.processing.as_deref().and_then(|filter| {
                                get_filter(filter, prepared_templates)
                                    .map_err(|e| error!("Failed to parse target processing filter: {e}"))
                                    .ok()
                            });
                            target.filter.t_persist = target.filter.persist.as_deref().and_then(|filter| {
                                get_filter(filter, prepared_templates)
                                    .map_err(|e| error!("Failed to parse target persist filter: {e}"))
                                    .ok()
                            });
                            if let Some(sort) = target.sort.as_mut() {
                                for rule in &mut sort.rules {
                                    rule.t_filter = get_filter(&rule.filter, prepared_templates)
                                        .map_err(|e| error!("Failed to parse sort rule filter: {e}"))
                                        .ok();
                                }
                            }
                            for output in &mut target.output {
                                match output {
                                    TargetOutputDto::Xtream(o) => {
                                        o.t_filter = o.filter.as_ref().and_then(|flt| {
                                            get_filter(flt, prepared_templates)
                                                .map_err(|e| error!("Failed to parse Xtream output filter: {e}"))
                                                .ok()
                                        });
                                    }
                                    TargetOutputDto::M3u(o) => {
                                        o.t_filter = o.filter.as_ref().and_then(|flt| {
                                            get_filter(flt, prepared_templates)
                                                .map_err(|e| error!("Failed to parse M3U output filter: {e}"))
                                                .ok()
                                        });
                                    }
                                    TargetOutputDto::Strm(o) => {
                                        o.t_filter = o.filter.as_ref().and_then(|flt| {
                                            get_filter(flt, prepared_templates)
                                                .map_err(|e| error!("Failed to parse Strm output filter: {e}"))
                                                .ok()
                                        });
                                    }
                                    TargetOutputDto::Plugin(o) => {
                                        o.t_filter = o.filter.as_ref().and_then(|flt| {
                                            get_filter(flt, prepared_templates)
                                                .map_err(|e| error!("Failed to parse Plugin output filter: {e}"))
                                                .ok()
                                        });
                                    }
                                    TargetOutputDto::HdHomeRun(_) => {}
                                }
                            }
                        }
                    }

                    if let Some(mappings) = app_config.mappings.as_mut() {
                        for mapping in &mut mappings.mappings.mapping {
                            let templates = mapping.templates.as_deref();
                            if let Some(mappers) = mapping.mapper.as_mut() {
                                for mapper in mappers.iter_mut() {
                                    mapper.t_filter = get_filter(mapper.filter.as_str(), templates).ok();
                                    // Rhai scripts are compiled by the backend host; parsing them with the
                                    // mapper DSL here would report every Rhai program as invalid.
                                    mapper.t_script = if mapper.mapper_type.is_dsl() {
                                        MapperScript::parse(&mapper.script, templates).ok()
                                    } else {
                                        None
                                    };
                                }
                            }
                        }
                    }

                    Some(Rc::new(app_config))
                } else {
                    self.server_config.borrow().clone()
                }
            }
            Some(Err(Error::Forbidden(_))) | None => Some(Rc::new(AppConfigDto::default())),
            Some(Err(err)) => {
                error!("{err}");
                self.server_config.borrow().clone()
            }
        };

        let api_proxy_result = match api_proxy_response {
            Some(Ok(response)) => {
                if let Some(rev) = response.headers.get(HEADER_CONFIG_API_PROXY_REVISION) {
                    revisions.api_proxy = Some(rev.clone());
                }
                response.body.map(Rc::new).or_else(|| Some(Rc::new(ApiProxyConfigDto::default())))
            }
            Some(Err(err)) => {
                error!("{err}");
                self.api_proxy_config.borrow().clone()
            }
            None => None,
        };

        self.revisions.replace(revisions);
        self.server_config.replace(config_result.clone());
        self.config_channel.set(config_result);
        self.api_proxy_config.replace(api_proxy_result.clone());
        self.api_proxy_config_channel.set(api_proxy_result);
    }

    pub async fn get_plans_config(&self) -> Option<Rc<PlansConfigDto>> {
        match request_get::<PlansConfigDto>(&self.plans_config_path, None, None).await {
            Ok(dto) => dto.map(Rc::new),
            Err(err) => {
                error!("{err}");
                None
            }
        }
    }

    pub async fn save_plans_config(&self, dto: PlansConfigDto) -> Result<(), Error> {
        self.event_service.set_config_change_message_blocked(true);
        let result = request_put_meta::<PlansConfigDto, ()>(&self.plans_config_path, dto, None, None, None, &[]).await;
        self.event_service.set_config_change_message_blocked(false);
        match result {
            Ok(_) => Ok(()),
            Err(err) => {
                error!("{err}");
                Err(err)
            }
        }
    }

    pub async fn get_ip_info(&self) -> Option<IpCheckDto> {
        request_get::<IpCheckDto>(&self.ip_check_path, None, None).await.unwrap_or_else(|err| {
            error!("{err}");
            None
        })
    }

    pub async fn get_batch_input_content(&self, input: &ConfigInputDto) -> Option<String> {
        let id = input.id.to_string();
        let path = concat_path(&self.batch_input_content_path, &id);
        request_get::<String>(&path, None, Some(Encoding::Text)).await.unwrap_or_else(|err| {
            error!("{err}");
            None
        })
    }

    pub async fn get_xtream_login_info(&self, request: &XtreamLoginRequest) -> Result<XtreamLoginInfo, Error> {
        request_post::<&XtreamLoginRequest, XtreamLoginInfo>(&self.xtream_login_info_path, request, None, None)
            .await
            .map(std::option::Option::unwrap_or_default)
    }

    pub async fn save_config(&self, dto: ConfigDto) -> Result<(), Error> {
        let mut revision = self.revisions.borrow().main.clone();
        if revision.is_none() {
            self.fetch_server_config().await;
            revision = self.revisions.borrow().main.clone();
        }
        let Some(revision) = revision else {
            return Err(Error::PreconditionRequired(
                "Missing config revision. Reload configuration and retry.".to_string(),
            ));
        };

        let path = concat_path(&self.config_path, "main");
        let request_headers = vec![(HEADER_IF_MATCH.to_string(), revision)];
        self.event_service.set_config_change_message_blocked(true);
        match request_post_meta::<ConfigDto, ()>(
            &path,
            dto,
            None,
            None,
            Some(&request_headers),
            &[HEADER_CONFIG_MAIN_REVISION],
        )
        .await
        {
            Ok(response) => {
                if let Some(rev) = response.headers.get(HEADER_CONFIG_MAIN_REVISION) {
                    self.revisions.borrow_mut().main = Some(rev.clone());
                }
                self.event_service.set_config_change_message_blocked(false);
                Ok(())
            }
            Err(err) => {
                self.event_service.set_config_change_message_blocked(false);
                error!("{err}");
                Err(err)
            }
        }
    }

    pub async fn save_api_proxy_config(&self, dto: ApiProxyConfigDto) -> Result<(), Error> {
        let mut revision = self.revisions.borrow().api_proxy.clone();
        if revision.is_none() {
            self.fetch_server_config().await;
            revision = self.revisions.borrow().api_proxy.clone();
        }
        let Some(revision) = revision else {
            return Err(Error::PreconditionRequired(
                "Missing api-proxy revision. Reload configuration and retry.".to_string(),
            ));
        };

        let request_headers = vec![(HEADER_IF_MATCH.to_string(), revision)];
        self.event_service.set_config_change_message_blocked(true);
        match request_put_meta::<ApiProxyConfigDto, ()>(
            &self.api_proxy_config_path,
            dto,
            None,
            None,
            Some(&request_headers),
            &[HEADER_CONFIG_API_PROXY_REVISION],
        )
        .await
        {
            Ok(response) => {
                if let Some(rev) = response.headers.get(HEADER_CONFIG_API_PROXY_REVISION) {
                    self.revisions.borrow_mut().api_proxy = Some(rev.clone());
                }
                self.event_service.set_config_change_message_blocked(false);
                Ok(())
            }
            Err(err) => {
                self.event_service.set_config_change_message_blocked(false);
                error!("{err}");
                Err(err)
            }
        }
    }

    /// Returns the revision paired with the exact configuration delivered to the form.
    pub fn sources_revision_for(&self, config: &Rc<AppConfigDto>) -> Option<String> {
        self.server_config.borrow().as_ref().filter(|current| Rc::ptr_eq(current, config))?;
        self.revisions.borrow().sources.clone()
    }

    pub fn playlist_scope_for(&self, config: &Rc<AppConfigDto>) -> Option<String> {
        self.server_config.borrow().as_ref().filter(|current| Rc::ptr_eq(current, config))?;
        self.revisions.borrow().playlist_scope.clone()
    }

    pub(crate) async fn probe_mixer_candidate(
        &self,
        source_index: usize,
        candidate: &shared::model::MixerLiveCandidateDto,
        revision: String,
        authorization_token: &str,
        signal: &web_sys::AbortSignal,
    ) -> Result<MixerProbeMetrics, MixerProbeFailure> {
        let endpoint = concat_path_leading_slash(&self.config_path, "mixer/probe");
        let payload = MixerProbeRequest { source_index, input: &candidate.input, stream_id: &candidate.stream_id };
        // Pin the bearer checked by the checkout instead of using a token from another tab.
        let response = gloo_net::http::Request::post(&endpoint)
            .header(HEADER_IF_MATCH, &revision)
            .header("Authorization", &format!("Bearer {authorization_token}"))
            .header("Accept", "application/json")
            .abort_signal(Some(signal))
            .json(&payload)
            .map_err(|_| MixerProbeFailure::Failed)?
            .send()
            .await
            .map_err(|_| MixerProbeFailure::Failed)?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        decode_mixer_probe(status, &body)
    }

    pub async fn save_sources(&self, dto: SourcesConfigDto, revision: Option<String>) -> Result<Option<String>, Error> {
        let Some(revision) = revision else {
            return Err(Error::PreconditionRequired(
                "Missing source revision. Reload configuration and retry.".to_string(),
            ));
        };

        let request_headers = vec![(HEADER_IF_MATCH.to_string(), revision)];
        self.event_service.set_config_change_message_blocked(true);
        match request_post_meta::<SourcesConfigDto, ()>(
            &self.sources_path,
            dto,
            None,
            None,
            Some(&request_headers),
            &[HEADER_CONFIG_SOURCES_REVISION],
        )
        .await
        {
            Ok(response) => {
                self.event_service.set_config_change_message_blocked(false);
                Ok(response.headers.get(HEADER_CONFIG_SOURCES_REVISION).cloned())
            }
            Err(err) => {
                self.event_service.set_config_change_message_blocked(false);
                error!("{err}");
                Err(err)
            }
        }
    }

    pub async fn update_geoip(&self) -> Result<Option<()>, Error> {
        request_get::<()>(&self.geoip_path, None, None).await
    }

    pub async fn complete_setup(&self, payload: SetupCompleteRequestDto) -> Result<(), Error> {
        self.event_service.set_config_change_message_blocked(true);
        match request_post::<SetupCompleteRequestDto, ()>(&self.setup_complete_path, payload, None, None).await {
            Ok(_) => {
                self.event_service.set_config_change_message_blocked(false);
                Ok(())
            }
            Err(err) => {
                self.event_service.set_config_change_message_blocked(false);
                error!("{err}");
                Err(err)
            }
        }
    }
}
