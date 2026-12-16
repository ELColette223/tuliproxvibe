use super::{
    button, candidate_text,
    state::{ChannelId, CheckoutState, Direction, Edit},
    Input,
};
use crate::{
    app::components::{AppIcon, DropDownOption, DropDownSelection, Select},
    i18n::YewI18n,
    model::t_fmt,
};
use std::{collections::HashMap, rc::Rc};
use web_sys::{HtmlElement, KeyboardEvent};
use yew::prelude::*;

pub(super) fn channel_toolbar(
    translate: &YewI18n,
    state: &CheckoutState,
    edit: &Callback<Edit>,
    name_ref: &NodeRef,
) -> Html {
    let active = state.active_channel();
    let editor_open = active.is_some_and(|(id, _)| state.editing_channel_name() == Some(id));
    let rename_ref = NodeRef::default();
    let add_ref = NodeRef::default();
    let position = state.channel_position();
    let previous = state.adjacent_channel(Direction::Previous);
    let next = state.adjacent_channel(Direction::Next);
    html! {
        <div class="tp__mixer-workspace__channel-bar" role="group" aria-label={translate.t("MIXER_CHECKOUT.EDIT_CHANNEL")}>
            <div class="tp__mixer-workspace__channel-toolbar">
                if let Some((current, _)) = active {
                    <span id="mixer-channel-label">{translate.t("MIXER_CHECKOUT.EDIT_CHANNEL")}</span>
                    <div class="tp__mixer-workspace__channel-nav">
                        { channel_step(translate, edit, previous, "prev-channel", "ChevronLeft", "MIXER_CHECKOUT.PREVIOUS_CHANNEL") }
                        { channel_selector(translate, state, edit, current) }
                        { channel_step(translate, edit, next, "next-channel", "ChevronRight", "MIXER_CHECKOUT.NEXT_CHANNEL") }
                    </div>
                    if let Some((current, total)) = position {
                        <span class="tp__mixer-workspace__channel-position" aria-live="polite">{
                            t_fmt(translate, "MIXER_CHECKOUT.CHANNEL_POSITION", &[("current", &current.to_string()), ("total", &total.to_string())])
                        }</span>
                    }
                }
                <div class="tp__mixer-workspace__channel-actions">
                    <button type="button" class="tp__text-button primary" data-mixer-action="add-channel" ref={add_ref.clone()}
                        onclick={edit.reform(|_| Edit::AddChannel)}><span>{translate.t("MIXER_CHECKOUT.ADD_CHANNEL")}</span></button>
                    if let Some((id, _)) = active {
                        <button type="button" class="tp__text-button" data-mixer-action="rename-channel" aria-expanded={editor_open.to_string()}
                            ref={rename_ref.clone()} onclick={edit.reform(move |_| if editor_open { Edit::FinishChannelName(id) } else { Edit::BeginChannelName(id) })}>
                            <span>{translate.t("MIXER_CHECKOUT.RENAME_CHANNEL")}</span>
                        </button>
                    }
                </div>
            </div>
            if let Some((id, channel)) = active.filter(|_| editor_open) {
                {name_editor(translate, id, &channel.name, edit, name_ref, rename_ref, add_ref)}
            } else if active.is_none() {
                <p class="tp__mixer-workspace__hint" role="status">{translate.t("MIXER_CHECKOUT.NO_CHANNELS")}</p>
            }
        </div>
    }
}

