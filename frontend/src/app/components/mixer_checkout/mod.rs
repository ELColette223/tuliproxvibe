mod state;

use self::state::{source_choices, Catalog, CheckoutIssue, CheckoutState, Edit, Navigation, SourceChoice};
use crate::{
    app::{
        components::{input::Input, Card, DropDownOption, DropDownSelection, LoadingIndicator, Select},
        context::ConfigContext,
    },
    hooks::use_service_context,
    i18n::{use_translation, YewI18n},
    model::{
        mixer_checkout::{MixerCheckoutDraft, MixerCheckoutError, MixerCheckoutStep},
        t_fmt,
    },
};
use shared::model::{MixerDto, MixerLiveCandidateDto};
use std::{cell::RefCell, rc::Rc};
use web_sys::HtmlSelectElement;
use yew::{platform::spawn_local, prelude::*};

#[component]
pub(super) fn MixerCheckoutView() -> Html {
    let config = use_context::<ConfigContext>();
    let sources = use_memo(config.and_then(|ctx| ctx.config), |config| {
        config.as_ref().map_or_else(Vec::new, |config| source_choices(&config.sources))
    });
    html! { <Checkout {sources}/> }
}

#[derive(Properties, PartialEq)]
struct CheckoutProps {
    sources: Rc<Vec<SourceChoice>>,
}

