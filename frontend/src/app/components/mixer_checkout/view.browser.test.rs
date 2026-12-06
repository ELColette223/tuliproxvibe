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
let originalToken;
let requests;
let saveRequests;
let configReads;
let configSnapshots;
let equalConfigRefreshes;
export function startMixerMock(config, saveStatus) {
    originalFetch = window.fetch;
    originalLanguage = localStorage.getItem('tp_language');
    originalToken = localStorage.getItem('tuliprox.token');
    requests = [];
    saveRequests = [];
    configReads = 0;
    configSnapshots = new Map();
    equalConfigRefreshes = 0;
    window.fetch = async request => {
        const {pathname, search} = new URL(request.url);
        requests.push(request.method + ' ' + pathname);
        if (config && !search) {
            const json = (body, headers = {}, status = 200) => new Response(JSON.stringify(body), {
                status, headers: {'Content-Type': 'application/json', ...headers}
            });
            if (request.method === 'POST' && pathname.endsWith('/auth/token')) {
                return json({token: 'authorized', username: 'save-fixture'});
            }
            if (request.method === 'GET' && pathname.endsWith('/api/v1/config')) {
                const body = JSON.parse(config);
                const previous = configSnapshots.get(pathname);
                configSnapshots.set(pathname, body);
                if (previous && JSON.stringify(previous) === JSON.stringify(body)) equalConfigRefreshes++;
                configReads++;
                return json(body, {
                    'X-Tuliprox-Sources-Revision': 'sources-r1',
                    'X-Tuliprox-Playlist-Scope-Revision': 'playlist-r2'
                });
            }
            if (request.method === 'GET' && pathname.endsWith('/api/v1/config/apiproxy')) {
                return new Response(null, {status: 204});
            }
            if (request.method === 'POST' && pathname.endsWith('/api/v1/config/sources')) {
                saveRequests.push({revision: request.headers.get('If-Match'), body: await request.json()});
                return saveStatus === 200 ? new Response(null, {status: 200}) : json({error: 'Fixture stale Source revision'}, {}, 412);
            }
        }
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
export function mixerSaveRequests() { return JSON.stringify(saveRequests); }
export function mixerConfigReads() { return configReads; }
export function mixerEqualConfigRefreshes() { return equalConfigRefreshes; }
export function stopMixerMock() {
    window.fetch = originalFetch;
    if (originalLanguage === null) localStorage.removeItem('tp_language');
    else localStorage.setItem('tp_language', originalLanguage);
    if (originalToken === null) localStorage.removeItem('tuliprox.token');
    else localStorage.setItem('tuliprox.token', originalToken);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = startMixerMock)]
    fn start_mock(config: &str, save_status: u16);
    #[wasm_bindgen(js_name = mixerRequests)]
    fn requests() -> String;
    #[wasm_bindgen(js_name = mixerSaveRequests)]
    fn save_requests() -> String;
    #[wasm_bindgen(js_name = mixerConfigReads)]
    fn config_reads() -> u32;
    #[wasm_bindgen(js_name = mixerEqualConfigRefreshes)]
    fn equal_config_refreshes() -> u32;
    #[wasm_bindgen(js_name = stopMixerMock)]
    fn stop_mock();
}

struct MockGuard;
impl Drop for MockGuard {
    fn drop(&mut self) { stop_mock(); }
}

fn fixture_config() -> AppConfigDto {
    let mut config = AppConfigDto::default();
    config.sources.inputs.push(ConfigInputDto { name: Arc::from("input-a"), ..Default::default() });
    config.sources.sources.push(ConfigSourceDto {
        inputs: vec![Arc::from("input-a")],
        mixers: vec![],
        targets: vec![shared::model::ConfigTargetDto { name: "Keep this Target".into(), ..Default::default() }],
    });
    config
}

#[derive(Default, Properties, PartialEq)]
struct HarnessProps {
    #[prop_or_default]
    load_snapshot: bool,
}

