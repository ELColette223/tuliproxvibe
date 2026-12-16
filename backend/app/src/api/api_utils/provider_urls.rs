use super::is_media_server_input_stream_ref;
use crate::{
    api::model::{AppState, ProviderConfig},
    model::{AppConfig, ConfigInput},
};
use shared::{
    model::{InputType, PlaylistItemType, StreamChannel},
    utils::{extract_extension_from_url, get_credentials_from_url},
};
use std::sync::Arc;
use url::Url;

pub fn get_stream_alternative_url(
    stream_url: &str,
    input: &ConfigInput,
    alias_input: &Arc<ProviderConfig>,
) -> Option<String> {
    let (source_base_url, source_username, source_password) =
        if input.mirror_urls.is_empty() && input.mirror_account_names.is_empty() {
            input.get_matched_config_by_url(stream_url)?
        } else {
            let root = std::iter::once((input.name.as_ref(), &input.url, &input.username, &input.password));
            let alternatives = input
                .aliases
                .iter()
                .flatten()
                .map(|account| (account.name.as_ref(), &account.url, &account.username, &account.password));
            root.chain(alternatives).find_map(|(name, base, username, password)| {
                let info =
                    crate::model::InputUserInfo::new(input.input_type, username.as_deref(), password.as_deref(), base)?;
                if !stream_url_account_matches(stream_url, &info) {
                    return None;
                }
                let matched_base = std::iter::once(base)
                    .chain(input.account_mirror_urls(name))
                    .filter(|base| stream_url_base_matches(stream_url, base.trim_end_matches('/')))
                    .max_by_key(|base| base.len())?;
                Some((matched_base.trim_end_matches('/'), username.as_ref(), password.as_ref()))
            })?
        };
    let alt_input_user_info = alias_input.get_user_info()?;

    let modified = stream_url.replacen(source_base_url, &alt_input_user_info.base_url, 1);
    let mut url = Url::parse(&modified).ok()?;

    if let (Some(old_username), Some(old_password)) = (source_username, source_password) {
        let auth_updated = rewrite_url_auth_fields(
            &mut url,
            old_username,
            old_password,
            &alt_input_user_info.username,
            &alt_input_user_info.password,
        );
        if !auth_updated {
            return None;
        }
    }

    Some(url.to_string())
}

pub(super) fn rewrite_url_auth_fields(
    url: &mut Url,
    old_username: &str,
    old_password: &str,
    new_username: &str,
    new_password: &str,
) -> bool {
    if rewrite_query_auth_fields(url, new_username, new_password) {
        return true;
    }

    if url.username() == old_username && url.password() == Some(old_password) {
        return url.set_username(new_username).is_ok() && url.set_password(Some(new_password)).is_ok();
    }

    rewrite_path_auth_fields(url, old_username, old_password, new_username, new_password)
}

pub(super) fn rewrite_query_auth_fields(url: &mut Url, new_username: &str, new_password: &str) -> bool {
    let mut has_username = false;
    let mut has_password = false;
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| {
            if key.eq_ignore_ascii_case("username") {
                has_username = true;
                (key.into_owned(), new_username.to_string())
            } else if key.eq_ignore_ascii_case("password") {
                has_password = true;
                (key.into_owned(), new_password.to_string())
            } else {
                (key.into_owned(), value.into_owned())
            }
        })
        .collect();

    if !(has_username && has_password) {
        return false;
    }

    url.query_pairs_mut().clear().extend_pairs(pairs.iter().map(|(key, value)| (key.as_str(), value.as_str())));
    true
}

pub(super) fn collect_path_segments(url: &Url) -> Option<Vec<String>> {
    url.path_segments().map(|segments| segments.map(ToOwned::to_owned).collect::<Vec<_>>())
}

pub(super) fn find_path_auth_segment_index(segments: &[String], username: &str, password: &str) -> Option<usize> {
    segments.windows(2).position(|pair| {
        pair.first().is_some_and(|segment| segment == username)
            && pair.get(1).is_some_and(|segment| segment == password)
    })
}

pub(super) fn rewrite_path_auth_fields(
    url: &mut Url,
    old_username: &str,
    old_password: &str,
    new_username: &str,
    new_password: &str,
) -> bool {
    let Some(mut segments) = collect_path_segments(url) else {
        return false;
    };

    let credential_index = find_path_auth_segment_index(&segments, old_username, old_password);
    let Some(credential_index) = credential_index else {
        return false;
    };

    segments[credential_index] = new_username.to_string();
    segments[credential_index + 1] = new_password.to_string();

    let Ok(mut path_segments) = url.path_segments_mut() else {
        return false;
    };
    path_segments.clear().extend(segments.iter().map(String::as_str));
    true
}

pub(super) fn stream_url_matches_provider(stream_url: &str, provider_cfg: &ProviderConfig) -> bool {
    // Media servers authenticate with tokens, not path credentials, so the server base URL is the only identity
    // a native stream URL can be matched against.
    if provider_cfg.input_type.is_media_server() {
        return stream_url_base_matches(stream_url, provider_cfg.url.trim_end_matches('/'));
    }
    provider_cfg.get_user_info().is_some_and(|user_info| {
        stream_url_base_matches(stream_url, &user_info.base_url) && stream_url_account_matches(stream_url, &user_info)
    })
}

