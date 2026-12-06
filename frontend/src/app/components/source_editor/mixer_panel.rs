use crate::app::components::{mixer_checkout::MixerCheckoutView, SourceEditorContext};
use yew::{component, html, use_context, Callback, Html};

#[component]
pub(crate) fn SourceMixerPanel() -> Html {
    let context = use_context::<SourceEditorContext>().expect("SourceEditorContext not found");
    let translate = crate::i18n::use_translation();
    let selected = *context.selected_source_mixer;

    html! {
        <section class="tp__source-editor__mixer-panel" aria-labelledby="source-mixer-heading">
            <h2 id="source-mixer-heading">{translate.t("MIXER_CHECKOUT.TITLE")}</h2>
            <div class="tp__source-editor__mixer-sources">
                {for context.config.sources.sources.iter().enumerate().map(|(source_index, source)| {
                let open = context.open_source_mixer.clone();
                let source_label = crate::model::t_fmt(&translate, "MIXER_CHECKOUT.SOURCE_NUMBER", &[("number", &(source_index + 1).to_string())]);
                html! {
                    <article class="tp__source-editor__mixer-source" key={source_index}>
                        <h3>{source_label}</h3>
                        <p><strong>{translate.t("MIXER_CHECKOUT.SOURCE_INPUTS")}{": "}</strong>
                            {if source.inputs.is_empty() { translate.t("MIXER_CHECKOUT.NO_INPUTS") }
                             else { source.inputs.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", ") }}
                        </p>
                        <ul>{for source.mixers.iter().enumerate().map(|(index, mixer)| {
                            let open = open.clone();
                            let label = format!("{}: {}", translate.t("MIXER_CHECKOUT.EDIT_MIXER"), mixer.name);
                            html! { <li key={index}><button type="button" disabled={context.dirty || !context.mixer_allow_write}
                                data-open-source-mixer={format!("{source_index}:{index}")}
                                onclick={Callback::from(move |_| open.emit((source_index, Some(index))))}>{label}</button></li> }
                        })}</ul>
                        <button type="button" disabled={context.dirty || !context.mixer_allow_write}
                            data-open-source-mixer={format!("{source_index}:new")}
                            onclick={Callback::from(move |_| open.emit((source_index, None)))}>{translate.t("MIXER_CHECKOUT.ADD_MIXER")}</button>
                    </article>
                }
            })}
            </div>
            {if let Some((source_index, mixer_index)) = selected {
                html! { <div class="tp__source-editor__mixer-checkout">
                    <MixerCheckoutView key={format!("{source_index}-{:?}", mixer_index)} source_index={source_index}
                        mixer_index={mixer_index} is_existing={mixer_index.is_some()} />
                </div> }
            } else { html!{} }}
        </section>
    }
}
