use super::{
    button,
    state::{catalog_matches, Catalog, CheckoutState},
    Input, LoadingIndicator,
};
use crate::i18n::YewI18n;
use shared::model::MixerLiveCandidateDto;
use std::sync::Arc;
use yew::{classes, component, html, use_state, Callback, Html, Properties};

// Limit the displayed list, not the searchable catalog.
const MAX_VISIBLE_ROWS: usize = 60;

pub(super) fn catalog_picker(
    translate: &YewI18n,
    state: &CheckoutState,
    inputs: &[Arc<str>],
    load: &Callback<String>,
    on_pick: &Callback<MixerLiveCandidateDto>,
) -> Html {
    if inputs.is_empty() {
        return html! { <p class="tp__mixer-workspace__empty" role="status">{translate.t("MIXER_CHECKOUT.NO_INPUTS")}</p> };
    }
    html! {
        <section class="tp__mixer-input-catalogs" aria-label={translate.t("MIXER_CHECKOUT.SAVED_LIVE")}>
            <h4>{translate.t("MIXER_CHECKOUT.SAVED_LIVE")}</h4>
            <div class="tp__mixer-input-catalogs__columns">
                { for inputs.iter().enumerate().map(|(index, input)| {
                    let name = input.to_string();
                    let catalog = state.input_catalog(input);
                    let active = state.active_input.as_deref() == Some(input.as_ref());
                    let status = match catalog.map(|catalog| &catalog.catalog) {
                        None | Some(Catalog::Idle) => {
                            let name = name.clone();
                            button("load", translate.t("MIXER_CHECKOUT.CHOOSE_INPUT"), false, false, load.reform(move |_| name.clone()))
                        }
                        Some(Catalog::Loading) => html! {
                            <div role="status">{translate.t("LABEL.LOADING")}<LoadingIndicator loading={true}/></div>
                        },
                        Some(Catalog::Failed | Catalog::Forbidden) => {
                            let denied = matches!(catalog.map(|catalog| &catalog.catalog), Some(Catalog::Forbidden));
                            let key = if denied { "MIXER_CHECKOUT.CATALOG_FORBIDDEN" } else { "MIXER_CHECKOUT.LOAD_ERROR" };
                            let name = name.clone();
                            html! {
                                <>
                                    <p class="tp__input-error" role="alert">{translate.t(key)}</p>
                                    {button("retry", translate.t("LABEL.RETRY"), false, false, load.reform(move |_| name.clone()))}
                                </>
                            }
                        }
                        Some(Catalog::Unsaved) => html! { <p role="status">{translate.t("MIXER_CHECKOUT.EMPTY_LIVE")}</p> },
                        Some(Catalog::Ready(rows)) if rows.is_empty() => {
                            html! { <p role="status">{translate.t("MIXER_CHECKOUT.EMPTY_LIVE")}</p> }
                        }
                        Some(Catalog::Ready(rows)) => html! {
                            <CatalogList {index} rows={rows.clone()}
                                selected={catalog.filter(|_| active).and_then(|catalog| catalog.picked.clone())}
                                on_pick={on_pick.clone()} />
                        },
                    };
                    html! {
                        <article key={name.clone()} data-mixer-input={name.clone()}
                            class={classes!("tp__mixer-input-catalog", active.then_some("is-active"))}>
                            <h5>{name}</h5>
                            {status}
                        </article>
                    }
                }) }
            </div>
        </section>
    }
}

#[derive(Properties, PartialEq)]
struct CatalogListProps {
    index: usize,
    rows: std::rc::Rc<Vec<super::state::CatalogRow>>,
    selected: Option<MixerLiveCandidateDto>,
    on_pick: Callback<MixerLiveCandidateDto>,
}

#[component]
fn CatalogList(props: &CatalogListProps) -> Html {
    let translate = crate::i18n::use_translation();
    let query = use_state(String::new);
    let rows = catalog_matches(&props.rows, query.as_str(), MAX_VISIBLE_ROWS + 1);
    html! {
        <div data-mixer-catalog="true">
            <Input name={format!("mixer-search-{}", props.index)} label={translate.t("MIXER_CHECKOUT.SEARCH_LIVE")}
                value={(*query).clone()} on_change={Callback::from(move |value| query.set(value))} />
            if rows.is_empty() {
                <p role="status">{translate.t("MIXER_CHECKOUT.NO_MATCHES")}</p>
            } else {
                <ul class="tp__mixer-input-catalog__rows">
                    {for rows.iter().take(MAX_VISIBLE_ROWS).map(|row| {
                        let pair = row.pair.clone();
                        let selected = props.selected.as_ref() == Some(&pair);
                        let id = pair.stream_id.clone();
                        let name = if row.title.is_empty() { id.as_ref() } else { row.title.as_ref() };
                        let pick = props.on_pick.reform(move |_| pair.clone());
                        html! {
                            <li key={id.to_string()}>
                                <button type="button" data-mixer-action="pick-origin" aria-pressed={selected.to_string()} onclick={pick}>
                                    <span>{name}</span><small>{format!("ID {id}")}</small>
                                </button>
                            </li>
                        }
                    })}
                </ul>
                if rows.len() > MAX_VISIBLE_ROWS {
                    <p class="tp__mixer-workspace__hint">{translate.t("MIXER_CHECKOUT.REFINE_SEARCH")}</p>
                }
            }
        </div>
    }
}
