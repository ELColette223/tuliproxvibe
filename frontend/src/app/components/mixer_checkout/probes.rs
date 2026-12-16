use super::{
    button,
    state::{ChannelId, CheckoutState, ProbeAttempt, ProbeStatus, SourceChoice},
    CheckoutProps,
};
use crate::{
    hooks::use_service_context,
    i18n::YewI18n,
    model::{mixer_status_model::format_mbps, t_fmt},
    services::{get_token, MixerProbeFailure, MixerProbeMetrics, MixerProbeQos, MixerProbeRedirectReason},
};
use futures::{
    channel::mpsc,
    future::{AbortHandle, Abortable},
    StreamExt,
};
use shared::model::{permission::Permission, AppConfigDto, MixerLiveCandidateDto, MixerLiveChannelDto};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use web_sys::{AbortController, HtmlSelectElement};
use yew::{platform::spawn_local, prelude::*};

const CONCURRENT_PROBES: usize = 4;

#[derive(Clone)]
pub(super) enum ProbeAction {
    Channel(ChannelId),
    Origin(ChannelId, MixerLiveCandidateDto),
}

/// One queue and one browser abort signal per auth/config/Test scope. Unmounting or
/// invalidating this scope stops both queued work and the actual Fetch requests.
#[hook]
pub(super) fn use_mixer_probe_worker(
    state: Rc<RefCell<CheckoutState>>,
    snapshot: Option<Rc<AppConfigDto>>,
    revision: Option<String>,
    sources: Rc<Vec<SourceChoice>>,
    enabled: bool,
) -> Callback<ProbeAction> {
    let services = use_service_context();
    let changed = use_force_update();
    let queue = use_mut_ref(|| None::<mpsc::UnboundedSender<ProbeAttempt>>);
    let session = services.auth.session_generation();
    let token =
        enabled.then(get_token).flatten().filter(|token| services.auth.token_is_current_authenticated_identity(token));
    let key = (
        Rc::as_ptr(&state),
        snapshot.as_ref().map(Rc::as_ptr),
        revision.clone(),
        session,
        token.as_ref().map(|token| blake3::hash(token.as_bytes())),
    );
    {
        let state = state.clone();
        let queue = queue.clone();
        let changed = changed.clone();
        let services = services.clone();
        let revision = revision.clone();
        use_effect_with(key, move |_| {
            // The old worker has been torn down before this scope is installed. Refresh
            // any running labels cleared by that cleanup on a configuration/session change.
            changed.force_update();
            let worker = snapshot.zip(revision).zip(token).and_then(|((snapshot, revision), token)| {
                let controller = AbortController::new().ok()?;
                let signal = controller.signal();
                let (sender, receiver) = mpsc::unbounded::<ProbeAttempt>();
                *queue.borrow_mut() = Some(sender);
                let (abort, registration) = AbortHandle::new_pair();
                // The endpoint rejecting the session or scope invalidates every request still
                // queued for it; stop sending them instead of repeating the same failure.
                let revoked = Rc::new(Cell::new(None::<MixerProbeFailure>));
                let requests = receiver.for_each_concurrent(CONCURRENT_PROBES, {
                    let state = state.clone();
                    move |attempt| {
                        let services = services.clone();
                        let state = state.clone();
                        let changed = changed.clone();
                        let token = token.clone();
                        let snapshot = snapshot.clone();
                        let signal = signal.clone();
                        let revoked = revoked.clone();
                        let matching_revision = attempt.revision == revision;
                        async move {
                            let is_current = || {
                                !signal.aborted()
                                    && matching_revision
                                    && services.auth.session_generation() == session
                                    && services.auth.has_permission(Permission::SourceWrite)
                                    && services.auth.token_is_current_authenticated_identity(&token)
                                    && get_token().as_deref() == Some(token.as_str())
                                    && services.config.playlist_scope_for(&snapshot).as_deref()
                                        == Some(attempt.revision.as_str())
                            };
                            if let Some(failure) = revoked.get() {
                                if state.borrow_mut().complete_probe(&attempt, Err(failure)) {
                                    changed.force_update();
                                }
                                return;
                            }
                            if !is_current() {
                                if state.borrow_mut().complete_probe(&attempt, Err(MixerProbeFailure::StaleScope)) {
                                    changed.force_update();
                                }
                                return;
                            }
                            if !state.borrow_mut().start_probe(&attempt) {
                                return;
                            }
                            changed.force_update();
                            let result = services
                                .config
                                .probe_mixer_candidate(
                                    attempt.source_index,
                                    &attempt.candidate,
                                    attempt.revision.clone(),
                                    &token,
                                    &signal,
                                )
                                .await;
                            let result = if is_current() { result } else { Err(MixerProbeFailure::StaleScope) };
                            if let Err(failure @ (MixerProbeFailure::Forbidden | MixerProbeFailure::StaleScope)) =
                                result
                            {
                                revoked.set(Some(failure));
                            }
                            if state.borrow_mut().complete_probe(&attempt, result) {
                                changed.force_update();
                            }
                        }
                    }
                });
                spawn_local(async move {
                    let _ = Abortable::new(requests, registration).await;
                });
                Some((controller, abort))
            });
            move || {
                queue.borrow_mut().take();
                state.borrow_mut().clear_probes();
                if let Some((controller, abort)) = worker {
                    controller.abort();
                    abort.abort();
                }
            }
        });
    }
    Callback::from(move |action: ProbeAction| {
        if !enabled {
            return;
        }
        let queue = queue.borrow();
        let Some(sender) = queue.as_ref() else { return };
        let (id, origin) = match &action {
            ProbeAction::Channel(id) => (*id, None),
            ProbeAction::Origin(id, origin) => (*id, Some(origin)),
        };
        let mut state = state.borrow_mut();
        let requests = state.queue_probes(id, origin, revision.as_deref(), &sources);
        if !requests.is_empty() {
            for request in requests {
                if sender.unbounded_send(request.clone()).is_err() {
                    state.complete_probe(&request, Err(MixerProbeFailure::Failed));
                }
            }
            changed.force_update();
        }
    })
}

