use super::{
    activate_session_before_stream_open_with_playback_id, effective_playback_id_for_user, get_stream_throttle,
    is_socket_bound_playback_session, is_throttled_stream, prepare_stream_metering, record_connect_failed_attempt,
    release_reservation_and_exhausted_response, stream_admission_rejected_response, try_unwrap_body,
    ConnectFailedAttempt, PlaybackRequestClass, SessionActivationRequest,
};
use crate::{
    api::model::{
        create_active_client_stream, create_custom_video_stream_response, AppState, CustomVideoStreamType,
        StreamDetails, ThrottledStream,
    },
    auth::Fingerprint,
    model::{ConfigInput, GracePeriodOptions, ProxyUserCredentials},
    utils::async_file_reader,
};
use axum::{
    body::Body,
    http::{header, HeaderMap, Response, StatusCode},
    response::IntoResponse,
};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use log::{error, info};
use shared::{
    model::{ConnectFailureReason, FailureStage, StreamChannel, UserConnectionPermission, VirtualId},
    utils::{extract_extension_from_url, human_readable_kbps},
};
use std::{path::Path, sync::Arc};
use tokio_util::io::ReaderStream;

#[allow(clippy::missing_panics_doc)]
pub async fn serve_file(file_path: &Path, mime_type: String, cache_control: Option<&str>) -> impl IntoResponse + Send {
    match tokio::fs::try_exists(file_path).await {
        Ok(exists) => {
            if !exists {
                return StatusCode::NOT_FOUND.into_response();
            }
        }
        Err(err) => {
            error!("Failed to open file {}, {err:?}", file_path.display());
            return StatusCode::NOT_FOUND.into_response();
        }
    }

    match tokio::fs::File::open(file_path).await {
        Ok(file) => {
            let last_modified = file.metadata().await.ok().and_then(|m| m.modified().ok()).map(|m| {
                let dt: DateTime<Utc> = m.into();
                dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
            });

            let reader = async_file_reader(file);
            let stream = ReaderStream::new(reader);
            let body = Body::from_stream(stream);

            let mut builder = axum::response::Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime_type)
                .header(header::CACHE_CONTROL, cache_control.unwrap_or("no-cache"));

            if let Some(lm) = last_modified {
                builder = builder.header(header::LAST_MODIFIED, lm);
            }

            try_unwrap_body!(builder.body(body))
        }
        Err(_) => internal_server_error!(),
    }
}

/// Refuses a local-file request whose user has no free connection, before any file is opened.
///
/// A session that may reopen past the limit continues as `Allowed`, which is the
/// same decision a fresh request would get.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn admit_local_file_connection(
    fingerprint: &Fingerprint,
    app_state: &Arc<AppState>,
    pli: &StreamChannel,
    req_headers: &HeaderMap,
    input: &ConfigInput,
    user: &ProxyUserCredentials,
    connection_permission: UserConnectionPermission,
    playback_session_token: Option<&str>,
) -> Result<UserConnectionPermission, Box<Response<Body>>> {
    if connection_permission != UserConnectionPermission::Exhausted {
        return Ok(connection_permission);
    }
    let allow_session_reopen = if let Some(session_token) = playback_session_token {
        user.max_connections > 0
            && app_state
                .active_users
                .connection_permission_for_session(
                    &user.username,
                    user.max_connections,
                    user.soft_connections,
                    session_token,
                )
                .await
                != UserConnectionPermission::Exhausted
    } else {
        false
    };
    if allow_session_reopen {
        return Ok(UserConnectionPermission::Allowed);
    }
    record_connect_failed_attempt(ConnectFailedAttempt {
        app_state,
        fingerprint,
        user,
        stream_channel: pli.clone(),
        provider_name: input.name.clone(),
        req_headers,
        reason: ConnectFailureReason::UserConnectionsExhausted,
        failure_stage: FailureStage::Admission,
    });
    Err(Box::new(
        create_custom_video_stream_response(
            &app_state.provider_stream_ctx(),
            &fingerprint.addr,
            CustomVideoStreamType::UserConnectionsExhausted,
        )
        .into_response(),
    ))
}

