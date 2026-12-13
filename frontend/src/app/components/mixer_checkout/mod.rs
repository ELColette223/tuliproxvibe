mod input_catalogs;
mod state;

use self::{
    input_catalogs::catalog_picker,
    state::{source_choices, CheckoutIssue, CheckoutState, Edit, Navigation, ProbeFailure, ProbeStatus, SourceChoice},
};
use crate::{
    app::{
        components::{input::Input, Card, LoadingIndicator},
        context::ConfigContext,
    },
    hooks::use_service_context,
    i18n::{use_translation, YewI18n},
    model::{
        mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
        t_fmt,
    },
};
use gloo_events::EventListener;
use shared::model::{permission::Permission, AppConfigDto, MixerDto, MixerLiveCandidateDto};
use std::{cell::RefCell, rc::Rc, sync::Arc};
use web_sys::HtmlSelectElement;
use yew::{platform::spawn_local, prelude::*};

#[derive(Properties, PartialEq)]
pub(crate) struct MixerCheckoutProps {
    pub source_index: Option<usize>,
    #[prop_or_default]
    pub is_existing: bool,
    #[prop_or_default]
    pub initial_mixer: Option<MixerDto>,
    #[prop_or_default]
    pub connected_inputs: Vec<Arc<str>>,
    pub mixer_id: String,
    /// The Mixer Target block this checkout edits; absent for a Mixer saved by the previous format.
    #[prop_or_default]
    pub target_block: Option<crate::app::components::BlockId>,
}

#[component]
pub(crate) fn MixerCheckoutView(props: &MixerCheckoutProps) -> Html {
    let services = use_service_context();
    let credential_changed = use_force_update();
    use_effect_with((), move |()| {
        let listener = web_sys::window()
            .map(|window| EventListener::new(&window, "storage", move |_| credential_changed.force_update()));
        move || drop(listener)
    });
    let config = use_context::<ConfigContext>().and_then(|ctx| ctx.config);
    let playlist_scope = config.as_ref().and_then(|snapshot| services.config.playlist_scope_for(snapshot));
    let sources_revision = config.as_ref().and_then(|snapshot| services.config.sources_revision_for(snapshot));
    let sources_snapshot = config.clone();
    let sources = use_memo(config.as_ref().map(Rc::as_ptr).map(|snapshot| snapshot as usize), move |_| {
        sources_snapshot.as_ref().map_or_else(Vec::new, |config| source_choices(&config.sources))
    });
    let can_save = services.auth.has_permission(Permission::SourceWrite);
    // The config API redacts Web UI settings for users without ConfigRead. A real web
    // credential, unlike the no-auth sentinel, identifies the authenticated router here.
    let can_probe = can_save
        && services.auth.is_authenticated()
        && crate::services::get_token()
            .is_some_and(|token| services.auth.token_is_current_authenticated_identity(&token));
    html! { <Checkout source_index={props.source_index} is_existing={props.is_existing} initial_mixer={props.initial_mixer.clone()} connected_inputs={props.connected_inputs.clone()} mixer_id={props.mixer_id.clone()} target_block={props.target_block} {sources} {config} {playlist_scope} {sources_revision} {can_probe} {can_save}/> }
}

#[derive(Properties)]
struct CheckoutProps {
    source_index: Option<usize>,
    is_existing: bool,
    initial_mixer: Option<MixerDto>,
    connected_inputs: Vec<Arc<str>>,
    mixer_id: String,
    target_block: Option<crate::app::components::BlockId>,
    sources: Rc<Vec<SourceChoice>>,
    config: Option<Rc<AppConfigDto>>,
    playlist_scope: Option<String>,
    sources_revision: Option<String>,
    can_probe: bool,
    can_save: bool,
}

impl PartialEq for CheckoutProps {
    fn eq(&self, other: &Self) -> bool {
        let same_snapshot = match (&self.config, &other.config) {
            (Some(left), Some(right)) => Rc::ptr_eq(left, right),
            (None, None) => true,
            _ => false,
        };
        self.source_index == other.source_index
            && self.is_existing == other.is_existing
            && self.initial_mixer == other.initial_mixer
            && self.connected_inputs == other.connected_inputs
            && self.mixer_id == other.mixer_id
            && self.target_block == other.target_block
            && same_snapshot
            && self.sources == other.sources
            && self.playlist_scope == other.playlist_scope
            && self.sources_revision == other.sources_revision
            && self.can_probe == other.can_probe
            && self.can_save == other.can_save
    }
}

