use super::{
    button,
    catalog_rows::CatalogRows,
    state::{Catalog, CheckoutState, Edit},
    Input,
};
use crate::{app::components::LoadingIndicator, i18n::YewI18n, model::t_fmt};
use std::{collections::HashMap, sync::Arc};
use web_sys::{HtmlElement, HtmlSelectElement};
use yew::prelude::*;

pub(super) struct CatalogActions<'a> {
    pub(super) load: &'a Callback<String>,
    pub(super) open_all: &'a Callback<()>,
    pub(super) search: &'a Callback<String>,
    pub(super) edit: &'a Callback<Edit>,
}

pub(super) fn catalog_picker(
    translate: &YewI18n,
    state: &CheckoutState,
    inputs: &[Arc<str>],
    actions: CatalogActions<'_>,
    search_ref: &NodeRef,
    rail_ref: &NodeRef,
) -> Html {
    if inputs.is_empty() {
        return html! { <p class="tp__mixer-workspace__empty" role="status">{translate.t("MIXER_CHECKOUT.NO_INPUTS")}</p> };
    }
    let active = state.active_channel();
    let has_unopened = inputs
        .iter()
        .any(|input| matches!(state.input_catalog(input).map(|entry| &entry.catalog), None | Some(Catalog::Idle)));
    let compare = active.and_then(|(_, channel)| {
        let name = channel.name.trim().to_owned();
        (!name.is_empty()).then(|| {
            let label = t_fmt(translate, "MIXER_CHECKOUT.SEARCH_CHANNEL", &[("name", &name)]);
            let search = actions.search.clone();
            let search_ref = search_ref.clone();
            button(
                "search-channel",
                label,
                false,
                false,
                Callback::from(move |_| {
                    search.emit(name.clone());
                    if let Some(input) = search_ref.cast::<HtmlElement>() {
                        let _ = input.focus();
                    }
                }),
            )
        })
    });
    let jump_to_source = {
        let rail_ref = rail_ref.clone();
        Callback::from(move |event: Event| {
            let select = event.target_unchecked_into::<HtmlSelectElement>();
            let Some(index) = usize::try_from(select.selected_index()).ok().and_then(|index| index.checked_sub(1))
            else {
                return;
            };
            let Some(rail) = rail_ref.cast::<HtmlElement>() else { return };
            if let Some(card) = rail.query_selector(&format!("#{}", card_id(index))).ok().flatten() {
                let card_rect = card.get_bounding_client_rect();
                let rail_rect = rail.get_bounding_client_rect();
                let rtl = web_sys::window()
                    .and_then(|window| window.get_computed_style(&rail).ok().flatten())
                    .and_then(|style| style.get_property_value("direction").ok())
                    .is_some_and(|direction| direction == "rtl");
                let delta =
                    if rtl { card_rect.right() - rail_rect.right() } else { card_rect.left() - rail_rect.left() };
                rail.set_scroll_left(rail.scroll_left().saturating_add(delta.round() as i32));
            }
            // Make the same source selectable again after the operator scrolls elsewhere.
            select.set_selected_index(0);
        })
    };
    let mut priorities = HashMap::<&str, HashMap<Arc<str>, usize>>::new();
    if let Some((_, channel)) = active {
        for (index, pair) in channel.candidates.iter().enumerate() {
            priorities.entry(&pair.input).or_default().entry(pair.stream_id.clone()).or_insert(index + 1);
        }
    }
    html! {
        <section class="tp__mixer-input-catalogs" aria-labelledby="mixer-catalog-title">
            <div class="tp__mixer-input-catalogs__heading">
                <h4 id="mixer-catalog-title">{translate.t("MIXER_CHECKOUT.SAVED_LIVE")}</h4>
                if inputs.len() > 1 {
                    <select class="tp__mixer-input-catalogs__jump" name="mixer-jump-source"
                        aria-label={translate.t("MIXER_CHECKOUT.JUMP_SOURCE")} onchange={jump_to_source}>
                        <option value="" disabled=true selected=true>{translate.t("MIXER_CHECKOUT.JUMP_SOURCE")}</option>
                        {for inputs.iter().enumerate().map(|(index, input)| {
                            let name = input.to_string();
                            let label = match state.input_catalog(input).map(|entry| &entry.catalog) {
                                Some(Catalog::Ready(matches)) => format!("{name} ({})", matches.len()),
                                _ => name,
                            };
                            html! { <option key={input.to_string()} value={card_id(index)}>{label}</option> }
                        })}
                    </select>
                }
            </div>
            <div class="tp__mixer-input-catalogs__tools">
                <div class="tp__mixer-input-catalogs__search">
                    <Input name="mixer-catalog-search" label={translate.t("MIXER_CHECKOUT.SEARCH_LIVE")}
                        input_type="search" input_ref={search_ref.clone()} value={state.catalog_query().to_owned()}
                        on_change={actions.search.clone()} />
                </div>
                {compare}
                if has_unopened {
                    {button("open-catalogs", translate.t("MIXER_CHECKOUT.OPEN_CATALOGS"), false, false, {
                        let open_all = actions.open_all.clone();
                        let rail_ref = rail_ref.clone();
                        Callback::from(move |_: MouseEvent| {
                            open_all.emit(());
                            if let Some(rail) = rail_ref.cast::<HtmlElement>() {
                                let _ = rail.focus();
                            }
                        })
                    })}
                }
            </div>
            <div class={classes!("tp__mixer-input-catalogs__columns", format!("mixer-columns-{}", inputs.len().min(3)))}
                role="region" aria-labelledby="mixer-catalog-title" tabindex="0" ref={rail_ref.clone()}>
                {for inputs.iter().enumerate().map(|(index, input)| {
                    let name = input.to_string();
                    let card = card_id(index);
                    let title_id = format!("{card}-title");
                    let catalog = state.input_catalog(input);
                    let priorities = priorities.remove(input.as_ref()).unwrap_or_default();
                    let contains_origins = !priorities.is_empty();
                    let status = match catalog.map(|catalog| &catalog.catalog) {
                        None | Some(Catalog::Idle) => {
                            let name = name.clone();
                            button("load", translate.t("MIXER_CHECKOUT.CHOOSE_INPUT"), false, false, actions.load.reform(move |_| name.clone()))
                        }
                        Some(Catalog::Loading) => html! {
                            <div role="status">{translate.t("LABEL.LOADING")}<LoadingIndicator loading={true}/></div>
                        },
                        Some(Catalog::Failed | Catalog::Forbidden) => {
                            let denied = matches!(catalog.map(|entry| &entry.catalog), Some(Catalog::Forbidden));
                            let key = if denied { "MIXER_CHECKOUT.CATALOG_FORBIDDEN" } else { "MIXER_CHECKOUT.LOAD_ERROR" };
                            let name = name.clone();
                            html! {
                                <>
                                    <p class="tp__input-error" role="alert">{translate.t(key)}</p>
                                    {button("retry", translate.t("LABEL.RETRY"), false, false, actions.load.reform(move |_| name.clone()))}
                                </>
                            }
                        }
                        Some(Catalog::Unsaved) => html! { <p role="status">{translate.t("MIXER_CHECKOUT.EMPTY_LIVE")}</p> },
                        Some(Catalog::Ready(matches)) => {
                            let empty_key = if matches.catalog_is_empty() { "MIXER_CHECKOUT.EMPTY_LIVE" } else { "MIXER_CHECKOUT.NO_MATCHES" };
                            let context = active.and_then(|(id, _)| {
                                catalog.and_then(|entry| entry.request.as_ref()).map(|request| (id, request.generation))
                            });
                            html! {
                                <>
                                    if matches.is_empty() {
                                        <p role="status">{translate.t(empty_key)}</p>
                                    }
                                    <CatalogRows matches={matches.clone()} {context} {priorities} edit={actions.edit.clone()} />
                                </>
                            }
                        }
                    };
                    let result_count = match catalog.map(|entry| &entry.catalog) {
                        Some(Catalog::Ready(matches)) => Some(t_fmt(translate, "MIXER_CHECKOUT.RESULT_COUNT", &[("count", &matches.len().to_string())])),
                        _ => None,
                    };
                    html! {
                        <article key={name.clone()} id={card} data-mixer-input={name.clone()} aria-labelledby={title_id.clone()}
                            class={classes!("tp__mixer-input-catalog", contains_origins.then_some("is-active"))}>
                            <header>
                                <h5 id={title_id} title={name.clone()}>{name}</h5>
                                if let Some(count) = result_count {
                                    <span class="tp__mixer-input-catalog__count">{count}</span>
                                }
                            </header>
                            <div class="tp__mixer-input-catalog__content">{status}</div>
                        </article>
                    }
                })}
            </div>
        </section>
    }
}

fn card_id(index: usize) -> String { format!("mixer-catalog-input-{index}") }