#[component]
fn Checkout(props: &CheckoutProps) -> Html {
    let translate = use_translation();
    let services = use_service_context();
    let sources = props.sources.clone();
    // A new Source list starts a fresh draft synchronously. Old async callbacks keep only the old state.
    let state = use_memo(sources.clone(), |_| RefCell::new(CheckoutState::default()));
    let issue = use_state(|| None::<CheckoutIssue>);
    let changed = use_force_update();
    {
        let state = state.clone();
        use_effect_with(sources.clone(), move |_| move || state.borrow_mut().clear_input());
    }
    let select_source = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        let sources = sources.clone();
        Callback::from(move |value: String| {
            state.borrow_mut().select_source(value.parse().ok(), &sources);
            issue.set(None);
            changed.force_update();
        })
    };
    let load_input = {
        let state = state.clone();
        let issue = issue.clone();
        let changed = changed.clone();
        let sources = sources.clone();
        let playlist = services.playlist.clone();
        Callback::from(move |input: String| {
            if input.is_empty() {
                state.borrow_mut().clear_input();
                changed.force_update();
                return;
            }
            if let Some(request) = state.borrow_mut().load_input(&input, &sources) {
                issue.set(None);
                changed.force_update();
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
        Callback::from(move |navigation| {
            issue.set(state.borrow_mut().navigate(navigation).err());
            changed.force_update();
        })
    };
    let pick_candidate = {
        let state = state.clone();
        Callback::from(move |(generation, index)| {
            state.borrow_mut().pick_candidate(generation, index);
            changed.force_update();
        })
    };

    let state = state.borrow();
    let draft = state.draft();
    let step = draft.map_or(MixerCheckoutStep::Channels, MixerCheckoutDraft::step);
    let on_exit = select_source.reform(|_| String::new());
    let current_source = state.source.and_then(|index| sources.get(index).map(|source| (index, source)));
    html! {
        <section class="tp__form-page" aria-labelledby="mixer-checkout-title">
            <h2 id="mixer-checkout-title">{translate.t("MIXER_CHECKOUT.TITLE")}</h2>
            <p>{translate.t("MIXER_CHECKOUT.LOCAL_ONLY")}</p>
            <ol>
                { for [MixerCheckoutStep::Channels, MixerCheckoutStep::Categories, MixerCheckoutStep::Test,
                    MixerCheckoutStep::Confirmation].map(|item| html! {
                    <li aria-current={(item == step).then_some("step")}>
                        if item == step {
                            <strong>{translate.t(step_key(item))}</strong>
                        } else {
                            {translate.t(step_key(item))}
                        }
                    </li>
                }) }
            </ol>
            if step == MixerCheckoutStep::Channels {
                if sources.is_empty() {
                    <p role="status">{translate.t("MIXER_CHECKOUT.NO_SOURCES")}</p>
                } else {
                    { select_field("mixer-source", &translate.t("LABEL.SOURCE"), &translate.t("MIXER_CHECKOUT.CHOOSE_SOURCE"),
                        &state.source.map_or_else(String::new, |index| index.to_string()),
                        sources.iter().enumerate().map(|(index, source)| (index.to_string(), source_label(&translate, index, source))),
                        select_source.clone()) }
                }
            } else if let Some((index, source)) = current_source {
                <p>{source_label(&translate, index, source)}</p>
            }
            if let Some(draft) = draft {
                <div class="tp__form-page__body">
                    <h3>{translate.t(step_key(step))}</h3>
                    { match step {
                        MixerCheckoutStep::Channels => current_source.map_or_else(Html::default, |(_, source)| {
                            html! {
                                <>
                                    <Input name="mixer-name" label={translate.t("MIXER_CHECKOUT.MIXER_NAME")}
                                        value={draft.mixer().name.clone()} on_change={edit.reform(Edit::MixerName)}/>
                                    { catalog_picker(&translate, &state, source, &load_input, &pick_candidate) }
                                    { channels(&translate, draft.mixer(), &state, &edit) }
                                </>
                            }
                        }),
                        MixerCheckoutStep::Categories => categories(&translate, draft.mixer(), &edit),
                        MixerCheckoutStep::Test => html! { <p role="status">{translate.t("MIXER_CHECKOUT.TEST_UNAVAILABLE")}</p> },
                        MixerCheckoutStep::Confirmation => confirmation(&translate, draft.mixer()),
                    } }
                </div>
                if let Some(error) = issue.as_ref() {
                    <p class="tp__input-error" role="alert">{issue_message(&translate, error)}</p>
                }
                <div class="tp__form-page__toolbar">
                    if step != MixerCheckoutStep::Confirmation {
                        { button("cancel", translate.t("LABEL.CANCEL"), false, false, on_exit.clone()) }
                    }
                    if step != MixerCheckoutStep::Channels {
                        { button("back", translate.t("LABEL.BACK"), false, false, navigate.reform(|_| Navigation::Back)) }
                    }
                    { match step {
                        MixerCheckoutStep::Channels | MixerCheckoutStep::Categories =>
                            button("next", translate.t("MIXER_CHECKOUT.NEXT"), true, false, navigate.reform(|_| Navigation::Next)),
                        MixerCheckoutStep::Test => button("continue-without-test", translate.t("MIXER_CHECKOUT.CONTINUE_WITHOUT_TEST"),
                            true, false, navigate.reform(|_| Navigation::ContinueWithoutTest)),
                        MixerCheckoutStep::Confirmation => button("finish", translate.t("LABEL.CLOSE"), true, false, on_exit),
                    } }
                </div>
            }
        </section>
    }
}

fn source_label(translate: &YewI18n, index: usize, source: &SourceChoice) -> String {
    let label = t_fmt(translate, "MIXER_CHECKOUT.SOURCE_NUMBER", &[("number", &(index + 1).to_string())]);
    let summary = if source.targets.is_empty() {
        source.inputs.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", ")
    } else {
        source.targets.join(", ")
    };
    if summary.is_empty() {
        label
    } else {
        format!("{label} — {summary}")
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

fn catalog_picker(
    translate: &YewI18n,
    state: &CheckoutState,
    source: &SourceChoice,
    load: &Callback<String>,
    on_pick: &Callback<(u64, usize)>,
) -> Html {
    if source.inputs.is_empty() {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.NO_INPUTS")}</p> };
    }
    let input = state.request.as_ref().map_or("", |request| &request.input);
    let status = match &state.catalog {
        Catalog::Idle => Html::default(),
        Catalog::Loading => html! {
            <div role="status">{translate.t("LABEL.LOADING")}<LoadingIndicator loading={true}/></div>
        },
        Catalog::Failed => {
            let input = input.to_owned();
            html! {
                <>
                    <p class="tp__input-error" role="alert">{translate.t("MIXER_CHECKOUT.LOAD_ERROR")}</p>
                    { button("retry", translate.t("LABEL.RETRY"), false, false, load.reform(move |_| input.clone())) }
                </>
            }
        }
        Catalog::Ready(rows) if rows.is_empty() => {
            html! { <p role="status">{translate.t("MIXER_CHECKOUT.EMPTY_LIVE")}</p> }
        }
        Catalog::Ready(rows) => {
            let generation = state.request.as_ref().map_or(0, |request| request.generation);
            let on_pick = on_pick.clone();
            let on_select = Callback::from(move |(_, selection)| {
                if let DropDownSelection::Single(index) = selection {
                    if let Ok(index) = index.parse() {
                        on_pick.emit((generation, index));
                    }
                }
            });
            let options = Rc::new(
                rows.iter()
                    .enumerate()
                    .map(|(index, row)| {
                        let id = &row.pair.stream_id;
                        let label = if row.title.is_empty() { id.to_string() } else { format!("{} ({id})", row.title) };
                        DropDownOption::new(&index.to_string(), html! { {label} }, state.picked == Some(index))
                    })
                    .collect(),
            );
            let label = translate.t("MIXER_CHECKOUT.SAVED_LIVE");
            html! {
                <div class="tp__input" data-mixer-catalog="true">
                    <label>{label.clone()}</label>
                    <Select key={generation.to_string()} name={label} searchable={true} {options} {on_select}/>
                </div>
            }
        }
    };
    html! {
        <>
            { select_field("mixer-input", &translate.t("LABEL.INPUT"), &translate.t("MIXER_CHECKOUT.CHOOSE_INPUT"),
                input, source.inputs.iter().map(|name| (name.to_string(), name.to_string())), load.clone()) }
            {status}
        </>
    }
}

fn channels(translate: &YewI18n, mixer: &MixerDto, state: &CheckoutState, edit: &Callback<Edit>) -> Html {
    html! {
        <>
            <p>{translate.t("MIXER_CHECKOUT.CANDIDATE_ORDER")}</p>
            { for mixer.live.iter().enumerate().map(|(index, channel)| html! {
                <Card>
                    <Input name={format!("mixer-channel-{index}")} label={translate.t("MIXER_CHECKOUT.CHANNEL_NAME")}
                        value={channel.name.clone()} on_change={edit.reform(move |name| Edit::ChannelName(index, name))}/>
                    <ol>
                        { for channel.candidates.iter().enumerate().map(|(candidate_index, candidate)| html! {
                            <li>
                                {candidate_text(candidate)}
                                { button("remove-candidate", translate.t("MIXER_CHECKOUT.REMOVE_CANDIDATE"), false, false,
                                    edit.reform(move |_| Edit::RemoveCandidate(index, candidate_index))) }
                            </li>
                        }) }
                    </ol>
                    <div class="tp__form-page__toolbar">
                        { state.request.as_ref().map(|request| {
                            let generation = request.generation;
                            let can_add = state.picked_pair().is_some_and(|pair| !channel.candidates.contains(pair));
                            button("add-candidate", translate.t("MIXER_CHECKOUT.ADD_CANDIDATE"), false, !can_add,
                                edit.reform(move |_| Edit::AddCandidate(index, generation)))
                        }) }
                        { button("remove-channel", translate.t("MIXER_CHECKOUT.REMOVE_CHANNEL"), false, false,
                            edit.reform(move |_| Edit::RemoveChannel(index))) }
                    </div>
                </Card>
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

fn confirmation(translate: &YewI18n, mixer: &MixerDto) -> Html {
    html! {
        <Card>
            <p role="status">{translate.t("MIXER_CHECKOUT.NOT_APPLIED")}</p>
            <h4>{&mixer.name}</h4>
            <h5>{translate.t("LABEL.CHANNELS")}</h5>
            <ul>
                { for mixer.live.iter().map(|channel| html! {
                    <li>{&channel.name}<ol>
                        { for channel.candidates.iter().map(|candidate| html! { <li>{candidate_text(candidate)}</li> }) }
                    </ol></li>
                }) }
            </ul>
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

fn candidate_text(candidate: &MixerLiveCandidateDto) -> String {
    format!("{} — {}", candidate.input, candidate.stream_id)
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
            MixerCheckoutError::MissingChannels => translate.t("MIXER_CHECKOUT.MISSING_CHANNELS"),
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

#[cfg(all(test, target_arch = "wasm32"))]
#[path = "view.browser.test.rs"]
mod browser_tests;