#[component]
fn Checkout(props: &CheckoutProps) -> Html {
    let translate = use_translation();
    let services = use_service_context();
    let source_editor = use_context::<crate::app::components::SourceEditorContext>();
    let sources = props.sources.clone();
    // Graph identity owns the draft. Refreshing configuration or losing a credential invalidates
    // async results, not the operator's unsaved edits.
    let scope = (
        props.source_index,
        props.is_existing,
        props.initial_mixer.clone(),
        props.connected_inputs.clone(),
        props.mixer_id.clone(),
    );
    let initial_mixer = props.initial_mixer.clone();
    let connected_inputs = props.connected_inputs.clone();
    let state = use_memo(scope.clone(), |_| {
        RefCell::new(CheckoutState::start_with_mixer(
            props.source_index,
            props.is_existing,
            initial_mixer,
            connected_inputs,
        ))
    });
    let issue = use_state(|| None::<CheckoutIssue>);
    let save_issue = use_state(|| None::<String>);
    let changed = use_force_update();
    let is_saving = source_editor.as_ref().is_some_and(|editor| editor.saving_sources);
    let heading_ref = use_node_ref();
    {
        let state = state.clone();
        let changed = changed.clone();
        use_effect_with((props.playlist_scope.clone(), props.sources_revision.clone(), props.can_probe), move |_| {
            {
                let mut state = state.borrow_mut();
                state.clear_input();
                state.clear_probes();
            }
            changed.force_update();
        });
    }
    let load_input = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        let config = props.config.clone();
        let playlist = services.playlist.clone();
        Callback::from(move |input: String| {
            let registered = config.as_ref().is_some_and(|config| {
                config.sources.inputs.iter().any(|entry| entry.input_type.is_xtream() && entry.name.as_ref() == input)
            });
            let request = state.borrow_mut().load_connected_catalog(&input, registered);
            issue.set(None);
            changed.force_update();
            if let Some(request) = request {
                let state = state.clone();
                let changed = changed.clone();
                let playlist = playlist.clone();
                spawn_local(async move {
                    let rows = playlist.get_saved_live_input(&request.input).await;
                    if state.borrow_mut().complete_catalog(&request, rows) {
                        changed.force_update();
                    }
                });
            }
        })
    };
    let edit = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        Callback::from(move |edit| {
            issue.set(state.borrow_mut().edit(edit).err());
            changed.force_update();
        })
    };
    let navigate = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        let save_issue = save_issue.clone();
        Callback::from(move |navigation| {
            if !is_saving {
                issue.set(state.borrow_mut().navigate(navigation).err());
                save_issue.set(None);
                changed.force_update();
            }
        })
    };
    let pick_candidate = {
        let state = state.clone();
        let changed = changed.clone();
        Callback::from(move |candidate: MixerLiveCandidateDto| {
            state.borrow_mut().pick_candidate(&candidate);
            changed.force_update();
        })
    };

    let run_probe = {
        let state = state.clone();
        let changed = changed.clone();
        let sources = sources.clone();
        let services = services.clone();
        let snapshot = props.config.clone();
        let revision = props.playlist_scope.clone();
        Callback::from(move |candidate: MixerLiveCandidateDto| {
            let Some(snapshot) = snapshot.as_ref() else { return };
            if !services.auth.has_permission(Permission::SourceWrite)
                || !services.auth.is_authenticated()
                || services.config.playlist_scope_for(snapshot) != revision
            {
                return;
            }
            let token = crate::services::get_token()
                .filter(|token| services.auth.token_is_current_authenticated_identity(token));
            let Some(token) = token else { return };
            let attempt = state.borrow_mut().begin_probe(&candidate, revision.as_deref(), &sources);
            if let Some(attempt) = attempt {
                changed.force_update();
                let state = state.clone();
                let changed = changed.clone();
                let services = services.clone();
                let snapshot = snapshot.clone();
                let session = services.auth.session_generation();
                let expected_token = token.clone();
                spawn_local(async move {
                    let token_is_current = || {
                        crate::services::get_token().as_deref() == Some(expected_token.as_str())
                            && services.auth.token_is_current_authenticated_identity(&expected_token)
                    };
                    let current_scope =
                        || services.config.playlist_scope_for(&snapshot).as_deref() == Some(attempt.revision.as_str());
                    if services.auth.session_generation() != session || !token_is_current() || !current_scope() {
                        let _ = state.borrow_mut().complete_probe(&attempt, Err(crate::error::Error::RequestError));
                        changed.force_update();
                        return;
                    }
                    let result = services
                        .config
                        .probe_mixer_candidate(
                            attempt.source_index,
                            &attempt.candidate,
                            attempt.revision.clone(),
                            expected_token.clone(),
                        )
                        .await;
                    if services.auth.session_generation() == session && token_is_current() && current_scope() {
                        if state.borrow_mut().complete_probe(&attempt, result) {
                            changed.force_update();
                        }
                    } else {
                        let _ = state.borrow_mut().complete_probe(&attempt, Err(crate::error::Error::RequestError));
                        changed.force_update();
                    }
                });
            }
        })
    };

    let save = {
        let editor = source_editor.clone();
        let state = state.clone();
        let save_issue = save_issue.clone();
        let mixer_id = props.mixer_id.clone();
        let can_save = props.can_save;
        Callback::from(move |_| {
            if is_saving || !can_save {
                return;
            }
            let Some(editor) = &editor else { return };
            let Some(selection) = (*editor.selected_source_mixer).as_ref().filter(|s| s.draft_id == mixer_id) else {
                return;
            };
            let state = state.borrow();
            let Some(draft) = state.draft().filter(|draft| draft.step() == MixerCheckoutStep::Confirmation) else {
                return;
            };
            save_issue.set(editor.save_reviewed_mixer.emit((selection.clone(), draft.mixer().clone())).err());
        })
    };

    let step = state.borrow().draft().map_or(MixerCheckoutStep::Channels, MixerCheckoutDraft::step);
    {
        let heading_ref = heading_ref.clone();
        use_effect_with(step, move |_| {
            if let Some(heading) = heading_ref.cast::<web_sys::HtmlElement>() {
                let _ = heading.focus();
            }
        });
    }
    let state = state.borrow();
    let draft = state.draft();
    let on_exit = source_editor.as_ref().map_or_else(Callback::noop, |editor| editor.close_source_mixer.reform(|_| ()));
    // A Mixer Target keeps the ordinary Target form for its name, filter, sort and mapping.
    let open_target_options = props.target_block.map(|block_id| {
        let source_editor = source_editor.clone();
        Callback::from(move |_: ()| {
            if let Some(editor) = &source_editor {
                editor.close_source_mixer.emit(());
                editor.open_target_options.emit(block_id);
            }
        })
    });
    html! {
        <section class="tp__mixer-workspace" aria-labelledby="mixer-checkout-title" aria-busy={is_saving.to_string()}>
            <header class="tp__mixer-workspace__header">
                <div class="tp__mixer-workspace__title">
                    <h2 id="mixer-checkout-title">{
                        draft.filter(|_| props.is_existing).map_or_else(|| translate.t("MIXER_CHECKOUT.TITLE"), |draft| draft.mixer().name.clone())
                    }</h2>
                    if let Some(open) = open_target_options.clone() {
                        if !is_saving {
                            {button("target-options", translate.t("MIXER_CHECKOUT.TARGET_OPTIONS"), false, false,
                                Callback::from(move |_: MouseEvent| open.emit(())))}
                        }
                    }
                </div>
                <nav aria-label={translate.t("MIXER_CHECKOUT.TITLE")}>
                    <ol>
                        { for MixerCheckoutStep::ORDER.into_iter().map(|item| html! {
                            <li aria-current={(item == step).then_some("step")}>
                                if item.index() < step.index() {
                                    {button("reopen-step", translate.t(step_key(item)), false, is_saving,
                                        navigate.reform(move |_| Navigation::Reopen(item)))}
                                } else {
                                    <span>{translate.t(step_key(item))}</span>
                                }
                            </li>
                        }) }
                    </ol>
                </nav>
            </header>
            if let Some(draft) = draft {
                <div class="tp__mixer-workspace__body" role="region" aria-labelledby="mixer-checkout-step" tabindex="0" key={step.index().to_string()}>
                    <h3 id="mixer-checkout-step" tabindex="-1" ref={heading_ref}>{translate.t(step_key(step))}</h3>
                    { match step {
                        MixerCheckoutStep::Channels => html! {
                            <>
                                if !props.is_existing {
                                    <Input name="mixer-name" label={translate.t("MIXER_CHECKOUT.MIXER_NAME")}
                                        value={draft.mixer().name.clone()} on_change={edit.reform(Edit::MixerName)}/>
                                }
                                { catalog_picker(&translate, &state, &props.connected_inputs, &load_input, &pick_candidate) }
                                { channels(&translate, draft.mixer(), &state, &edit) }
                            </>
                        },
                        MixerCheckoutStep::Categories => categories(&translate, draft.mixer(), &edit),
                        MixerCheckoutStep::Test => probe_candidates(&translate, draft.mixer(), &state, props, &run_probe),
                        MixerCheckoutStep::Confirmation => confirmation(&translate, draft.mixer(), &state),
                    } }
                </div>
                <footer class="tp__mixer-workspace__footer">
                if let Some(error) = issue.as_ref() {
                    <p class="tp__input-error" role="alert">{issue_message(&translate, error)}</p>
                }
                if let Some(error) = save_issue.as_ref() {
                    <p class="tp__input-error" role="alert">{error}</p>
                }
                if is_saving {
                    <p role="status">{translate.t("LABEL.LOADING")}</p>
                }
                <div class="tp__form-page__toolbar">
                    { button(if step == MixerCheckoutStep::Confirmation { "finish" } else { "cancel" },
                        translate.t("LABEL.CANCEL"), false, is_saving, on_exit) }
                    if step != MixerCheckoutStep::Channels {
                        { button("back", translate.t("LABEL.BACK"), false, is_saving, navigate.reform(|_| Navigation::Back)) }
                    }
                    { match step {
                        MixerCheckoutStep::Channels | MixerCheckoutStep::Categories =>
                            button("next", translate.t("MIXER_CHECKOUT.NEXT"), true, false, navigate.reform(|_| Navigation::Next)),
                        MixerCheckoutStep::Test => button("continue-without-test", translate.t("MIXER_CHECKOUT.REVIEW_DRAFT"),
                            true, false, navigate.reform(|_| Navigation::ContinueWithoutTest)),
                        MixerCheckoutStep::Confirmation => html! {
                            <>
                                if props.can_save {
                                    { button("save", translate.t("LABEL.SAVE"), true, is_saving, save) }
                                }
                            </>
                        },
                    } }
                </div>
                </footer>
            }
        </section>
    }
}

