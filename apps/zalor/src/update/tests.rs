//! Against a fake release server on this computer.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Instant;

use super::*;

/// Answers every request with `status` and `body`, and hands each request's text to the
/// receiver.
fn server(status: &'static str, body: String) -> (String, mpsc::Receiver<String>) {
    zalo_client::install_crypto_provider();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/releases", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&request).into_owned());
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, rx)
}

fn releases(tags: &[(&str, bool, bool)]) -> String {
    let list: Vec<_> = tags
        .iter()
        .map(|(tag, prerelease, draft)| {
            serde_json::json!({
                "tag_name": tag,
                "prerelease": prerelease,
                "draft": draft,
                "html_url": format!("{RELEASES_PAGE}/tag/{tag}"),
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

fn newer_than(current: &str, tags: &[(&str, bool, bool)]) -> Option<String> {
    let list: Vec<Release> = serde_json::from_str(&releases(tags)).unwrap();
    newer(&list, &Version::parse(current).unwrap()).map(|(v, _)| v.to_string())
}

#[test]
fn versions_are_compared_as_versions() {
    let tags = [
        ("v0.9.0", false, false),
        ("v0.10.0", false, false),
        ("v0.11.0-rc.1", true, false),
        ("v2.0.0", false, true),
        ("nightly", false, false),
    ];
    assert_eq!(newer_than("0.9.0", &tags).as_deref(), Some("0.10.0"));
    assert_eq!(newer_than("0.10.0", &tags), None, "no pre-release or draft");
    assert_eq!(
        newer_than("0.10.0-rc.1", &tags).as_deref(),
        Some("0.11.0-rc.1"),
        "someone on a pre-release is told of them"
    );
    assert_eq!(
        newer_than(
            "0.1.1-nightly.20261224.1",
            &[("v0.1.1-nightly.20261225.1", true, false)]
        )
        .as_deref(),
        Some("0.1.1-nightly.20261225.1")
    );
    assert_eq!(newer_than("1.0.0", &tags), None);
}

#[test]
fn only_the_projects_release_pages_are_offered() {
    // Whatever address the answer holds, the page is built from the tag.
    for url in [
        "https://evil.example/zalor.exe",
        "https://github.com/tnowad/zalor/releases/%2e%2e/%2e%2e/%2e%2e/other/repo",
        "javascript:alert(1)",
    ] {
        let body = serde_json::json!([{ "tag_name": "v9.0.0", "html_url": url }]).to_string();
        let list: Vec<Release> = serde_json::from_str(&body).unwrap();
        let (_, offered) = newer(&list, &Version::new(1, 0, 0)).unwrap();
        assert_eq!(offered, format!("{RELEASES_PAGE}/tag/v9.0.0"), "{url}");
    }
}

#[test]
fn a_tag_that_is_not_a_short_version_is_passed_over() {
    let long = format!("v9.0.0-{}", "a".repeat(MAX_TAG));
    for tag in [
        long.as_str(),
        "v9.0.0/../../x",
        "v9.0.0-%2e",
        "v9.0.0 \u{202e}x",
    ] {
        assert_eq!(
            newer_than("1.0.0-rc.1", &[(tag, false, false)]),
            None,
            "{tag}"
        );
    }
}

#[test]
fn nightlies_stand_before_their_release() {
    let now = "0.1.1-nightly.20261224.2";
    let one = |tag: &str| newer_than(now, &[(tag, true, false)]);
    assert_eq!(one("v0.1.1-nightly.20261224.1"), None);
    assert_eq!(one("v0.1.1-nightly.20261224"), None);
    assert!(one("v0.1.1-nightly.20261224.10").is_some());
    assert_eq!(
        newer_than(now, &[("v0.1.1", false, false)]).as_deref(),
        Some("0.1.1")
    );
    assert_eq!(newer_than("0.1.1", &[("v0.1.1+again", false, false)]), None);
}

#[test]
fn a_final_release_asks_for_the_latest_final_one() {
    // The list would hold only nightlies once there are thirty of them.
    let one = serde_json::json!({ "tag_name": "v1.1.0" }).to_string();
    let (url, requests) = server("200 OK", one);
    assert!(
        matches!(check(&url, "1.0.0"), UpdateStatus::Newer { version, .. } if version == "1.1.0")
    );
    assert!(
        requests
            .recv()
            .unwrap()
            .starts_with("GET /releases/latest HTTP/1.1")
    );
    let (url, _requests) = server("404 Not Found", "{}".to_owned());
    assert_eq!(
        check(&url, "1.0.0"),
        UpdateStatus::UpToDate,
        "no final release yet"
    );
    assert_eq!(check(&url, "1.0.0-rc.1"), UpdateStatus::Failed);
}

#[test]
fn the_request_carries_nothing_about_the_user() {
    let (url, requests) = server("200 OK", releases(&[("v9.0.0", false, false)]));
    assert_eq!(
        check(&url, "1.0.0-rc.1"),
        UpdateStatus::Newer {
            version: "9.0.0".into(),
            url: format!("{RELEASES_PAGE}/tag/v9.0.0"),
        }
    );
    let request = requests.recv().unwrap().to_ascii_lowercase();
    assert!(
        request.starts_with("get /releases?per_page=30 http/1.1\r\n"),
        "{request}"
    );
    let mut headers: Vec<&str> = request
        .lines()
        .skip(1)
        .filter_map(|l| Some(l.split_once(':')?.0))
        .collect();
    headers.sort_unstable();
    assert_eq!(headers, ["accept", "host", "user-agent"], "{request}");
    assert!(request.contains("user-agent: zalor\r\n"), "{request}");
    assert!(!request.contains("1.0.0"), "not even the version");
}

#[test]
fn a_bad_answer_is_a_failure_not_an_update() {
    for (status, body) in [
        ("403 Forbidden", releases(&[("v9.0.0", false, false)])),
        ("200 OK", "<html>".to_owned()),
        ("302 Found", String::new()),
    ] {
        let (url, _requests) = server(status, body);
        assert_eq!(check(&url, "1.0.0-rc.1"), UpdateStatus::Failed, "{status}");
    }
    let (url, _requests) = server("200 OK", "[]".to_owned());
    assert_eq!(check(&url, "1.0.0-rc.1"), UpdateStatus::UpToDate);
}

#[test]
fn nothing_is_asked_until_wanted_and_news_is_told_once() {
    let (url, requests) = server("200 OK", releases(&[("v9.0.0", false, false)]));
    let (found_tx, found) = mpsc::channel();
    let ms = Duration::from_millis;
    let updates = Updates::spawn_with(
        &url,
        "1.0.0-rc.1",
        Waker::new(),
        move |v| {
            let _ = found_tx.send(v);
        },
        (ms(20), ms(20)),
    )
    .unwrap();
    assert!(requests.recv_timeout(ms(200)).is_err(), "off by default");
    assert_eq!(updates.status(), UpdateStatus::Idle);

    updates.check();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !matches!(updates.status(), UpdateStatus::Newer { .. }) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(ms(5));
    }
    assert!(found.try_recv().is_err(), "the page already shows it");

    updates.set_auto(true);
    assert_eq!(
        found.recv_timeout(Duration::from_secs(60)).unwrap(),
        "9.0.0"
    );
    // Later rounds ask again but do not tell again.
    for _ in 0..3 {
        requests.recv_timeout(Duration::from_secs(60)).unwrap();
    }
    assert!(found.try_recv().is_err());
}
