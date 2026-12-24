//! Against a fake server on the loopback address; nothing leaves the machine.

use std::io::{Read, Write};
use std::net::TcpListener;

use url::Url;

use super::*;

/// Answers each connection with the next of `responses` and returns the request heads.
fn serve(responses: Vec<String>) -> (Url, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for response in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let _ = tx.send(String::from_utf8_lossy(&head).into_owned());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (url, rx)
}

fn ok(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

const TIMEOUT: Duration = Duration::from_secs(5);

/// A picture or file URL comes from a chat partner or the server: it must not reach services
/// of this machine or its network.
#[tokio::test]
async fn downloads_refuse_local_addresses() {
    let (url, requests) = serve(vec![ok("secret"); 3]);
    let t = ReqwestTransport::new("test", &[], CookieJar::new()).unwrap();
    assert!(t.get_bytes(url.clone(), TIMEOUT).await.is_err());
    assert!(
        t.get_bytes_progress(url.clone(), TIMEOUT, 100, &|_, _| {})
            .await
            .is_err()
    );
    let dest = std::env::temp_dir().join("zalor-refused-download");
    assert!(
        t.download(url, TIMEOUT, &dest, 100, &|_, _| {})
            .await
            .is_err()
    );
    assert!(requests.try_recv().is_err(), "a request was sent");
}

/// A transport allowed to talk to the fake server, without the environment's proxy.
fn local() -> ReqwestTransport {
    ReqwestTransport::build("test", &[], CookieJar::new(), true).unwrap()
}

/// The address is judged where the connection is made, so a name that answers differently
/// there than it did before still cannot reach this machine.
#[tokio::test]
async fn the_download_client_checks_the_address_it_connects_to() {
    let (mut url, requests) = serve(vec![ok("secret")]);
    url.set_host(Some("localhost")).unwrap();
    let t = ReqwestTransport::new("test", &[], CookieJar::new()).unwrap();
    // Past `guard::check`, straight to the client. Behind a proxy the proxy would connect.
    if !t.proxied {
        assert!(t.downloads.get(url).send().await.is_err());
        assert!(requests.try_recv().is_err(), "a request was sent");
    }
}

fn redirect(to: &str) -> String {
    format!(
        "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    )
}

#[tokio::test]
async fn a_download_follows_redirects_it_may_follow() {
    let (url, requests) = serve(vec![redirect("/next"), ok("body")]);
    let t = local();
    let jar = t.cookie_jar();
    jar.store_set_cookie(&url, "a=1; Path=/");
    assert_eq!(
        t.get_bytes(url, TIMEOUT).await.unwrap(),
        (200, b"body".to_vec())
    );
    for path in ["GET / ", "GET /next "] {
        let head = requests.recv().unwrap();
        assert!(head.starts_with(path), "{head}");
        assert!(head.contains("cookie: a=1"), "{head}");
    }
}

#[tokio::test]
async fn a_redirect_to_a_local_network_or_another_scheme_is_refused() {
    for target in [
        "http://10.0.0.1/",
        "ftp://example.com/",
        "file:///etc/passwd",
    ] {
        let (url, _requests) = serve(vec![redirect(target)]);
        let err = local().get_bytes(url, TIMEOUT).await.unwrap_err();
        assert!(err.to_string().contains("refused"), "{target}: {err}");
    }
}

/// A download host is often one a chat partner chose; it must not add cookies to the jar.
#[tokio::test]
async fn a_download_cannot_set_cookies() {
    let (url, _requests) = serve(vec![
        "HTTP/1.1 200 OK\r\nset-cookie: a=1\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            .to_owned(),
    ]);
    let t = local();
    t.get_bytes(url, TIMEOUT).await.unwrap();
    assert!(t.cookie_jar().snapshot().is_empty());
}

/// File links work for whoever holds them: errors end up in logs and must not repeat them.
#[tokio::test]
async fn a_download_error_names_the_host_only() {
    // Nothing listens on port 1.
    let url = Url::parse("http://127.0.0.1:1/secret-token/file.jpg?sig=1").unwrap();
    let err = local().get_bytes(url, TIMEOUT).await.unwrap_err();
    assert!(!err.to_string().contains("secret-token"), "{err}");
    assert!(!err.to_string().contains("sig=1"), "{err}");
}

#[tokio::test]
async fn a_body_past_the_limit_is_refused() {
    let huge = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\nx",
        1u64 << 40
    );
    let (url, _requests) = serve(vec![huge.clone(), huge]);
    let t = local();
    let req = HttpRequest {
        method: Method::Get,
        url: url.clone(),
        headers: Vec::new(),
        form: None,
        multipart: None,
        timeout: Some(TIMEOUT),
    };
    for err in [
        t.send(req).await.unwrap_err(),
        t.get_bytes(url, TIMEOUT).await.unwrap_err(),
    ] {
        assert!(err.to_string().contains("too large"), "{err}");
    }
}