fn select_field(
    id: &str,
    label: &str,
    placeholder: &str,
    selected_value: &str,
    options: impl IntoIterator<Item = (String, String)>,
    on_select: Callback<String>,
) -> Html {
    let onchange = on_select.reform(|event: Event| event.target_unchecked_into::<HtmlSelectElement>().value());
    html! {
        <div class="tp__input">
            <label for={id.to_owned()}>{label}</label>
            <select id={id.to_owned()} {onchange}>
                <option value="" selected={selected_value.is_empty()}>{placeholder}</option>
                { for options.into_iter().map(|(value, label)| {
                    let selected = value == selected_value;
                    html! { <option {selected} {value}>{label}</option> }
                }) }
            </select>
        </div>
    }
}

fn channels(translate: &YewI18n, mixer: &MixerDto, state: &CheckoutState, edit: &Callback<Edit>) -> Html {
    html! {
        <>
            <h4>{translate.t("LABEL.CHANNELS")}</h4>
            <p class="tp__mixer-workspace__hint">{translate.t("MIXER_CHECKOUT.CANDIDATE_ORDER")}</p>
            if mixer.live.is_empty() {
                <p role="status">{translate.t("MIXER_CHECKOUT.NO_CHANNELS")}</p>
            }
            { for mixer.live.iter().enumerate().map(|(index, channel)| html! {
                <article class="tp__mixer-workspace__channel">
                    <Input name={format!("mixer-channel-{index}")} label={translate.t("MIXER_CHECKOUT.CHANNEL_NAME")}
                        value={channel.name.clone()} on_change={edit.reform(move |name| Edit::ChannelName(index, name))}/>
                    <ol class="tp__mixer-workspace__origins">
                        { for channel.candidates.iter().enumerate().map(|(candidate_index, candidate)| html! {
                            <li>
                                <span>{candidate_text(state, candidate)}</span>
                                { button("remove-candidate", translate.t("MIXER_CHECKOUT.REMOVE_CANDIDATE"), false, false,
                                    edit.reform(move |_| Edit::RemoveCandidate(index, candidate_index))) }
                            </li>
                        }) }
                    </ol>
                    <div class="tp__form-page__toolbar">
                        { state.active_catalog().and_then(|catalog| catalog.request.as_ref()).map(|request| {
                            let generation = request.generation;
                            let pair = state.picked_pair();
                            let can_add = pair.is_some_and(|pair| !channel.candidates.contains(pair));
                            let channel_name = if channel.name.trim().is_empty() {
                                t_fmt(translate, "MIXER_CHECKOUT.UNNAMED_CHANNEL", &[("number", &(index + 1).to_string())])
                            } else { channel.name.clone() };
                            let title = t_fmt(translate, "MIXER_CHECKOUT.ADD_ORIGIN_TO", &[("channel", &channel_name)]);
                            html! {
                                <>
                                    if let Some(pair) = pair {
                                        <span class="tp__mixer-workspace__hint">{candidate_text(state, pair)}</span>
                                    }
                                    { button("add-candidate", title, false, !can_add, edit.reform(move |_| Edit::AddCandidate(index, generation))) }
                                </>
                            }
                        }) }
                        { button("remove-channel", translate.t("MIXER_CHECKOUT.REMOVE_CHANNEL"), false, false,
                            edit.reform(move |_| Edit::RemoveChannel(index))) }
                    </div>
                </article>
            }) }
            { button("add-channel", translate.t("MIXER_CHECKOUT.ADD_CHANNEL"), false, false, edit.reform(|_| Edit::AddChannel)) }
        </>
    }
}

