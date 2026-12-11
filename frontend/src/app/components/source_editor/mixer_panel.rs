use crate::app::components::{mixer_checkout::MixerCheckoutView, SourceEditorContext};
use yew::{component, html, use_context, Html};

/// Dedicated Mixer workspace overlay. Mixers are opened from their canvas blocks;
/// no Source-indexed list is rendered below the canvas.
#[component]
pub(crate) fn SourceMixerPanel() -> Html {
    let context = use_context::<SourceEditorContext>().expect("SourceEditorContext not found");
    let translate = crate::i18n::use_translation();
    let selected = (*context.selected_source_mixer).clone();

    html! {
        if let Some(selection) = selected {
            <section class="tp__mixer-checkout-overlay" aria-label="Mixer checkout" data-mixer-checkout={selection.draft_id.clone()}>
                <div class="tp__mixer-checkout-overlay__header">
                    <h2>{translate.t("MIXER_CHECKOUT.TITLE")}</h2>
                    <button type="button" disabled={context.saving_sources} onclick={context.close_source_mixer.reform(|_| ())}>{translate.t("LABEL.CANCEL")}</button>
                </div>
                <p>{translate.t("MIXER_CHECKOUT.LOCAL_ONLY")}</p>
                <ol class="tp__mixer-checkout-steps">
                    <li>{translate.t("MIXER_CHECKOUT.MIXER_NAME")}</li>
                    <li>{translate.t("MIXER_CHECKOUT.CATEGORIES")}</li>
                    <li>{translate.t("MIXER_CHECKOUT.TEST")}</li>
                    <li>{translate.t("MIXER_CHECKOUT.CONFIRMATION")}</li>
                </ol>
                <div class="tp__mixer-checkout-content">
                    <MixerCheckoutView key={selection.draft_id.clone()} source_index={selection.source_index} mixer_index={None}
                        is_existing={selection.is_existing} initial_mixer={Some(selection.initial_mixer)}
                        connected_inputs={selection.connected_inputs} mixer_id={selection.draft_id.clone()} />
                </div>
            </section>
        }
    }
}