fn name_editor(
    translate: &YewI18n,
    id: ChannelId,
    name: &str,
    edit: &Callback<Edit>,
    name_ref: &NodeRef,
    rename_ref: NodeRef,
    add_ref: NodeRef,
) -> Html {
    let finish = {
        let edit = edit.clone();
        Callback::from(move |()| {
            edit.emit(Edit::FinishChannelName(id));
            if let Some(rename) = rename_ref.cast::<HtmlElement>() {
                let _ = rename.focus();
            }
        })
    };
    let onkeydown = {
        let finish = finish.clone();
        Callback::from(move |event: KeyboardEvent| {
            if event.key() == "Enter" && !event.is_composing() {
                event.prevent_default();
                finish.emit(());
            }
        })
    };
    let remove = {
        let edit = edit.clone();
        Callback::from(move |_| {
            edit.emit(Edit::DeleteChannel(id));
            if let Some(add) = add_ref.cast::<HtmlElement>() {
                let _ = add.focus();
            }
        })
    };
    html! {
        <div class="tp__mixer-workspace__name-editor" key={id.to_string()}>
            <Input name="mixer-active-channel-name" label={translate.t("MIXER_CHECKOUT.CHANNEL_NAME")}
                input_ref={name_ref.clone()} value={name.to_owned()} on_change={edit.reform(move |name| Edit::RenameChannel(id, name))}
                {onkeydown}/>
            {button("finish-channel-name", translate.t("LABEL.CLOSE"), false, false, finish.reform(|_| ()))}
            {button("remove-channel", translate.t("MIXER_CHECKOUT.REMOVE_CHANNEL"), false, false, remove)}
        </div>
    }
}

fn channel_step(
    translate: &YewI18n,
    edit: &Callback<Edit>,
    channel: Option<ChannelId>,
    action: &'static str,
    icon: &'static str,
    label_key: &'static str,
) -> Html {
    let edit = edit.clone();
    let onclick = Callback::from(move |_| {
        if let Some(id) = channel {
            edit.emit(Edit::SelectChannel(id));
        }
    });
    icon_button(action, icon, translate.t(label_key), channel.is_none(), onclick)
}

fn channel_selector(translate: &YewI18n, state: &CheckoutState, edit: &Callback<Edit>, current: ChannelId) -> Html {
    let mut keys = HashMap::new();
    let options = state
        .channels()
        .enumerate()
        .map(|(index, (id, channel))| {
            let label = if channel.name.trim().is_empty() {
                t_fmt(translate, "MIXER_CHECKOUT.UNNAMED_CHANNEL", &[("number", &(index + 1).to_string())])
            } else {
                channel.name.clone()
            };
            let key = id.to_string();
            let option = DropDownOption::new(&key, html! { <span>{label}</span> }, id == current);
            keys.insert(key, id);
            option
        })
        .collect();
    let edit = edit.clone();
    let on_select = Callback::from(move |(_, selection): (String, DropDownSelection)| {
        if let DropDownSelection::Single(key) = selection {
            if let Some(&id) = keys.get(&key) {
                edit.emit(Edit::SelectChannel(id));
            }
        }
    });
    html! {
        <div id="mixer-active-channel" class="tp__mixer-workspace__channel-picker">
            <Select name={translate.t("MIXER_CHECKOUT.EDIT_CHANNEL")} options={Rc::new(options)} searchable={true} {on_select} />
        </div>
    }
}