#[derive(Default)]
struct Progress {
    eligible: usize,
    pending: usize,
    finished: usize,
    failed: usize,
}

impl Progress {
    fn for_channel(channel: &MixerLiveChannelDto, state: &CheckoutState, props: &CheckoutProps) -> Self {
        let mut progress = Self::default();
        for origin in &channel.candidates {
            if !state.can_test_candidate(origin, &props.sources) {
                continue;
            }
            progress.eligible += 1;
            match state.probe_status(origin, props.playlist_scope.as_deref(), &props.sources) {
                ProbeStatus::Queued | ProbeStatus::Running => progress.pending += 1,
                ProbeStatus::Ready(_) => progress.finished += 1,
                ProbeStatus::Failed(_) => {
                    progress.finished += 1;
                    progress.failed += 1;
                }
                ProbeStatus::Idle => (),
            }
        }
        progress
    }

    fn label(&self, translate: &YewI18n) -> String {
        t_fmt(
            translate,
            "MIXER_CHECKOUT.PROBE_PROGRESS",
            &[
                ("done", &self.finished.to_string()),
                ("total", &self.eligible.to_string()),
                ("pending", &self.pending.to_string()),
                ("failed", &self.failed.to_string()),
            ],
        )
    }
}

pub(super) fn probe_workspace(
    translate: &YewI18n,
    state: &CheckoutState,
    props: &CheckoutProps,
    select: &Callback<ChannelId>,
    run: &Callback<ProbeAction>,
) -> Html {
    let Some(id) = state.test_channel_id() else {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.NOTHING_TO_TEST")}</p> };
    };
    if state.channels().all(|(_, channel)| channel.candidates.is_empty()) {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.NOTHING_TO_TEST")}</p> };
    }
    if !props.can_probe {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.TEST_UNAVAILABLE")}</p> };
    }
    let Some(revision) = props.playlist_scope.as_deref().filter(|revision| !revision.is_empty()) else {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.PROBE_SCOPE")}</p> };
    };
    let overview = state
        .channels()
        .enumerate()
        .map(|(index, (id, channel))| {
            let name = if channel.name.trim().is_empty() {
                t_fmt(translate, "MIXER_CHECKOUT.UNNAMED_CHANNEL", &[("number", &(index + 1).to_string())])
            } else {
                channel.name.clone()
            };
            (id, channel, name, Progress::for_channel(channel, state, props))
        })
        .collect::<Vec<_>>();
    let Some((_, channel, title, progress)) = overview.iter().find(|(channel_id, ..)| id == *channel_id) else {
        return Html::default();
    };
    let onselect = {
        let select = select.clone();
        let choices =
            overview.iter().map(|(id, ..)| (id.to_string(), *id)).collect::<std::collections::HashMap<_, _>>();
        Callback::from(move |event: Event| {
            let select_element: HtmlSelectElement = event.target_unchecked_into();
            if let Some(id) = choices.get(&select_element.value()).copied() {
                select.emit(id);
            }
        })
    };
    html! {
        <div class="tp__mixer-test">
            <p class="tp__mixer-workspace__hint">{translate.t("MIXER_CHECKOUT.PROBE_HINT")}</p>
            <div class={classes!("tp__mixer-test__layout", (overview.len() > 1).then_some("has-channel-list"))}>
                if overview.len() > 1 {
                    <nav class="tp__mixer-test__nav" aria-label={translate.t("LABEL.CHANNELS")}>
                        <ul class="tp__mixer-test__channels" role="list">
                            {for overview.iter().map(|(channel_id, _, name, progress)| {
                                let channel_id = *channel_id;
                                html! {
                                    <li key={channel_id.to_string()}>
                                        <button type="button" data-mixer-test-channel={channel_id.to_string()}
                                            aria-current={(channel_id == id).then_some("true")}
                                            aria-controls="mixer-test-channel-panel" onclick={select.reform(move |_| channel_id)}>
                                            <strong>{name}</strong><small>{progress.label(translate)}</small>
                                        </button>
                                    </li>
                                }
                            })}
                        </ul>
                        <div class="tp__mixer-test__channel-select">
                            <label for="mixer-test-channel-select">{translate.t("LABEL.CHANNELS")}</label>
                            <select id="mixer-test-channel-select" onchange={onselect}>
                                {for overview.iter().map(|(channel_id, _, name, _)| html! {
                                    <option key={channel_id.to_string()} value={channel_id.to_string()} selected={*channel_id == id}>{name}</option>
                                })}
                            </select>
                        </div>
                    </nav>
                }
                <section class="tp__mixer-test__panel" id="mixer-test-channel-panel" aria-labelledby="mixer-test-channel-title">
                    <header class="tp__mixer-test__header">
                        <div>
                            <h4 id="mixer-test-channel-title">{title}</h4>
                            <p role="status" data-mixer-probe-progress="true">{progress.label(translate)}</p>
                        </div>
                        {button("probe-channel", translate.t("MIXER_CHECKOUT.PROBE_CHANNEL"), true,
                            progress.eligible == 0 || progress.pending != 0,
                            run.reform(move |_| ProbeAction::Channel(id)))}
                    </header>
                    if channel.candidates.is_empty() {
                        <p role="status">{translate.t("MIXER_CHECKOUT.NOTHING_TO_TEST")}</p>
                    } else {
                        <ol class="tp__mixer-test__origins" role="list">
                            {for channel.candidates.iter().enumerate().map(|(index, origin)| {
                                let status = state.probe_status(origin, Some(revision), &props.sources);
                                let available = state.can_test_candidate(origin, &props.sources);
                                let owned = origin.clone();
                                let action = if matches!(status, ProbeStatus::Failed(_) | ProbeStatus::Ready(_)) { "retry-probe" } else { "probe" };
                                let label = if action == "retry-probe" { "LABEL.RETRY" } else { "MIXER_CHECKOUT.PROBE_RUN" };
                                let primary_url = props.config.as_ref().and_then(|config| {
                                    let input = config.sources.inputs.iter().find(|input| input.name == origin.input)?;
                                    shared::model::mixer_primary_address(&input.url)
                                });
                                let details = state.origin_title(origin).map_or_else(
                                    || format!("ID {}", origin.stream_id),
                                    |title| format!("{title} · ID {}", origin.stream_id),
                                );
                                html! {
                                    <li key={format!("{id}:{index}")} class="tp__mixer-test__origin" data-mixer-probe-input={origin.input.to_string()}>
                                        <div class="tp__mixer-test__identity">
                                            <span class="tp__mixer-test__position" aria-hidden="true">{index + 1}</span>
                                            <div><strong>{origin.input.as_ref()}</strong>
                                                if let Some(url) = primary_url { <small>{url}</small> }
                                                <small>{details}</small>
                                            </div>
                                        </div>
                                        {outcome(translate, status, available)}
                                        <div class="tp__mixer-test__action">
                                            if available {
                                                {button(action, translate.t(label), false, status.pending(), run.reform(move |_| ProbeAction::Origin(id, owned.clone())))}
                                            }
                                        </div>
                                    </li>
                                }
                            })}
                        </ol>
                    }
                </section>
            </div>
        </div>
    }
}

