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
    if !t.behind_proxy {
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
        // Not a Zalo host: the jar's cookie stays here, on the redirect too.
        assert!(!head.contains("cookie:"), "{head}");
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

/// No `content-length` to refuse early: the body must be cut off while it arrives.
fn chunked(status: &str, chunks: usize) -> String {
    format!(
        "HTTP/1.1 {status}\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n{}0\r\n\r\n",
        "a\r\n0123456789\r\n".repeat(chunks)
    )
}

#[tokio::test]
async fn a_chunked_body_past_the_limit_is_refused() {
    let (url, _requests) = serve(vec![chunked("200 OK", 100); 3]);
    let t = local();
    let err = t
        .get_bytes_progress(url.clone(), TIMEOUT, 100, &|_, _| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");

    let dir = std::env::temp_dir().join(format!("zalor-chunked-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("file");
    let err = t
        .download(url.clone(), TIMEOUT, &dest, 100, &|_, _| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
    assert!(!dest.exists(), "the partial file stayed");
    std::fs::remove_dir(&dir).unwrap();

    // The limit of the API answers and unbounded downloads, on a small scale.
    let resp = t.downloads.get(url).send().await.unwrap();
    assert!(read_limited(resp, 100).await.is_err());
}

/// An error page cannot be used to fill the memory either; its status still arrives.
#[tokio::test]
async fn an_endless_error_page_is_cut_off() {
    let (url, _requests) = serve(vec![chunked("404 Not Found", 100)]);
    let (status, body) = local()
        .get_bytes_progress(url, TIMEOUT, 100, &|_, _| {})
        .await
        .unwrap();
    assert_eq!((status, body.len()), (404, 100));
}

#[test]
fn a_redirect_from_https_to_plain_http_is_refused() {
    let url = |s: &str| Url::parse(s).unwrap();
    let secure = url("https://a.test/");
    assert!(check_redirect(&secure, &url("http://a.test/")).is_err());
    assert!(check_redirect(&secure, &url("https://b.test/")).is_ok());
    assert!(check_redirect(&url("http://a.test/"), &url("http://b.test/")).is_ok());
    assert!(check_redirect(&url("http://a.test/"), &secure).is_ok());
}

#[test]
fn only_zalo_hosts_may_add_cookies() {
    use reqwest::cookie::CookieStore;
    let jar = CookieJar::new();
    let header = HeaderValue::from_static("a=1; Path=/");
    let set = |url: &str| {
        jar.set_cookies(&mut std::iter::once(&header), &Url::parse(url).unwrap());
        let stored = jar.snapshot().len();
        jar.clear();
        stored
    };
    for url in [
        "https://id.zalo.me/",
        "https://wpa.zaloapp.com/",
        "https://zaloapp.com/",
        "https://zalo-api.zadn.vn/",
    ] {
        assert_eq!(set(url), 1, "{url}");
    }
    for url in [
        "https://shop.com.vn/",
        "https://evilzalo.me/",
        "https://zalo.me.example/",
        "https://127.0.0.1/",
    ] {
        assert_eq!(set(url), 0, "{url}");
    }
}

/// A message can name any address: whatever the jar holds, and through redirects between
/// hosts, no cookie or account header reaches them.
#[tokio::test]
async fn an_address_a_message_names_gets_no_cookie() {
    let (url, requests) = serve(vec![redirect("http://zalo.me.example.com:1/b")]);
    let port = url.port().unwrap();
    let (other, others) = serve(vec![ok("y")]);
    let jar = CookieJar::new();
    jar.set_session_cookie("SECRET");
    // As a login might leave one: not marked `Secure`.
    jar.store_set_cookie(
        &Url::parse("https://chat.zalo.me/").unwrap(),
        "plain=SECRET2; Domain=zalo.me; Path=/",
    );
    let mut t = ReqwestTransport::build("test", &[], jar, true).unwrap();
    let here = |port| std::net::SocketAddr::from(([127, 0, 0, 1], port));
    t.downloads = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("chat.zalo.me", here(port))
        .resolve("zalo.me.example.com", here(other.port().unwrap()))
        .no_proxy()
        .build()
        .unwrap();
    let get = |u: String| t.get_bytes(Url::parse(&u).unwrap(), TIMEOUT);
    // A Zalo name over plain http, answering with a redirect (to a port nothing listens on).
    let _ = get(format!("http://chat.zalo.me:{port}/a")).await;
    get(format!(
        "http://zalo.me.example.com:{}/c",
        other.port().unwrap()
    ))
    .await
    .unwrap();
    for head in [requests.recv().unwrap(), others.recv().unwrap()] {
        let head = head.to_ascii_lowercase();
        assert!(!head.contains("secret"), "{head}");
        for name in ["cookie:", "authorization:", "referer:", "origin:"] {
            assert!(!head.contains(name), "{head}");
        }
    }
}

/// What is fetched without the user asking is marked: a Zalo host cannot send it elsewhere.
#[tokio::test]
async fn a_marked_download_never_leaves_zalo() {
    let (other, others) = serve(vec![ok("y")]);
    let elsewhere = other.port().unwrap();
    let away = format!("http://zalo.me.example.com:{elsewhere}/b");
    let (first, asked) = serve(vec![redirect(&away)]);
    let port = first.port().unwrap();
    let here = |port| std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut t = ReqwestTransport::build("test", &[], CookieJar::new(), true).unwrap();
    t.downloads = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("chat.zalo.me", here(port))
        .resolve("zalo.me.example.com", here(elsewhere))
        .no_proxy()
        .build()
        .unwrap();
    let get = |u: String| t.get_bytes(Url::parse(&u).unwrap(), TIMEOUT);
    let marked = get(format!("http://chat.zalo.me:{port}/a#{ZALO_ONLY}")).await;
    assert!(marked.is_err(), "{marked:?}");
    assert!(asked.recv().is_ok());
    assert!(others.try_recv().is_err(), "the other host was asked");
    // Not marked, as after the user pressed: the redirect is followed.
    let (again, _) = serve(vec![redirect(&away)]);
    t.downloads = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve("chat.zalo.me", here(again.port().unwrap()))
        .resolve("zalo.me.example.com", here(elsewhere))
        .no_proxy()
        .build()
        .unwrap();
    let url = format!("http://chat.zalo.me:{}/a", again.port().unwrap());
    let (status, body) = t
        .get_bytes(Url::parse(&url).unwrap(), TIMEOUT)
        .await
        .unwrap();
    assert_eq!((status, body.as_slice()), (200, &b"y"[..]));
    assert!(others.recv().is_ok());
}

#[test]
fn download_cookies_go_to_zalo_over_https_only() {
    let jar = CookieJar::new();
    jar.set_session_cookie("sek");
    let cookie = |u: &str| download_cookie(&jar, &Url::parse(u).unwrap());
    assert!(cookie("https://chat.zalo.me/x").is_some());
    assert!(cookie("https://wpa.zaloapp.com/x").is_some());
    for other in [
        "http://chat.zalo.me/x",
        "https://zalo.me.example.com/x",
        "https://notzalo.me/x",
        "https://chat.zalo.me@example.com/x",
        "https://example.com/?u=https://chat.zalo.me",
    ] {
        assert_eq!(cookie(other), None, "{other}");
    }
    // A cookie of another site in the jar is not sent either.
    jar.store_set_cookie(&Url::parse("https://example.com/").unwrap(), "a=b");
    assert_eq!(cookie("https://example.com/"), None);
}

#[test]
fn a_download_nobody_asked_for_stays_with_zalo() {
    let ok = |u: &str| stays_with_zalo(&Url::parse(u).unwrap());
    assert!(ok("https://f.zdn.vn/a"));
    assert!(ok("https://video-stal-1.dlmd.me/a"));
    assert!(ok("https://file-stal-3.dlfl.vn./a"));
    for other in [
        "https://evildlfl.vn/a",
        "https://dlmd.me.example.com/a",
        "https://example.com/?u=https://f.zdn.vn",
    ] {
        assert!(!ok(other), "{other}");
    }
}