fn categories(translate: &YewI18n, mixer: &MixerDto, edit: &Callback<Edit>) -> Html {
    html! {
        <>
            <p>{translate.t("MIXER_CHECKOUT.CATEGORIES_OPTIONAL")}</p>
            { for mixer.categories.iter().enumerate().map(|(index, category)| html! {
                <Card>
                    <Input name={format!("mixer-category-{index}")} label={translate.t("MIXER_CHECKOUT.CATEGORY_NAME")}
                        value={category.name.clone()} on_change={edit.reform(move |name| Edit::CategoryName(index, name))}/>
                    <ul>
                        { for category.channels.iter().enumerate().map(|(reference, name)| {
                            let missing = !mixer.live.iter().any(|channel| channel.name == *name);
                            html! {
                                <li>
                                    <span class={classes!(missing.then_some("tp__input-error"))}>
                                        {name} { missing.then(|| translate.t("MIXER_CHECKOUT.MISSING_REFERENCE")) }
                                    </span>
                                    { button("remove-assignment", translate.t("MIXER_CHECKOUT.REMOVE_ASSIGNMENT"), false, false,
                                        edit.reform(move |_| Edit::RemoveAssignment(index, reference))) }
                                </li>
                            }
                        }) }
                    </ul>
                    { select_field(&format!("mixer-assignment-{index}"), &translate.t("MIXER_CHECKOUT.ASSIGN_CHANNEL"),
                        &translate.t("MIXER_CHECKOUT.CHOOSE_CHANNEL"), "",
                        mixer.live.iter().filter(|channel| !category.channels.contains(&channel.name))
                            .map(|channel| (channel.name.clone(), channel.name.clone())),
                        edit.reform(move |name| Edit::AssignChannel(index, name))) }
                    { button("remove-category", translate.t("MIXER_CHECKOUT.REMOVE_CATEGORY"), false, false,
                        edit.reform(move |_| Edit::RemoveCategory(index))) }
                </Card>
            }) }
            { button("add-category", translate.t("MIXER_CHECKOUT.ADD_CATEGORY"), false, false, edit.reform(|_| Edit::AddCategory)) }
        </>
    }
}

