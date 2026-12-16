use crate::{
    app::{
        components::{
            convert_bool_to_chip_style, make_translated_header_callback, menu_item::MenuItem, popup_menu::PopupMenu,
            AppIcon, Chip, FilterView, PlaylistMappings, PlaylistProcessing, RevealContent, Table, TableDefinition,
            TargetOptions, TargetOutput, TargetRename, TargetSort, TargetWatch, ToggleSwitch,
        },
        ConfigContext,
    },
    hooks::use_service_context,
    html_if,
    i18n::use_translation,
    model::DialogResult,
    services::DialogService,
};
use shared::model::{ConfigTargetDto, SortOrder, SourcesConfigDto};
use std::{rc::Rc, str::FromStr};
use yew::{platform::spawn_local, prelude::*};

crate::app::components::define_table_columns! {
    enum TargetColumn {
        Actions => ("actions", "TABLE_COLUMNS.ACTIONS") {
            can_hide: false,
            content: false,
            header_label: Some("LABEL.EMPTY"),
        },
        Enabled => ("enabled", "LABEL.ENABLED"),
        Name => ("name", "LABEL.NAME") { can_hide: false },
        Output => ("output", "LABEL.OUTPUT"),
        Options => ("options", "LABEL.OPTIONS"),
        Sort => ("sort", "LABEL.SORT"),
        Filter => ("filter", "LABEL.FILTER"),
        Rename => ("rename", "LABEL.RENAME"),
        Mapping => ("mapping", "LABEL.MAPPING"),
        ProcessingOrder => ("processing_order", "LABEL.PROCESSING_ORDER"),
        Watch => ("watch", "LABEL.WATCH"),
        UseMemoryCache => ("use_memory_cache", "LABEL.USE_MEMORY_CACHE"),
    }
}

#[derive(Properties, PartialEq, Clone)]
pub struct TargetTableProps {
    pub targets: Option<Vec<Rc<ConfigTargetDto>>>,
}