pub(super) fn origins_panel(
    translate: &YewI18n,
    state: &CheckoutState,
    edit: &Callback<Edit>,
    panel_ref: &NodeRef,
    expanded: &UseStateHandle<bool>,
) -> Html {
    let Some((id, channel)) = state.active_channel() else { return Html::default() };
    let title = if channel.name.trim().is_empty() {
        translate.t("MIXER_CHECKOUT.ORIGINS")
    } else {
        t_fmt(translate, "MIXER_CHECKOUT.CHANNEL_ORIGINS", &[("name", &channel.name)])
    };
    let count = channel.candidates.len();
    let summary = html! {
        <>
            <span class="tp__mixer-workspace__origins-title">{title}</span>
            <span class="tp__mixer-workspace__origin-count" aria-live="polite">{
                t_fmt(translate, "MIXER_CHECKOUT.ORIGIN_COUNT", &[("count", &count.to_string())])
            }</span>
        </>
    };
    let hint = translate.t("MIXER_CHECKOUT.CANDIDATE_ORDER");
    let toggle = {
        let expanded = expanded.clone();
        Callback::from(move |_| expanded.set(!*expanded))
    };
    let mut repeated = HashMap::new();
    html! {
        <aside class={classes!("tp__mixer-workspace__origins-panel", (**expanded).then_some("is-expanded"))}
            tabindex="-1" ref={panel_ref.clone()} aria-label={translate.t("MIXER_CHECKOUT.ORIGINS")}>
            <button type="button" class="tp__mixer-workspace__origins-toggle" data-mixer-action="toggle-origins"
                aria-expanded={(**expanded).to_string()} aria-controls="mixer-origins-content" onclick={toggle}>
                {summary.clone()}
                <AppIcon name={if **expanded { "ArrowUp" } else { "ArrowDown" }} />
            </button>
            <div class="tp__mixer-workspace__origins-desktop">{summary}</div>
            <div id="mixer-origins-content" class="tp__mixer-workspace__origins-content" data-mixer-origin-channel={id.to_string()}>
                if count == 0 {
                    <p class="tp__mixer-workspace__hint">{translate.t("MIXER_CHECKOUT.NO_ORIGINS")}</p>
                } else {
                    <p class="tp__mixer-workspace__hint">{hint}</p>
                    <ol role="list" class="tp__mixer-workspace__origins">
                        {for channel.candidates.iter().enumerate().map(|(index, candidate)| {
                            let occurrence = repeated.entry((&candidate.input, &candidate.stream_id)).or_insert(0usize);
                            let key = format!("{id}:{occurrence}:{}:{}{}", candidate.input.len(), candidate.input, candidate.stream_id);
                            *occurrence += 1;
                            let label = candidate_text(state, candidate);
                            let metadata = format!("{} / ID {}", candidate.input, candidate.stream_id);
                            let stream = state.origin_title(candidate).unwrap_or(candidate.stream_id.as_ref());
                            let earlier = candidate.clone();
                            let later = candidate.clone();
                            let remove = candidate.clone();
                            let action_label = |key| format!("{}: {label}", translate.t(key));
                            html! {
                                <li key={key}
                                    data-mixer-origin-input={candidate.input.to_string()} data-mixer-origin-id={candidate.stream_id.to_string()}>
                                    <div class="tp__mixer-workspace__origin-details">
                                        <span class="tp__mixer-workspace__origin-position" aria-hidden="true">{index + 1}</span>
                                        <div>
                                            <strong title={stream.to_owned()}>{stream}</strong>
                                            <small title={metadata.clone()}>{metadata}</small>
                                        </div>
                                    </div>
                                    <div class="tp__mixer-workspace__origin-actions">
                                        {icon_button("move-origin-up", "ArrowUp", action_label("LABEL.MOVE_UP"), index == 0,
                                            edit.reform(move |_| Edit::MoveCandidate(id, earlier.clone(), Direction::Previous)))}
                                        {icon_button("move-origin-down", "ArrowDown", action_label("LABEL.MOVE_DOWN"), index + 1 == count,
                                            edit.reform(move |_| Edit::MoveCandidate(id, later.clone(), Direction::Next)))}
                                        {icon_button("remove-candidate", "Close", action_label("MIXER_CHECKOUT.REMOVE_CANDIDATE"), false,
                                            edit.reform(move |_| Edit::RemoveCandidate(id, remove.clone())))}
                                    </div>
                                </li>
                            }
                        })}
                    </ol>
                }
            </div>
        </aside>
    }
}

fn icon_button(
    action: &'static str,
    icon: &'static str,
    label: String,
    disabled: bool,
    onclick: Callback<MouseEvent>,
) -> Html {
    html! {
        <button type="button" class="tp__icon-button tp__mixer-workspace__compact-action" data-mixer-action={action}
            aria-label={label.clone()} title={label} aria-disabled={disabled.to_string()}
            onclick={Callback::from(move |event: MouseEvent| { if !disabled { onclick.emit(event); } })}>
            <AppIcon name={icon} />
        </button>
    }
}
