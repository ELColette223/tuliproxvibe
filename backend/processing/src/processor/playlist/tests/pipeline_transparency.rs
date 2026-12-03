use super::{playlist_update_run_result, report_input_job_completion, InputJobState, PlaylistRunCollectSink};
use shared::{
    error::TuliproxError,
    model::{
        EventMessage, InputRefreshPolicy, PlaylistUpdateClusterDecision, PlaylistUpdateClusterTelemetry,
        PlaylistUpdateDataSource, PlaylistUpdateInputTelemetry, PlaylistUpdateRunId, PlaylistUpdateRunOrder,
        PlaylistUpdateState, XtreamCluster,
    },
};

#[test]
fn playlist_update_run_input_completion_uses_existing_success_partial_failure_classification() {
    let success = playlist_update_run_result(1, InputJobState::Ready, Vec::new(), false);
    let rejection = playlist_update_run_result(2, InputJobState::Ready, Vec::new(), true);
    let failure = playlist_update_run_result(
        4,
        InputJobState::Ready,
        vec![TuliproxError::RepositoryPlaylist("technical".to_string())],
        false,
    );

    assert_eq!(success.update_state(), PlaylistUpdateState::Success);
    assert_eq!(rejection.update_state(), PlaylistUpdateState::Partial);
    assert_eq!(failure.update_state(), PlaylistUpdateState::Failure);
}

#[test]
fn pipeline_transparency_input_completion_reuses_correlated_progress_event_for_typed_telemetry() {
    let events = PlaylistRunCollectSink::default();
    let run_id = PlaylistUpdateRunId::from("pipeline-transparency-run");
    let execution_order = PlaylistUpdateRunOrder::from(19);
    let mut result = playlist_update_run_result(7, InputJobState::Ready, Vec::new(), true);
    let telemetry = PlaylistUpdateInputTelemetry {
        refresh_policy: InputRefreshPolicy::NORMAL,
        source: None,
        clusters: vec![PlaylistUpdateClusterTelemetry {
            cluster: XtreamCluster::Video,
            requested: true,
            source: Some(PlaylistUpdateDataSource::Provider),
            baseline_count: Some(12_543),
            candidate_count: Some(217),
            active_count: Some(12_543),
            threshold: Some(90),
            quality: Some(1),
            decision: Some(PlaylistUpdateClusterDecision::Rejected),
            technical_state: None,
        }],
    };
    result.input_telemetry = Some(telemetry.clone());

    report_input_job_completion(&events, &run_id, execution_order, &result);

    let emitted = events.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let EventMessage::PlaylistUpdateProgress(progress) = &emitted[0] else {
        panic!("expected existing playlist progress event");
    };
    assert_eq!(progress.run_id.as_ref(), Some(&run_id));
    assert_eq!(progress.execution_order, Some(execution_order));
    assert_eq!(progress.input_id, Some(7));
    assert_eq!(progress.state, Some(PlaylistUpdateState::Partial));
    assert_eq!(progress.input_telemetry, Some(telemetry));
}

#[test]
fn playlist_update_run_technical_failure_progress_is_correlated_sanitized_and_input_scoped() {
    let events = PlaylistRunCollectSink::default();
    let run_id = PlaylistUpdateRunId::from("processing-run");
    let execution_order = PlaylistUpdateRunOrder::from(17);
    let failed = playlist_update_run_result(
        7,
        InputJobState::Failed,
        vec![TuliproxError::RepositoryPlaylist("https://user:secret@provider.example/playlist".to_string())],
        false,
    );
    let succeeded = playlist_update_run_result(8, InputJobState::Ready, Vec::new(), false);

    report_input_job_completion(&events, &run_id, execution_order, &failed);
    report_input_job_completion(&events, &run_id, execution_order, &succeeded);

    let emitted = events.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let progress = emitted
        .iter()
        .filter_map(|event| match event {
            EventMessage::PlaylistUpdateProgress(progress) => Some(progress),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(progress.len(), 2);
    assert!(progress.iter().all(|event| event.run_id.as_ref() == Some(&run_id)));
    assert!(progress.iter().all(|event| event.execution_order == Some(execution_order)));
    assert_eq!(progress[0].input_id, Some(7));
    assert_eq!(progress[0].state, Some(PlaylistUpdateState::Failure));
    assert_eq!(progress[0].message, "Input 'input-7' failed during update");
    assert!(!progress[0].message.contains("secret"));
    assert!(!progress[0].message.contains("previous accepted data"));
    assert_eq!(progress[1].input_id, Some(8));
    assert_eq!(progress[1].state, Some(PlaylistUpdateState::Success));
    assert!(!progress[1].message.contains("failed during update"));
}