#[component]
pub fn TargetTable(props: &TargetTableProps) -> Html {
    let translate = use_translation();
    let columns = use_memo((), |()| TargetColumn::columns());
    let services = use_service_context();
    let dialog = use_context::<DialogService>().expect("Dialog service not found");
    let config_ctx = use_context::<ConfigContext>().expect("Config context not found");
    let popup_anchor_ref = use_state(|| None::<web_sys::Element>);
    let popup_is_open = use_state(|| false);
    let selected_dto = use_state(|| None::<Rc<ConfigTargetDto>>);

    let handle_popup_close = {
        let set_is_open = popup_is_open.clone();
        Callback::from(move |()| {
            set_is_open.set(false);
        })
    };

    let handle_popup_onclick = {
        let set_selected_dto = selected_dto.clone();
        let set_anchor_ref = popup_anchor_ref.clone();
        let set_is_open = popup_is_open.clone();
        Callback::from(move |(dto, event): (Rc<ConfigTargetDto>, MouseEvent)| {
            if let Some(target) = event.target_dyn_into::<web_sys::Element>() {
                set_selected_dto.set(Some(dto.clone()));
                set_anchor_ref.set(Some(target));
                set_is_open.set(true);
            }
        })
    };

    let render_header_cell = make_translated_header_callback(translate.clone(), |index| {
        TargetColumn::from_index(index).map(TargetColumn::header_label)
    });

    let render_data_cell = {
        let translator = translate.clone();
        let popup_onclick = handle_popup_onclick.clone();
        Callback::<(usize, usize, Rc<ConfigTargetDto>), Html>::from(
            move |(row, col, dto): (usize, usize, Rc<ConfigTargetDto>)| match TargetColumn::from_index(col) {
                Some(TargetColumn::Actions) => {
                    let popup_onclick = popup_onclick.clone();
                    html! {
                        <button class="tp__icon-button"
                            onclick={Callback::from(move |event: MouseEvent| popup_onclick.emit((dto.clone(), event)))}
                            data-row={row.to_string()}>
                            <AppIcon name="Popup"></AppIcon>
                        </button>
                    }
                }
                Some(TargetColumn::Enabled) => html! { <Chip class={ convert_bool_to_chip_style(dto.enabled) }
                label={if dto.enabled {translator.t("LABEL.ACTIVE")} else { translator.t("LABEL.DISABLED")} }
                 /> },
                Some(TargetColumn::Name) => html! { dto.name.as_str() },
                Some(TargetColumn::Output) => html! { <TargetOutput target={Rc::clone(&dto)} /> },
                Some(TargetColumn::Options) => {
                    html! { <RevealContent preview={ html!{translator.t("LABEL.SETTINGS")}}><TargetOptions target={Rc::clone(&dto)} /></RevealContent> }
                }
                Some(TargetColumn::Sort) => dto.sort.as_ref().map_or_else(
                    || html! {},
                    |_s| html! { <RevealContent><TargetSort target={Rc::clone(&dto)} /></RevealContent> },
                ),
                Some(TargetColumn::Filter) => {
                    let filters = [
                        (translator.t("LABEL.FILTER"), dto.filter.t_processing.as_ref()),
                        (translator.t("LABEL.PERSIST_FILTER"), dto.filter.t_persist.as_ref()),
                    ];
                    let rendered = filters.into_iter().filter_map(|(label, filter)| {
                        filter.map(|filter| {
                            html! {
                                <div>
                                    <strong>{label}</strong>
                                    <FilterView pretty={true} filter={filter.clone()} />
                                </div>
                            }
                        })
                    });
                    html! { <RevealContent>{ for rendered }</RevealContent> }
                }
                Some(TargetColumn::Rename) => dto.rename.as_ref().map_or_else(
                    || html! {},
                    |_r| html! { <RevealContent><TargetRename target={Rc::clone(&dto)} /></RevealContent> },
                ),
                Some(TargetColumn::Mapping) => {
                    let mapping_oneliner = dto.mapping.as_ref().map(|v| v.join(", ")).unwrap_or_default();
                    html_if!(!mapping_oneliner.is_empty(),
                            { <RevealContent preview={Some(html! { mapping_oneliner })}><PlaylistMappings mappings={dto.mapping.clone()} /></RevealContent> })
                }
                Some(TargetColumn::ProcessingOrder) => html! { <PlaylistProcessing order={dto.processing_order} /> },
                Some(TargetColumn::Watch) => html! { <TargetWatch  target={Rc::clone(&dto)} /> },
                Some(TargetColumn::UseMemoryCache) => {
                    html! { <ToggleSwitch value={dto.use_memory_cache} readonly={true} /> }
                }
                _ => html! {""},
            },
        )
    };

    let on_sort = Callback::<Option<(usize, SortOrder)>, ()>::from(move |_args| {});

    let table_definition = {
        let columns = columns.clone();
        // first register for config update
        let render_header_cell_cb = render_header_cell.clone();
        let render_data_cell_cb = render_data_cell.clone();

        let on_sort = on_sort.clone();

        use_memo(props.targets.clone(), move |targets| {
            let list = targets.as_deref().unwrap_or_default();
            {
                Rc::new(TableDefinition::<ConfigTargetDto> {
                    table_id: "playlist.targets".into(),
                    columns: columns.clone(),
                    row_key: Callback::from(|(_, item): (usize, Rc<ConfigTargetDto>)| item.id.to_string().into()),
                    items: if list.is_empty() { None } else { Some(Rc::new(list.to_vec())) },

                    on_sort,
                    render_header_cell: render_header_cell_cb,
                    render_data_cell: render_data_cell_cb,
                })
            }
        })
    };

    let handle_menu_click = {
        let popup_is_open_state = popup_is_open.clone();
        let confirm = dialog.clone();
        let translate = translate.clone();
        let services_ctx = services.clone();
        let selected_dto = selected_dto.clone();
        let config_ctx = config_ctx.clone();
        Callback::from(move |(name, _): (String, _)| {
            if let Ok(action) = TargetTableAction::from_str(&name) {
                match action {
                    TargetTableAction::Refresh => {
                        let translate = translate.clone();
                        let services_ctx = services_ctx.clone();
                        let dto_name = selected_dto.as_ref().map_or_else(String::new, |d| d.name.clone());
                        spawn_local(async move {
                            let targets = vec![dto_name.as_str()];
                            if services_ctx.playlist.update_targets(&targets).await {
                                services_ctx.toastr.success(translate.t("MESSAGES.PLAYLIST_UPDATE.SUCCESS"));
                            } else {
                                services_ctx.toastr.error(translate.t("MESSAGES.PLAYLIST_UPDATE.FAIL"));
                            }
                        });
                    }
                    TargetTableAction::Delete => {
                        let confirm = confirm.clone();
                        let translator = translate.clone();
                        let services_ctx = services_ctx.clone();
                        let config_ctx = config_ctx.clone();
                        let target_name = selected_dto.as_ref().map_or_else(String::new, |d| d.name.clone());
                        spawn_local(async move {
                            let result = confirm.confirm(&translator.t("MESSAGES.CONFIRM_DELETE")).await;
                            if result != DialogResult::Ok {
                                return;
                            }
                            let Some(app_config) = config_ctx.config.as_ref() else {
                                return;
                            };
                            let mut sources = app_config.sources.clone();
                            remove_target_and_mixer_wires(&mut sources, &target_name);
                            let revision = services_ctx.config.sources_revision_for(app_config);
                            match services_ctx.config.save_sources(sources, revision).await {
                                Ok(_) => {
                                    services_ctx.toastr.success(translator.t("MESSAGES.SAVE.SOURCES_CONFIG.SUCCESS"));
                                    let _ = services_ctx.config.get_server_config().await;
                                }
                                Err(err) => services_ctx.toastr.error(err.to_string()),
                            }
                        });
                    }
                }
            }
            popup_is_open_state.set(false);
        })
    };

    html! {
        <div class="tp__target-table">
            <Table::<ConfigTargetDto> definition={(*table_definition).clone()} />
            <PopupMenu is_open={*popup_is_open} anchor_ref={(*popup_anchor_ref).clone()} on_close={handle_popup_close}>
                <MenuItem icon="Refresh" name={TargetTableAction::Refresh.to_string()} label={translate.t("LABEL.REFRESH")} onclick={&handle_menu_click} class="tp__update_action"/>
                <hr/>
                <MenuItem icon="Delete" name={TargetTableAction::Delete.to_string()} label={translate.t("LABEL.DELETE")} onclick={&handle_menu_click} class="tp__delete_action"/>
            </PopupMenu>
        </div>
    }
}

