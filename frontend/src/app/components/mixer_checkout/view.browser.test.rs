use super::MixerCheckoutView;
use crate::{
    app::context::ConfigContext,
    hooks::{IconDefinition, ServiceContext},
    i18n::I18nProvider,
    model::WebConfig,
    provider::{DialogProvider, IconContextProvider},
    services::FlagsService,
};
use gloo_timers::future::TimeoutFuture;
use shared::model::{AppConfigDto, ConfigInputDto, ConfigSourceDto};
use std::{collections::HashMap, rc::Rc, sync::Arc};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{Element, Event, EventInit, HtmlElement, HtmlInputElement, HtmlSelectElement};
use yew::prelude::*;

#[wasm_bindgen(inline_js = r#"
let originalFetch;
let originalLanguage;
let requests;
export function startMixerMock() {
    originalFetch = window.fetch;
    originalLanguage = localStorage.getItem('tp_language');
    requests = [];
    window.fetch = async request => {
        requests.push(request.method + ' ' + new URL(request.url).pathname);
        const expected = /\/api\/v1\/playlist\/live$/;
        if (request.method !== 'POST' || !expected.test(new URL(request.url).pathname) || new URL(request.url).search) {
            throw new Error('Unexpected Mixer request: ' + request.url);
        }
        const body = await request.json();
        if (body.Input !== 'input-a') throw new Error('Expected exact registered input');
        const row = [123, 'provider-id', 'Provider News', 'Provider News', 'Group', '',
            'https://fixture.invalid/not-for-display', 'Live', 'Live', 1, 0, 'input-a', 'stable-007'];
        return new Response(JSON.stringify([row]), {headers: {'Content-Type': 'application/json'}});
    };
}
export function mixerRequests() { return requests.join(','); }
export function stopMixerMock() {
    window.fetch = originalFetch;
    if (originalLanguage === null) localStorage.removeItem('tp_language');
    else localStorage.setItem('tp_language', originalLanguage);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = startMixerMock)]
    fn start_mock();
    #[wasm_bindgen(js_name = mixerRequests)]
    fn requests() -> String;
    #[wasm_bindgen(js_name = stopMixerMock)]
    fn stop_mock();
}

struct MockGuard;
impl Drop for MockGuard {
    fn drop(&mut self) { stop_mock(); }
}

#[component]
fn MixerHarness() -> Html {
    let services = use_state(|| ServiceContext::new(&WebConfig::default(), FlagsService::default()));
    let config = use_state(|| {
        let mut config = AppConfigDto::default();
        config.sources.inputs.push(ConfigInputDto { name: Arc::from("input-a"), ..Default::default() });
        config.sources.sources.push(ConfigSourceDto {
            inputs: vec![Arc::from("input-a")],
            mixers: vec![],
            targets: vec![],
        });
        ConfigContext { config: Some(Rc::new(config)), api_proxy: None }
    });
    let translations = use_memo((), |()| {
        HashMap::from([(
            "en".into(),
            serde_json::from_str(include_str!("../../../../public/assets/i18n/en.json")).unwrap(),
        )])
    });
    let icons = use_memo((), |()| {
        serde_json::from_str::<Vec<Rc<IconDefinition>>>(include_str!("../../../../public/assets/icons.json")).unwrap()
    });
    html! {
        <ContextProvider<UseStateHandle<ServiceContext>> context={services}>
            <ContextProvider<ConfigContext> context={(*config).clone()}>
                <I18nProvider translations={(*translations).clone()}>
                    <IconContextProvider icons={(*icons).clone()}>
                        <DialogProvider><MixerCheckoutView/></DialogProvider>
                    </IconContextProvider>
                </I18nProvider>
            </ContextProvider<ConfigContext>>
        </ContextProvider<UseStateHandle<ServiceContext>>>
    }
}

async fn wait_for(root: &Element, selector: &str) -> Result<Element, JsValue> {
    for _ in 0..100 {
        if let Some(element) = root.query_selector(selector)? {
            return Ok(element);
        }
        TimeoutFuture::new(20).await;
    }
    Err(JsValue::from_str(&format!("Missing {selector}; rendered: {}", root.text_content().unwrap_or_default())))
}

async fn settle() { TimeoutFuture::new(0).await; }

async fn click(root: &Element, selector: &str) -> Result<(), JsValue> {
    wait_for(root, selector).await?.dyn_into::<HtmlElement>()?.click();
    settle().await;
    Ok(())
}

async fn select(root: &Element, selector: &str, value: &str) -> Result<(), JsValue> {
    let select = wait_for(root, selector).await?.dyn_into::<HtmlSelectElement>()?;
    select.set_value(value);
    select.dispatch_event(&Event::new_with_event_init_dict("change", &bubbling())?)?;
    settle().await;
    Ok(())
}

fn bubbling() -> EventInit {
    let options = EventInit::new();
    options.set_bubbles(true);
    options
}

async fn input(root: &Element, selector: &str, value: &str) -> Result<(), JsValue> {
    let input = wait_for(root, selector).await?.dyn_into::<HtmlInputElement>()?;
    input.set_value(value);
    let event = web_sys::InputEvent::new("input")?;
    event.init_event_with_bubbles("input", true);
    input.dispatch_event(&event)?;
    settle().await;
    Ok(())
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_previews_a_saved_live_candidate_without_testing_or_saving() -> Result<(), JsValue> {
    start_mock();
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    settle().await;

    select(&root, "#mixer-source", "0").await?;
    input(&root, "#mixer-name", "Local Mix").await?;
    select(&root, "#mixer-input", "input-a").await?;
    click(&root, "[data-mixer-catalog] [role='combobox']").await?;
    click(&document.body().unwrap().into(), "[role='listbox'] [role='option']").await?;
    click(&root, "[data-mixer-action='add-channel']").await?;
    input(&root, "#mixer-channel-0", "News").await?;
    click(&root, "[data-mixer-action='add-candidate']:enabled").await?;
    click(&root, "[data-mixer-action='next']").await?;
    click(&root, "[data-mixer-action='next']").await?;
    assert!(root.text_content().unwrap_or_default().contains("Testing is unavailable"));
    assert!(root.query_selector("[data-mixer-action='next']")?.is_none());
    click(&root, "[data-mixer-action='continue-without-test']").await?;
    let text = root.text_content().unwrap_or_default();
    for expected in ["Confirmation", "not tested, saved or applied", "Local Mix", "News", "input-a", "stable-007"] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    for forbidden in ["fixture.invalid", "provider-id"] {
        assert!(!text.contains(forbidden));
    }
    assert!(root.query_selector("input, select, [data-mixer-action='next'], [data-mixer-action='save']")?.is_none());
    click(&root, "[data-mixer-action='finish']").await?;
    assert!(root.query_selector("#mixer-source")?.is_some());
    assert!(root.query_selector("#mixer-name")?.is_none());
    assert_eq!(requests(), "POST /api/v1/playlist/live");

    handle.destroy();
    root.remove();
    Ok(())
}
