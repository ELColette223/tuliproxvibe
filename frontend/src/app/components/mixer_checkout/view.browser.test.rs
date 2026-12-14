use crate::{
    app::{components::SourceEditor, context::ConfigContext},
    hooks::{IconDefinition, ServiceContext},
    i18n::I18nProvider,
    model::WebConfig,
    provider::{DialogProvider, IconContextProvider},
    services::FlagsService,
};
use gloo_timers::future::TimeoutFuture;
use shared::model::{
    permission::Permission, AppConfigDto, Claims, ConfigInputDto, ConfigSourceDto, RoleSet, TargetOutputDto, UserId,
    CURRENT_PERMISSION_SCHEMA_VERSION,
};
use std::{collections::HashMap, rc::Rc, sync::Arc};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{
    Element, Event, EventInit, HtmlElement, HtmlInputElement, HtmlSelectElement, KeyboardEvent, KeyboardEventInit,
    MouseEvent,
};
use yew::prelude::*;

#[wasm_bindgen(inline_js = r#"
let originalFetch;
let originalLanguage;
let originalToken;
let requests;
let catalogInputs;
let catalogRows;
let probeGate;
let aborts;
let saveRequests;
let configReads;
let equalConfigRefreshes;
export function startMixerMock(config, token, saveStatus) {
    originalFetch = window.fetch;
    originalLanguage = localStorage.getItem('tp_language');
    originalToken = localStorage.getItem('tuliprox.token');
    requests = [];
    catalogInputs = [];
    catalogRows = 1;
    probeGate = null;
    aborts = 0;
    saveRequests = [];
    configReads = 0;
    equalConfigRefreshes = 0;
    let activeConfig = config;
    let previousConfig;
    let probes = 0;
    const json = (body, headers = {}, status = 200) => new Response(JSON.stringify(body), {
        status, headers: {'Content-Type': 'application/json', ...headers}
    });
    window.fetch = async request => {
        const {pathname, search} = new URL(request.url);
        requests.push(request.method + ' ' + pathname);
        if (activeConfig && !search) {
            if (request.method === 'POST' && pathname.endsWith('/auth/token')) {
                return json({token, username: 'mixer-test'});
            }
            if (request.headers.get('Authorization') !== 'Bearer ' + token) {
                throw new Error('Missing Mixer authorization');
            }
            if (request.method === 'GET' && pathname.endsWith('/api/v1/config')) {
                const body = JSON.parse(activeConfig);
                configReads++;
                const snapshot = JSON.stringify(body);
                if (previousConfig === snapshot) equalConfigRefreshes++;
                previousConfig = snapshot;
                return json(body, {
                    'X-Tuliprox-Playlist-Scope-Revision': 'playlist-r2',
                    'X-Tuliprox-Main-Revision': 'main-r1',
                    'X-Tuliprox-Sources-Revision': 'sources-r1',
                    'X-Tuliprox-ApiProxy-Revision': 'proxy-r1'
                });
            }
            if (request.method === 'GET' && pathname.endsWith('/api/v1/config/apiproxy')) {
                return new Response(null, {status: 204});
            }
            if (request.method === 'POST' && pathname.endsWith('/api/v1/config/sources')) {
                const body = await request.json();
                saveRequests.push({revision: request.headers.get('If-Match'), body});
                if (saveStatus === 200) {
                    activeConfig = JSON.stringify({...JSON.parse(activeConfig), sources: body});
                    return new Response(null, {status: 200});
                }
                return json({error: 'Reload Sources before saving: the revision changed.'}, {}, 409);
            }
            if (request.method === 'POST' && pathname.endsWith('/api/v1/config/mixer/probe')) {
                const body = await request.json();
                if (request.headers.get('Authorization') !== 'Bearer ' + token ||
                    request.headers.get('If-Match') !== 'playlist-r2' ||
                    Object.keys(body).sort().join(',') !== 'input,source_index,stream_id' ||
                    body.source_index !== 1 || ![
                        'input-a:stable-007', 'input-b:stable-008', 'input-a:old-id'
                    ].includes(`${body.input}:${body.stream_id}`)) {
                    throw new Error('Incorrect Mixer probe identity or precondition');
                }
                if (probeGate) {
                    const abort = () => { aborts++; };
                    request.signal.addEventListener('abort', abort, {once: true});
                    try { await probeGate.promise; }
                    finally { request.signal.removeEventListener('abort', abort); }
                }
                if (body.input === 'input-b') {
                    return json({error: 'mixer_probe_upstream_status', stage: 'http', upstream_status: 404}, {}, 502);
                }
                const cached = ++probes > 1;
                return json({cached, measured_at_ms: 1700000000000, throughput_bps: 8000000,
                    ttff_ms: 45, required_bitrate_bps: 128000, qos: 'good', bitrate_estimated: false});
            }
        }
        const expected = /\/api\/v1\/playlist\/live$/;
        if (request.method !== 'POST' || !expected.test(pathname) || search) {
            throw new Error('Unexpected Mixer request: ' + request.url);
        }
        const body = await request.json();
        catalogInputs.push(body.Input);
        if (!['input-a', 'input-b'].includes(body.Input)) throw new Error('Expected a connected Input');
        const row = [123, 'provider-id', 'Provider News', 'Provider News', 'Group', '',
            'https://fixture.invalid/not-for-display', 'Live', 'Live', 1, 0, body.Input, body.Input === 'input-a' ? 'stable-007' : 'stable-008'];
        const rows = [row];
        if (body.Input === 'input-a') {
            for (let index = 1; index < catalogRows; index++) {
                const title = `Browse fixture ${index}`;
                rows.push([123 + index, 'provider-id', title, title, 'Group', '', row[6],
                    'Live', 'Live', 1, 0, body.Input, `long-${index}`]);
            }
        }
        return new Response(JSON.stringify(rows), {headers: {'Content-Type': 'application/json'}});
    };
}
export function setMixerCatalogRows(count) { catalogRows = count; }
export function mixerRequests() { return requests.join(','); }
export function mixerProbeAborts() { return aborts; }
export function mixerCatalogInputs() { return catalogInputs.join(','); }
export function mixerSaveRequests() { return JSON.stringify(saveRequests); }
export function mixerConfigReads() { return configReads; }
export function mixerEqualConfigRefreshes() { return equalConfigRefreshes; }
export function dragMixerTileToCanvas(brick, canvas) {
    const transfer = new DataTransfer();
    const started = new DragEvent('dragstart', {bubbles: true, dataTransfer: transfer, clientX: 12, clientY: 12});
    brick.dispatchEvent(started);
    const dropped = new DragEvent('drop', {bubbles: true, cancelable: true, dataTransfer: transfer, clientX: 480, clientY: 320});
    canvas.dispatchEvent(dropped);
}
export function deferMixerProbe() {
    let resolve;
    const promise = new Promise(done => { resolve = done; });
    probeGate = {promise, resolve};
}
export function resolveMixerProbe() {
    if (probeGate) probeGate.resolve();
}
export function changeMixerCredential(token) {
    const key = 'tuliprox.token';
    const oldValue = localStorage.getItem(key);
    const newValue = JSON.stringify(token);
    localStorage.setItem(key, newValue);
    window.dispatchEvent(new StorageEvent('storage', {key, oldValue, newValue, storageArea: localStorage}));
}
export function stopMixerMock() {
    resolveMixerProbe();
    window.fetch = originalFetch;
    if (originalLanguage === null) localStorage.removeItem('tp_language');
    else localStorage.setItem('tp_language', originalLanguage);
    if (originalToken === null) localStorage.removeItem('tuliprox.token');
    else localStorage.setItem('tuliprox.token', originalToken);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = startMixerMock)]
    fn start_mock(config: &str, token: &str, save_status: u16);
    #[wasm_bindgen(js_name = setMixerCatalogRows)]
    fn set_catalog_rows(count: u32);
    #[wasm_bindgen(js_name = mixerRequests)]
    fn requests() -> String;
    #[wasm_bindgen(js_name = mixerProbeAborts)]
    fn probe_aborts() -> u32;
    #[wasm_bindgen(js_name = mixerCatalogInputs)]
    fn catalog_inputs() -> String;
    #[wasm_bindgen(js_name = mixerSaveRequests)]
    fn save_requests() -> String;
    #[wasm_bindgen(js_name = mixerConfigReads)]
    fn config_reads() -> u32;
    #[wasm_bindgen(js_name = mixerEqualConfigRefreshes)]
    fn equal_config_refreshes() -> u32;
    #[wasm_bindgen(js_name = dragMixerTileToCanvas)]
    fn drag_mixer_tile_to_canvas(brick: &Element, canvas: &Element);
    #[wasm_bindgen(js_name = deferMixerProbe)]
    fn defer_probe();
    #[wasm_bindgen(js_name = resolveMixerProbe)]
    fn resolve_probe();
    #[wasm_bindgen(js_name = changeMixerCredential)]
    fn change_credential(token: &str);
    #[wasm_bindgen(js_name = stopMixerMock)]
    fn stop_mock();
}

