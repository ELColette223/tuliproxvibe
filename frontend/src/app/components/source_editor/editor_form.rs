use crate::app::components::{
    mixer_checkout::MixerCheckoutView, BlockInstance, ConfigInputView, ConfigOutputView, ConfigTargetView, EditMode,
    SourceEditorContext,
};
use yew::{classes, component, html, use_context, use_effect_with, use_state, Callback, Html};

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
                        BlockInstance::Mixer(source_index) => {
                            let source_index = *source_index;
                            let source = source_editor_ctx.config.sources.sources.get(source_index);
                            html! {
                                <div class="tp__source-editor__mixer-block">
                                    <h2>{format!("Source {} Mixer", source_index + 1)}</h2>
                                    if let Some(source) = source {
                                        <p><strong>{"Inputs: "}</strong>{source.inputs.iter().map(|name| name.as_ref()).collect::<Vec<_>>().join(", ")}</p>
                                        <p><strong>{"Targets: "}</strong>{if source.targets.is_empty() { "None".to_owned() } else { source.targets.iter().map(|target| target.name.as_str()).collect::<Vec<_>>().join(", ") }}</p>
                                        <ul>
                                            {for source.mixers.iter().enumerate().map(|(index, mixer)| {
                                                let open = source_editor_ctx.open_source_mixer.clone();
                                                html! { <li>
                                                    <button type="button" disabled={source_editor_ctx.dirty}
                                                        data-open-source-mixer={format!("{source_index}:{index}")}
                                                        onclick={Callback::from(move |_| open.emit((source_index, Some(index))))}>{format!("Edit {}", mixer.name)}</button>
                                                </li> }
                                            })}
                                        </ul>
                                        <button type="button" disabled={source_editor_ctx.dirty} data-open-source-mixer={format!("{source_index}:new")}
                                            onclick={{ let open = source_editor_ctx.open_source_mixer.clone(); Callback::from(move |_| open.emit((source_index, None))) }}>{"Add Mixer"}</button>
                                    }
                                    if let Some((selected_source, mixer_index)) = *source_editor_ctx.selected_source_mixer {
                                        if selected_source == source_index {
                                            <MixerCheckoutView key={format!("{source_index}-{:?}", mixer_index)} source_index={source_index} mixer_index={mixer_index} is_existing={mixer_index.is_some()} />
                                        }
                                    }
                                </div>
                            }
                        },
                    }
                } else {
                    html!{}
                }
            }
        </div>
    }
}
