use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::hosts::HostMap;
use crate::http::{HttpRequest, HttpResponse};
use crate::testing::{FakeSession, ScriptedTransport};

const FILE_HOST: &str = "https://f.zalo";

fn info() -> ClientInfo {
    ClientInfo::new("imei-1", "box")
}

fn client(t: ScriptedTransport) -> ApiClient<ScriptedTransport> {
    let hosts = HostMap::from_login(&json!({"zpw_service_map_v3": {"file": [FILE_HOST]}}));
    ApiClient::new(t, info(), hosts)
}

fn keys(p: &Params) -> Vec<&str> {
    p.keys().collect()
}

/// The decoded `params` of a recorded upload request (query, `s:` + JSON).
fn query_params(r: &HttpRequest) -> Value {
    let p = r
        .url
        .query_pairs()
        .find(|(k, _)| k == "params")
        .unwrap()
        .1
        .into_owned();
    serde_json::from_str(p.strip_prefix("s:").unwrap()).unwrap()
}

#[expect(clippy::unnecessary_wraps, reason = "the shape a route returns")]
fn ok(data: &Value) -> Result<HttpResponse, crate::TransportError> {
    Ok(HttpResponse {
        status: 200,
        body: json!({"error_code": 0, "data": data}).to_string(),
    })
}

/// PC `getDefaultChunkSize`: the server's size when it is a number of at least 64000.
#[test]
fn the_chunk_size_is_the_servers() {
    let info =
        |size: Value| json!({"setttings": {"features": {"sharefile": {"chunk_size_file": size}}}});
    assert_eq!(
        chunk_size_of_server_info(&info(json!(3_145_728))),
        3_145_728
    );
    assert_eq!(chunk_size_of_server_info(&info(json!("512000"))), 512_000);
    assert_eq!(chunk_size_of_server_info(&info(json!(64_000))), 64_000);
    for bad in [json!(63_999), json!("x"), json!(null), json!(-1)] {
        assert_eq!(chunk_size_of_server_info(&info(bad)), CHUNK_SIZE);
    }
    assert_eq!(chunk_size_of_server_info(&json!({})), CHUNK_SIZE);
}

#[test]
fn chunking_splits_on_chunk_size() {
    assert_eq!(chunk_count(0, 4), 1);
    assert_eq!(chunk_count(4, 4), 1);
    assert_eq!(chunk_count(5, 4), 2);
    assert_eq!(chunk_count(600_000, CHUNK_SIZE), 3);
    assert_eq!(chunk_range(10, 4, 1), (0, 4));
    assert_eq!(chunk_range(10, 4, 3), (8, 10));
    assert_eq!(chunk_range(10, 4, 4), (10, 10));
    assert_eq!(chunk_range(0, 4, 1), (0, 0));
}

#[test]
fn chunk_request_shape() {
    let c = UploadChunk {
        e2ee: false,
        kind: UploadKind::Photo,
        dest: Dest::group("77"),
        file_name: "a.jpg".into(),
        client_id: 1700,
        total_size: 10,
        total_chunk: 3,
        chunk_id: 2,
        data: b"abcd".to_vec().into(),
    };
    let p = c.params(&info());
    assert_eq!(
        keys(&p),
        [
            "totalChunk",
            "fileName",
            "clientId",
            "totalSize",
            "imei",
            "chunkId",
            "grid"
        ]
    );
    assert_eq!(
        p.to_json(),
        r#"{"totalChunk":3,"fileName":"a.jpg","clientId":1700,"totalSize":10,"imei":"imei-1","chunkId":2,"grid":"77"}"#
    );
    let e2ee = UploadChunk {
        e2ee: true,
        dest: Dest::user("5"),
        ..c.clone()
    };
    assert_eq!(
        e2ee.params(&info()).to_json(),
        r#"{"totalChunk":3,"fileName":"a.jpg","clientId":1700,"totalSize":10,"imei":"imei-1","chunkId":2,"isE2EE":1,"toid":"5","eeType":"normal"}"#
    );
    let req = c.request_with(&info(), Multipart::with_boundary("B"));
    assert_eq!(
        req.target,
        crate::http::Target::Domain(DomainType::File, "/api/group/photo_original/upload".into())
    );
    assert_eq!(req.query, [("type".to_owned(), "11".to_owned())]);
    let body = req.multipart.unwrap();
    assert_eq!(
        body.encode(),
        b"--B\r\nContent-Disposition: form-data; name=\"chunkContent\"; filename=\"a.jpg\"\r\n\
Content-Type: application/octet-stream\r\n\r\nabcd\r\n--B--\r\n"
            .to_vec()
    );

    let file = UploadChunk {
        e2ee: false,
        kind: UploadKind::File,
        dest: Dest::user("5"),
        ..c
    };
    let req = file.request(&info());
    assert_eq!(
        req.target,
        crate::http::Target::Domain(DomainType::File, "/api/message/asyncfile/upload".into())
    );
    assert_eq!(req.query, [("type".to_owned(), "2".to_owned())]);
    assert_eq!(file.params(&info()).get("toid"), Some(&json!("5")));
}

