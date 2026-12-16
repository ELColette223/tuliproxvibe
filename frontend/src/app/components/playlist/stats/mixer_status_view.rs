use crate::{
    app::components::{LoadingIndicator, NoContent, TextButton},
    error::Error,
    hooks::use_service_context,
    i18n::{use_translation, YewI18n},
    model::{
        mixer_status_model::{
            format_mbps, mixer_channel_health, mixer_server_summary, mixer_visible_rows, row_status_at,
            MixerChannelHealth,
        },
        t_fmt,
    },
    services::get_token,
};
use gloo_timers::callback::Timeout;
use shared::model::{
    MixerChannelStatusDto, MixerLivePublication, MixerOriginStatusDto, MixerStatusDto, MixerStatusFailureDto,
    MixerStatusQos, MixerTestStatusDto, Permission,
};
use std::{cell::Cell, rc::Rc};
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

const PAGE_SIZE: usize = 50;

#[derive(Clone, PartialEq, Properties)]
pub(super) struct MixerStatusProps {
    pub target_id: u16,
    pub target_name: String,
    pub revision: String,
    pub on_back: Callback<String>,
    pub on_scope_expired: Callback<()>,
}

#[derive(Clone, PartialEq)]
struct Snapshot {
    status: Rc<MixerStatusDto>,
    request_started_at: f64,
}

impl Snapshot {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn elapsed_ms(&self, now: f64) -> u64 { (now - self.request_started_at).max(0.0) as u64 }

    fn next_expiry(&self, now: f64) -> Option<u64> {
        let elapsed = self.elapsed_ms(now);
        self.status
            .channels
            .iter()
            .flat_map(|channel| &channel.origins)
            .filter_map(|origin| origin.last_test.as_ref())
            .filter_map(|test| test.valid_for_ms.checked_sub(elapsed).filter(|remaining| *remaining > 0))
            .min()
    }
}

fn monotonic_ms() -> f64 {
    web_sys::window().and_then(|window| window.performance()).map_or_else(js_sys::Date::now, |clock| clock.now())
}

