use super::*;
use crate::http::Target;

fn info() -> ClientInfo {
    let mut info = ClientInfo::new("imei-test", "box");
    info.language = "en".into();
    info
}

#[test]
fn update_profile_is_a_post_with_the_bundles_field_order() {
    let call = UpdateProfile {
        name: "Lan Anh".into(),
        gender: 1,
        dob: "1999-02-03".into(),
    };
    let req = call.request(&info());
    assert_eq!(req.method, Method::Post);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::Profile, "/api/social/profile/update".into())
    );
    assert_eq!(
        req.params.unwrap().to_json(),
        r#"{"name":"Lan Anh","gender":1,"dob":"1999-02-03","language":"en"}"#
    );
}

#[test]
fn user_mode_is_a_get_with_only_the_mode() {
    let req = SetUserMode { mode: 2 }.request(&info());
    assert_eq!(req.method, Method::Get);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::Profile, "/api/social/profile/mode".into())
    );
    assert_eq!(req.params.unwrap().to_json(), r#"{"mode":2}"#);
}

#[test]
fn status_escapes_the_text() {
    let call = SetStatus {
        status: "say \"hi\"".into(),
    };
    assert_eq!(
        call.params(&info()).unwrap().to_json(),
        r#"{"status":"say \"hi\""}"#
    );
}

#[test]
fn avatar_upload_shape() {
    let up = UploadAvatar {
        client_id: 1_700_000_000_000,
        origin: (1000, 800),
        processed: (640, 512),
        jpeg: vec![0xff, 0xd8, 0xff],
    };
    let req = up.request(&info());
    assert_eq!(req.method, Method::Post);
    assert_eq!(
        req.target,
        Target::Domain(DomainType::File, "/api/profile/upavatar".into())
    );
    let p = req.params.clone().unwrap().to_json();
    assert!(
        p.starts_with(r#"{"avatarSize":160,"clientId":1700000000000,"language":"en","metaData":"#)
    );
    assert!(req.multipart.is_some());
    let meta: serde_json::Value = serde_json::from_str(&up.meta_data()).unwrap();
    assert_eq!(meta["origin"]["width"], 1000);
    assert_eq!(meta["processed"]["height"], 512);
    assert_eq!(meta["processed"]["size"], 3);
}