fn file_job(len: usize) -> UploadJob {
    UploadJob {
        e2ee: false,
        kind: UploadKind::File,
        dest: Dest::user("5"),
        file_name: "doc.pdf".into(),
        client_id: 42,
        data: (0..len).map(|i| i as u8).collect::<Vec<_>>().into(),
        chunk_size: 4,
    }
}

/// Answers chunks as the server does: `finished` on the last one.
fn chunk_server(t: &ScriptedTransport, finished_ids: &'static str) {
    t.route(&format!("{FILE_HOST}/api/"), move |r| {
        let p = query_params(r);
        let last = p["chunkId"] == p["totalChunk"];
        let id = if extension(p["fileName"].as_str().unwrap()) == "jpg" {
            "photoId"
        } else {
            "fileId"
        };
        if last {
            ok(&json!({"finished": 1, id: finished_ids, "chunkId": p["chunkId"]}))
        } else {
            ok(&json!({"finished": 0, id: -1, "chunkId": p["chunkId"]}))
        }
    });
}

#[tokio::test]
async fn file_upload_sends_every_chunk_then_waits_for_file_done() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "f-1");
    let api = client(t);
    let hub = DoneHub::new();
    let job = file_job(10);
    let seen = Mutex::new(Vec::new());
    let hub2 = hub.clone();
    let deliver = async move {
        tokio::task::yield_now().await;
        hub2.deliver(UploadDone::File {
            file_id: "f-1".into(),
            url: "https://cdn/doc.pdf".into(),
        });
    };
    let cancel = CancelToken::new();
    let (res, ()) = tokio::join!(
        upload(&api, &FakeSession, &hub, &job, &cancel, |s, t| {
            seen.lock().unwrap().push((s, t));
        }),
        deliver
    );
    assert_eq!(
        res.unwrap(),
        Uploaded::File {
            file_id: "f-1".into(),
            url: "https://cdn/doc.pdf".into()
        }
    );
    assert_eq!(*seen.lock().unwrap(), [(4, 10), (8, 10), (10, 10)]);
    let sent = api.transport().requests();
    assert_eq!(sent.len(), 3);
    let ids: Vec<_> = sent
        .iter()
        .map(|r| query_params(r)["chunkId"].clone())
        .collect();
    assert_eq!(ids, [json!(1), json!(2), json!(3)]);
    let parts: Vec<Vec<u8>> = sent
        .iter()
        .map(|r| {
            r.multipart
                .as_ref()
                .unwrap()
                .get("chunkContent")
                .unwrap()
                .data
                .to_vec()
        })
        .collect();
    assert_eq!(parts, [vec![0, 1, 2, 3], vec![4, 5, 6, 7], vec![8, 9]]);
    assert!(sent.iter().all(|r| r.form.is_none()));
}

