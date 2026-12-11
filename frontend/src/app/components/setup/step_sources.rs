use super::setup_helpers::{
    build_setup_app_config, collect_setup_warnings, format_setup_error_message, move_to_next_step,
    move_to_previous_step, prepare_config_and_api_proxy, prepare_sources,
};
use crate::{
    app::{
        components::{Card, SetupContext, SetupStep, SourceEditor, TextButton},
        context::ConfigContext,
    },
    hooks::use_service_context,
    i18n::use_translation,
};
use shared::model::{AppConfigDto, SourcesConfigDto};
use std::rc::Rc;
use yew::prelude::*;

fn source_editor_config(draft: Option<AppConfigDto>) -> ConfigContext {
    ConfigContext {
        api_proxy: draft.as_ref().and_then(|cfg| cfg.api_proxy.as_ref()).map(|api_proxy| Rc::new(api_proxy.clone())),
        config: draft.map(Rc::new),
    }
}

#[component]
pub fn SourcesStep() -> Html {
    let setup_ctx = use_context::<SetupContext>().expect("Setup context not found");
    let config_ctx = use_context::<ConfigContext>().expect("ConfigContext not found");
    let services = use_service_context();
    let translate = use_translation();

    let local_config_context = use_memo(
        (config_ctx.clone(), (*setup_ctx.config_forms).clone(), (*setup_ctx.sources).clone()),
        |(config_ctx, form_state, sources)| {
            source_editor_config(
                sources.as_ref().map(|draft| build_setup_app_config(config_ctx, form_state, draft.clone())),
            )
        },
    );

    let draft_ready = local_config_context.config.is_some();
    let source_error = use_state(|| None::<String>);
    let handle_sources_change = {
        let setup_ctx = setup_ctx.clone();
        let source_error = source_error.clone();
        Callback::from(move |result: Result<SourcesConfigDto, String>| match result {
            Ok(sources) => {
                setup_ctx.sources.set(Some(sources));
                source_error.set(None);
            }
            Err(error) => {
                source_error.set(Some(error));
                // The sidebar can skip already-unlocked steps, including straight to Finish.
                // Require a valid Sources step again before allowing forward navigation.
                if setup_ctx.max_unlocked_step.index() > SetupStep::Sources.index() {
                    setup_ctx.max_unlocked_step.set(SetupStep::Sources);
                }
            }
        })
    };

    let handle_previous = {
        let setup_ctx = setup_ctx.clone();
        Callback::from(move |_| move_to_previous_step(&setup_ctx, SetupStep::Sources))
    };

    let handle_next = {
        let setup_ctx = setup_ctx.clone();
        let config_ctx = config_ctx.clone();
        let services = services.clone();
        let source_error = source_error.clone();
        Callback::from(move |_| {
            if source_error.is_some() {
                return;
            }
            let Some(sources) = setup_ctx.sources.as_ref() else { return };
            let mut app_config = build_setup_app_config(&config_ctx, &setup_ctx.config_forms, sources.clone());
            for warning in collect_setup_warnings(&app_config) {
                services.toastr.warning(warning);
            }

            if let Err(err) = prepare_config_and_api_proxy(&mut app_config) {
                services.toastr.error(format_setup_error_message(err));
                return;
            }

            if let Err(err) = prepare_sources(&mut app_config) {
                services.toastr.error(format_setup_error_message(err));
                return;
            }

            setup_ctx.submit_error.set(None);
            move_to_next_step(&setup_ctx, SetupStep::Sources);
        })
    };

    html! {
        <div class="tp__setup__step tp__setup__step-sources">
            <Card class="tp__setup__step-sources-card">
                <div class="tp__webui-config-view__info tp__config-view-page__info">
                    <span class="info">
                        {"Step 13/16: configure source.yml using the source editor."}
                    </span>
                </div>
                if draft_ready {
                    <div class="tp__setup__source-editor-wrap">
                        <ContextProvider<ConfigContext> context={(*local_config_context).clone()}>
                            <SourceEditor show_save_button={false} on_sources_change={Some(handle_sources_change)} />
                        </ContextProvider<ConfigContext>>
                    </div>
                } else {
                    <p role="status">{ translate.t("LABEL.LOADING") }</p>
                }
                if let Some(error) = source_error.as_ref() {
                    <p class="tp__input-error" role="alert">{ error.clone() }</p>
                }
                <div class="tp__config-view__toolbar tp__form-page__toolbar">
                    <TextButton
                        class="secondary"
                        name="setup_sources_previous"
                        icon="ArrowLeft"
                        title={"Back"}
                        onclick={handle_previous}
                    />
                    <TextButton
                        class="primary"
                        name="setup_sources_next"
                        icon="ArrowRight"
                        title={"Next: ApiUsers"}
                        disabled={!draft_ready || source_error.is_some()}
                        onclick={handle_next}
                    />
                </div>
            </Card>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::model::{ConfigSourceDto, MixerDto};

    #[test]
    fn setup_source_editor_waits_for_delayed_mixer_draft() {
        let initial = source_editor_config(None);
        assert!(initial.config.is_none(), "a pending fetch must not mount the editor with an empty graph");

        let mixer = MixerDto { name: "delivered mixer".into(), ..Default::default() };
        let draft = AppConfigDto {
            sources: SourcesConfigDto {
                inputs: vec![shared::model::ConfigInputDto { name: "input".into(), ..Default::default() }],
                sources: vec![ConfigSourceDto {
                    source_key: String::new(),
                    inputs: vec!["input".into()],
                    targets: vec![shared::model::ConfigTargetDto {
                        name: "bound".into(),
                        mixer: Some(mixer.name.clone()),
                        ..Default::default()
                    }],
                    mixers: vec![mixer.clone()],
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let delivered = source_editor_config(Some(draft));
        let config = delivered.config.unwrap();
        assert_eq!(config.sources.sources[0].mixers, [mixer]);
        assert_eq!(config.sources.sources[0].targets[0].mixer.as_deref(), Some("delivered mixer"));
    }

    #[test]
    fn setup_source_editor_accepts_delivered_default_draft() {
        let delivered = source_editor_config(Some(AppConfigDto::default()));
        assert_eq!(delivered.config.unwrap().sources, SourcesConfigDto::default());
    }
}
