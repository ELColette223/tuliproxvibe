//! Output providers against the built `provider-probe` fixture.
//! Skips, with a note, when the fixtures are not built (`bin/build_plugin_fixture.sh`).

mod common;

use common::{load_probe, probe_entry};
use shared::model::{HookCtx, PluginHost, PluginOutputRequest};
use std::path::Path;

async fn render(
    system: &impl PluginHost,
    plugin: &str,
    format: &str,
    options: &[(String, String)],
    path: &Path,
    items: &[shared::model::PlaylistItem],
) -> Result<(), String> {
    let refs: Vec<_> = items.iter().collect();
    let request = PluginOutputRequest { target: "target", format, options, path };
    system.render_output(plugin, &HookCtx::new("target").with_view("base"), &request, &refs).await
}

#[tokio::test]
async fn render_output_writes_header_lines_and_trailer_and_leaves_no_temp_file() {
    let Some(probe) = load_probe(vec![probe_entry("provider-probe", serde_json::json!({}))], common::default_services)
    else {
        return;
    };
    let summary = probe.system.api_list(None).into_iter().find(|entry| entry.id == "provider-probe").unwrap();
    assert!(summary.hooks.iter().any(|hook| hook == "output.render"));
    assert!(!summary.hooks.iter().any(|hook| hook == "input.fetch"), "the legacy export is not a supported source");
    let dir = tempfile::tempdir().expect("temporary dir");
    let path = dir.path().join("list.txt");
    let items = common::items(3);

    render(
        &probe.system,
        "provider-probe",
        "probe-txt",
        &[("title".to_string(), "My list".to_string())],
        &path,
        &items,
    )
    .await
    .expect("render-output");

    let text = std::fs::read_to_string(&path).expect("the output file");
    assert_eq!(
        text,
        "# My list\nchannel 0|News|http://provider/live/0.ts\nchannel 1|News|http://provider/live/1.ts\n\
         channel 2|News|http://provider/live/2.ts\n# end 3\n"
    );
    let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(leftovers, ["list.txt"], "the temp file was renamed away");
}

#[tokio::test]
async fn render_output_is_byte_identical_for_the_same_items() {
    let Some(probe) = load_probe(vec![probe_entry("provider-probe", serde_json::json!({}))], common::default_services)
    else {
        return;
    };
    let dir = tempfile::tempdir().expect("temporary dir");
    let items = common::items(4);
    let mut contents = Vec::new();
    for name in ["one.txt", "two.txt"] {
        let path = dir.path().join(name);
        render(&probe.system, "provider-probe", "", &[], &path, &items).await.expect("render-output");
        contents.push(std::fs::read(&path).unwrap());
    }
    assert_eq!(contents[0], contents[1]);
}

#[tokio::test]
async fn a_configured_format_that_is_not_the_plugins_fails_the_output_and_keeps_the_old_file() {
    let Some(probe) = load_probe(vec![probe_entry("provider-probe", serde_json::json!({}))], common::default_services)
    else {
        return;
    };
    let dir = tempfile::tempdir().expect("temporary dir");
    let path = dir.path().join("list.txt");
    std::fs::write(&path, "previous run").unwrap();

    let err = render(&probe.system, "provider-probe", "other-format", &[], &path, &common::items(2)).await.unwrap_err();

    assert!(err.contains("probe-txt"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "previous run");
    assert!(!dir.path().join("list.txt.tmp").exists());
    assert_eq!(probe.system.output_format("provider-probe").as_deref(), Some("probe-txt"));
    assert_eq!(probe.system.output_format("probe-full"), None);
}