fn probe_candidates(
    translate: &YewI18n,
    mixer: &MixerDto,
    state: &CheckoutState,
    props: &CheckoutProps,
    run: &Callback<MixerLiveCandidateDto>,
) -> Html {
    if mixer.live.iter().all(|channel| channel.candidates.is_empty()) {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.NOTHING_TO_TEST")}</p> };
    }
    if !props.can_probe {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.TEST_UNAVAILABLE")}</p> };
    }
    if props.playlist_scope.is_none() {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.PROBE_SCOPE")}</p> };
    }
    html! {
        <>
            <p>{translate.t("MIXER_CHECKOUT.PROBE_HINT")}</p>
            { for mixer.live.iter().map(|channel| html! {
                <Card>
                    <h4>{&channel.name}</h4>
                    <ol>
                        { for channel.candidates.iter().map(|candidate| {
                            let status = state.probe_status(candidate);
                            let (action, key) = match status {
                                ProbeStatus::Failed(_) | ProbeStatus::Ready(_) => ("retry-probe", "LABEL.RETRY"),
                                _ => ("probe", "MIXER_CHECKOUT.PROBE_RUN"),
                            };
                            let candidate = candidate.clone();
                            let label = candidate_text(state, &candidate);
                            let available = state.can_test_candidate(&candidate, &props.sources);
                            let onclick = run.reform(move |_| candidate.clone());
                            html! {
                                <li>
                                    <p>{label}</p>
                                    { probe_result(translate, status) }
                                    if available {
                                        { button(action, translate.t(key), false, state.probe_running(), onclick) }
                                    } else {
                                        <p class="tp__mixer-workspace__hint">{translate.t("MIXER_CHECKOUT.SAVE_WIRE_TO_TEST")}</p>
                                    }
                                </li>
                            }
                        }) }
                    </ol>
                </Card>
            }) }
        </>
    }
}

