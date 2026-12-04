use super::*;

#[test]
fn sequential_group_rejects_zero() {
    let mut zero = ConfigInputDto {
        name: "zero_group".intern(),
        url: "http://example.com/list.m3u".to_string(),
        sequential_group: Some(0),
        ..ConfigInputDto::default()
    };
    let err = prepare_dto(&mut zero).expect_err("group zero must be rejected");
    assert!(err.to_string().contains("sequential_group"), "Error: {err}");
}

#[test]
fn prepare_type_does_not_validate_media_server_config() {
    let mut dto = ConfigInputDto {
        name: "emby_media_server".intern(),
        input_type: InputType::Emby,
        url: "https://media.example.invalid".to_string(),
        ..ConfigInputDto::default()
    };

    dto.prepare_type().expect("prepare_type only normalizes type/url");
    let err = prepare_dto(&mut dto).expect_err("full prepare should validate missing media_server block");
    assert!(err.to_string().contains("media_server configuration is mandatory"));
}
