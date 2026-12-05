use super::{v1_api_config_register, v1_api_config_register_with_permissions};
use crate::{api::model::create_test_app_state, auth::create_jwt_web_user, model::Config};
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use shared::model::{Permission, UserId, WebAuthConfigDto, WebUiConfigDto};
use tower::ServiceExt;

const PROBE_PATH: &str = "/config/mixer/probe";
const CANDIDATE: &str = r#"{"source_index":0,"input":"fixture-input","stream_id":"123"}"#;

fn secured_config() -> Config {
    let web_ui = WebUiConfigDto {
        auth: Some(WebAuthConfigDto {
            enabled: true,
            issuer: "mixer-router-fixture".to_owned(),
            secret: "mixer-router-fixture-only".to_owned(),
            ..Default::default()
        }),
        ..Default::default()
    };
    Config { web_ui: Some((&web_ui).into()), ..Default::default() }
}

fn token(config: &Config, name: &str, permission: Permission) -> String {
    let auth = config.web_ui.as_ref().and_then(|ui| ui.auth.as_ref()).unwrap();
    create_jwt_web_user(auth, name, permission.into(), 0, UserId::web(name)).unwrap()
}

async fn probe_status(router: &Router, bearer: Option<&str>, revision: Option<&str>, body: &'static str) -> StatusCode {
    let mut request =
        Request::builder().method("POST").uri(PROBE_PATH).header(header::CONTENT_TYPE, "application/json");
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    if let Some(revision) = revision {
        request = request.header(header::IF_MATCH, revision);
    }
    router.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap().status()
}

#[tokio::test]
async fn mixer_probe_route_is_authenticated_and_requires_source_write() {
    let config = secured_config();
    let reader = token(&config, "mixer-reader", Permission::SourceRead);
    let config_writer = token(&config, "mixer-config-writer", Permission::ConfigWrite);
    let state = create_test_app_state(config);
    let router = v1_api_config_register_with_permissions(&state).with_state(state);
    assert_eq!(probe_status(&router, None, None, CANDIDATE).await, StatusCode::UNAUTHORIZED);
    for bearer in [&reader, &config_writer] {
        assert_eq!(probe_status(&router, Some(bearer), None, CANDIDATE).await, StatusCode::FORBIDDEN);
    }

    let state = create_test_app_state(Config::default());
    let public_router = v1_api_config_register(Router::new()).with_state(state);
    assert_eq!(probe_status(&public_router, None, None, CANDIDATE).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mixer_probe_route_rejects_missing_or_stale_scope_and_arbitrary_url_fields() {
    let config = secured_config();
    let writer = token(&config, "mixer-writer", Permission::SourceWrite);
    let state = create_test_app_state(config);
    let revision = state.app_config.sources.load().playlist_update_scope().revision();
    let router = v1_api_config_register_with_permissions(&state).with_state(state);
    for (scope, body, expected) in [
        (None, CANDIDATE, StatusCode::PRECONDITION_REQUIRED),
        (Some("stale-scope"), CANDIDATE, StatusCode::PRECONDITION_FAILED),
        (
            Some(revision.as_str()),
            r#"{"source_index":0,"input":"fixture-input","stream_id":"123","url":"https://fixture.invalid/"}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (Some(revision.as_str()), CANDIDATE, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(probe_status(&router, Some(&writer), scope, body).await, expected, "scope: {scope:?}, body: {body}");
    }
}
