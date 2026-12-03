//! Minimal Xtream catalog used by the synthetic origins. Media handlers own the bytes and faults.

use crate::bootstrap::ORIGIN_PASSWORD;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub const MOVIE_ID: u32 = 901;
pub const SERIES_ID: u32 = 902;
pub const EPISODE_ID: u32 = 903;

#[derive(Debug, Deserialize)]
pub struct CatalogQuery {
    pub username: String,
    password: String,
    #[serde(default)]
    action: String,
    series_id: Option<u32>,
}

/// Serve the import and optional inline series resolution endpoints. The declared series has a
/// numeric episode ID, so the SUT can construct account-specific native playback URLs.
pub fn catalog(query: &CatalogQuery, markers: impl IntoIterator<Item = u32>, live_group: &str, vod: bool) -> Response {
    if query.username.is_empty() || query.password != ORIGIN_PASSWORD {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let document = match query.action.as_str() {
        "" | "get_account_info" => json!({
            "user_info": {"auth": 1, "username": query.username, "status": "Active"}
        }),
        "get_live_categories" => categories(live_group),
        "get_live_streams" => Value::Array(
            markers
                .into_iter()
                .map(|marker| {
                    json!({
                        "stream_id": marker,
                        "name": format!("Test channel {marker}"),
                        "stream_type": "live",
                        "category_id": "1",
                        "epg_channel_id": format!("test-{marker}"),
                    })
                })
                .collect(),
        ),
        "get_vod_categories" if vod => categories("Movies"),
        "get_vod_streams" if vod => json!([{
            "stream_id": MOVIE_ID,
            "name": "Test Movie",
            "stream_type": "movie",
            "category_id": "1",
            "container_extension": "mkv",
        }]),
        "get_series_categories" if vod => categories("Series"),
        "get_series" if vod => json!([{"series_id": SERIES_ID, "name": "Test Series", "category_id": "1"}]),
        "get_series_info" if vod && query.series_id == Some(SERIES_ID) => json!({
            "info": {"name": "Test Series", "category_id": "1"},
            "seasons": [{"name": "Season 1", "season_number": 1, "episode_count": 1}],
            "episodes": {"1": [{
                "id": EPISODE_ID.to_string(), "episode_num": 1, "season": 1,
                "title": "Test Series S01E01", "container_extension": "mkv",
            }]},
        }),
        "get_vod_categories" | "get_vod_streams" | "get_series_categories" | "get_series" => json!([]),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(axum::http::header::CONNECTION, "close")], Json(document)).into_response()
}

fn categories(name: &str) -> Value { json!([{"category_id": "1", "category_name": name, "parent_id": 0}]) }

#[cfg(test)]
mod tests {
    use super::*;

    fn query(action: &str, password: &str) -> CatalogQuery {
        CatalogQuery {
            username: "testkit-origin".to_owned(),
            password: password.to_owned(),
            action: action.to_owned(),
            series_id: None,
        }
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_wrong_password_is_rejected() {
        assert_eq!(
            catalog(&query("get_live_streams", "wrong"), [17], "Live", false).status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn live_streams_keep_the_catalog_order() {
        let document = body(catalog(&query("get_live_streams", ORIGIN_PASSWORD), [19, 17], "Live", false)).await;
        let streams: Value = serde_json::from_str(&document).unwrap();
        let ids =
            streams.as_array().unwrap().iter().map(|stream| stream["stream_id"].as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids, [19, 17]);
    }

    #[tokio::test]
    async fn a_failover_member_catalog_omits_vod_like_outputs() {
        let live = body(catalog(&query("get_vod_categories", ORIGIN_PASSWORD), [17], "General", false)).await;
        assert_eq!(live, "[]");
        let full = body(catalog(&query("get_vod_categories", ORIGIN_PASSWORD), [17], "General", true)).await;
        assert!(full.contains("\"Movies\""), "{full}");
    }
}