fn outcome(translate: &YewI18n, status: ProbeStatus, available: bool) -> Html {
    if let ProbeStatus::Ready(metrics) = status {
        return probe_metrics(translate, metrics);
    }
    let message = if available {
        match status {
            ProbeStatus::Idle => translate.t("MIXER_CHECKOUT.PROBE_NOT_TESTED"),
            ProbeStatus::Queued => translate.t("MIXER_CHECKOUT.PROBE_QUEUED"),
            ProbeStatus::Running => translate.t("MIXER_CHECKOUT.PROBE_RUNNING"),
            ProbeStatus::Failed(failure) => failure_message(translate, failure),
            ProbeStatus::Ready(_) => unreachable!(),
        }
    } else {
        translate.t("MIXER_CHECKOUT.SAVE_WIRE_TO_TEST")
    };
    html! {
        <div class="tp__mixer-test__result">
            <p class={classes!(matches!(status, ProbeStatus::Failed(_)).then_some("tp__input-error"))}>{message}</p>
        </div>
    }
}

fn failure_message(translate: &YewI18n, failure: MixerProbeFailure) -> String {
    use MixerProbeFailure as Failure;
    let key = match failure {
        Failure::StaleScope => "PROBE_SCOPE",
        Failure::Forbidden => "TEST_UNAVAILABLE",
        Failure::MissingCandidate => "PROBE_MISSING",
        Failure::Unavailable => "PROBE_UNAVAILABLE",
        Failure::Busy => "PROBE_BUSY",
        Failure::Timeout => "PROBE_TIMEOUT",
        Failure::MetadataTimeout => "PROBE_METADATA_TIMEOUT",
        Failure::RedirectRejected(reason) | Failure::MetadataRedirectRejected(reason) => match reason {
            Some(MixerProbeRedirectReason::LimitOrLoop) => "PROBE_REDIRECT_LOOP",
            Some(MixerProbeRedirectReason::InvalidLocation) => "PROBE_REDIRECT_INVALID",
            Some(MixerProbeRedirectReason::DestinationPolicy) | None => "PROBE_REDIRECT_REJECTED",
        },
        Failure::UpstreamRequest | Failure::MetadataUpstreamRequest => "PROBE_UPSTREAM_REQUEST",
        Failure::UpstreamStatus(_) | Failure::MetadataUpstreamStatus(_) => "PROBE_UPSTREAM_STATUS",
        Failure::IncompleteSample => "PROBE_INCOMPLETE",
        Failure::MetadataIncompleteSample => "PROBE_METADATA_EMPTY",
        Failure::Metadata => "PROBE_METADATA_FAILED",
        Failure::Cancelled => "PROBE_CANCELLED",
        Failure::Failed => "PROBE_FAILED",
    };
    let key = format!("MIXER_CHECKOUT.{key}");
    let reason = if let Failure::UpstreamStatus(status) | Failure::MetadataUpstreamStatus(status) = failure {
        t_fmt(translate, &key, &[("status", &status.to_string())])
    } else {
        translate.t(&key)
    };
    if matches!(
        failure,
        Failure::MetadataRedirectRejected(_) | Failure::MetadataUpstreamRequest | Failure::MetadataUpstreamStatus(_)
    ) {
        t_fmt(translate, "MIXER_CHECKOUT.PROBE_METADATA_REASON", &[("reason", &reason)])
    } else {
        reason
    }
}