/// Registers a local-file byte stream with the session, connection and metering state.
///
/// The returned stream owns the registration: dropping it releases the user
/// connection and the active stream. A user that lost the slot meanwhile gets the
/// exhausted response instead of bytes.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn activate_local_file_stream(
    app_state: &Arc<AppState>,
    fingerprint: &Fingerprint,
    pli: &StreamChannel,
    req_headers: &HeaderMap,
    input: &ConfigInput,
    user: &ProxyUserCredentials,
    connection_permission: UserConnectionPermission,
    connection_kind: crate::api::model::ConnectionKind,
    playback_session_token: Option<&str>,
    request_class: Option<PlaybackRequestClass>,
    stream: crate::api::model::BoxedProviderStream,
) -> Result<crate::api::model::BoxedProviderStream, Box<Response<Body>>> {
    let grace_admitted = connection_permission == UserConnectionPermission::GracePeriod;
    let socket_bound = is_socket_bound_playback_session(pli.item_type, extract_extension_from_url(&pli.url));
    let playback_id = effective_playback_id_for_user(&app_state.app_config.config.load(), user, req_headers);
    let admission = if let Some(session_token) = playback_session_token {
        activate_local_file_session(
            app_state,
            SessionActivationRequest {
                fingerprint,
                input,
                user,
                session_token,
                request_class,
                virtual_id: VirtualId::new(pli.virtual_id),
                item_type: pli.item_type,
                stream_url: &pli.url,
                connection_permission,
                connection_kind,
                granted_grace_mode: None,
                socket_bound,
            },
            playback_id,
        )
        .await?
    } else {
        LocalFileStreamAdmission {
            grace_mode: None,
            placeholder_identity: None,
            connection_permission,
            connection_kind,
        }
    };
    let LocalFileStreamAdmission { grace_mode, mut placeholder_identity, connection_permission, connection_kind } =
        admission;
    let (grace_period_options, resolved_connection_kind) = resolve_local_file_stream_options(
        app_state,
        user,
        playback_session_token,
        connection_permission,
        connection_kind,
        grace_mode,
    )
    .await;
    if let Some(session_token) = playback_session_token {
        let session_params = crate::api::model::CreateUserSessionParams {
            user,
            session_token,
            virtual_id: pli.virtual_id,
            provider: input.name.as_ref(),
            stream_url: &pli.url,
            addr: &fingerprint.addr,
            connection_permission,
            connection_kind: Some(resolved_connection_kind),
            socket_bound,
        };
        placeholder_identity =
            register_local_file_session(app_state, session_params, placeholder_identity, playback_id)
                .await
                .map_err(|error| Box::new(stream_admission_rejected_response(error, &user.username)))?;
    }
    let metering = prepare_stream_metering(app_state, &pli.url, false, true, false);
    let mut stream_details = StreamDetails::from_stream(stream, grace_period_options);
    if let Some(identity) = placeholder_identity {
        let limits_enabled = app_state.app_config.config.load().user_access_control
            && (user.max_connections > 0 || user.soft_connections > 0);
        stream_details.session_registration = Some(tuliprox_session::PlaybackSessionRegistration {
            identity,
            enforce_limits: limits_enabled,
            grace_admitted,
        });
    }
    let outcome = create_active_client_stream(crate::api::model::ActiveClientStreamParams {
        stream_details,
        app_state,
        user,
        connection_permission,
        connection_kind: resolved_connection_kind,
        fingerprint,
        stream_channel: pli.clone(),
        socket_bound,
        session_token: playback_session_token,
        req_headers,
        meter_uid: metering.meter_uid,
        meter_stream: metering.meter_stream,
        group_failover: None,
    })
    .await
    .map_err(|error| Box::new(stream_admission_rejected_response(error, &user.username)))?;
    Ok(crate::api::model::ActiveClientStreamOutcome::into_stream(outcome))
}

/// Values an activated local-file session contributes to its stream registration.
struct LocalFileStreamAdmission {
    grace_mode: Option<crate::api::model::GraceMode>,
    placeholder_identity: Option<tuliprox_session::SessionIdentity>,
    connection_permission: UserConnectionPermission,
    connection_kind: crate::api::model::ConnectionKind,
}

