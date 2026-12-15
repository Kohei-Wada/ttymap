//! `HttpClient` against a local server: status, redirect, gzip, form
//! POST, large bodies, timeouts and broken bodies, each mapped to the
//! `FetchError` callers expect.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ttymap_engine::shared::http::{FetchError, HttpClient};

struct Request {
    head: String,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim())
        })
    }
}

fn read_request(s: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).ok()? == 0 {
            return None;
        }
        buf.push(byte[0]);
    }
    let head = String::from_utf8(buf).ok()?;
    let mut req = Request {
        head,
        body: Vec::new(),
    };
    let len: usize = req
        .header("content-length")
        .map_or(0, |v| v.parse().unwrap());
    req.body.resize(len, 0);
    s.read_exact(&mut req.body).ok()?;
    Some(req)
}

/// Serve every connection with `handle` until the test ends; each
/// request is also sent back on the returned channel.
fn serve(
    handle: impl Fn(&Request, &mut TcpStream) + Send + 'static,
) -> (String, mpsc::Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            while let Some(req) = read_request(&mut s) {
                handle(&req, &mut s);
                if tx.send(req).is_err() {
                    return;
                }
            }
        }
    });
    (base, rx)
}

fn respond(s: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{headers}\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

fn client(timeout: Duration) -> HttpClient {
    HttpClient::with_timeout("test", timeout)
}

#[test]
fn non_2xx_is_http_error() {
    let (base, _rx) = serve(|req, s| {
        let status = if req.head.starts_with("GET /missing") {
            "404 Not Found"
        } else {
            "503 Service Unavailable"
        };
        respond(s, status, "", b"nope");
    });
    let http = client(Duration::from_secs(5));
    assert_eq!(
        http.get_bytes(&format!("{base}/missing")),
        Err(FetchError::Http(404))
    );
    assert_eq!(
        http.get_bytes(&format!("{base}/busy")),
        Err(FetchError::Http(503))
    );
    assert_eq!(
        http.get_json::<serde_json::Value>(&format!("{base}/missing")),
        Err(FetchError::Http(404))
    );
}

#[test]
fn follows_redirects_and_sends_user_agent() {
    let (base, rx) = serve(|req, s| {
        if req.head.starts_with("GET /old") {
            respond(s, "302 Found", "Location: /new\r\n", b"");
        } else {
            respond(s, "200 OK", "", b"{\"ok\":true}");
        }
    });
    let http = client(Duration::from_secs(5));
    let v: serde_json::Value = http.get_json(&format!("{base}/old")).unwrap();
    assert_eq!(v["ok"], true);
    let first = rx.recv().unwrap();
    assert!(first.header("user-agent").unwrap().starts_with("ttymap/"));
    assert!(rx.recv().unwrap().head.starts_with("GET /new "));
}

#[test]
fn gzip_body_arrives_decoded() {
    use flate2::{Compression, write::GzEncoder};
    let plain = b"hello tiles ".repeat(1000);
    let expected = plain.clone();
    let (base, _rx) = serve(move |req, s| {
        let gzip = req
            .header("accept-encoding")
            .is_some_and(|v| v.contains("gzip"));
        if gzip {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&plain).unwrap();
            respond(
                s,
                "200 OK",
                "Content-Encoding: gzip\r\n",
                &enc.finish().unwrap(),
            );
        } else {
            respond(s, "200 OK", "", &plain);
        }
    });
    let http = client(Duration::from_secs(5));
    assert_eq!(http.get_bytes(&format!("{base}/t")).unwrap(), expected);
}

#[test]
fn form_post_with_headers() {
    let (base, rx) = serve(|_, s| respond(s, "200 OK", "", b"token"));
    let http = client(Duration::from_secs(5));
    let body = http
        .request_bytes(
            "POST",
            &format!("{base}/token"),
            &[("Authorization".into(), "Basic abc".into())],
            &[
                ("grant_type".into(), "client_credentials".into()),
                ("scope".into(), "a b&c=d".into()),
            ],
        )
        .unwrap();
    assert_eq!(body, b"token");
    let req = rx.recv().unwrap();
    assert!(req.head.starts_with("POST /token "));
    assert_eq!(req.header("authorization"), Some("Basic abc"));
    assert_eq!(
        req.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        String::from_utf8(req.body).unwrap(),
        "grant_type=client_credentials&scope=a+b%26c%3Dd"
    );
}

#[test]
fn body_over_ten_megabytes_is_read_whole() {
    let big = vec![b'x'; 11 << 20];
    let (base, _rx) = serve(move |_, s| respond(s, "200 OK", "", &big));
    let http = client(Duration::from_secs(5));
    assert_eq!(
        http.get_bytes(&format!("{base}/big")).unwrap().len(),
        11 << 20
    );
}