#[derive(Debug, Clone, Eq, PartialEq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
enum TargetTableAction {
    Refresh,
    Delete,
}

fn remove_target_and_mixer_wires(config: &mut SourcesConfigDto, target_name: &str) {
    if target_name.is_empty() {
        return;
    }
    config.sources.retain_mut(|source| {
        let previous_len = source.targets.len();
        source.targets.retain(|target| target.name != target_name);
        for mixer in &mut source.mixers {
            mixer.targets.retain(|name| name.trim() != target_name);
        }
        source.targets.len() == previous_len
            || !(source.targets.is_empty() && source.inputs.is_empty() && source.mixers.is_empty())
    });
}

#[cfg(test)]
mod tests {
    use super::remove_target_and_mixer_wires;
    use shared::model::SourcesConfigDto;

    #[test]
    fn deleting_the_last_mixer_fed_target_drops_its_empty_source() {
        let mut config: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [],
            "sources": [
                {
                    "source_key": "mix", "inputs": [], "targets": [],
                    "mixers": [{"name": "Draft", "targets": ["Remove"]}]
                },
                {
                    "source_key": "publication", "inputs": [],
                    "targets": [{"name": "Remove", "output": [{"type": "xtream"}]}]
                }
            ]
        }))
        .unwrap();
        remove_target_and_mixer_wires(&mut config, "Remove");
        assert_eq!(config.sources.len(), 1);
        assert_eq!(config.sources[0].source_key, "mix");
        assert_eq!(config.sources[0].mixers[0].targets, [] as [std::string::String; 0]);
        config.prepare(false, None, None).expect("removing the Target leaves only the valid empty Mixer");
    }

    #[test]
    fn deleting_a_target_removes_only_its_mixer_wires_across_sources() {
        let mut config: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [{
                "name": "provider-a", "type": "xtream", "url": "https://provider.example",
                "username": "fixture-user", "password": "fixture-password"
            }],
            "sources": [
                {
                    "source_key": "source-a", "inputs": ["provider-a"],
                    "targets": [
                        {"id": 1, "name": "Remove", "output": [{"type": "m3u"}]},
                        {"id": 2, "name": "Keep", "mixer": "First", "output": [{"type": "xtream"}]}
                    ],
                    "mixers": [{"name": "First", "targets": ["Remove", "Keep"]}]
                },
                {
                    "source_key": "source-b", "inputs": ["provider-a"],
                    "targets": [{"name": "Other", "output": [{"type": "m3u"}]}],
                    "mixers": [{
                        "name": "Second", "targets": [" Remove ", "Other", "Remove"],
                        "outputs": [{"type": "m3u", "filename": "mixer.m3u"}]
                    }]
                }
            ]
        }))
        .expect("source fixture");
        let mut expected = config.clone();
        expected.sources[0].targets.remove(0);
        expected.sources[0].mixers[0].targets = vec!["Keep".into()];
        expected.sources[1].mixers[0].targets = vec!["Other".into()];

        remove_target_and_mixer_wires(&mut config, "Remove");
        assert_eq!(config, expected);
        config.prepare(false, None, None).expect("deleting a Target must leave no dangling Mixer wire");
    }
}
