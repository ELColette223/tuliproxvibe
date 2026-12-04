use super::{InputJobResult, MetadataUpdateSink, PlaylistProcessingContext};
use crate::input_cache::{resolve_input_storage_path, update_input_status};
use shared::model::{EventSink, PersistedPlaylistUpdateInputResult, PlaylistUpdateState, PluginHost};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) async fn persist_input_job_result<E: EventSink + Clone + 'static, M: MetadataUpdateSink, P: PluginHost>(
    ctx: &PlaylistProcessingContext<E, M, P>,
    result: &InputJobResult,
) {
    // Successful in-run reuse has no new acquisition facts and must not replace the
    // original result (in particular Partial) or advance its completion timestamp.
    let state = result.update_state();
    if result.input_telemetry.is_some() || state == PlaylistUpdateState::Failure {
        persist_input_completion(ctx, result.input_id, &result.input_name, state).await;
    }
}

pub(super) async fn persist_input_completion<E: EventSink + Clone + 'static, M: MetadataUpdateSink, P: PluginHost>(
    ctx: &PlaylistProcessingContext<E, M, P>,
    input_id: u16,
    input_name: &Arc<str>,
    state: PlaylistUpdateState,
) {
    // Same per-input lock and canonical writer as acquisition. Called after its
    // own critical section.
    let _input_lock = ctx.get_input_lock(input_name).await;
    let storage_dir = ctx.config.config.load().storage_dir.clone();
    let path = resolve_input_storage_path(&storage_dir, input_name).await;
    {
        // Shared by source contexts of this run only; never compare with the
        // previous run's persisted result. Weaker/equal completions do not move
        // the timestamp belonging to an already recorded stronger result.
        let mut completions = ctx.input_completions.lock().await;
        if let Some(current) = completions.get(&input_id) {
            use PlaylistUpdateState::{Failure, Partial, Success};
            match (current, state) {
                (Failure, _) | (Partial, Partial | Success) | (Success, Success) => return,
                (Partial, Failure) | (Success, Partial | Failure) => {}
            }
        }
        completions.insert(input_id, state);
    }
    update_input_status(&path, move |status| {
        status.last_input_update = Some(PersistedPlaylistUpdateInputResult {
            state,
            timestamp: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        });
        true
    })
    .await;
}