#[component]
pub(super) fn MixerStatusView(props: &MixerStatusProps) -> Html {
    let translate = use_translation();
    let services = use_service_context();
    let state = use_state(|| None::<Result<Snapshot, Error>>);
    let request = use_state(|| 0_u64);
    let now = use_state(monotonic_ms);
    let query = use_state(String::new);
    let page = use_state(|| 0_usize);
    let scope_expired = props.on_scope_expired.clone();
    {
        let state = state.clone();
        let now = now.clone();
        let services = services.clone();
        let expected_name = props.target_name.clone();
        use_effect_with((props.target_id, props.revision.clone(), *request), move |(id, revision, _)| {
            let live = Rc::new(Cell::new(true));
            let id = *id;
            let revision = revision.clone();
            let liveness = live.clone();
            spawn_local(async move {
                let request_started_at = monotonic_ms();
                let session = services.auth.session_generation();
                let token = get_token();
                let result = services.playlist.get_mixer_status(id, &revision).await;
                if !liveness.get()
                    || session != services.auth.session_generation()
                    || !services.auth.has_permission(Permission::PlaylistRead)
                    || token != get_token()
                {
                    return;
                }
                now.set(monotonic_ms());
                match result {
                    Ok(status) if status.target_id == id && status.target_name == expected_name => {
                        state.set(Some(Ok(Snapshot { status: Rc::new(status), request_started_at })));
                    }
                    Ok(_) | Err(Error::PreconditionFailed(_) | Error::PreconditionRequired(_) | Error::NotFound) => {
                        scope_expired.emit(());
                        state.set(Some(Err(Error::NotFound)));
                    }
                    Err(error) => state.set(Some(Err(error))),
                }
            });
            move || live.set(false)
        });
    }
    {
        let next_expiry =
            state.as_ref().and_then(|result| result.as_ref().ok()).and_then(|snapshot| snapshot.next_expiry(*now));
        let clock_state = now.clone();
        use_effect_with((*now, next_expiry), move |(rendered_at, next_expiry)| {
            let clock = next_expiry.map(|delay| {
                // Use the server's remaining lifetime, conservatively measured from request start.
                // Round the render lag up by a millisecond so callbacks advance past the deadline.
                let lag = (monotonic_ms() - rendered_at).max(0.0);
                let delay = u32::try_from(delay.min(60_000)).unwrap_or(60_000);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let time = (f64::from(delay) - lag).max(1.0).ceil() as u32;
                Timeout::new(time, move || clock_state.set(monotonic_ms()))
            });
            move || drop(clock)
        });
    }
    let on_refresh = {
        let state = state.clone();
        Callback::from(move |_| {
            state.set(None);
            request.set(request.wrapping_add(1));
        })
    };
    let selection = {
        let query = query.clone();
        let page = page.clone();
        Callback::from(move |input: InputEvent| {
            query.set(input.target_unchecked_into::<HtmlInputElement>().value());
            page.set(0);
        })
    };

    html! {
        <section class="tp__mixer-status" aria-labelledby="mixer-status-heading" aria-busy={state.is_none().to_string()}>
            <div class="tp__mixer-status__heading">
                <div>
                    <h2 id="mixer-status-heading">{format!("{}: {}", translate.t("MIXER_STATUS.TITLE"), props.target_name)}</h2>
                    <p>{translate.t("MIXER_STATUS.HINT")}</p>
                </div>
                <div class="tp__playlist-stats__header-tools">
                    <TextButton name="mixer_status_back" title={translate.t("MIXER_STATUS.BACK")} onclick={props.on_back.clone()} />
                    <TextButton name="mixer_status_refresh" icon="Refresh" title={translate.t("MIXER_STATUS.REFRESH")} disabled={state.is_none()} onclick={on_refresh} />
                </div>
            </div>
            {match &*state {
                None => html! { <LoadingIndicator loading={true} /> },
                Some(Err(_)) => html! { <p role="alert">{translate.t("MIXER_STATUS.LOAD_ERROR")}</p> },
                Some(Ok(snapshot)) => {
                    // Start the UI timeout at request start, not response receipt. The result cannot stay fresh
                    // longer in the view than on the server just because the fetch took time.
                    let elapsed = snapshot.elapsed_ms(*now);
                    status_contents(&translate, &snapshot.status, elapsed, &query, &page, &selection)
                }
            }}
        </section>
    }
}

