use super::{
    button,
    state::{Catalog, CheckoutState},
    DropDownOption, DropDownSelection, LoadingIndicator, Select,
};
use crate::i18n::YewI18n;
use shared::model::MixerLiveCandidateDto;
use std::rc::Rc;
use yew::{classes, html, Callback, Html};

const MAX_RENDERED_ROWS: usize = 1_000;

pub(super) fn catalog_picker(
    translate: &YewI18n,
    state: &CheckoutState,
    inputs: &[std::sync::Arc<str>],
    load: &Callback<String>,
    on_pick: &Callback<MixerLiveCandidateDto>,
) -> Html {
    if inputs.is_empty() {
        return html! { <p role="status">{translate.t("MIXER_CHECKOUT.NO_INPUTS")}</p> };
    }

    html! {
        <section class="tp__mixer-input-catalogs tp__mixer-inputs" aria-label={translate.t("LABEL.INPUT")}>
            <h4>{translate.t("MIXER_CHECKOUT.SAVED_LIVE")}</h4>
            <div class="tp__mixer-input-catalogs__columns">
                { for inputs.iter().map(|input| {
                    let name = input.to_string();
                    let catalog = state.input_catalog(&name);
                    let active = state.active_input.as_deref() == Some(input.as_ref());
                    let request_generation = catalog.and_then(|catalog| catalog.request.as_ref()).map(|request| request.generation);
                    let status = match catalog.map(|catalog| &catalog.catalog) {
                        None | Some(Catalog::Idle) => html! { <p role="status">{translate.t("MIXER_CHECKOUT.CHOOSE_INPUT")}</p> },
                        Some(Catalog::Loading) => html! {
                            <div role="status">{translate.t("LABEL.LOADING")}<LoadingIndicator loading={true}/></div>
                        },
                        Some(Catalog::Failed) => {
                            let name = name.clone();
                            html! {
                                <>
                                    <p class="tp__input-error" role="alert">{translate.t("MIXER_CHECKOUT.LOAD_ERROR")}</p>
                                    {button("retry", translate.t("LABEL.RETRY"), false, false, load.reform(move |_| name.clone()))}
                                </>
                            }
                        }
                        Some(Catalog::Ready(rows)) if rows.is_empty() => {
                            html! { <p role="status">{translate.t("MIXER_CHECKOUT.EMPTY_LIVE")}</p> }
                        }
                        Some(Catalog::Ready(rows)) => {
                            let selected = catalog.and_then(|catalog| catalog.picked.as_ref());
                            let options = Rc::new(rows.iter().take(MAX_RENDERED_ROWS).map(|row| {
                                let id = &row.pair.stream_id;
                                let label = if row.title.is_empty() { id.to_string() } else { format!("{} ({id})", row.title) };
                                DropDownOption::new(id, html! { {label} }, selected == Some(&row.pair))
                            }).collect());
                            let input_name = name.clone();
                            let on_pick = on_pick.clone();
                            let on_select = Callback::from(move |(_, selection)| {
                                if let DropDownSelection::Single(id) = selection {
                                    on_pick.emit(MixerLiveCandidateDto {
                                        input: input_name.clone().into(),
                                        stream_id: id.into(),
                                    });
                                }
                            });
                            let dropdown_name = name.clone();
                            let label = translate.t("MIXER_CHECKOUT.SAVED_LIVE");
                            html! {
                                <>
                                    <div class="tp__input" data-mixer-catalog="true">
                                        <label>{label.clone()}</label>
                                        <Select key={request_generation.unwrap_or_default().to_string()} name={dropdown_name} searchable={true} {options} {on_select}/>
                                    </div>
                                    if rows.len() > MAX_RENDERED_ROWS {
                                        <p role="status">{"Showing the first 1,000 live channels."}</p>
                                    }
                                </>
                            }
                        }
                    };
                    let load_name = name.clone();
                    html! {
                        <article data-mixer-input={name.clone()} class={classes!("tp__mixer-input-catalog", "tp__mixer-inputs__column", active.then_some("is-active"))}>
                            <h5>{name.clone()}</h5>
                            {status}
                            if !active {
                                {button("load", translate.t("MIXER_CHECKOUT.CHOOSE_INPUT"), false, false, load.reform(move |_| load_name.clone()))}
                            }
                        </article>
                    }
                }) }
            </div>
        </section>
    }
}