fn probe_metrics(translate: &YewI18n, metrics: MixerProbeMetrics) -> Html {
    let cache = if metrics.cached { "MIXER_CHECKOUT.PROBE_CACHED" } else { "MIXER_CHECKOUT.PROBE_FRESH" };
    let measured_at = i64::try_from(metrics.measured_at_ms).ok().and_then(chrono::DateTime::from_timestamp_millis);
    let required = metrics.required_bitrate_bps.filter(|bitrate| *bitrate > 0);
    let bitrate = required.map_or_else(|| translate.t("MIXER_CHECKOUT.PROBE_BITRATE_UNKNOWN"), format_mbps);
    let qos = required.and(metrics.qos);
    // An unknown total bitrate has no QoS grade: show no badge instead of a neutral one.
    let badge = qos.map(|qos| {
        let (tone, label) = match qos {
            MixerProbeQos::Good => ("good", "MIXER_CHECKOUT.PROBE_QOS_GOOD"),
            MixerProbeQos::Acceptable => ("acceptable", "MIXER_CHECKOUT.PROBE_QOS_ACCEPTABLE"),
            MixerProbeQos::Insufficient => ("insufficient", "MIXER_CHECKOUT.PROBE_QOS_INSUFFICIENT"),
        };
        html! { <span data-mixer-qos={tone} class="tp__mixer-test__badge">{translate.t(label)}</span> }
    });
    html! {
        <div class="tp__mixer-test__result" data-mixer-probe-metrics="true">
            <div class="tp__mixer-test__quality">
                {badge}
                <small>{translate.t(cache)}
                    if let Some(time) = measured_at {
                        {" · "}<time datetime={time.to_rfc3339()} title={time.to_rfc3339()}>{time.format("%H:%M:%S UTC").to_string()}</time>
                    }
                </small>
            </div>
            <dl class="tp__mixer-test__metrics">
                <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_BANDWIDTH")}</dt><dd>{format_mbps(metrics.throughput_bps)}</dd></div>
                <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_BITRATE")}</dt><dd>{bitrate}
                    if required.is_some() && metrics.bitrate_estimated {
                        <small>{translate.t("MIXER_CHECKOUT.PROBE_ESTIMATED")}</small>
                    }
                </dd></div>
                <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_TTFF")}</dt><dd>{format!("{} ms", metrics.ttff_ms)}</dd></div>
            </dl>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::format_mbps;

    #[test]
    fn mixer_probe_mbps_uses_decimal_bits_without_hiding_small_rates() {
        assert_eq!(format_mbps(8_000_000), "8 Mbps");
        assert_eq!(format_mbps(128_000), "0.128 Mbps");
        assert_eq!(format_mbps(3_686_112), "3.686 Mbps");
        assert_eq!(format_mbps(8), "<0.001 Mbps");
        assert_eq!(format_mbps(0), "0 Mbps");
    }
}