fn status_contents(
    translate: &YewI18n,
    status: &MixerStatusDto,
    elapsed: u64,
    query: &UseStateHandle<String>,
    page: &UseStateHandle<usize>,
    selection: &Callback<InputEvent>,
) -> Html {
    let published = status.published_live_count.map_or_else(
        || translate.t("MIXER_STATUS.CATALOG_UNKNOWN"),
        |total| t_fmt(translate, "MIXER_STATUS.CATALOG_COUNT", &[("count", &total.to_string())]),
    );
    if status.channels.is_empty() {
        return html! {
            <>
                <p class="tp__mixer-status__meta">{published}</p>
                <NoContent text={translate.t("MIXER_STATUS.NO_CHANNELS")} hint={translate.t("MIXER_STATUS.PASSTHROUGH")} />
            </>
        };
    }
    let rows = mixer_visible_rows(&status.channels, query.as_str());
    let pages = rows.len().div_ceil(PAGE_SIZE);
    let current = (**page).min(pages.saturating_sub(1));
    let group = mixer_server_summary(&status.channels, elapsed);
    let previous = {
        let page = page.clone();
        Callback::from(move |_| page.set(current.saturating_sub(1)))
    };
    let next = {
        let page = page.clone();
        Callback::from(move |_| page.set((current + 1).min(pages.saturating_sub(1))))
    };

    html! {
        <>
            <div class="tp__mixer-status__meta">
                <span>{published}</span>
                if !status.enabled { <span>{translate.t("MIXER_STATUS.DISABLED")}</span> }
            </div>
            <div class="tp__mixer-status__filter">
                <label for="mixer-status-search">{translate.t("MIXER_STATUS.FILTER")}</label>
                <input id="mixer-status-search" type="search" value={query.to_string()} oninput={selection.clone()} />
            </div>
            if rows.is_empty() {
                <NoContent text={translate.t("MIXER_STATUS.NO_RESULTS")} />
            } else {
                <div class="tp__mixer-status__channels">
                    {for rows.iter().skip(current * PAGE_SIZE).take(PAGE_SIZE).map(|&index| {
                        channel_view(translate, &status.channels[index], elapsed, index)
                    })}
                </div>
            }
            if pages > 1 {
                <div class="tp__mixer-status__pagination">
                    <TextButton name="mixer_status_previous" title={translate.t("MIXER_STATUS.PREVIOUS")} disabled={current == 0} onclick={previous} />
                    <span>{t_fmt(translate, "MIXER_STATUS.PAGE", &[("current", &(current + 1).to_string()), ("total", &pages.to_string())])}</span>
                    <TextButton name="mixer_status_next" title={translate.t("MIXER_STATUS.NEXT")} disabled={current + 1 == pages} onclick={next} />
                </div>
            }
            <details class="tp__mixer-status__servers">
                <summary>{translate.t("MIXER_STATUS.SERVERS")}</summary>
                <div class="tp__mixer-status__scroll" tabindex="0" role="region" aria-label={translate.t("MIXER_STATUS.SERVERS")}>
                    <table>
                        <thead><tr>{ for ["INPUT", "CHANNELS", "RECOMMENDED_COUNT", "FAILED_COUNT", "UNTESTED_COUNT"].iter().map(|label| html! {
                            <th scope="col">{translate.t(&format!("MIXER_STATUS.{label}"))}</th>
                        }) }</tr></thead>
                        <tbody>{for group.into_iter().map(|server| html! {
                            <tr key={server.input.clone()}><th scope="row">{server.input}</th><td>{server.channels}</td>
                                <td>{server.recommended_channels}</td><td>{server.failed_channels}</td><td>{server.untested_channels}</td></tr>
                        })}</tbody>
                    </table>
                </div>
            </details>
        </>
    }
}

fn channel_view(translate: &YewI18n, channel: &MixerChannelStatusDto, elapsed: u64, index: usize) -> Html {
    let (winner, sustainable) = row_status_at(channel, elapsed);
    let publication_key = match channel.publication {
        MixerLivePublication::Published => "PUBLISHED",
        MixerLivePublication::NoMatchingRow => "NO_PUBLISHED_MATCH",
        MixerLivePublication::NoCatalog => "NO_CATALOG",
        MixerLivePublication::Unavailable => "CATALOG_UNKNOWN",
    };
    let recommend = match mixer_channel_health(channel, elapsed) {
        MixerChannelHealth::Sustainable => winner
            .map(|index| t_fmt(translate, "MIXER_STATUS.RECOMMENDED", &[("input", &channel.origins[index].input)]))
            .unwrap_or_default(),
        MixerChannelHealth::NoRecentTest => translate.t("MIXER_STATUS.NO_RECENT_TEST"),
        MixerChannelHealth::AllRecentTestsFailed => translate.t("MIXER_STATUS.ALL_FAILED"),
        MixerChannelHealth::NoSustainableOrigin => translate.t("MIXER_STATUS.NO_SUSTAINABLE"),
    };
    html! {
        <details class="tp__mixer-status__channel" key={index}>
            <summary>
                <span class="tp__mixer-status__identity"><strong>{channel.name.as_str()}</strong>
                    if !channel.categories.is_empty() { <small>{channel.categories.join(", ")}</small> }
                </span>
                <span class="tp__mixer-status__meta">{translate.t(&format!("MIXER_STATUS.{publication_key}"))}</span>
                <span class="tp__mixer-status__recommendation">{recommend}
                    {winner.and_then(|index| channel.origins[index].last_test.as_ref()).map(|test| match &test.outcome {
                        MixerTestStatusDto::Measurement(measurement) => qos_badge(translate, measurement.qos),
                        MixerTestStatusDto::Failure(_) => Html::default(),
                    })}
                    if sustainable > 0 {
                        <small>{t_fmt(translate, "MIXER_STATUS.SUSTAINABLE_COUNT", &[("count", &sustainable.to_string())])}</small>
                    }
                </span>
            </summary>
            <ol class="tp__mixer-status__origins">
                {for channel.origins.iter().enumerate().map(|(index, origin)| origin_view(
                    translate, origin, index, winner == Some(index), channel.published_origin == Some(index), elapsed,
                ))}
            </ol>
        </details>
    }
}

