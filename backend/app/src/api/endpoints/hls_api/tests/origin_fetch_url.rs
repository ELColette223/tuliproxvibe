use super::ConfigInput;
use crate::api::endpoints::hls_api::known_binding_fetch_url;
use shared::utils::Internable;

/// The root account keeps the entry URL fallback; a resolved URL always wins.
#[test]
fn known_root_binding_keeps_the_entry_url_fallback() {
    let input = ConfigInput { name: "root-account".intern(), ..ConfigInput::default() };
    let entry = "provider://cdn/ChannelA/mono.m3u8?token=root-token";
    assert_eq!(known_binding_fetch_url(None, &input, "root-account", entry), Some(entry.to_string()));
    let resolved = Some("http://pl.example.com/x.m3u8".to_string());
    assert_eq!(known_binding_fetch_url(resolved.clone(), &input, "alias-account", entry), resolved);
}

#[test]
fn known_alias_binding_without_url_does_not_fall_back_to_root_entry() {
    let input = ConfigInput { name: "root-account".intern(), ..ConfigInput::default() };
    let entry = "provider://cdn/live/root/password/42.m3u8";
    assert_eq!(known_binding_fetch_url(None, &input, "alias-account", entry), None);
}