#[tokio::test(start_paused = true)]
async fn missing_control_replays_the_last_chunk_then_fails() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "f-2");
    let api = client(t);
    let hub = DoneHub::new();
    let err = upload(
        &api,
        &FakeSession,
        &hub,
        &file_job(6),
        &CancelToken::new(),
        |_, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("no upload control"), "{err}");
    let ids: Vec<_> = api
        .transport()
        .requests()
        .iter()
        .map(|r| query_params(r)["chunkId"].clone())
        .collect();
    // 1, 2, then the replay of 2.
    assert_eq!(ids, [json!(1), json!(2), json!(2)]);
}

#[tokio::test(start_paused = true)]
async fn control_after_the_replay_completes_the_upload() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "f-3");
    let api = client(t);
    let hub = DoneHub::new();
    let hub2 = hub.clone();
    let late = async move {
        tokio::time::sleep(Duration::from_secs(45)).await;
        hub2.deliver(UploadDone::File {
            file_id: "f-3".into(),
            url: "u".into(),
        });
    };
    let job = file_job(3);
    let cancel = CancelToken::new();
    let (res, ()) = tokio::join!(
        upload(&api, &FakeSession, &hub, &job, &cancel, |_, _| {}),
        late
    );
    assert!(matches!(res.unwrap(), Uploaded::File { url, .. } if url == "u"));
    assert_eq!(api.transport().requests().len(), 2);
}

#[tokio::test]
async fn cancel_stops_before_the_next_chunk_and_while_waiting() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "f-4");
    let api = client(t);
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    let err = upload(
        &api,
        &FakeSession,
        &DoneHub::new(),
        &file_job(10),
        &cancel,
        move |sent, _| {
            if sent == 4 {
                c2.cancel();
            }
        },
    )
    .await
    .unwrap_err();
    assert!(is_cancelled(&err));
    assert_eq!(api.transport().requests().len(), 1);

    // While waiting for the control.
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    let job = file_job(2);
    let hub = DoneHub::new();
    let (res, ()) = tokio::join!(
        upload(&api, &FakeSession, &hub, &job, &cancel, |_, _| {}),
        async move {
            tokio::task::yield_now().await;
            c2.cancel();
        }
    );
    assert!(is_cancelled(&res.unwrap_err()));
}

#[tokio::test]
async fn no_finished_flag_is_an_error() {
    let t = ScriptedTransport::new();
    t.push_fn(FILE_HOST, |_| ok(&json!({"finished": 0, "fileId": -1})));
    let api = client(t);
    let err = upload(
        &api,
        &FakeSession,
        &DoneHub::new(),
        &file_job(2),
        &CancelToken::new(),
        |_, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("ECLIENT_NO_FINISH_FLAG"), "{err}");
}

#[tokio::test]
async fn photo_control_arriving_early_is_kept() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "p-1");
    let api = client(t);
    let hub = DoneHub::new();
    let raw = json!({"controlId": 1, "content": {"act_type": "photo_success", "act": "photo",
        "fileId": "p-1", "data": {"thumb": "t", "org": "o", "hd": "", "thumbSize": 5, "fileSize": "9", "hdSize": 9}}});
    let data = raw["content"]["data"].clone();
    hub.deliver(UploadDone::from_control("photo_success", "photo", &data, &raw).unwrap());
    let job = UploadJob {
        kind: UploadKind::Photo,
        file_name: "a.jpg".into(),
        ..file_job(5)
    };
    let res = upload(
        &api,
        &FakeSession,
        &hub,
        &job,
        &CancelToken::new(),
        |_, _| {},
    )
    .await
    .unwrap();
    assert_eq!(
        res,
        Uploaded::Photo {
            photo_id: "p-1".into(),
            urls: PhotoUrls {
                thumb: "t".into(),
                normal: "o".into(),
                hd: "o".into(),
                thumb_size: Some(5),
                file_size: Some(9),
                hd_size: Some(9),
            }
        }
    );
}