#[component]
fn MixerHarness(props: &HarnessProps) -> Html {
    let services = use_state(|| ServiceContext::new(&WebConfig::default(), FlagsService::default()));
    let load_snapshot = props.load_snapshot;
    let config =
        use_state(|| ConfigContext { config: (!load_snapshot).then(|| Rc::new(fixture_config())), api_proxy: None });
    {
        let config = config.clone();
        let services = services.services();
        use_effect_with(load_snapshot, move |load_snapshot| {
            if *load_snapshot {
                yew::platform::spawn_local(async move {
                    services.auth.authenticate("save-fixture".into(), "fixture".into()).await.unwrap();
                    let (loaded, api_proxy) = services.config.get_server_config().await;
                    config.set(ConfigContext { config: loaded, api_proxy });
                });
            }
        });
    }
    // Simulate Home's second GET on WebSocket connection, after the first config has rendered.
    let refreshed = use_state(|| false);
    let refresh = {
        let services = services.services();
        let config = config.clone();
        let refreshed = refreshed.clone();
        Callback::from(move |_| {
            let services = services.clone();
            let config = config.clone();
            let refreshed = refreshed.clone();
            yew::platform::spawn_local(async move {
                let (loaded, api_proxy) = services.config.get_server_config().await;
                config.set(ConfigContext { config: loaded, api_proxy });
                refreshed.set(true);
            });
        })
    };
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
            <button id="refresh-fixture" onclick={refresh} disabled={*refreshed}>{"Refresh fixture"}</button>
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

async fn open_test_step(root: &Element) -> Result<(), JsValue> {
    wait_for(root, "#mixer-source option[value='0']").await?;
    select(root, "#mixer-source", "0").await?;
    input(root, "#mixer-name", "Local Mix").await?;
    select(root, "#mixer-input", "input-a").await?;
    click(root, "[data-mixer-catalog] [role='combobox']").await?;
    click(&gloo_utils::document().body().unwrap().into(), "[role='listbox'] [role='option']").await?;
    click(root, "[data-mixer-action='add-channel']").await?;
    input(root, "#mixer-channel-0", "News").await?;
    click(root, "[data-mixer-action='add-candidate']:enabled").await?;
    click(root, "[data-mixer-action='next']").await?;
    click(root, "[data-mixer-action='next']").await
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_previews_a_saved_live_candidate_without_testing_or_saving() -> Result<(), JsValue> {
    start_mock("", 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    settle().await;

    open_test_step(&root).await?;
    assert!(root.text_content().unwrap_or_default().contains("Testing is unavailable"));
    assert!(root.query_selector("[data-mixer-action='next']")?.is_none());
    click(&root, "[data-mixer-action='continue-without-test']").await?;
    let text = root.text_content().unwrap_or_default();
    for expected in ["Confirmation", "not been saved or applied", "Local Mix", "News", "input-a", "stable-007"] {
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

#[wasm_bindgen_test(async)]
async fn first_save_after_equal_config_refresh_posts_the_reviewed_sources_revision_once() -> Result<(), JsValue> {
    start_mock(&serde_json::to_string(&fixture_config()).unwrap(), 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { load_snapshot: true }).render();
    let outcome = async {
        wait_for(&root, "#mixer-source option[value='0']").await?;
        click(&root, "#refresh-fixture").await?;
        wait_for(&root, "#refresh-fixture:disabled").await?;
        assert_eq!(config_reads(), 2);
        assert_eq!(equal_config_refreshes(), 1, "the second GET returns an equal DTO under a new Rc snapshot");
        open_test_step(&root).await?;
        click(&root, "[data-mixer-action='continue-without-test']").await?;
        assert_eq!(save_requests(), "[]");
        click(&root, "[data-mixer-action='save']:enabled").await?;
        for _ in 0..100 {
            if save_requests() != "[]" {
                break;
            }
            TimeoutFuture::new(20).await;
        }
        let attempts: Vec<serde_json::Value> = serde_json::from_str(&save_requests()).unwrap();
        assert_eq!(attempts.len(), 1, "first Save must emit exactly one Sources POST");
        assert_eq!(config_reads(), 2);
        assert_eq!(attempts[0]["revision"], "sources-r1", "If-Match must come from the config GET");
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_saves_only_on_click_and_retains_draft_after_stale_revision() -> Result<(), JsValue> {
    let config = fixture_config();
    start_mock(&serde_json::to_string(&config).unwrap(), 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { load_snapshot: true }).render();
    let outcome = async {
        open_test_step(&root).await?;
        click(&root, "[data-mixer-action='cancel']").await?;
        assert_eq!(save_requests(), "[]", "Cancel must not submit a write");
        open_test_step(&root).await?;
        click(&root, "[data-mixer-action='continue-without-test']").await?;
        assert_eq!(save_requests(), "[]", "review must not submit a write");
        click(&root, "[data-mixer-action='save']:enabled").await?;
        let error = wait_for(&root, "[role='alert']").await?.text_content().unwrap_or_default();
        assert!(error.contains("Reload"), "stale write should explain the next action: {error}");
        let attempts: Vec<serde_json::Value> = serde_json::from_str(&save_requests()).unwrap();
        assert_eq!(attempts.len(), 1, "do not automatically retry a 412");
        assert_eq!(attempts[0]["revision"], "sources-r1");
        let mut expected = serde_json::to_value(config.sources).unwrap();
        expected["sources"][0]["mixers"] = serde_json::json!([{
            "name": "Local Mix",
            "live": [{"name": "News", "candidates": [{"input": "input-a", "stream_id": "stable-007"}]}]
        }]);
        assert_eq!(attempts[0]["body"], expected, "only the selected Source's Mixer list may change");
        let text = root.text_content().unwrap_or_default();
        assert!(text.contains("Confirmation") && text.contains("Local Mix"));
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}