fn probe_result(translate: &YewI18n, status: ProbeStatus) -> Html {
    match status {
        ProbeStatus::Idle => Html::default(),
        ProbeStatus::Running => html! { <p role="status">{translate.t("LABEL.LOADING")}</p> },
        ProbeStatus::Failed(failure) => {
            let key = match failure {
                ProbeFailure::StaleScope => "MIXER_CHECKOUT.PROBE_SCOPE",
                ProbeFailure::Forbidden => "MIXER_CHECKOUT.TEST_UNAVAILABLE",
                ProbeFailure::Failed => "MIXER_CHECKOUT.PROBE_FAILED",
            };
            html! { <p class="tp__input-error" role="alert">{translate.t(key)}</p> }
        }
        ProbeStatus::Ready(metrics) => {
            let cache = if metrics.cached { "MIXER_CHECKOUT.PROBE_CACHED" } else { "MIXER_CHECKOUT.PROBE_FRESH" };
            let bitrate = metrics
                .required_bitrate_bps
                .map_or_else(|| translate.t("MIXER_CHECKOUT.PROBE_BITRATE_UNKNOWN"), |value| format!("{value} bps"));
            let measured_at = i64::try_from(metrics.measured_at_ms)
                .ok()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|time| time.to_rfc3339());
            html! {
                <div data-mixer-probe-metrics="true" role="status">
                    <p>{translate.t(cache)}
                        if let Some(time) = measured_at {
                            {" — "}<time datetime={time.clone()}>{time}</time>
                        }
                    </p>
                    <dl>
                        <dt>{translate.t("MIXER_CHECKOUT.PROBE_BANDWIDTH")}</dt>
                        <dd>{format!("{} bps", metrics.throughput_bps)}</dd>
                        <dt>{translate.t("MIXER_CHECKOUT.PROBE_BITRATE")}</dt><dd>{bitrate}</dd>
                        <dt>{translate.t("MIXER_CHECKOUT.PROBE_TTFF")}</dt>
                        <dd>{format!("{} ms", metrics.ttff_ms)}</dd>
                    </dl>
                </div>
            }
        }
    }
}

fn confirmation(translate: &YewI18n, mixer: &MixerDto, state: &CheckoutState) -> Html {
    html! {
        <Card>
            <h4>{&mixer.name}</h4>
            <p>{translate.t("MIXER_CHECKOUT.SAVE_SCOPE")}</p>
            <h5>{translate.t("LABEL.CHANNELS")}</h5>
            if mixer.live.is_empty() {
                <p>{translate.t("MIXER_CHECKOUT.NO_CHANNELS")}</p>
            } else {
                <ul>
                    { for mixer.live.iter().map(|channel| html! {
                        <li>{&channel.name}<ol>
                            { for channel.candidates.iter().map(|candidate| html! { <li>{candidate_text(state, candidate)}</li> }) }
                        </ol></li>
                    }) }
                </ul>
            }
            <h5>{translate.t("MIXER_CHECKOUT.CATEGORIES")}</h5>
            if mixer.categories.is_empty() {
                <p>{translate.t("MIXER_CHECKOUT.NO_CATEGORIES")}</p>
            } else {
                <ul>
                    { for mixer.categories.iter().map(|category| html! {
                        <li>{&category.name}<ul>{ for category.channels.iter().map(|name| html! { <li>{name}</li> }) }</ul></li>
                    }) }
                </ul>
            }
        </Card>
    }
}