/// The chunks of a photo add up to the bytes, and every chunk says the same total, name and
/// chunk count.
#[tokio::test]
async fn photo_chunks_match_the_encoded_bytes() {
    let t = ScriptedTransport::new();
    chunk_server(&t, "p-3");
    let api = client(t);
    let hub = DoneHub::new();
    let urls = PhotoUrls {
        thumb: "t".into(),
        normal: "o".into(),
        ..PhotoUrls::default()
    };
    hub.deliver(UploadDone::Photo {
        photo_id: "p-3".into(),
        urls,
    });
    let job = UploadJob {
        kind: UploadKind::Photo,
        file_name: "clipboard.jpg".into(),
        ..file_job(11)
    };
    upload(
        &api,
        &FakeSession,
        &hub,
        &job,
        &CancelToken::new(),
        |_, _| {},
    )
    .await
    .unwrap();
    let sent = api.transport().requests();
    let mut body = Vec::new();
    for (i, r) in sent.iter().enumerate() {
        let p = query_params(r);
        assert_eq!(p["totalSize"], json!(11));
        assert_eq!(p["totalChunk"], json!(3));
        assert_eq!(p["chunkId"], json!(i + 1));
        assert_eq!(p["fileName"], json!("clipboard.jpg"));
        body.extend(
            r.multipart
                .as_ref()
                .unwrap()
                .get("chunkContent")
                .unwrap()
                .data
                .to_vec(),
        );
    }
    assert_eq!(body[..], job.data.read(0, job.data.len()).unwrap()[..]);
}

#[tokio::test(start_paused = true)]
async fn photo_falls_back_to_the_chunk_urls() {
    let t = ScriptedTransport::new();
    t.push_fn(FILE_HOST, |_| {
        ok(&json!({"finished": true, "photoId": 88, "normalUrl": "n", "hdUrl": "h", "thumbUrl": "t"}))
    });
    let api = client(t);
    let job = UploadJob {
        kind: UploadKind::Photo,
        file_name: "a.jpg".into(),
        ..file_job(3)
    };
    let res = upload(
        &api,
        &FakeSession,
        &DoneHub::new(),
        &job,
        &CancelToken::new(),
        |_, _| {},
    )
    .await
    .unwrap();
    assert!(
        matches!(&res, Uploaded::Photo { photo_id, urls } if photo_id == "88" && urls.normal == "n" && urls.hd == "h")
    );
    assert_eq!(api.transport().requests().len(), 1);
}

#[test]
fn controls_parse() {
    let raw =
        json!({"content": {"act_type": "file_done", "fileId": 12, "data": {"url": "https://f"}}});
    assert_eq!(
        UploadDone::from_control("file_done", "", &raw["content"]["data"], &raw),
        Some(UploadDone::File {
            file_id: "12".into(),
            url: "https://f".into()
        })
    );
    assert_eq!(
        UploadDone::from_control("file_done", "", &json!({}), &raw),
        None
    );
    assert_eq!(
        UploadDone::from_control("group", "", &json!({"url": "x"}), &raw),
        None
    );
}

