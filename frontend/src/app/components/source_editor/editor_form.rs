use crate::app::components::{
    BlockInstance, ConfigInputView, ConfigOutputView, ConfigTargetView, EditMode, SourceEditorContext,
};
use yew::{classes, component, html, use_context, use_effect_with, use_state, Html};

#[component]
pub fn SourceEditorForm() -> Html {
    let source_editor_ctx = use_context::<SourceEditorContext>().expect("SourceEditorContext not found");
    let visible = use_state(|| false);
    let is_active = matches!(*source_editor_ctx.edit_mode, EditMode::Active(..));

    {
        let visible_set = visible.clone();
        use_effect_with(is_active, move |is_active| {
            if *is_active {
                visible_set.set(true);
            } else {
                visible_set.set(false);
            }
        });
    }

    html! {
        <div class={classes!("tp__source-editor-form-wrapper", if *visible { "active" } else { "" }) }>
            {
                if let EditMode::Active(block, token) = &*source_editor_ctx.edit_mode {
                    match &block.instance {
                        BlockInstance::Input(input) => html! { <ConfigInputView form_token={*token} input={Some(input.clone())} allow_write={source_editor_ctx.allow_write}></ConfigInputView> },
                        BlockInstance::Target(target) => html! { <ConfigTargetView form_token={*token} target={Some(target.clone())} allow_write={source_editor_ctx.allow_write}></ConfigTargetView> },
                        BlockInstance::Output(output) => html! { <ConfigOutputView form_token={*token} output={Some(output.clone())} allow_write={source_editor_ctx.allow_write}></ConfigOutputView> },
                        BlockInstance::Mixer { draft_id } => html! { <div class="tp__source-editor__mixer-form" data-mixer-draft-id={draft_id.clone()}></div> },
                    }
                } else {
                    html!{}
                }
            }
        </div>
    }
}
