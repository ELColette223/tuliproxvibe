use super::{
    common::CommonInputForm, libraries_from_text, libraries_to_text, mutate_media_server, ConfigInputFormAction,
    ConfigInputFormState, LABEL_API_KEY, LABEL_CATALOG_OPTIONS, LABEL_INCLUDE_MEDIA_SOURCES, LABEL_LIBRARIES,
    LABEL_MEDIA_SERVER, LABEL_PAGE_SIZE, LABEL_REQUEST_DELAY_MS, LABEL_TOKEN, LABEL_USER_ID,
};
use crate::{
    app::components::{
        input::Input, number_input::NumberInput, selection_parse_first, Card, DropDownOption, DropDownSelection,
        HideContent, Select, TitledCard, ToggleSwitch,
    },
    config_field_child,
    i18n::use_translation,
};
use shared::model::{InputType, MediaServerInputConfigDto};
use std::rc::Rc;
use yew::{component, html, Callback, Html, Properties, UseReducerHandle};

pub fn media_server_flavor_label_key(flavor: InputType) -> &'static str {
    match flavor {
        InputType::Emby => "LABEL.EMBY",
        InputType::Jellyfin => "LABEL.JELLYFIN",
        _ => "LABEL.MEDIA_SERVER",
    }
}

fn media_server_flavor_options(selected: InputType, translate: impl Fn(&str) -> String) -> Rc<Vec<DropDownOption>> {
    let flavors = [InputType::Jellyfin, InputType::Emby];
    Rc::new(
        flavors
            .iter()
            .map(|&flavor| {
                let id = flavor.to_string();
                let label = translate(media_server_flavor_label_key(flavor));
                DropDownOption::new(&id, html! { label }, flavor == selected)
            })
            .collect(),
    )
}

#[derive(Properties, Clone)]
pub(super) struct MediaServerInputFormProps {
    pub state: UseReducerHandle<ConfigInputFormState>,
    pub allow_write: bool,
}

impl PartialEq for MediaServerInputFormProps {
    fn eq(&self, _other: &Self) -> bool { false }
}

#[component]
pub(super) fn MediaServerInputForm(props: &MediaServerInputFormProps) -> Html {
    let translate = use_translation();
    let state = props.state.clone();
    let input_type = state.form.input_type;

    let flavor_field = if props.allow_write {
        let options = media_server_flavor_options(input_type, |key| translate.t(key));
        let on_flavor_select = {
            let state = state.clone();
            Callback::from(move |(_, selection): (String, DropDownSelection)| {
                if let Some(new_flavor) = selection_parse_first::<InputType>(&selection) {
                    if new_flavor.is_media_server() && new_flavor != state.form.input_type {
                        state.dispatch(ConfigInputFormAction::InputType(new_flavor));
                    }
                }
            })
        };
        config_field_child!(translate.t(LABEL_MEDIA_SERVER), "INPUT_FORM.MEDIA_SERVER_FLAVOR", {
            html! {
                <Select name="media_server_flavor" multi_select={false} required={true}
                    options={options} on_select={on_flavor_select} />
            }
        })
    } else {
        config_field_child!(translate.t(LABEL_MEDIA_SERVER), "INPUT_FORM.MEDIA_SERVER_FLAVOR", {
            html! { <span class="tp__form-field__value">{translate.t(media_server_flavor_label_key(input_type))}</span> }
        })
    };

    let lead = html! {
        <div class="tp__config-view__cols-2">
            { flavor_field }
        </div>
    };

    html! {
        <CommonInputForm state={props.state.clone()} allow_write={props.allow_write} simple_url={true} lead={lead} />
    }
}

#[derive(Properties, Clone)]
pub(super) struct MediaServerSettingsFormProps {
    pub state: UseReducerHandle<ConfigInputFormState>,
    pub allow_write: bool,
}

impl PartialEq for MediaServerSettingsFormProps {
    fn eq(&self, _other: &Self) -> bool { false }
}