#[test]
fn album_params() {
    assert_eq!(album(5, 1), [None]);
    let a = album(1700, 3);
    assert_eq!(a.len(), 3);
    assert_eq!(
        a[2],
        Some(AlbumInfo {
            group_layout_id: "1700".into(),
            total_item_in_group: 3,
            id_in_group: 2,
        })
    );
    let send = SendPhoto {
        dest: Dest::user("5"),
        photo_id: "p".into(),
        client_id: 1701,
        desc: String::new(),
        width: 2560,
        height: 1440,
        album: a[0].clone(),
        urls: PhotoUrls {
            thumb: "t".into(),
            normal: "n".into(),
            hd: "h".into(),
            thumb_size: Some(1),
            file_size: Some(2),
            hd_size: Some(3),
        },
        send_source: send_source::CLICK_ICON_SEND_PHOTO,
        ttl: 0,
    };
    let p = send.params(&info());
    assert_eq!(
        keys(&p),
        [
            "photoId",
            "clientId",
            "desc",
            "width",
            "height",
            "groupLayoutId",
            "totalItemInGroup",
            "isGroupLayout",
            "idInGroup",
            "toid",
            "rawUrl",
            "thumbUrl",
            "normalUrl",
            "hdUrl",
            "thumbSize",
            "fileSize",
            "hdSize",
            "language",
            "zsource",
            "jcp",
            "ttl",
            "imei"
        ]
    );
    assert_eq!(p.get("groupLayoutId"), Some(&json!("1700")));
    assert_eq!(p.get("isGroupLayout"), Some(&json!(1)));
    assert_eq!(p.get("idInGroup"), Some(&json!(0)));
    assert_eq!(p.get("jcp"), Some(&json!(r#"{"sendSource":301}"#)));

    let group = SendPhoto {
        dest: Dest::group("9"),
        album: None,
        ..send
    };
    let p = group.params(&info());
    assert!(p.get("groupLayoutId").is_none());
    assert_eq!(p.get("grid"), Some(&json!("9")));
    assert_eq!(p.get("oriUrl"), Some(&json!("n")));
    assert!(p.get("normalUrl").is_none());
    assert!(p.get("imei").is_some());
    assert_eq!(
        group.request(&info()).target,
        crate::http::Target::Domain(DomainType::File, "/api/group/photo_original/send".into())
    );
}

#[test]
fn file_send_params() {
    assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(extension("a.tar.gz"), "gz");
    assert_eq!(extension(".bashrc"), "");
    assert_eq!(extension("README"), "");
    assert!(is_blocked_file("setup.EXE"));
    assert!(!is_blocked_file("report.pdf"));
    let f = SendFile {
        dest: Dest::user("5"),
        file_id: "f".into(),
        checksum: md5_hex(b"abc"),
        total_size: 3,
        file_name: "r.pdf".into(),
        client_id: 7,
        file_url: "https://f".into(),
        send_source: send_source::DEFAULT,
        ttl: 0,
        folder: None,
    };
    let p = f.params(&info());
    assert_eq!(
        keys(&p),
        [
            "fileId",
            "checksum",
            "checksumSha",
            "extension",
            "totalSize",
            "fileName",
            "clientId",
            "fType",
            "fileCount",
            "fdata",
            "toid",
            "fileUrl",
            "zsource",
            "jcp",
            "ttl",
            "imei"
        ]
    );
    assert_eq!(p.get("extension"), Some(&json!("pdf")));
    assert_eq!(p.get("fdata"), Some(&json!("{}")));
    let g = SendFile {
        dest: Dest::group("9"),
        ..f
    };
    let p = g.params(&info());
    assert!(p.get("imei").is_none());
    assert_eq!(p.get("grid"), Some(&json!("9")));
    assert_eq!(
        g.request(&info()).target,
        crate::http::Target::Domain(DomainType::File, "/api/group/asyncfile/msg".into())
    );
}

#[test]
fn contact_card_payload() {
    let c = SendContactCard {
        dest: Dest::user("5"),
        contact_uid: "42".into(),
        qr_code_url: "https://qr/42".into(),
        phone: None,
        client_id: 9,
        ttl: 0,
    };
    let p = c.params(&info());
    assert_eq!(
        p.to_json(),
        r#"{"toId":"5","imei":"imei-1","ttl":0,"msgType":6,"clientId":9,"msgInfo":"{\"contactUid\":\"42\",\"qrCodeUrl\":\"https://qr/42\"}"}"#
    );
    let g = SendContactCard {
        dest: Dest::group("9"),
        phone: Some("0901234567".into()),
        ..c
    };
    let p = g.params(&info());
    assert_eq!(
        keys(&p),
        [
            "grid",
            "visibility",
            "ttl",
            "msgType",
            "clientId",
            "msgInfo"
        ]
    );
    assert_eq!(
        p.get("msgInfo"),
        Some(&json!(
            r#"{"contactUid":"42","qrCodeUrl":"https://qr/42","phone":"0901234567"}"#
        ))
    );
    assert_eq!(
        g.request(&info()).target,
        crate::http::Target::Domain(DomainType::File, "/api/group/forward".into())
    );
    let q = GetQr {
        uids: vec!["42".into()],
    };
    assert_eq!(
        q.request(&info()).params.unwrap().to_json(),
        r#"{"fids":["42"]}"#
    );
    assert_eq!(
        GetQr::url_of(&json!({"42": "https://qr/42"}), "42").as_deref(),
        Some("https://qr/42")
    );
}

#[test]
fn bank_card_payload() {
    let b = SendBankCard {
        dest: Dest::group("9"),
        bin: "970436".into(),
        account_number: "0011001234567".into(),
        holder: normalize_holder("  Nguyễn   Văn Đức "),
        cli_msg_id: 100,
        ts: 101,
    };
    assert_eq!(b.holder, "NGUYEN VAN DUC");
    assert_eq!(
        b.params(&info()).to_json(),
        r#"{"binBank":970436,"numAccBank":"0011001234567","nameAccBank":"NGUYEN VAN DUC","cliMsgId":100,"tsMsg":101,"destUid":"9","destType":1}"#
    );
    let req = b.request(&info());
    assert_eq!(
        req.target,
        crate::http::Target::Domain(DomainType::ZinstantMsg, "/api/transfer/card".into())
    );
    assert_eq!(req.method, Method::Post);
    assert!(valid_bank_account("0011001234567", "NGUYEN VAN DUC"));
    assert!(!valid_bank_account("001-1", "NGUYEN VAN DUC"));
    assert!(!valid_bank_account("0011", "NGUY"));
    let banks = parse_bank_list(&json!({"banks": [
        {"bin": 970_436, "short_name": "Vietcombank", "name": "Ngoại thương", "logo": "https://l"},
        {"name": "no bin"}
    ]}));
    assert_eq!(
        banks,
        [BankEntry {
            bin: "970436".into(),
            short_name: "Vietcombank".into(),
            name: "Ngoại thương".into(),
            logo: Some("https://l".into()),
        }]
    );
    assert_eq!(bank_list_request().method, Method::Get);
}

#[test]
fn video_message_payload() {
    let v = SendVideo {
        dest: Dest::user("5"),
        video_url: "https://v/1".into(),
        thumb_url: "https://t/1".into(),
        duration_ms: 12_345,
        width: 640,
        height: 360,
        file_size: 9_000,
        title: String::new(),
        client_id: 9,
        ttl: 0,
    };
    assert_eq!(
        v.params(&info()).to_json(),
        r#"{"toId":"5","imei":"imei-1","ttl":0,"msgType":5,"clientId":9,"msgInfo":"{\"videoUrl\":\"https://v/1\",\"thumbUrl\":\"https://t/1\",\"duration\":12345,\"width\":640,\"height\":360,\"fileSize\":9000,\"title\":\"\"}"}"#
    );
    assert_eq!(
        v.request(&info()).target,
        crate::http::Target::Domain(DomainType::File, "/api/message/forward".into())
    );
    // PC defaults an unknown duration to 1.
    let g = SendVideo {
        dest: Dest::group("7"),
        duration_ms: 0,
        ..v
    };
    assert_eq!(
        keys(&g.params(&info())),
        [
            "grid",
            "visibility",
            "ttl",
            "msgType",
            "clientId",
            "msgInfo"
        ]
    );
    assert!(g.msg_info().contains(r#""duration":1,"#));
    assert_eq!(
        g.request(&info()).target,
        crate::http::Target::Domain(DomainType::File, "/api/group/forward".into())
    );
}

#[test]
fn video_uploads_use_the_video_endpoints() {
    let chunk = |kind, group| UploadChunk {
        kind,
        dest: if group {
            Dest::group("9")
        } else {
            Dest::user("5")
        },
        e2ee: false,
        file_name: "a.mp4".into(),
        client_id: 1,
        total_size: 4,
        total_chunk: 1,
        chunk_id: 1,
        data: b"abcd"[..].into(),
    };
    let path = |kind, group| match chunk(kind, group).request(&info()).target {
        crate::http::Target::Domain(DomainType::File, p) => p,
        t => panic!("{t:?}"),
    };
    assert_eq!(
        path(UploadKind::Video, false),
        "/api/message/video/file/upload"
    );
    assert_eq!(
        path(UploadKind::Video, true),
        "/api/group/video/file/upload"
    );
    assert_eq!(
        path(UploadKind::VideoThumb, false),
        "/api/message/video/thumb/upload"
    );
    assert_eq!(
        path(UploadKind::VideoThumb, true),
        "/api/group/video/thumb/upload"
    );
}