pub(super) fn stream_url_base_matches(stream_url: &str, base_url: &str) -> bool {
    stream_url
        .strip_prefix(base_url)
        .is_some_and(|remaining| remaining.is_empty() || remaining.starts_with(['/', '?', '#']))
}

pub(super) fn stream_url_account_matches(stream_url: &str, user_info: &crate::model::InputUserInfo) -> bool {
    let Ok(url) = Url::parse(stream_url) else {
        return false;
    };

    let (url_username, url_password) = get_credentials_from_url(&url);
    if let (Some(url_username), Some(url_password)) = (url_username.as_deref(), url_password.as_deref()) {
        return url_username == user_info.username && url_password == user_info.password;
    }

    let mut has_query_username = false;
    let mut has_query_password = false;
    for (key, value) in url.query_pairs() {
        if key.eq_ignore_ascii_case("username") {
            has_query_username = value == user_info.username;
        } else if key.eq_ignore_ascii_case("password") {
            has_query_password = value == user_info.password;
        }
    }
    if has_query_username || has_query_password {
        return has_query_username && has_query_password;
    }

    let Some(segments) = collect_path_segments(&url) else {
        return false;
    };

    find_path_auth_segment_index(&segments, &user_info.username, &user_info.password).is_some()
}

/// Stream URL for the selected account: the URL itself when it targets the account, or a rewritten alternative.
pub(crate) async fn select_provider_stream_url(
    stream_url: &str,
    input: &ConfigInput,
    provider_cfg: &Arc<ProviderConfig>,
    accept_requested_stream_url: bool,
    _app_config: &Arc<AppConfig>,
) -> Option<(Arc<str>, String)> {
    // Media-server stream refs are not provider URLs; the media-server client resolves them from the input.
    if accept_requested_stream_url || is_media_server_input_stream_ref(input, stream_url) {
        return Some((provider_cfg.name.clone(), stream_url.to_string()));
    }

    if stream_url_matches_provider(stream_url, provider_cfg) {
        Some((provider_cfg.name.clone(), stream_url.to_string()))
    } else {
        get_stream_alternative_url(stream_url, input, provider_cfg).map(|url| (provider_cfg.name.clone(), url))
    }
}

/// Stored Xtream VOD entries belong to their named input even when their URL uses a CDN host.
pub(super) fn resolve_xtream_vod_provider_url(
    stream_url: &str,
    input: &ConfigInput,
    provider_cfg: &ProviderConfig,
    channel: &StreamChannel,
) -> Option<String> {
    if input.input_type != InputType::Xtream
        || provider_cfg.input_type != InputType::Xtream
        || channel.item_type != PlaylistItemType::Video
        || channel.input_name != input.name
        || channel.url.as_ref() != stream_url
        || channel.provider_id == 0
    {
        return None;
    }
    let url = Url::parse(stream_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let is_main = provider_cfg.name == input.name;
    if !is_main
        && !input.aliases.as_ref().is_some_and(|aliases| aliases.iter().any(|alias| alias.name == provider_cfg.name))
    {
        return None;
    }
    let selected = provider_cfg.get_user_info()?;
    let origin = input.get_user_info()?;
    if is_main
        && selected.base_url == origin.base_url
        && selected.username == origin.username
        && selected.password == origin.password
    {
        return Some(stream_url.to_string());
    }

    // A direct source may carry account-bound tokens. A different account obtains its own redirect.
    let extension = channel
        .technical
        .as_ref()
        .map(|technical| technical.container.as_str())
        .filter(|container| !container.is_empty())
        .map(|container| match container {
            "mpegts" => "ts",
            "hls" => "m3u8",
            "dash" => "mpd",
            other => other,
        })
        .or_else(|| extract_extension_from_url(&channel.url).and_then(|extension| extension.strip_prefix('.')));
    let base_url = selected.base_url.trim_end_matches('/');
    let mut url = format!("{base_url}/movie/{}/{}/{}", selected.username, selected.password, channel.provider_id);
    if let Some(extension) = extension {
        url.push('.');
        url.push_str(extension);
    }
    Some(url)
}

pub(super) fn get_redirect_alternative_url(
    app_state: &Arc<AppState>,
    redirect_url: &Arc<str>,
    input: &ConfigInput,
) -> Arc<str> {
    if let Some((base_url, username, password)) = input.get_matched_config_by_url(redirect_url) {
        if let Some(provider_cfg) = app_state.active_provider.get_next_provider(&input.name) {
            let mut new_url = redirect_url.replacen(base_url, provider_cfg.url.as_str(), 1);
            if let (Some(old_username), Some(old_password)) = (username, password) {
                if let (Some(new_username), Some(new_password)) =
                    (provider_cfg.username.as_ref(), provider_cfg.password.as_ref())
                {
                    new_url = new_url.replacen(old_username, new_username, 1);
                    new_url = new_url.replacen(old_password, new_password, 1);
                    return new_url.into();
                }
                // one has credentials the other not, something not right
                return redirect_url.clone();
            }
            return new_url.into();
        }
    }
    redirect_url.clone()
}
