use crate::{app::components::Chip, i18n::use_translation};
use shared::model::InputType;
use yew::prelude::*;

#[derive(Properties, Clone, PartialEq, Debug)]
pub struct InputTypeViewProps {
    pub input_type: InputType,
}

#[must_use]
pub const fn input_type_label_key(input_type: InputType) -> &'static str {
    match input_type {
        InputType::Xtream => "LABEL.XTREAM",
        InputType::XtreamBatch => "LABEL.XTREAM_BATCH",
        InputType::Emby => "LABEL.EMBY",
        InputType::Jellyfin => "LABEL.JELLYFIN",
    }
}

#[component]
pub fn InputTypeView(props: &InputTypeViewProps) -> Html {
    let translate = use_translation();

    html! {
        <Chip label={translate.t(input_type_label_key(props.input_type))} class={props.input_type.to_string()} />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_input_type_label_exists_in_each_supported_locale() {
        let input_types = [InputType::Xtream, InputType::XtreamBatch, InputType::Emby, InputType::Jellyfin];
        for locale in [
            include_str!("../../../../../public/assets/i18n/en.json"),
            include_str!("../../../../../public/assets/i18n/ar.json"),
            include_str!("../../../../../public/assets/i18n/de.json"),
            include_str!("../../../../../public/assets/i18n/es.json"),
            include_str!("../../../../../public/assets/i18n/ru.json"),
            include_str!("../../../../../public/assets/i18n/tr.json"),
        ] {
            let translations: serde_json::Value = serde_json::from_str(locale).unwrap();
            for input_type in input_types {
                let pointer = format!("/{}", input_type_label_key(input_type).replace('.', "/"));
                assert!(translations.pointer(&pointer).and_then(serde_json::Value::as_str).is_some(), "{pointer}");
            }
        }
    }
}
