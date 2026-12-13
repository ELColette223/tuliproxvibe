use crate::app::components::{mixer_checkout::MixerCheckoutView, SourceEditorContext};
use yew::{component, html, use_context, Html};

/// Mixer workspace overlay, opened from a Mixer Target on the canvas.
#[component]
pub(crate) fn SourceMixerPanel() -> Html {
    let context = use_context::<SourceEditorContext>().expect("SourceEditorContext not found");
    let selected = (*context.selected_source_mixer).clone();

    html! {
        if let Some(selection) = selected {
            <section class="tp__mixer-checkout-overlay" role="dialog" aria-modal="true"
                aria-labelledby="mixer-checkout-title" data-mixer-checkout={selection.draft_id.clone()}>
                <MixerCheckoutView key={selection.draft_id.clone()} source_index={selection.source_index}
                    is_existing={selection.is_existing} initial_mixer={Some(selection.initial_mixer)}
                    connected_inputs={selection.connected_inputs} mixer_id={selection.draft_id.clone()}
                    target_block={selection.target_block.map(|token| token.block_id)} />
            </section>
        }
    }
}