fn origin_view(
    translate: &YewI18n,
    origin: &MixerOriginStatusDto,
    index: usize,
    recommended: bool,
    published: bool,
    elapsed: u64,
) -> Html {
    html! {
        <li key={index}>
            <div class="tp__mixer-status__identity">
                <strong>{origin.input.as_str()}</strong>
                if let Some(url) = &origin.primary_url { <small>{url.as_str()}</small> }
                <small>{t_fmt(translate, "MIXER_STATUS.ORIGIN_ID", &[("position", &(index + 1).to_string()), ("id", &origin.stream_id)])}</small>
                if published { <small>{translate.t("MIXER_STATUS.PUBLISHED_ORIGIN")}</small> }
                if recommended { <small>{translate.t("MIXER_STATUS.PREFERRED")}</small> }
                if origin.maintenance { <small>{translate.t("MIXER_STATUS.MAINTENANCE")}</small> }
            </div>
            { if let Some(last) = &origin.last_test {
                let expired = last.valid_for_ms <= elapsed;
                html! {
                    <div class="tp__mixer-status__test">
                        <div class="tp__mixer-status__meta">
                            {test_time(translate, "MIXER_STATUS.LAST_TEST", last.finished_at_ms)}
                            if expired { <span class="tp__playlist-stats__badge tp__playlist-stats__badge--stale">{translate.t("MIXER_STATUS.EXPIRED")}</span> }
                        </div>
                        {match &last.outcome {
                            MixerTestStatusDto::Failure(failure) => html! { <span>{failure_text(translate, failure)}</span> },
                            MixerTestStatusDto::Measurement(measurement) => {
                                let bitrate = measurement.required_bitrate_bps.map_or_else(|| translate.t("MIXER_CHECKOUT.PROBE_BITRATE_UNKNOWN"), format_mbps);
                                html! {
                                    <>
                                        <div class="tp__mixer-status__meta">
                                            {qos_badge(translate, measurement.qos)}
                                            {test_time(translate, "MIXER_STATUS.SAMPLED_AT", measurement.sampled_at_ms)}
                                            if measurement.cached { <small>{translate.t("MIXER_CHECKOUT.PROBE_CACHED")}</small> }
                                        </div>
                                        <dl class="tp__mixer-status__metrics">
                                            <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_BANDWIDTH")}</dt><dd>{format_mbps(measurement.throughput_bps)}</dd></div>
                                            <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_BITRATE")}</dt><dd>{bitrate}
                                                if measurement.bitrate_estimated { <small>{translate.t("MIXER_CHECKOUT.PROBE_ESTIMATED")}</small> }
                                            </dd></div>
                                            <div><dt>{translate.t("MIXER_CHECKOUT.PROBE_TTFF")}</dt><dd>{format!("{} ms", measurement.ttff_ms)}</dd></div>
                                        </dl>
                                    </>
                                }
                            }
                        }}
                    </div>
                }
            } else { html! { <span class="tp__mixer-status__meta">{translate.t("MIXER_STATUS.NO_TEST")}</span> } }}
        </li>
    }
}