fn button(action: &'static str, title: String, primary: bool, disabled: bool, onclick: Callback<MouseEvent>) -> Html {
    html! {
        <button type="button" data-mixer-action={action} class={classes!("tp__text-button", primary.then_some("primary"))}
            {disabled} {onclick}><span>{title}</span></button>
    }
}

fn candidate_text(state: &CheckoutState, candidate: &MixerLiveCandidateDto) -> String {
    state.origin_title(candidate).map_or_else(
        || format!("{} / ID {}", candidate.input, candidate.stream_id),
        |title| format!("{} / {title} / ID {}", candidate.input, candidate.stream_id),
    )
}

fn step_key(step: MixerCheckoutStep) -> &'static str {
    match step {
        MixerCheckoutStep::Channels => "LABEL.CHANNELS",
        MixerCheckoutStep::Categories => "MIXER_CHECKOUT.CATEGORIES",
        MixerCheckoutStep::Test => "MIXER_CHECKOUT.TEST",
        MixerCheckoutStep::Confirmation => "MIXER_CHECKOUT.CONFIRMATION",
    }
}

fn issue_message(translate: &YewI18n, issue: &CheckoutIssue) -> String {
    let numbered = |key, index: usize| t_fmt(translate, key, &[("number", &(index + 1).to_string())]);
    match issue {
        CheckoutIssue::MissingMixerName => translate.t("MIXER_CHECKOUT.MISSING_MIXER_NAME"),
        CheckoutIssue::DuplicateChannelName(index) => numbered("MIXER_CHECKOUT.DUPLICATE_CHANNEL", *index),
        CheckoutIssue::MissingCategoryName(index) => numbered("MIXER_CHECKOUT.MISSING_CATEGORY_NAME", *index),
        CheckoutIssue::Draft(error) => match error {
            MixerCheckoutError::StepNotReached => translate.t("MIXER_CHECKOUT.STEP_NOT_REACHED"),
            MixerCheckoutError::MissingChannelName { channel } => {
                numbered("MIXER_CHECKOUT.MISSING_CHANNEL_NAME", *channel)
            }
            MixerCheckoutError::MissingCandidates { channel } => {
                numbered("MIXER_CHECKOUT.MISSING_CANDIDATES", *channel)
            }
            MixerCheckoutError::DuplicateCandidate { .. } => translate.t("MIXER_CHECKOUT.DUPLICATE_CANDIDATE"),
            MixerCheckoutError::DanglingCategoryChannel { category, .. } => {
                numbered("MIXER_CHECKOUT.DANGLING_REFERENCE", *category)
            }
            MixerCheckoutError::ExplicitContinueRequired | MixerCheckoutError::NotAtTest => {
                translate.t("MIXER_CHECKOUT.TEST_UNAVAILABLE")
            }
            MixerCheckoutError::ReadOnlyConfirmation => translate.t("MIXER_CHECKOUT.NOT_APPLIED"),
            MixerCheckoutError::UnknownChannel { .. }
            | MixerCheckoutError::UnknownInput { .. }
            | MixerCheckoutError::MissingStreamId { .. } => translate.t("MIXER_CHECKOUT.INVALID_CANDIDATE"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_checkout_receives_new_probe_snapshot_even_when_scope_revision_is_unchanged() {
        let config = Rc::new(AppConfigDto::default());
        let sources = Rc::new(vec![]);
        let props_for = |config| CheckoutProps {
            source_index: Some(0),
            is_existing: false,
            initial_mixer: None,
            connected_inputs: vec![],
            mixer_id: "test-mixer".into(),
            target_block: None,
            sources: sources.clone(),
            config: Some(config),
            playlist_scope: Some("scope-r1".into()),
            sources_revision: Some("sources-r1".into()),
            can_probe: true,
            can_save: true,
        };
        let props = props_for(config.clone());
        let same_snapshot = props_for(config.clone());
        let new_snapshot = props_for(Rc::new((*config).clone()));
        assert!(props == same_snapshot);
        assert!(props != new_snapshot, "the mounted checkout must replace its old probe callback after reload");
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
#[path = "view.browser.test.rs"]
mod browser_tests;
