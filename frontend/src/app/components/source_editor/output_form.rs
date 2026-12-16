use crate::app::components::{
    BlockFormToken, BlockType, EditMode, HdHomeRunTargetOutputView, M3uTargetOutputView, PluginTargetOutputView,
    SourceEditorContext, StrmTargetOutputView, XtreamTargetOutputView,
};
use shared::model::TargetOutputDto;
use std::rc::Rc;
use yew::{component, html, use_context, Html, Properties};

#[derive(Properties, PartialEq, Clone)]
pub struct ConfigOutputViewProps {
    pub(crate) form_token: BlockFormToken,
    pub(crate) output: Option<Rc<TargetOutputDto>>,
    #[prop_or(true)]
    pub(crate) allow_write: bool,
}

#[component]
pub fn ConfigOutputView(props: &ConfigOutputViewProps) -> Html {
    let source_editor_ctx = use_context::<SourceEditorContext>().expect("SourceEditorContext not found");

    let form_token = props.form_token;

    match &*source_editor_ctx.edit_mode {
        EditMode::Active(block_instance, _) => match block_instance.block_type {
            BlockType::InputXtream
            | BlockType::InputMediaServer
            | BlockType::Target
            | BlockType::TargetMixer
            | BlockType::Mixer => html! {},
            BlockType::OutputM3u => {
                let output = props.output.as_ref().and_then(|to| {
                    if let TargetOutputDto::M3u(m3u) = &**to {
                        Some(Rc::new(m3u.clone()))
                    } else {
                        None
                    }
                });

                html! { <M3uTargetOutputView form_token={form_token} output={output} allow_write={props.allow_write} /> }
            }
            BlockType::OutputXtream => {
                let output = props.output.as_ref().and_then(|to| {
                    if let TargetOutputDto::Xtream(xtream) = &**to {
                        Some(Rc::new(xtream.clone()))
                    } else {
                        None
                    }
                });

                html! { <XtreamTargetOutputView form_token={form_token} output={output} allow_write={props.allow_write} /> }
            }
            BlockType::OutputHdHomeRun => {
                let output = props.output.as_ref().and_then(|to| {
                    if let TargetOutputDto::HdHomeRun(hdhomerun) = &**to {
                        Some(Rc::new(hdhomerun.clone()))
                    } else {
                        None
                    }
                });

                html! { <HdHomeRunTargetOutputView form_token={form_token} output={output} allow_write={props.allow_write} /> }
            }
            BlockType::OutputStrm => {
                let output = props.output.as_ref().and_then(|to| {
                    if let TargetOutputDto::Strm(strm) = &**to {
                        Some(Rc::new(strm.clone()))
                    } else {
                        None
                    }
                });

                html! { <StrmTargetOutputView form_token={form_token} output={output} allow_write={props.allow_write} /> }
            }
            BlockType::OutputPlugin => {
                let output = props.output.as_ref().and_then(|to| {
                    if let TargetOutputDto::Plugin(plugin) = &**to {
                        Some(Rc::new(plugin.clone()))
                    } else {
                        None
                    }
                });

                html! { <PluginTargetOutputView form_token={form_token} output={output} allow_write={props.allow_write} /> }
            }
        },
        EditMode::Inactive => html! {},
    }
}