struct MockGuard;
impl Drop for MockGuard {
    fn drop(&mut self) { stop_mock(); }
}

fn fixture_config() -> AppConfigDto {
    let mut config = AppConfigDto::default();
    config.sources.inputs =
        ["input-a", "input-b"].map(|name| ConfigInputDto { name: Arc::from(name), ..Default::default() }).to_vec();
    config.sources.sources.push(ConfigSourceDto {
        source_key: "source-input-a".into(),
        inputs: vec![Arc::from("input-a"), Arc::from("input-b")],
        mixers: vec![],
        // A Mixer Target: an ordinary Target that carries its mix and owns its Outputs.
        targets: vec![shared::model::ConfigTargetDto {
            name: "Keep this Target".into(),
            mix: Some(shared::model::MixerTargetDto {
                live: vec![shared::model::MixerLiveChannelDto {
                    name: "Existing News".into(),
                    candidates: vec![shared::model::MixerLiveCandidateDto {
                        input: Arc::from("input-a"),
                        stream_id: Arc::from("old-id"),
                    }],
                }],
                ..Default::default()
            }),
            output: vec![TargetOutputDto::Xtream(Default::default())],
            ..Default::default()
        }],
    });
    config.sources.sources.push(ConfigSourceDto {
        source_key: "source-input-b".into(),
        inputs: vec![Arc::from("input-b")],
        mixers: vec![],
        targets: vec![shared::model::ConfigTargetDto {
            name: "Preserve this other Target".into(),
            output: vec![TargetOutputDto::M3u(Default::default())],
            ..Default::default()
        }],
    });
    config.sources.sources.swap(0, 1); // Exercise a non-zero owner; zero is another valid Source.
    config
}