#[component]
pub(super) fn MediaServerSettingsForm(props: &MediaServerSettingsFormProps) -> Html {
    let translate = use_translation();
    let state = props.state.clone();

    let media_server = state.form.media_server.clone().unwrap_or_default();
    let token = media_server.token.clone().unwrap_or_default();
    let api_key = media_server.api_key.clone().unwrap_or_default();
    let user_id = media_server.user_id.clone().unwrap_or_default();
    let libraries = libraries_to_text(&media_server.libraries);
    let page_size = media_server.catalog.page_size;
    let request_delay_ms = media_server.catalog.request_delay_ms;
    let include_media_sources = media_server.catalog.include_media_sources;

    if !props.allow_write {
        return html! {
            <>
                <Card class="tp__config-view__card">
                    <TitledCard title={translate.t(LABEL_MEDIA_SERVER)}>
                        <div class="tp__config-view__cols-2">
                            { secret_field(translate.t(LABEL_TOKEN), "MEDIA_SERVER.TOKEN", token) }
                            { secret_field(translate.t(LABEL_API_KEY), "MEDIA_SERVER.API_KEY", api_key) }
                        </div>
                        <div class="tp__config-view__cols-2">
                            { text_field(translate.t(LABEL_USER_ID), "MEDIA_SERVER.USER_ID", user_id) }
                        </div>
                    </TitledCard>
                </Card>
                <Card class="tp__config-view__card">
                    { text_field(translate.t(LABEL_LIBRARIES), "MEDIA_SERVER.LIBRARIES", libraries) }
                </Card>
                <Card class="tp__config-view__card">
                    <TitledCard title={translate.t(LABEL_CATALOG_OPTIONS)}>
                        <div class="tp__config-view__cols-2">
                            { config_field_child!(translate.t(LABEL_PAGE_SIZE), "MEDIA_SERVER.PAGE_SIZE", { html! { <span class="tp__form-field__value">{page_size.to_string()}</span> } }) }
                            { config_field_child!(translate.t(LABEL_REQUEST_DELAY_MS), "MEDIA_SERVER.REQUEST_DELAY_MS", { html! { <span class="tp__form-field__value">{request_delay_ms.to_string()}</span> } }) }
                        </div>
                        <div class="tp__config-view__cols-2">
                            { config_field_child!(translate.t(LABEL_INCLUDE_MEDIA_SOURCES), "MEDIA_SERVER.INCLUDE_MEDIA_SOURCES", {
                                html! { <ToggleSwitch value={include_media_sources} readonly={true} /> }
                            })}
                        </div>
                    </TitledCard>
                </Card>
            </>
        };
    }

    let text_callback = |update: fn(&mut MediaServerInputConfigDto, Option<String>)| {
        let state = state.clone();
        Callback::from(move |value: String| {
            let value = (!value.is_empty()).then_some(value);
            let media_server = mutate_media_server(&state.form.media_server, |config| update(config, value));
            state.dispatch(ConfigInputFormAction::MediaServer(media_server));
        })
    };
    let bool_callback = |update: fn(&mut MediaServerInputConfigDto, bool)| {
        let state = state.clone();
        Callback::from(move |value| {
            let media_server = mutate_media_server(&state.form.media_server, |config| update(config, value));
            state.dispatch(ConfigInputFormAction::MediaServer(media_server));
        })
    };
    let on_libraries = {
        let state = state.clone();
        Callback::from(move |value: String| {
            let media_server = mutate_media_server(&state.form.media_server, |config| {
                config.libraries = libraries_from_text(&value, &config.libraries);
            });
            state.dispatch(ConfigInputFormAction::MediaServer(media_server));
        })
    };

    html! {
        <>
            <Card class="tp__config-view__card">
                <TitledCard title={translate.t(LABEL_MEDIA_SERVER)}>
                    <div class="tp__config-view__cols-2">
                        <Input name="media_server_token" field_id={Some("MEDIA_SERVER.TOKEN".to_string())}
                            label={Some(translate.t(LABEL_TOKEN))} value={token} hidden={true}
                            on_change={Some(text_callback(|config, value| config.token = value))} />
                        <Input name="media_server_api_key" field_id={Some("MEDIA_SERVER.API_KEY".to_string())}
                            label={Some(translate.t(LABEL_API_KEY))} value={api_key} hidden={true}
                            on_change={Some(text_callback(|config, value| config.api_key = value))} />
                    </div>
                    <div class="tp__config-view__cols-2">
                        <Input name="media_server_user_id" field_id={Some("MEDIA_SERVER.USER_ID".to_string())}
                            label={Some(translate.t(LABEL_USER_ID))} value={user_id}
                            on_change={Some(text_callback(|config, value| config.user_id = value))} />
                    </div>
                </TitledCard>
            </Card>
            <Card class="tp__config-view__card">
                <Input name="media_server_libraries" field_id={Some("MEDIA_SERVER.LIBRARIES".to_string())}
                    label={Some(translate.t(LABEL_LIBRARIES))} value={libraries} on_change={Some(on_libraries)} />
            </Card>
            <Card class="tp__config-view__card">
                <TitledCard title={translate.t(LABEL_CATALOG_OPTIONS)}>
                    <div class="tp__config-view__cols-2">
                        <NumberInput name="media_server_page_size" field_id={Some("MEDIA_SERVER.PAGE_SIZE".to_string())}
                            label={Some(translate.t(LABEL_PAGE_SIZE))} value={Some(i64::from(page_size))}
                            min_i64={Some(1)} max_i64={Some(i64::from(u16::MAX))}
                            on_change={Callback::from({
                                let state = state.clone();
                                move |value: Option<i64>| {
                                    if let Some(value) = value.and_then(|v| u16::try_from(v).ok()).filter(|&v| v > 0) {
                                        let media_server = mutate_media_server(&state.form.media_server, |config| {
                                            config.catalog.page_size = value;
                                        });
                                        state.dispatch(ConfigInputFormAction::MediaServer(media_server));
                                    }
                                }
                            })} />
                        <NumberInput name="media_server_request_delay_ms" field_id={Some("MEDIA_SERVER.REQUEST_DELAY_MS".to_string())}
                            label={Some(translate.t(LABEL_REQUEST_DELAY_MS))} value={Some(i64::try_from(request_delay_ms).unwrap_or(0))}
                            min_i64={Some(0)}
                            on_change={Callback::from({
                                let state = state.clone();
                                move |value: Option<i64>| {
                                    if let Some(value) = value.and_then(|v| u64::try_from(v).ok()) {
                                        let media_server = mutate_media_server(&state.form.media_server, |config| {
                                            config.catalog.request_delay_ms = value;
                                        });
                                        state.dispatch(ConfigInputFormAction::MediaServer(media_server));
                                    }
                                }
                            })} />
                    </div>
                    <div class="tp__config-view__cols-2">
                        { config_field_child!(translate.t(LABEL_INCLUDE_MEDIA_SOURCES), "MEDIA_SERVER.INCLUDE_MEDIA_SOURCES", {
                            html! { <ToggleSwitch value={include_media_sources}
                                on_change={bool_callback(|config, value| config.catalog.include_media_sources = value)} /> }
                        })}
                    </div>
                </TitledCard>
            </Card>
        </>
    }
}

fn secret_field(label: String, field_id: &'static str, value: String) -> Html {
    config_field_child!(label, field_id, {
        html! { <span class="tp__form-field__value"><HideContent content={value} /></span> }
    })
}

fn text_field(label: String, field_id: &'static str, value: String) -> Html {
    config_field_child!(label, field_id, {
        html! { <span class="tp__form-field__value">{value}</span> }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_server_picker_offers_only_jellyfin_and_emby() {
        let options = media_server_flavor_options(InputType::Emby, str::to_owned);
        assert_eq!(options.iter().map(|option| option.id.as_str()).collect::<Vec<_>>(), ["jellyfin", "emby"]);
        assert!(!options[0].selected && options[1].selected);
    }
}
