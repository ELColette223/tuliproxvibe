mod catalog_rows;
mod channels;
mod input_catalogs;
mod probes;
mod state;

use self::{
    channels::{channel_toolbar, origins_panel},
    input_catalogs::{catalog_picker, CatalogActions},
    probes::{probe_workspace, use_mixer_probe_worker},
    state::{source_choices, CatalogRequest, CheckoutIssue, CheckoutState, Edit, FocusHint, Navigation, SourceChoice},
};
use crate::{
    app::{
        components::{input::Input, Card},
        context::ConfigContext,
    },
    hooks::use_service_context,
    i18n::{use_translation, YewI18n},
    model::{
        mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
        t_fmt,
    },
};
use futures::{
    channel::mpsc,
    future::{AbortHandle, Abortable},
    StreamExt,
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
    {
        let auth = services.auth.clone();
        use_effect_with((), move |()| {
            let listener = web_sys::window().map(|window| {
                let changed = credential_changed.clone();
                EventListener::new(&window, "storage", move |_| changed.force_update())
            });
            let (abort, registration) = AbortHandle::new_pair();
            spawn_local(async move {
                let mut on_identity = |_| {
                    credential_changed.force_update();
                    std::future::ready(())
                };
                let _ = Abortable::new(auth.identity_subscribe(&mut on_identity), registration).await;
            });
            move || {
                abort.abort();
                drop(listener);
            }
        });
    }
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
    let auth_session = services.auth.session_generation();
    html! { <Checkout source_index={props.source_index} is_existing={props.is_existing} initial_mixer={props.initial_mixer.clone()} connected_inputs={props.connected_inputs.clone()} mixer_id={props.mixer_id.clone()} target_block={props.target_block} {sources} {config} {playlist_scope} {sources_revision} {can_probe} {can_save} {auth_session}/> }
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
    auth_session: u64,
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
            && self.auth_session == other.auth_session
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
    let channel_name_ref = use_node_ref();
    let mixer_name_ref = use_node_ref();
    let category_name_ref = use_node_ref();
    let origins_panel_ref = use_node_ref();
    let origins_expanded = use_state(|| false);
    let catalog_search_ref = use_node_ref();
    let catalog_rail_ref = use_node_ref();
    let catalog_queue = use_mut_ref(|| None::<mpsc::UnboundedSender<CatalogRequest>>);
    {
        let state = state.clone();
        let queue = catalog_queue.clone();
        let playlist = services.playlist.clone();
        let changed = changed.clone();
        use_effect_with(scope, move |_| {
            let (sender, requests) = mpsc::unbounded::<CatalogRequest>();
            *queue.borrow_mut() = Some(sender);
            // One worker per checkout: manual opens, retries, and a global search all share the limit.
            let (abort, registration) = AbortHandle::new_pair();
            let worker = requests.for_each_concurrent(3, move |request| {
                let playlist = playlist.clone();
                let state = state.clone();
                let changed = changed.clone();
                async move {
                    if !state.borrow_mut().start_catalog_request(&request) {
                        return;
                    }
                    let rows = playlist.get_saved_live_input(&request.input).await;
                    if state.borrow_mut().complete_catalog(&request, rows) {
                        changed.force_update();
                    }
                }
            });
            spawn_local(async move {
                let _ = Abortable::new(worker, registration).await;
            });
            move || {
                abort.abort();
                queue.borrow_mut().take();
            }
        });
    }
    let registered_input = {
        let config = props.config.clone();
        move |input: &str| {
            config.as_ref().is_some_and(|snapshot| {
                snapshot.sources.inputs.iter().any(|entry| entry.input_type.is_xtream() && entry.name.as_ref() == input)
            })
        }
    };
    {
        let state = state.clone();
        let changed = changed.clone();
        let queue = catalog_queue.clone();
        let connected_inputs = props.connected_inputs.clone();
        let registered_input = registered_input.clone();
        use_effect_with((props.playlist_scope.clone(), props.sources_revision.clone(), props.can_probe), move |_| {
            if let Some(queue) = queue.borrow().as_ref() {
                let mut state = state.borrow_mut();
                state.clear_input();
                state.clear_probes();
                for request in state.queue_requested_catalogs(&connected_inputs, registered_input) {
                    let _ = queue.unbounded_send(request);
                }
            }
            changed.force_update();
        });
    }
    let load_input = {
        let state = state.clone();
        let changed = changed.clone();
        let queue = catalog_queue.clone();
        let registered_input = registered_input.clone();
        Callback::from(move |input: String| {
            if let Some(queue) = queue.borrow().as_ref() {
                let mut state = state.borrow_mut();
                if let Some(request) = state.load_connected_catalog(&input, registered_input(&input)) {
                    let _ = queue.unbounded_send(request);
                }
                changed.force_update();
            }
        })
    };
    let queue_catalogs = {
        let state = state.clone();
        let changed = changed.clone();
        let queue = catalog_queue.clone();
        let inputs = props.connected_inputs.clone();
        let registered_input = registered_input.clone();
        Callback::from(move |query: Option<String>| {
            let mut state = state.borrow_mut();
            if let Some(query) = query {
                state.set_catalog_query(query);
            } else {
                state.open_catalogs();
            }
            if let Some(queue) = queue.borrow().as_ref() {
                for request in state.queue_requested_catalogs(&inputs, &registered_input) {
                    let _ = queue.unbounded_send(request);
                }
            }
            changed.force_update();
        })
    };
    let search_catalogs = queue_catalogs.reform(Some);
    let open_catalogs = queue_catalogs.reform(|()| None);
    let edit = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        Callback::from(move |edit| {
            if !is_saving {
                issue.set(state.borrow_mut().edit(edit).err());
                changed.force_update();
            }
        })
    };
    let navigate = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        let save_issue = save_issue.clone();
        let queue = catalog_queue.clone();
        let inputs = props.connected_inputs.clone();
        Callback::from(move |navigation| {
            if !is_saving {
                let mut state = state.borrow_mut();
                let result = state.navigate(navigation);
                if let Some(queue) = queue.borrow().as_ref() {
                    for request in state.queue_requested_catalogs(&inputs, &registered_input) {
                        let _ = queue.unbounded_send(request);
                    }
                }
                issue.set(result.err());
                save_issue.set(None);
                changed.force_update();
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
    let run_probe = use_mixer_probe_worker(
        state.clone(),
        props.config.clone(),
        props.playlist_scope.clone(),
        sources.clone(),
        step == MixerCheckoutStep::Test && props.can_probe && !is_saving,
    );
    let select_test_channel = {
        let state = state.clone();
        let changed = changed.clone();
        Callback::from(move |id| {
            state.borrow_mut().select_test_channel(id);
            changed.force_update();
        })
    };
    let editing_name = state.borrow().editing_channel_name();
    let bad_field = issue.as_ref().and_then(CheckoutIssue::focus_hint);
    {
        let heading_ref = heading_ref.clone();
        use_effect_with(step, move |_| {
            if let Some(element) = heading_ref.cast::<web_sys::HtmlElement>() {
                let _ = element.focus();
            }
        });
    }
    {
        let heading_ref = heading_ref.clone();
        let channel_name_ref = channel_name_ref.clone();
        let mixer_name_ref = mixer_name_ref.clone();
        let category_name_ref = category_name_ref.clone();
        let catalog_search_ref = catalog_search_ref.clone();
        let origins_panel_ref = origins_panel_ref.clone();
        let origins_expanded = origins_expanded.clone();
        let invalid_channel = bad_field.and_then(|_| state.borrow().active_channel().map(|(id, _)| id));
        use_effect_with((step, editing_name, bad_field, invalid_channel), move |(_, editing_name, field, _)| {
            let reference = match field {
                Some(FocusHint::MixerName) => &mixer_name_ref,
                Some(FocusHint::Channel) => &channel_name_ref,
                Some(FocusHint::Catalog) => &catalog_search_ref,
                Some(FocusHint::Origins) => {
                    origins_expanded.set(true);
                    &origins_panel_ref
                }
                Some(FocusHint::Category(_)) => &category_name_ref,
                None if editing_name.is_some() => &channel_name_ref,
                None => return,
            };
            if let Some(element) = reference.cast::<web_sys::HtmlElement>().or_else(|| heading_ref.cast()) {
                let _ = element.focus();
            }
        });
    }
    let state = state.borrow();
    let draft = state.draft();
    let on_exit = source_editor.as_ref().map_or_else(Callback::noop, |editor| editor.close_source_mixer.reform(|_| ()));
    // A Mixer Target keeps the ordinary Target form for its name, filter, sort and mapping.
    let open_target_options = props.target_block.map(|block_id| {
        let source_editor = source_editor.clone();
        Callback::from(move |(): ()| {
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
                                <button type="button" class="tp__text-button" data-mixer-step={item.index().to_string()}
                                    disabled={is_saving || item == step} onclick={navigate.reform(move |_: MouseEvent| Navigation::Open(item))}>
                                    <span>{translate.t(step_key(item))}</span>
                                </button>
                            </li>
                        }) }
                    </ol>
                </nav>
            </header>
            if let Some(draft) = draft {
                <div class={classes!("tp__mixer-workspace__body", (step == MixerCheckoutStep::Channels).then_some("tp__mixer-workspace__body--channels"))}
                    role="region" aria-labelledby="mixer-checkout-step" tabindex="0" key={step.index().to_string()}>
                    <h3 id="mixer-checkout-step" tabindex="-1" ref={heading_ref}>{translate.t(step_key(step))}</h3>
                    { match step {
                        MixerCheckoutStep::Channels => html! {
                            <>
                                if !props.is_existing {
                                    <Input name="mixer-name" label={translate.t("MIXER_CHECKOUT.MIXER_NAME")}
                                        input_ref={mixer_name_ref.clone()}
                                        value={draft.mixer().name.clone()} on_change={edit.reform(Edit::MixerName)}/>
                                }
                                { channel_toolbar(&translate, &state, &edit, &channel_name_ref) }
                                <div class="tp__mixer-workspace__mixer-grid">
                                    { origins_panel(&translate, &state, &edit, &origins_panel_ref, &origins_expanded) }
                                    { catalog_picker(&translate, &state, &props.connected_inputs,
                                        CatalogActions { load: &load_input, open_all: &open_catalogs, search: &search_catalogs, edit: &edit },
                                        &catalog_search_ref, &catalog_rail_ref) }
                                </div>
                            </>
                        },
                        MixerCheckoutStep::Categories => categories(&translate, draft.mixer(), &edit, bad_field, &category_name_ref),
                        MixerCheckoutStep::Test => probe_workspace(&translate, &state, props, &select_test_channel, &run_probe),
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

fn categories(
    translate: &YewI18n,
    mixer: &MixerDto,
    edit: &Callback<Edit>,
    focus: Option<FocusHint>,
    name_ref: &NodeRef,
) -> Html {
    html! {
        <>
            <p>{translate.t("MIXER_CHECKOUT.CATEGORIES_OPTIONAL")}</p>
            { for mixer.categories.iter().enumerate().map(|(index, category)| html! {
                <Card>
                    <Input name={format!("mixer-category-{index}")} label={translate.t("MIXER_CHECKOUT.CATEGORY_NAME")}
                        input_ref={(focus == Some(FocusHint::Category(index))).then(|| name_ref.clone())}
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
            auth_session: 1,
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
