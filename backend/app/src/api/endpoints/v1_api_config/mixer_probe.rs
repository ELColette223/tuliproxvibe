use crate::api::model::AppState;
use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    Json,
};
use std::sync::Arc;
use tuliprox_repository::resolve_mixer_catalog_candidate;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MixerProbeRequest {
    source_index: usize,
    input: String,
    stream_id: String,
}

// Registered only in the authenticated SourceWrite router. The transport is a
// separate change: a resolvable candidate never opens a connection here.
pub(super) async fn probe_mixer_candidate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(request): Json<MixerProbeRequest>,
) -> StatusCode {
    if !headers.contains_key(header::IF_MATCH) {
        return StatusCode::PRECONDITION_REQUIRED;
    }
    let sources = match state.playlist_sources_for_request(&headers) {
        Ok(sources) => sources,
        Err(status) => return status,
    };
    match resolve_mixer_catalog_candidate(
        &state.app_config,
        &sources,
        request.source_index,
        &request.input,
        &request.stream_id,
    )
    .await
    {
        Ok(Some(_)) => StatusCode::SERVICE_UNAVAILABLE,
        Ok(None) => StatusCode::NOT_FOUND,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}