fn qos_badge(translate: &YewI18n, qos: Option<MixerStatusQos>) -> Html {
    let Some(qos) = qos else { return Html::default() };
    let (tone, key) = match qos {
        MixerStatusQos::Good => ("ok", "MIXER_CHECKOUT.PROBE_QOS_GOOD"),
        MixerStatusQos::Acceptable => ("stale", "MIXER_CHECKOUT.PROBE_QOS_ACCEPTABLE"),
        MixerStatusQos::Insufficient => ("error", "MIXER_CHECKOUT.PROBE_QOS_INSUFFICIENT"),
    };
    html! { <span class={classes!("tp__playlist-stats__badge", format!("tp__playlist-stats__badge--{tone}"))}>{translate.t(key)}</span> }
}

fn test_time(translate: &YewI18n, key: &str, millis: u64) -> Html {
    i64::try_from(millis).ok().and_then(chrono::DateTime::from_timestamp_millis).map_or_else(Html::default, |date| {
        html! { <small>{translate.t(key)}{" "}<time datetime={date.to_rfc3339()}>{date.format("%Y-%m-%d %H:%M:%S UTC").to_string()}</time></small> }
    })
}

fn failure_text(translate: &YewI18n, failure: &MixerStatusFailureDto) -> String {
    let key = match failure.code.as_str() {
        "mixer_probe_timeout" if failure.stage.as_deref() == Some("metadata") => "PROBE_METADATA_TIMEOUT",
        "mixer_probe_timeout" => "PROBE_TIMEOUT",
        "mixer_probe_upstream_status" if failure.upstream_status.is_some() => "PROBE_UPSTREAM_STATUS",
        "mixer_probe_upstream_status" | "mixer_probe_upstream_request" => "PROBE_UPSTREAM_REQUEST",
        "mixer_probe_redirect_rejected" => match failure.redirect_reason.as_deref() {
            Some("limit_or_loop") => "PROBE_REDIRECT_LOOP",
            Some("invalid_location") => "PROBE_REDIRECT_INVALID",
            _ => "PROBE_REDIRECT_REJECTED",
        },
        "mixer_probe_incomplete_sample" if failure.stage.as_deref() == Some("metadata") => "PROBE_METADATA_EMPTY",
        "mixer_probe_incomplete_sample" => "PROBE_INCOMPLETE",
        "mixer_probe_ffprobe" => "PROBE_METADATA_FAILED",
        "mixer_probe_busy" => "PROBE_BUSY",
        "mixer_probe_cancelled" => "PROBE_CANCELLED",
        "mixer_probe_unavailable"
        | "direct_source"
        | "maintenance"
        | "proxy"
        | "custom_headers"
        | "provider_mismatch"
        | "ineligible_input"
        | "invalid_provider_route"
        | "destination_policy" => "PROBE_UNAVAILABLE",
        _ => "PROBE_FAILED",
    };
    let label = format!("MIXER_CHECKOUT.{key}");
    let description = if key == "PROBE_UPSTREAM_STATUS" {
        t_fmt(translate, &label, &[("status", &failure.upstream_status.unwrap_or_default().to_string())])
    } else {
        translate.t(&label)
    };
    if failure.stage.as_deref() == Some("metadata")
        && matches!(
            key,
            "PROBE_UPSTREAM_STATUS"
                | "PROBE_UPSTREAM_REQUEST"
                | "PROBE_REDIRECT_LOOP"
                | "PROBE_REDIRECT_INVALID"
                | "PROBE_REDIRECT_REJECTED"
        )
    {
        t_fmt(translate, "MIXER_CHECKOUT.PROBE_METADATA_REASON", &[("reason", &description)])
    } else {
        description
    }
}