/// Activates the local-file playback session before its first byte is served.
///
/// Returns the admission values the stream registration needs. A session that lost its slot
/// during activation is answered with the exhausted response instead.
async fn activate_local_file_session(
    app_state: &Arc<AppState>,
    request: SessionActivationRequest<'_>,
    playback_id: Option<&str>,
) -> Result<LocalFileStreamAdmission, Box<Response<Body>>> {
    let fingerprint = request.fingerprint;
    let user = request.user;
    let session_token = request.session_token;
    let fallback_kind = request.connection_kind;
    let activation = activate_session_before_stream_open_with_playback_id(app_state, request, playback_id).await;
    let connection_permission = activation.admission.permission();
    let connection_kind = activation.admission.kind().unwrap_or(fallback_kind);
    if connection_permission == UserConnectionPermission::Exhausted {
        let response = release_reservation_and_exhausted_response(
            app_state,
            user,
            session_token,
            activation.placeholder_transition_version,
            activation.admission.is_reentry_suppressed(),
            fingerprint,
        )
        .await;
        return Err(Box::new(response));
    }
    Ok(LocalFileStreamAdmission {
        grace_mode: activation.grace_mode,
        placeholder_identity: activation.placeholder_identity,
        connection_permission,
        connection_kind,
    })
}

/// Resolves the grace period options and connection kind for an activated local-file stream.
///
/// A stream outside the grace period runs without a grace window. A session that already stores
/// a connection kind keeps it.
async fn resolve_local_file_stream_options(
    app_state: &Arc<AppState>,
    user: &ProxyUserCredentials,
    playback_session_token: Option<&str>,
    connection_permission: UserConnectionPermission,
    connection_kind: crate::api::model::ConnectionKind,
    grace_mode: Option<crate::api::model::GraceMode>,
) -> (GracePeriodOptions, crate::api::model::ConnectionKind) {
    let mut grace_period_options = app_state.get_grace_options();
    if connection_permission != UserConnectionPermission::GracePeriod {
        grace_period_options.period_millis = 0;
    }
    if let Some(resolved_mode) = grace_mode {
        grace_period_options.hold_stream = matches!(resolved_mode, crate::api::model::GraceMode::Hold);
    }
    let resolved_connection_kind = if let Some(session_token) = playback_session_token {
        app_state
            .active_users
            .get_and_update_user_session(&user.username, session_token)
            .await
            .and_then(|session| session.connection_kind)
            .unwrap_or(connection_kind)
    } else {
        connection_kind
    };
    (grace_period_options, resolved_connection_kind)
}

/// Registers the activated local-file session and returns its refreshed placeholder identity.
///
/// An unfenced registration never fails. A refresh that no longer matches the placeholder is
/// rejected.
async fn register_local_file_session(
    app_state: &Arc<AppState>,
    session_params: crate::api::model::CreateUserSessionParams<'_>,
    placeholder_identity: Option<tuliprox_session::SessionIdentity>,
    playback_id: Option<&str>,
) -> Result<Option<tuliprox_session::SessionIdentity>, crate::api::model::StreamAdmissionError> {
    let Some(identity) = placeholder_identity else {
        let _ = app_state.active_users.create_user_session_with_playback_id(session_params, playback_id).await;
        return Ok(None);
    };
    let Some((_, refreshed_identity)) = app_state
        .active_users
        .create_user_session_checked_with_playback_id(session_params, Some((identity, None)), playback_id)
        .await
    else {
        return Err(crate::api::model::StreamAdmissionError::RegistrationRejected);
    };
    Ok(Some(refreshed_identity))
}

/// Applies the configured stream throttle to a local byte stream.
///
/// Recordings served as Xtream VOD honour the configured `throttle_kbps` setting.
pub(crate) fn apply_stream_throttle(
    app_state: &Arc<AppState>,
    item_type: shared::model::PlaylistItemType,
    stream: crate::api::model::BoxedProviderStream,
) -> crate::api::model::BoxedProviderStream {
    let throttle_kbps = usize::try_from(get_stream_throttle(app_state)).unwrap_or_default();
    if is_throttled_stream(item_type, throttle_kbps) {
        info!("Stream throttling active: {}", human_readable_kbps(u64::try_from(throttle_kbps).unwrap_or_default()));
        ThrottledStream::new(stream, throttle_kbps).boxed()
    } else {
        stream
    }
}