#[derive(Default, Properties, PartialEq)]
struct HarnessProps {
    #[prop_or_default]
    authenticated: bool,
}

#[component]
fn MixerHarness(props: &HarnessProps) -> Html {
    let services = use_state(|| ServiceContext::new(&WebConfig::default(), FlagsService::default()));
    let authenticated = props.authenticated;
    let loads = use_state(|| 0_u8);
    let config =
        use_state(|| ConfigContext { config: (!authenticated).then(|| Rc::new(fixture_config())), api_proxy: None });
    {
        let services = services.services();
        let config = config.clone();
        use_effect_with(authenticated, move |authenticated| {
            if *authenticated {
                yew::platform::spawn_local(async move {
                    services.auth.authenticate("mixer-test".into(), "fixture".into()).await.unwrap();
                    let (loaded, api_proxy) = services.config.get_server_config().await;
                    config.set(ConfigContext { config: loaded, api_proxy });
                });
            }
        });
    }
    let reload = {
        let service = services.services().config.clone();
        let config = config.clone();
        let loads = loads.clone();
        Callback::from(move |_| {
            let service = service.clone();
            let config = config.clone();
            let loads = loads.clone();
            yew::platform::spawn_local(async move {
                let (loaded, api_proxy) = service.get_server_config().await;
                config.set(ConfigContext { config: loaded, api_proxy });
                loads.set(2);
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
            <ContextProvider<ConfigContext> context={(*config).clone()}>
                <I18nProvider translations={(*translations).clone()}>
                    <IconContextProvider icons={(*icons).clone()}>
                        <DialogProvider>
                            if authenticated {
                                <button id="reload-mixer-config" type="button" data-mixer-config-loads={loads.to_string()}
                                    onclick={reload}>{"Reload config"}</button>
                            }
                            <SourceEditor/>
                        </DialogProvider>
                    </IconContextProvider>
                </I18nProvider>
            </ContextProvider<ConfigContext>>
        </ContextProvider<UseStateHandle<ServiceContext>>>
    }
}

/// Ordinary Targets and Mixer Targets: both are Target blocks.
const TARGET_BLOCKS: &str = ".tp__source-editor__block-Target, .tp__source-editor__block-TargetMixer";
const NEWS_PROBE: &str = "#mixer-test-channel-panel [data-mixer-probe-input='input-a']";
const NEWS_SECOND_PROBE: &str = "#mixer-test-channel-panel [data-mixer-probe-input='input-b']";

fn canvas_wire_snapshot(canvas: &Element) -> Result<(Vec<String>, Vec<String>), JsValue> {
    let mut targets = Vec::new();
    let nodes = canvas.query_selector_all(TARGET_BLOCKS)?;
    for index in 0..nodes.length() {
        let target =
            nodes.item(index).ok_or_else(|| JsValue::from_str("missing Target node"))?.dyn_into::<Element>()?;
        targets.push(format!("{}:{}", target.id(), target.get_attribute("title").unwrap_or_default()));
    }
    let mut edges = Vec::new();
    let paths = canvas.query_selector_all("path[id^='conn-']")?;
    for index in 0..paths.length() {
        let path =
            paths.item(index).ok_or_else(|| JsValue::from_str("missing connection path"))?.dyn_into::<Element>()?;
        edges.push(path.id());
    }
    targets.sort();
    edges.sort();
    Ok((targets, edges))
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

fn add_catalog_fixture_styles(root: &Element) -> Result<(), JsValue> {
    let style = gloo_utils::document().create_element("style")?;
    style.set_text_content(Some(concat!(
        ".tp__mixer-input-catalog__viewport{height:160px;width:400px;overflow:auto}",
        ".tp__mixer-input-catalog__rows{position:relative;margin:0;padding:0;list-style:none}",
        ".tp__mixer-input-catalog__rows>li{position:absolute;inset-inline:0;block-size:var(--mixer-row-height)}",
    )));
    root.append_child(&style)?;
    Ok(())
}

async fn double_click(root: &Element, selector: &str) -> Result<(), JsValue> {
    let element = wait_for(root, selector).await?.dyn_into::<HtmlElement>()?;
    for event_type in ["click", "click", "dblclick"] {
        let event = MouseEvent::new(event_type)?;
        element.dispatch_event(&event)?;
        settle().await;
    }
    Ok(())
}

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

fn assert_reviewed_mixer_payload(payload: &serde_json::Value) {
    let config = fixture_config();
    let expected = serde_json::to_value(&config.sources).unwrap();
    let mut reviewed = config.sources.sources[1].targets[0].mix.clone().unwrap();
    reviewed.live.push(shared::model::MixerLiveChannelDto {
        name: "News".into(),
        candidates: vec![
            shared::model::MixerLiveCandidateDto { input: "input-a".into(), stream_id: "stable-007".into() },
            shared::model::MixerLiveCandidateDto { input: "input-b".into(), stream_id: "stable-008".into() },
        ],
    });
    reviewed
        .categories
        .push(shared::model::MixerCategoryDto { name: "Favorites".into(), channels: vec!["News".into()] });
    for index in 0..2 {
        for key in ["source_key", "inputs"] {
            assert_eq!(payload["sources"][index][key], expected["sources"][index][key]);
        }
        assert!(
            payload["sources"][index]["mixers"] == serde_json::json!([])
                || payload["sources"][index]["mixers"].is_null()
        );
    }
    assert_eq!(payload["sources"][0]["targets"], expected["sources"][0]["targets"], "the ordinary Target is untouched");
    let mixer_target = &payload["sources"][1]["targets"][0];
    assert_eq!(mixer_target["mix"], serde_json::to_value(reviewed).unwrap(), "the reviewed mix is saved on its Target");
    assert_eq!(mixer_target["output"], expected["sources"][1]["targets"][0]["output"]);
    assert_eq!(mixer_target["name"], "Keep this Target");
}

async fn open_test_step(root: &Element) -> Result<(), JsValue> {
    let canvas = wait_for(root, ".tp__source-editor__canvas").await?;
    let targets_before = canvas.query_selector_all(TARGET_BLOCKS)?.length();
    let outputs_before = canvas
        .query_selector_all(".tp__source-editor__block-OutputM3u, .tp__source-editor__block-OutputXtream")?
        .length();
    assert_eq!(targets_before, 2, "both Targets render in the graph before checkout");
    assert_eq!(outputs_before, 2, "only Target-owned Outputs render before checkout");
    let ordinary = canvas
        .query_selector(".tp__source-editor__block[title='Preserve this other Target']")?
        .ok_or_else(|| JsValue::from_str("missing ordinary Target"))?;
    let ordinary_id = ordinary.id().replace("block-", "");
    let paths = canvas.query_selector_all("path[id^='conn-']")?;
    let incoming = |target_id: &str| -> Result<u32, JsValue> {
        let mut incoming = 0;
        for index in 0..paths.length() {
            let Some(path) = paths.item(index) else { continue };
            if path.dyn_into::<Element>()?.id().ends_with(&format!("-{target_id}")) {
                incoming += 1;
            }
        }
        Ok(incoming)
    };
    assert_eq!(incoming(&ordinary_id)?, 1, "an ordinary Target keeps its direct Source input connection");
    assert_eq!(
        canvas.query_selector_all(".tp__source-editor__block-TargetMixer")?.length(),
        1,
        "the configured Mixer is a Target block"
    );
    let mixer_block =
        wait_for(&canvas, ".tp__source-editor__block-TargetMixer .tp__source-editor__block-content").await?;
    mixer_block.dyn_into::<HtmlElement>()?.dispatch_event(&Event::new("dblclick")?)?;
    settle().await;
    wait_for(root, ".tp__mixer-checkout-overlay [data-mixer-input='input-a']").await?;
    wait_for(root, ".tp__mixer-checkout-overlay [data-mixer-input='input-b']").await?;
    assert!(root.text_content().unwrap_or_default().contains("Keep this Target"));
    assert_eq!(catalog_inputs(), "", "opening checkout does not read catalogs");
    assert!(!requests().contains("POST /api/v1/config/mixer/probe"));
    assert!(root.text_content().unwrap_or_default().contains("Preserve this other Target"));
    assert_eq!(
        canvas.query_selector_all(TARGET_BLOCKS)?.length(),
        targets_before,
        "opening Mixer leaves Target blocks visible"
    );
    assert_eq!(
        canvas
            .query_selector_all(".tp__source-editor__block-OutputM3u, .tp__source-editor__block-OutputXtream")?
            .length(),
        outputs_before,
        "opening Mixer leaves Target outputs visible"
    );
    let bound = canvas
        .query_selector(".tp__source-editor__block[title='Keep this Target']")?
        .ok_or_else(|| JsValue::from_str("missing bound Target"))?;
    assert_eq!(
        bound.closest(".tp__source-editor__canvas")?.is_some(),
        true,
        "Target remains independently selectable in the graph"
    );
    if root.query_selector("#mixer-name")?.is_some() {
        input(root, "#mixer-name", "Local Mix").await?;
    }
    assert!(
        root.query_selector("#mixer-active-channel-name")?.is_none(),
        "opening a saved channel is navigation, not rename"
    );
    click(root, "[data-mixer-action='add-channel']").await?;
    input(root, "#mixer-active-channel-name", "News").await?;
    click(root, "[data-mixer-action='search-channel']").await?;
    let pick_a = "[data-mixer-input='input-a'] [data-mixer-stream-id='stable-007'][aria-disabled='false']";
    let pick_b = "[data-mixer-input='input-b'] [data-mixer-stream-id='stable-008'][aria-disabled='false']";
    wait_for(root, pick_a).await?;
    wait_for(root, pick_b).await?;
    assert_eq!(catalog_inputs(), "input-a,input-b", "the shared search opens both saved catalogs");
    click(root, pick_b).await?;
    click(root, pick_a).await?;
    // Save must preserve the reviewed priority, not selection order.
    let origins_toggle = wait_for(root, "[data-mixer-action='toggle-origins']").await?.dyn_into::<HtmlElement>()?;
    if origins_toggle.offset_height() > 0 {
        origins_toggle.click();
        settle().await;
    }
    click(root, "[data-mixer-origin-input='input-a'] [data-mixer-action='move-origin-up']").await?;
    let first = wait_for(root, ".tp__mixer-workspace__origins > li:first-child").await?;
    assert_eq!(first.get_attribute("data-mixer-origin-input").as_deref(), Some("input-a"));
    assert_eq!(wait_for(root, pick_a).await?.get_attribute("aria-pressed").as_deref(), Some("true"));
    assert!(root.text_content().unwrap_or_default().contains("Selected sources: 2"));
    input(root, "#mixer-catalog-search", "stable-007").await?;
    assert!(root.query_selector(pick_b)?.is_none());
    click(root, "[data-mixer-action='prev-channel']").await?;
    assert_eq!(wait_for(root, pick_a).await?.get_attribute("aria-pressed").as_deref(), Some("false"));
    click(root, "[data-mixer-action='next-channel']").await?;
    assert_eq!(wait_for(root, pick_a).await?.get_attribute("aria-pressed").as_deref(), Some("true"));
    assert_eq!(wait_for(root, "#mixer-catalog-search").await?.dyn_into::<HtmlInputElement>()?.value(), "stable-007");
    assert!(root.query_selector("#mixer-active-channel-name")?.is_none(), "switching channels does not focus rename");
    assert_eq!(catalog_inputs(), "input-a,input-b", "typing and switching channels reuse the same saved catalogs");
    click(root, "[data-mixer-step='2']:enabled").await?;
    assert_eq!(root.query_selector("[aria-current='step'] button[data-mixer-step='2']")?.is_some(), true);
    assert!(!requests().contains("POST /api/v1/config/mixer/probe"), "navigating must not probe automatically");
    click(root, "[data-mixer-step='1']:enabled").await?;
    click(root, "[data-mixer-action='add-category']").await?;
    assert!(root.query_selector("#mixer-assignment-0")?.is_some(), "Categories step should expose channel assignment");
    input(root, "#mixer-category-0", "Favorites").await?;
    select(root, "#mixer-assignment-0", "News").await?;
    click(root, "[data-mixer-action='next']").await?;
    assert!(root.text_content().unwrap_or_default().contains("Test"), "Test step must be visible before Confirmation");
    click(root, "[data-mixer-action='continue-without-test']").await?;
    let confirmation = root.text_content().unwrap_or_default();
    for expected in ["Confirmation", "Keep this Target", "News", "input-a"] {
        assert!(confirmation.contains(expected), "missing {expected} from Confirmation: {confirmation}");
    }
    assert_eq!(save_requests(), "[]", "reviewing all steps must not persist without explicit Save");
    click(root, "[data-mixer-action='back']").await?;
    assert!(root.text_content().unwrap_or_default().contains("Test"), "Back should return to Test");
    assert_eq!(save_requests(), "[]");
    click(root, "[data-mixer-action='back']").await?;
    assert!(root.query_selector("#mixer-assignment-0")?.is_some(), "category draft survives backward navigation");
    Ok(())
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_scrolls_the_entire_saved_catalog_and_keeps_its_place() -> Result<(), JsValue> {
    start_mock("", "", 412);
    let _mock = MockGuard;
    set_catalog_rows(1001);
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    let outcome = async {
        double_click(&root, ".tp__source-editor__block-TargetMixer .tp__source-editor__block-content").await?;
        // Trunk's SCSS is not part of the WASM test harness; model only the scroll geometry here.
        add_catalog_fixture_styles(&root)?;
        click(&root, "[data-mixer-action='open-catalogs']").await?;
        let query = wait_for(&root, "#mixer-catalog-search").await?.dyn_into::<HtmlInputElement>()?;
        assert!(query.value().is_empty());
        let catalog =
            wait_for(&root, "[data-mixer-input='input-a'] [data-mixer-catalog]").await?.dyn_into::<HtmlElement>()?;
        assert!(catalog.query_selector("[data-mixer-stream-id='long-60']")?.is_none());
        catalog.set_scroll_top(60 * 40);
        catalog.dispatch_event(&Event::new("scroll")?)?;
        let sixty_first = wait_for(&catalog, "[data-mixer-stream-id='long-60']").await?.dyn_into::<HtmlElement>()?;
        sixty_first.focus()?;
        let options = KeyboardEventInit::new();
        options.set_key("End");
        options.set_bubbles(true);
        let end_key: Event = KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &options)?.into();
        sixty_first.dispatch_event(&end_key)?;
        let last = wait_for(&catalog, "[data-mixer-stream-id='long-1000']").await?.dyn_into::<HtmlElement>()?;
        settle().await;
        assert_eq!(
            document.active_element().unwrap().get_attribute("data-mixer-stream-id").as_deref(),
            Some("long-1000")
        );
        assert!(catalog.query_selector_all("[data-mixer-stream-id]")?.length() < 20);
        last.click();
        settle().await;
        assert_eq!(last.get_attribute("aria-pressed").as_deref(), Some("true"));
        let position = catalog.scroll_top();
        click(&root, "[data-mixer-action='add-channel']").await?;
        click(&root, "[data-mixer-action='prev-channel']").await?;
        assert_eq!(catalog.scroll_top(), position);
        assert!(query.value().is_empty());
        assert_eq!(last.get_attribute("aria-pressed").as_deref(), Some("true"));
        assert_eq!(catalog_inputs(), "input-a,input-b");
        click(&root, "[data-mixer-action='cancel']").await?;
        assert_eq!(save_requests(), "[]");
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn new_canvas_mixer_accepts_inputs_from_multiple_sources_and_keeps_target_path_independent() -> Result<(), JsValue>
{
    start_mock("", "", 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    settle().await;

    let canvas = wait_for(&root, ".tp__source-editor__canvas").await?;
    let targets_before = canvas.query_selector_all(TARGET_BLOCKS)?.length();
    let target = canvas
        .query_selector(".tp__source-editor__block[title='Keep this Target']")?
        .ok_or_else(|| JsValue::from_str("missing first Target"))?;
    let input_a = canvas
        .query_selector(".tp__source-editor__block[title='input-a']")?
        .ok_or_else(|| JsValue::from_str("missing Input A"))?;
    let input_b = canvas
        .query_selector(".tp__source-editor__block[title='input-b']")?
        .ok_or_else(|| JsValue::from_str("missing Input B"))?;
    let brick = wait_for(&root, ".tp__source-editor__brick[data-block-type='TargetMixer']").await?;
    drag_mixer_tile_to_canvas(&brick, &canvas);
    settle().await;
    let mixers = canvas.query_selector_all(".tp__source-editor__block-TargetMixer")?;
    assert_eq!(mixers.length(), 2, "dropping the Mixer tile adds a distinct Target beside the saved Mixer Target");
    let mixer = mixers.item(1).ok_or_else(|| JsValue::from_str("missing new Mixer"))?.dyn_into::<Element>()?;
    let mixer_id = mixer.id().replace("block-", "");
    let target_id = target.id().replace("block-", "");
    let initial_outputs = canvas.query_selector_all(".tp__source-editor__block-OutputXtream")?.length();

    for (input, input_name) in [(&input_a, "input-a"), (&input_b, "input-b")] {
        let input_port = input
            .query_selector(".tp__source-editor__block-port--right")?
            .ok_or_else(|| JsValue::from_str("missing input output port"))?;
        let mixer_port = mixer
            .query_selector(".tp__source-editor__block-port--left")?
            .ok_or_else(|| JsValue::from_str("missing Mixer input port"))?;
        let input_press: Event = MouseEvent::new("mousedown")?.into();
        let mixer_release: Event = MouseEvent::new("mouseup")?.into();
        input_port.dispatch_event(&input_press)?;
        mixer_port.dispatch_event(&mixer_release)?;
        settle().await;
        let wire = format!("path#conn-{}-{}", input.id().replace("block-", ""), mixer_id);
        wait_for(&canvas, &wire).await?;
        assert!(catalog_inputs().is_empty(), "wiring {input_name} only edits the draft and does not load a catalog");
    }

    assert_eq!(
        canvas.query_selector_all(TARGET_BLOCKS)?.length(),
        targets_before + 1,
        "the Mixer tile adds one Target and nothing between Inputs and Targets"
    );
    assert_eq!(target.closest(".tp__source-editor__canvas")?.is_some(), true, "Target remains independently editable");
    assert_eq!(canvas.query_selector_all(".tp__source-editor__block-OutputXtream")?.length(), initial_outputs);
    assert!(canvas
        .query_selector(&format!("path#conn-{}-{}", input_a.id().replace("block-", ""), target_id))?
        .is_some());
    assert_eq!(save_requests(), "[]", "dragging and wiring are drafts until explicit Save");

    handle.destroy();
    root.remove();
    Ok(())
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_opens_from_canvas_block_and_cancel_preserves_targets_without_write() -> Result<(), JsValue> {
    start_mock("", "", 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    settle().await;

    let canvas = wait_for(&root, ".tp__source-editor__canvas").await?;
    let mixer = wait_for(&canvas, ".tp__source-editor__block-TargetMixer").await?;
    let targets_before = canvas.query_selector_all(TARGET_BLOCKS)?.length();
    assert_eq!(targets_before, 2);
    double_click(&root, ".tp__source-editor__block-TargetMixer .tp__source-editor__block-content").await?;
    let overlay = wait_for(&root, ".tp__mixer-checkout-overlay").await?;
    assert!(overlay.text_content().unwrap_or_default().contains("Keep this Target"));
    let text = overlay.text_content().unwrap_or_default();
    for step in ["Channels", "Categories", "Test", "Confirmation"] {
        assert!(text.contains(step), "missing checkout step {step}: {text}");
    }
    assert_eq!(canvas.query_selector_all(TARGET_BLOCKS)?.length(), targets_before);
    assert_eq!(canvas.query_selector_all(".tp__source-editor__block-TargetMixer")?.length(), 1);
    assert_eq!(requests(), "", "opening a new canvas Mixer and its checkout must not write or fetch catalogs");
    click(&overlay, "[data-mixer-action='cancel']").await?;
    assert!(root.query_selector(".tp__mixer-checkout-overlay")?.is_none());
    assert!(canvas.contains(Some(&mixer)));
    assert_eq!(save_requests(), "[]", "Cancel must not persist the draft");

    handle.destroy();
    root.remove();
    Ok(())
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_previews_a_saved_live_candidate_without_testing_or_saving() -> Result<(), JsValue> {
    start_mock("", "", 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle = yew::Renderer::<MixerHarness>::with_root(root.clone()).render();
    settle().await;

    open_test_step(&root).await?;
    assert!(root.query_selector("[data-mixer-action='probe'], [data-mixer-action='retry-probe']")?.is_none());
    assert!(root.text_content().unwrap_or_default().contains("Testing is unavailable"));
    assert!(root.query_selector("[data-mixer-action='next']")?.is_none());
    click(&root, "[data-mixer-action='continue-without-test']").await?;
    let text = root.text_content().unwrap_or_default();
    for expected in ["Confirmation", "does not update playlists", "News", "input-a", "Provider News", "stable-007"] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    for forbidden in ["fixture.invalid", "provider-id"] {
        assert!(!text.contains(forbidden));
    }
    assert!(root.query_selector("input, select, [data-mixer-action='next'], [data-mixer-action='save']")?.is_none());
    click(&root, "[data-mixer-action='cancel']").await?;
    wait_for(&root, ".tp__source-editor__block-TargetMixer").await?;
    assert!(root.query_selector("#mixer-name, .tp__mixer-checkout-overlay")?.is_none());
    assert_eq!(requests(), "POST /api/v1/playlist/live,POST /api/v1/playlist/live");

    handle.destroy();
    root.remove();
    Ok(())
}

fn source_write_token(username: &str, subject: &str) -> String {
    use base64::Engine as _;
    let claims = Claims {
        username: username.into(),
        iss: "mixer-browser-test".into(),
        iat: chrono::Utc::now().timestamp(),
        exp: chrono::Utc::now().timestamp() + 600,
        roles: RoleSet::default(),
        permissions: Permission::SourceRead | Permission::SourceWrite,
        pwd_version: 0,
        subject_id: Some(UserId::web(subject)),
        permission_schema_version: CURRENT_PERMISSION_SCHEMA_VERSION,
    };
    format!(
        "header.{}.signature",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap())
    )
}

fn probe_config(web_auth_enabled: bool) -> String {
    let mut config = fixture_config();
    let auth = shared::model::WebAuthConfigDto {
        enabled: web_auth_enabled,
        issuer: "mixer-test".into(),
        secret: "fixture-only".into(),
        ..Default::default()
    };
    config.config.web_ui.get_or_insert_with(Default::default).auth = Some(auth);
    serde_json::to_string(&config).unwrap()
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_retries_the_exact_probe_and_displays_cached_metrics() -> Result<(), JsValue> {
    let token = source_write_token("mixer-test", "mixer-test");
    start_mock(&probe_config(true), &token, 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    settle().await;
    let outcome = async {
        open_test_step(&root).await?;
        click(&root, "#reload-mixer-config").await?;
        wait_for(&root, "[data-mixer-config-loads='2']").await?;
        let probes = || requests().matches("POST /api/v1/config/mixer/probe").count();
        assert_eq!(requests().matches("POST /api/v1/config/sources").count(), 0);
        assert_eq!(probes(), 0, "entering Test or reloading config must not contact the origin");
        let news = wait_for(&root, NEWS_PROBE).await?;
        click(&news, "[data-mixer-action='probe']:enabled").await?;
        let fresh_metrics = wait_for(&root, "[data-mixer-probe-metrics]").await?.text_content().unwrap_or_default();
        for expected in ["New HTTP sample", "8 Mbps", "45 ms", "0.128 Mbps", "Good"] {
            assert!(fresh_metrics.contains(expected), "missing {expected} in {fresh_metrics}");
        }
        assert_eq!(probes(), 1);
        click(&root, "[data-mixer-action='retry-probe']:enabled").await?;
        let cached_metrics = wait_for(&root, "[data-mixer-probe-metrics]").await?.text_content().unwrap_or_default();
        assert!(cached_metrics.contains("Cached HTTP sample"), "missing cached marker in {cached_metrics}");
        for expected in ["8 Mbps", "45 ms", "0.128 Mbps", "Good"] {
            assert!(cached_metrics.contains(expected), "missing {expected} in {cached_metrics}");
        }
        assert_eq!(probes(), 2);
        click(&root, "[data-mixer-action='continue-without-test']").await?;
        assert_eq!(save_requests(), "[]", "probe and review must not save automatically");
        click(&root, "[data-mixer-action='save']:enabled").await?;
        for _ in 0..100 {
            if save_requests() != "[]" {
                break;
            }
            TimeoutFuture::new(20).await;
        }
        let attempts: Vec<serde_json::Value> = serde_json::from_str(&save_requests()).unwrap();
        assert_eq!(attempts.len(), 1, "explicit Save must emit exactly one Sources POST");
        assert_eq!(attempts[0]["revision"], "sources-r1");
        assert_reviewed_mixer_payload(&attempts[0]["body"]);
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_tests_a_channel_without_waiting_for_the_other_origins() -> Result<(), JsValue> {
    let token = source_write_token("mixer-test", "mixer-test");
    start_mock(&probe_config(true), &token, 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    let outcome = async {
        open_test_step(&root).await?;
        defer_probe();
        click(&root, "[data-mixer-action='probe-channel']:enabled").await?;
        let probes = || requests().matches("POST /api/v1/config/mixer/probe").count();
        for _ in 0..100 {
            if probes() == 2 {
                break;
            }
            TimeoutFuture::new(20).await;
        }
        assert_eq!(probes(), 2, "both independent inputs reach Fetch before either completes");
        assert!(root.query_selector("[data-mixer-action='probe-channel']:disabled")?.is_some());
        click(&root, ".tp__mixer-test__channels li:first-child button").await?;
        assert_eq!(probes(), 2, "selecting a different test channel does not start work");
        click(&root, "[data-mixer-action='probe-channel']:enabled").await?;
        for _ in 0..100 {
            if probes() == 3 {
                break;
            }
            TimeoutFuture::new(20).await;
        }
        assert_eq!(probes(), 3, "a second channel may start while the previous one is held");
        click(&root, ".tp__mixer-test__channels li:last-child button").await?;
        resolve_probe();
        let first = wait_for(&root, NEWS_PROBE).await?;
        let second = wait_for(&root, NEWS_SECOND_PROBE).await?;
        wait_for(&first, "[data-mixer-qos='good']").await?;
        wait_for(&second, "[data-mixer-action='retry-probe']:enabled").await?;
        assert!(second.text_content().unwrap_or_default().contains("HTTP 404"));
        assert!(second.query_selector("[data-mixer-qos]")?.is_none(), "a failed sample has no quality grade");
        assert_eq!(save_requests(), "[]");
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_leaves_test_unavailable_without_web_auth() -> Result<(), JsValue> {
    start_mock(&probe_config(false), shared::model::TOKEN_NO_AUTH, 412);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    let outcome = async {
        open_test_step(&root).await?;
        assert!(root.query_selector("[data-mixer-action='probe'], [data-mixer-action='retry-probe']")?.is_none());
        assert!(!requests().contains("POST /api/v1/config/mixer/probe"));
        click(&root, "[data-mixer-action='continue-without-test']").await?;
        assert!(root.text_content().unwrap_or_default().contains("Confirmation"));
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_discards_pending_probe_when_another_tab_switches_account() -> Result<(), JsValue> {
    let token = source_write_token("mixer-test", "mixer-test");
    let replacement = source_write_token("other-user", "other-user");
    start_mock(&probe_config(true), &token, 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    let outcome = async {
        open_test_step(&root).await?;
        defer_probe();
        let news = wait_for(&root, NEWS_PROBE).await?;
        click(&news, "[data-mixer-action='probe']:enabled").await?;
        wait_for(&news, "[data-mixer-action='probe']:disabled").await?;
        assert_eq!(requests().matches("POST /api/v1/config/mixer/probe").count(), 1);
        change_credential(&replacement);
        // The fetch must be aborted, not just ignored after resolving.
        for _ in 0..100 {
            if probe_aborts() == 1 {
                break;
            }
            TimeoutFuture::new(20).await;
        }
        assert_eq!(probe_aborts(), 1);
        resolve_probe();
        settle().await;
        assert!(root.query_selector("[data-mixer-probe-metrics], [data-mixer-action='retry-probe']")?.is_none());
        assert_eq!(requests().matches("POST /api/v1/config/mixer/probe").count(), 1);
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}

#[wasm_bindgen_test(async)]
async fn first_save_after_equal_config_refresh_posts_the_reviewed_sources_revision_once() -> Result<(), JsValue> {
    start_mock(&probe_config(true), &source_write_token("mixer-test", "mixer-test"), 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    let outcome = async {
        wait_for(&root, ".tp__source-editor__block-TargetMixer").await?;
        click(&root, "#reload-mixer-config").await?;
        wait_for(&root, "[data-mixer-config-loads='2']").await?;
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
async fn mixer_checkout_save_preserves_target_configuration_exactly() -> Result<(), JsValue> {
    start_mock(&serde_json::to_string(&fixture_config()).unwrap(), &source_write_token("mixer-test", "subject-1"), 200);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
    wait_for(&root, "#reload-mixer-config").await?;
    let canvas_before = wait_for(&root, ".tp__source-editor__canvas").await?;
    let target_snapshot = canvas_wire_snapshot(&canvas_before)?;
    open_test_step(&root).await?;
    click(&root, "[data-mixer-action='continue-without-test']").await?;
    click(&root, "[data-mixer-action='save']").await?;
    let requests: serde_json::Value =
        serde_json::from_str(&save_requests()).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let saved = &requests[0]["body"];
    assert_reviewed_mixer_payload(saved);
    let canvas = wait_for(&root, ".tp__source-editor__canvas").await?;
    assert_eq!(canvas.query_selector_all(TARGET_BLOCKS)?.length(), 2);
    assert_eq!(
        canvas
            .query_selector_all(".tp__source-editor__block-OutputM3u, .tp__source-editor__block-OutputXtream")?
            .length(),
        2
    );
    let text = root.text_content().unwrap_or_default();
    assert!(text.contains("Keep this Target") && text.contains("Preserve this other Target"));
    click(&root, "#reload-mixer-config").await?;
    wait_for(&root, "#reload-mixer-config[data-mixer-config-loads='2']").await?;
    assert_eq!(canvas.query_selector_all(TARGET_BLOCKS)?.length(), 2);
    let reloaded_canvas = wait_for(&root, ".tp__source-editor__canvas").await?;
    let reloaded_snapshot = canvas_wire_snapshot(&reloaded_canvas)?;
    assert_eq!(
        reloaded_snapshot, target_snapshot,
        "save/reload preserves Target identities and their incoming/outgoing publication edges"
    );
    handle.destroy();
    root.remove();
    Ok(())
}

#[wasm_bindgen_test(async)]
async fn mixer_checkout_browser_saves_only_on_click_and_retains_draft_after_stale_revision() -> Result<(), JsValue> {
    start_mock(&probe_config(true), &source_write_token("mixer-test", "mixer-test"), 409);
    let _mock = MockGuard;
    let document = gloo_utils::document();
    let root = document.create_element("div")?;
    document.body().ok_or_else(|| JsValue::from_str("missing body"))?.append_child(&root)?;
    let handle =
        yew::Renderer::<MixerHarness>::with_root_and_props(root.clone(), HarnessProps { authenticated: true }).render();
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
        assert_eq!(attempts.len(), 1, "do not automatically retry a conflict");
        assert_eq!(attempts[0]["revision"], "sources-r1");
        assert_reviewed_mixer_payload(&attempts[0]["body"]);
        let text = root.text_content().unwrap_or_default();
        assert!(text.contains("Confirmation") && text.contains("Keep this Target"));
        Ok(())
    }
    .await;
    handle.destroy();
    root.remove();
    outcome
}