#[test]
fn no_response_times_out_as_network_error() {
    let (base, _rx) = serve(|_, _| thread::sleep(Duration::from_secs(10)));
    let http = client(Duration::from_millis(500));
    let started = Instant::now();
    let err = http.get_bytes(&format!("{base}/slow")).unwrap_err();
    assert!(matches!(err, FetchError::Network(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn stalled_body_times_out_as_network_error() {
    let (base, _rx) = serve(|_, s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npartial");
        thread::sleep(Duration::from_secs(10));
    });
    let http = client(Duration::from_millis(500));
    let started = Instant::now();
    let err = http.get_bytes(&format!("{base}/stall")).unwrap_err();
    assert!(matches!(err, FetchError::Network(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn mid_body_disconnect() {
    let (base, _rx) = serve(|_, s| {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"a\":");
        let _ = s.shutdown(std::net::Shutdown::Both);
    });
    let http = client(Duration::from_secs(5));
    let err = http.get_bytes(&format!("{base}/cut")).unwrap_err();
    assert!(matches!(err, FetchError::Network(_)), "{err:?}");
    let err = http
        .get_json::<serde_json::Value>(&format!("{base}/cut"))
        .unwrap_err();
    assert!(matches!(err, FetchError::Parse(_)), "{err:?}");
}

fn target(req: &Request) -> &str {
    req.head.split(' ').nth(1).unwrap()
}

#[test]
fn url_is_percent_encoded_like_a_browser() {
    let (base, rx) = serve(|_, s| respond(s, "200 OK", "", b"ok"));
    let http = client(Duration::from_secs(5));
    for (path, sent) in [
        ("/w/東京", "/w/%E6%9D%B1%E4%BA%AC"),
        ("/s?q=a b", "/s?q=a%20b"),
        ("/s?q=a|b\"c<d>", "/s?q=a|b%22c%3Cd%3E"),
        ("/w/%E6%9D%B1%E4%BA%AC?q=%20", "/w/%E6%9D%B1%E4%BA%AC?q=%20"),
    ] {
        assert_eq!(http.get_bytes(&format!("{base}{path}")).unwrap(), b"ok");
        assert_eq!(target(&rx.recv().unwrap()), sent, "{path}");
    }
}

#[test]
fn redirect_location_is_encoded_too() {
    let (base, rx) = serve(|req, s| match target(req) {
        "/utf8" => respond(s, "302 Found", "Location: /w/東京\r\n", b""),
        "/space" => respond(s, "301 Moved", "Location: s?q=a b\r\n", b""),
        _ => respond(s, "200 OK", "", b"ok"),
    });
    let http = client(Duration::from_secs(5));
    for (path, sent) in [("/utf8", "/w/%E6%9D%B1%E4%BA%AC"), ("/space", "/s?q=a%20b")] {
        assert_eq!(http.get_bytes(&format!("{base}{path}")).unwrap(), b"ok");
        rx.recv().unwrap();
        assert_eq!(target(&rx.recv().unwrap()), sent, "{path}");
    }
}

#[test]
fn post_redirects_keep_or_drop_the_body_by_status() {
    let (base, rx) = serve(|req, s| match target(req) {
        "/307" => respond(s, "307 Temporary Redirect", "Location: /done\r\n", b""),
        "/303" => respond(s, "303 See Other", "Location: /done\r\n", b""),
        _ => respond(s, "200 OK", "", b"ok"),
    });
    let http = client(Duration::from_secs(5));
    let form = [("a".to_string(), "1".to_string())];
    for (path, method, body) in [("/307", "POST", "a=1"), ("/303", "GET", "")] {
        let got = http.request_bytes("POST", &format!("{base}{path}"), &[], &form);
        assert_eq!(got.unwrap(), b"ok", "{path}");
        rx.recv().unwrap();
        let next = rx.recv().unwrap();
        assert!(next.head.starts_with(&format!("{method} /done ")), "{path}");
        assert_eq!(
            String::from_utf8(next.body.clone()).unwrap(),
            body,
            "{path}"
        );
        assert_eq!(next.header("content-type").is_some(), !body.is_empty());
    }
}

#[test]
fn cross_host_redirect_drops_authorization_and_sends_referer() {
    let (other, other_rx) = serve(|_, s| respond(s, "200 OK", "", b"ok"));
    let (base, rx) = serve(move |req, s| match target(req) {
        "/same" => respond(s, "302 Found", "Location: /next\r\n", b""),
        "/cross" => respond(s, "302 Found", &format!("Location: {other}/next\r\n"), b""),
        _ => respond(s, "200 OK", "", b"ok"),
    });
    let http = client(Duration::from_secs(5));
    let auth = [("Authorization".to_string(), "Bearer t".to_string())];
    for (path, kept) in [("/same", true), ("/cross", false)] {
        let url = format!("{base}{path}");
        assert_eq!(http.request_bytes("GET", &url, &auth, &[]).unwrap(), b"ok");
        rx.recv().unwrap();
        let next = if kept { rx.recv() } else { other_rx.recv() }.unwrap();
        assert_eq!(next.header("authorization").is_some(), kept, "{path}");
        assert_eq!(next.header("referer"), Some(url.as_str()), "{path}");
    }
}

#[test]
fn eleventh_redirect_is_an_error() {
    let (base, _rx) = serve(|req, s| {
        let n: u32 = target(req)[1..].parse().unwrap();
        respond(s, "302 Found", &format!("Location: /{}\r\n", n + 1), b"");
    });
    let http = client(Duration::from_secs(5));
    let err = http.get_bytes(&format!("{base}/0")).unwrap_err();
    assert!(matches!(err, FetchError::Network(_)), "{err:?}");
}
