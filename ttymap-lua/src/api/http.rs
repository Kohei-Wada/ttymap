//! `ttymap.http` — HTTP fetch surface for Lua plugins.
//!
//! Two methods:
//!
//! - `:fetch(url [, opts])` — background request, returns a `LuaJob`
//!   userdata the plugin polls with `:try_take()`. Body is decoded as
//!   UTF-8; a network error, non-2xx status or non-UTF-8 body is
//!   reported once through `try_take`'s second return value. `opts`
//!   (a table) unlocks auth'd / non-GET
//!   requests without endpoint-specific Rust:
//!   - `method` — `"POST"` (default `"GET"`)
//!   - `headers` — `{ ["Authorization"] = "Bearer …" }`
//!   - `form` — `{ k = v }` sent as `x-www-form-urlencoded` (OAuth2
//!     client-credentials token exchange, …)
//!   - `json = true` — `try_take` returns the body decoded as JSON
//!     (same value rules as `ttymap.json.parse`) instead of the text.
//!     The text is parsed on the worker thread, and the tables are
//!     built a slice of each `try_take` call at a time, so a large
//!     feed never stalls one frame. Malformed JSON or a `null`
//!     document is reported as `"json: …"` through `err`.
//! - `:fetch_cached(url, ttl_secs)` — read-through disk cache. On
//!   fresh-enough hit (`age < ttl_secs`) emits the cached body
//!   without touching the network. On miss, real fetch + write-
//!   through. On HTTP error, falls back to the stale on-disk copy
//!   if one exists — critical for upstreams (e.g. CelesTrak's
//!   `gp.php`) that 403 a same-IP repeat fetch within their own
//!   refresh window — and says so: `try_take` then returns a third
//!   value, `{ stale = true, age = seconds, err = "…" }`. With
//!   `{ cache_only = true }` it answers from a fresh copy or fails with
//!   `"not cached"`, never asking the network.
//! - `:url_encode(s)` — percent-encode a query string per RFC 3986.
//!
//! `LuaJob` is the matching one-shot fetch handle. It stays alive
//! in the Lua state until the plugin drops its reference (or until
//! the setup-state Lua VM itself is dropped at program exit).
//! Lua-side: `local body, err = job:try_take()` polls — `nil, nil`
//! while in flight, `body, nil` on success, `nil, err` on failure
//! (`err` is a short string such as `"http 429"` or
//! `"network: …"`). Each outcome is delivered once; later polls
//! return `nil, nil`. `job:cancel()` requests early disposal — the
//! worker drops its result, and any already-buffered outcome becomes
//! unreachable from `try_take`.

use super::ns::Methods;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mlua::UserData;

use ttymap_engine::shared::http::{FetchError, HttpClient};

use super::json::LuaDecoder;

pub struct HostHttp {
    pub http: HttpClient,
    /// Resolved cache root passed in from `ttymap-config::AppDirs`
    /// (#362). The `lua-http/` subdir is appended at write time.
    /// `None` disables on-disk caching for `fetch_cached`.
    pub cache_root: Option<std::path::PathBuf>,
}

/// Answers kept in place of the network, for `ttymap test`. Once
/// [`answer_from_saved`] is called, no request in this process leaves
/// it: a URL that no answer matches fails and is listed.
#[derive(Default)]
pub struct Saved {
    answers: Mutex<Vec<(String, Answer)>>,
    unanswered: Mutex<Vec<String>>,
}

/// A body, or why there is none.
pub type Answer = Result<Vec<u8>, FetchError>;

static SAVED: OnceLock<Saved> = OnceLock::new();

pub(crate) fn saved() -> Option<&'static Saved> {
    SAVED.get()
}

/// Answer every request of this process from the saved answers.
pub fn answer_from_saved() -> &'static Saved {
    SAVED.get_or_init(Saved::default)
}

impl Saved {
    /// Answer requests whose URL contains `part` with `answer`; the
    /// first such answer saved wins.
    pub fn add(&self, part: String, answer: Answer) {
        self.answers.lock().expect("saved").push((part, answer));
    }

    /// The URLs asked for since the last call that no answer matched.
    pub fn take_unanswered(&self) -> Vec<String> {
        std::mem::take(&mut *self.unanswered.lock().expect("saved"))
    }

    /// Forget every answer and every unanswered URL.
    pub fn clear(&self) {
        self.answers.lock().expect("saved").clear();
        self.unanswered.lock().expect("saved").clear();
    }

    fn answer(&self, url: &str) -> Answer {
        let answers = self.answers.lock().expect("saved");
        match answers.iter().find(|(part, _)| url.contains(part.as_str())) {
            Some((_, answer)) => answer.clone(),
            None => {
                self.unanswered.lock().expect("saved").push(url.to_string());
                Err(FetchError::Network(format!("no saved answer for {url}")))
            }
        }
    }
}

/// A Lua-specified request: method + extra headers + optional form
/// body. `Default` is a plain GET, so the bare `fetch(url)` and the
/// cached path build one without parsing any options.
#[derive(Default)]
struct RequestSpec {
    method: String,
    headers: Vec<(String, String)>,
    form: Vec<(String, String)>,
    json: bool,
    cache_only: bool,
}

#[derive(Debug, PartialEq)]
enum Body {
    Text(String),
    Json(serde_json::Value),
}

fn decode(json: bool, body: String) -> Result<Body, String> {
    if !json {
        return Ok(Body::Text(body));
    }
    match serde_json::from_str(&body) {
        Ok(serde_json::Value::Null) => Err("json: document is null".to_string()),
        Ok(value) => Ok(Body::Json(value)),
        Err(e) => Err(format!("json: {e}")),
    }
}

/// How long one `try_take` call may spend building a decoded body's
/// Lua tables before it returns and lets the frame finish.
const DECODE_SLICE: Duration = Duration::from_millis(2);

/// Flatten a `{ name = value }` Lua table into ordered pairs. Missing
/// table → empty; non-string entries are skipped silently.
fn table_to_pairs(t: Option<mlua::Table>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(t) = t {
        for entry in t.pairs::<String, String>().flatten() {
            out.push(entry);
        }
    }
    out
}

fn parse_request_spec(opts: Option<mlua::Table>) -> mlua::Result<RequestSpec> {
    let Some(opts) = opts else {
        return Ok(RequestSpec::default());
    };
    super::args::check_keys(
        &opts,
        "ttymap.http.fetch",
        &["method", "headers", "form", "json"],
    )?;
    let method = opts
        .get::<Option<String>>("method")?
        .unwrap_or_else(|| "GET".to_string());
    // `request_bytes` is GET-or-POST only; reject anything else at the
    // Lua boundary so a typo (`"DELTE"`) errors instead of silently
    // falling through to a GET.
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("POST") {
        return Err(mlua::Error::external(format!(
            "ttymap.http.fetch: unsupported method {method:?} (expected \"GET\" or \"POST\")"
        )));
    }
    Ok(RequestSpec {
        method,
        headers: table_to_pairs(opts.get::<Option<mlua::Table>>("headers")?),
        form: table_to_pairs(opts.get::<Option<mlua::Table>>("form")?),
        json: opts.get::<Option<bool>>("json")?.unwrap_or(false),
        cache_only: false,
    })
}

impl HostHttp {
    pub(crate) fn add_methods(methods: &mut Methods<'_, Self>) {
        methods.add_method(
            "fetch",
            |_, this, (url, opts): (String, Option<mlua::Table>)| {
                let spec = parse_request_spec(opts)?;
                Ok(LuaJob::spawn(
                    &this.http,
                    url,
                    spec,
                    None,
                    this.cache_root.clone(),
                ))
            },
        );
        methods.add_method(
            "fetch_cached",
            |_, this, (url, ttl_secs, opts): (String, u64, Option<mlua::Table>)| {
                let cache_only = match opts {
                    Some(opts) => {
                        super::args::check_keys(
                            &opts,
                            "ttymap.http.fetch_cached",
                            &["cache_only"],
                        )?;
                        opts.get::<Option<bool>>("cache_only")?.unwrap_or(false)
                    }
                    None => false,
                };
                Ok(LuaJob::spawn(
                    &this.http,
                    url,
                    RequestSpec {
                        cache_only,
                        ..RequestSpec::default()
                    },
                    Some(ttl_secs),
                    this.cache_root.clone(),
                ))
            },
        );
        methods.add_method("url_encode", |_, _this, s: String| {
            Ok(ttymap_engine::shared::http::url::urlencoded(&s))
        });
    }
}

/// One-shot fetch handle. Stays alive in the Lua state until the
/// plugin drops its reference (or until the setup-state Lua VM
/// itself is dropped at program exit).
///
/// `cancelled` is a flag the spawning thread checks before every
/// send and `try_take` honours after the fact. Calling `cancel()` makes the
/// job poll-empty from then on regardless of whether the worker
/// finished — the in-flight HTTP request itself isn't aborted (the
/// underlying GET runs to completion, just into the void),
/// so the only cost of a cancelled fetch is the worker thread
/// finishing its current iteration silently.
pub struct LuaJob {
    rx: mpsc::Receiver<(Result<Body, String>, Option<Stale>)>,
    cancelled: Arc<AtomicBool>,
    decoding: Option<(LuaDecoder, Option<Stale>)>,
}

/// A cached copy `fetch_cached` served because the request failed.
#[derive(Clone, Debug, PartialEq)]
struct Stale {
    /// Seconds since the copy was written.
    age: f64,
    /// Why the request failed.
    err: String,
}

impl Stale {
    fn to_lua(&self, lua: &mlua::Lua) -> mlua::Result<mlua::Value> {
        let t = lua.create_table()?;
        t.set("stale", true)?;
        t.set("age", self.age)?;
        t.set("err", self.err.as_str())?;
        Ok(mlua::Value::Table(t))
    }
}

/// The cached copy at `p` and its age in seconds.
fn stale_copy(p: &std::path::Path) -> Option<(String, f64)> {
    let body = std::fs::read_to_string(p).ok()?;
    let age = std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    Some((body, age))
}

impl LuaJob {
    /// Background HTTP GET. With `cache_ttl == None` it's a plain
    /// fetch; with `Some(ttl_secs)` it's read-through against a
    /// disk cache (write-through on success, stale-fallback on HTTP
    /// error when a copy exists). Cache miss / stale rolls into the
    /// network path automatically. Every path ends in exactly one
    /// send unless cancelled.
    fn spawn(
        http: &HttpClient,
        url: String,
        spec: RequestSpec,
        cache_ttl: Option<u64>,
        cache_root: Option<std::path::PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancelled_for_worker = cancelled.clone();
        let http = http.clone();
        let path = cache_ttl.and_then(|_| http_cache_path(cache_root.as_deref(), &url));
        let saved = SAVED.get();
        let work = move || {
            let json = spec.json;
            let send = |outcome: Result<String, String>, stale: Option<Stale>| {
                if !cancelled_for_worker.load(Ordering::Relaxed) {
                    let _ = tx.send((outcome.and_then(|body| decode(json, body)), stale));
                }
            };
            // Fresh cache hit → return immediately, skip the network.
            if let (Some(ttl), Some(p)) = (cache_ttl, path.as_ref())
                && let Ok(meta) = std::fs::metadata(p)
                && let Ok(modified) = meta.modified()
                && let Ok(age) = SystemTime::now().duration_since(modified)
                && age.as_secs() < ttl
                && let Ok(body) = std::fs::read_to_string(p)
            {
                send(Ok(body), None);
                return;
            }
            if spec.cache_only {
                send(Err("not cached".to_string()), None);
                return;
            }

            // Cache miss / stale → real fetch.
            let method = if spec.method.is_empty() {
                "GET"
            } else {
                &spec.method
            };
            log::debug!("lua-host: http:fetch {method} {url}");
            let fetched = match saved {
                Some(saved) => saved.answer(&url),
                None => http.request_bytes(&spec.method, &url, &spec.headers, &spec.form),
            };
            match fetched {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(body) => {
                        if let Some(p) = path.as_ref() {
                            if let Some(parent) = p.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let _ = std::fs::write(p, &body);
                        }
                        send(Ok(body), None);
                    }
                    Err(e) => {
                        log::warn!("lua-host: http:fetch {}: not utf-8: {}", url, e);
                        send(Err(format!("parse: not utf-8: {e}")), None);
                    }
                },
                Err(e) => {
                    log::warn!("lua-host: http:fetch {}: {}", url, e);
                    match path.as_ref().and_then(|p| stale_copy(p)) {
                        Some((body, age)) => {
                            log::info!("lua-host: http:fetch {}: using stale cache", url);
                            let err = e.to_string();
                            send(Ok(body), Some(Stale { age, err }));
                        }
                        None => send(Err(e.to_string()), None),
                    }
                }
            }
        };
        // Saved answers come at once, so a test's frames see them in order.
        if saved.is_some() {
            work();
        } else {
            thread::spawn(work);
        }
        Self {
            rx,
            cancelled,
            decoding: None,
        }
    }
}

impl UserData for LuaJob {
    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method_mut("try_take", |lua, this, _: mlua::Variadic<mlua::Value>| {
            // Cancelled jobs report nothing even if the worker
            // raced and managed to send before the cancel landed —
            // `cancel()` should look the same to the caller
            // regardless of timing.
            let nil = mlua::Value::Nil;
            if this.cancelled.load(Ordering::Relaxed) {
                return Ok((nil.clone(), None, nil));
            }
            if this.decoding.is_none() {
                match this.rx.try_recv() {
                    Ok((Ok(Body::Text(body)), stale)) => {
                        let stale = stale.map_or(Ok(nil), |s| s.to_lua(lua))?;
                        return Ok((mlua::Value::String(lua.create_string(body)?), None, stale));
                    }
                    Ok((Ok(Body::Json(value)), stale)) => {
                        this.decoding = Some((LuaDecoder::new(value), stale))
                    }
                    Ok((Err(err), _)) => return Ok((nil.clone(), Some(err), nil)),
                    Err(_) => return Ok((nil.clone(), None, nil)),
                }
            }
            let (decoder, stale) = this.decoding.as_mut().expect("set above");
            let Some(done) = decoder.step(lua, Instant::now() + DECODE_SLICE)? else {
                return Ok((nil.clone(), None, nil));
            };
            let stale = stale.as_ref().map_or(Ok(nil), |s| s.to_lua(lua))?;
            this.decoding = None;
            Ok((done, None, stale))
        });
        // Idempotent — calling cancel twice (or after the worker
        // has already produced a body) is a harmless no-op.
        methods.add_method_mut("cancel", |_, this, _: ()| {
            this.cancelled.store(true, Ordering::Relaxed);
            this.decoding = None;
            Ok(())
        });
    }
}

/// Where we stash an HTTP response for `fetch_cached`. FNV-1a 64-bit
/// keeps the cache key deterministic across runs (Rust's default
/// hasher is not), and small enough to fit on every filesystem.
/// `cache_root` comes from `ttymap-config::AppDirs.cache` (#362);
/// `None` means the caller couldn't resolve a per-user cache dir
/// and treats every read as a permanent miss + no write.
fn http_cache_path(cache_root: Option<&std::path::Path>, url: &str) -> Option<std::path::PathBuf> {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in url.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let key = format!("{:016x}", hash);
    let dir = cache_root?.join("lua-http");
    Some(dir.join(format!("{}.txt", key)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::ObjectLike;

    type Outcome = (Result<Body, String>, Option<Stale>);

    fn make_job() -> (mpsc::Sender<Outcome>, LuaJob) {
        let (tx, rx) = mpsc::channel();
        let job = LuaJob {
            rx,
            cancelled: Arc::new(AtomicBool::new(false)),
            decoding: None,
        };
        (tx, job)
    }

    #[test]
    fn parse_request_spec_reads_method_headers_form() {
        let lua = mlua::Lua::new();
        let opts: mlua::Table = lua
            .load(
                r#"return {
                    method  = "POST",
                    headers = { Authorization = "Bearer tok" },
                    form    = { grant_type = "client_credentials" },
                }"#,
            )
            .eval()
            .expect("eval opts");
        let spec = parse_request_spec(Some(opts)).expect("parse");
        assert_eq!(spec.method, "POST");
        assert_eq!(
            spec.headers,
            vec![("Authorization".to_string(), "Bearer tok".to_string())]
        );
        assert_eq!(
            spec.form,
            vec![("grant_type".to_string(), "client_credentials".to_string())]
        );
    }

    #[test]
    fn parse_request_spec_none_is_plain_get() {
        let spec = parse_request_spec(None).expect("parse");
        assert_eq!(spec.method, "");
        assert!(spec.headers.is_empty());
        assert!(spec.form.is_empty());
    }

    #[test]
    fn parse_request_spec_rejects_unknown_method() {
        let lua = mlua::Lua::new();
        let opts: mlua::Table = lua
            .load(r#"return { method = "DELETE" }"#)
            .eval()
            .expect("eval opts");
        assert!(parse_request_spec(Some(opts)).is_err());
    }

    #[test]
    fn job_try_take_returns_nil_before_send() {
        // Build a job by hand (skip the HTTP path) so we can
        // assert try_take's non-blocking behaviour.
        let (tx, job) = make_job();
        let lua = mlua::Lua::new();
        let ud = lua.create_userdata(job).expect("create_userdata");
        let result: Option<String> = lua
            .load("return select(1, ...):try_take()")
            .call(ud.clone())
            .expect("call");
        assert!(result.is_none(), "try_take should be nil before send");

        // Send a value and the next try_take returns it.
        tx.send((Ok(Body::Text("hi".to_string())), None)).unwrap();
        let result: Option<String> = lua
            .load("return select(1, ...):try_take()")
            .call(ud)
            .expect("call");
        assert_eq!(result.as_deref(), Some("hi"));
    }

    #[test]
    fn job_try_take_reports_error_once_then_nil() {
        let (tx, job) = make_job();
        let lua = mlua::Lua::new();
        let ud = lua.create_userdata(job).expect("create_userdata");
        tx.send((Err("http 429".to_string()), None)).unwrap();
        drop(tx);
        let (body, err): (Option<String>, Option<String>) = lua
            .load("return select(1, ...):try_take()")
            .call(ud.clone())
            .expect("call");
        assert!(body.is_none());
        assert_eq!(err.as_deref(), Some("http 429"));

        let (body, err): (Option<String>, Option<String>) = lua
            .load("return select(1, ...):try_take()")
            .call(ud)
            .expect("call");
        assert!(body.is_none() && err.is_none());
    }

    #[test]
    fn fetch_cached_cache_only_never_asks_the_network() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("bind")
            .port();
        let url = format!("http://127.0.0.1:{port}/");
        let cache = std::env::temp_dir().join(format!("ttymap-http-cache-only-{port}"));
        let _ = std::fs::remove_dir_all(&cache);
        let http = HttpClient::new("test");
        let spec = || RequestSpec {
            cache_only: true,
            ..RequestSpec::default()
        };
        let take = |job: LuaJob| {
            job.rx
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("worker must report an outcome")
                .0
        };
        let miss = LuaJob::spawn(&http, url.clone(), spec(), Some(60), Some(cache.clone()));
        assert_eq!(take(miss), Err("not cached".to_string()));

        let path = http_cache_path(Some(&cache), &url).expect("path");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "tle").unwrap();
        let hit = LuaJob::spawn(&http, url, spec(), Some(60), Some(cache.clone()));
        let hit = take(hit);
        let _ = std::fs::remove_dir_all(&cache);
        assert_eq!(hit, Ok(Body::Text("tle".to_string())));
    }

    #[test]
    fn fetch_against_closed_port_reports_network_error() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("bind")
            .port();
        let http = HttpClient::new("test");
        let job = LuaJob::spawn(
            &http,
            format!("http://127.0.0.1:{port}/"),
            RequestSpec::default(),
            None,
            None,
        );
        let outcome = job
            .rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("worker must report an outcome");
        let err = outcome.0.expect_err("closed port must fail");
        assert!(err.starts_with("network:"), "{err}");
    }

    #[test]
    fn fetch_cached_says_when_it_serves_a_stale_copy() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("bind")
            .port();
        let url = format!("http://127.0.0.1:{port}/");
        let cache = std::env::temp_dir().join(format!("ttymap-http-stale-{port}"));
        let _ = std::fs::remove_dir_all(&cache);
        let path = http_cache_path(Some(&cache), &url).expect("path");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "old").unwrap();
        let job = LuaJob::spawn(
            &HttpClient::new("test"),
            url,
            RequestSpec::default(),
            Some(0),
            Some(cache.clone()),
        );
        let lua = mlua::Lua::new();
        let ud = lua.create_userdata(job).expect("create_userdata");
        let started = Instant::now();
        let (body, err, stale): (Option<String>, Option<String>, Option<mlua::Table>) = loop {
            let out: (Option<String>, Option<String>, Option<mlua::Table>) =
                ud.call_method("try_take", ()).expect("try_take");
            if out.0.is_some() || out.1.is_some() {
                break out;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no outcome");
            thread::sleep(Duration::from_millis(1));
        };
        let _ = std::fs::remove_dir_all(&cache);
        assert_eq!(body.as_deref(), Some("old"));
        assert_eq!(err, None);
        let stale = stale.expect("stale");
        assert!(stale.get::<bool>("stale").unwrap());
        assert!(stale.get::<f64>("age").unwrap() >= 0.0);
        assert!(stale.get::<String>("err").unwrap().starts_with("network:"));
    }

    #[test]
    fn fetch_cached_http_error_without_stale_copy_reports_status() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let cache = std::env::temp_dir().join(format!("ttymap-http-test-{port}"));
        let _ = std::fs::remove_dir_all(&cache);
        let http = HttpClient::new("test");
        let job = LuaJob::spawn(
            &http,
            format!("http://127.0.0.1:{port}/"),
            RequestSpec::default(),
            Some(60),
            Some(cache.clone()),
        );
        let outcome = job
            .rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("worker must report an outcome");
        let _ = std::fs::remove_dir_all(&cache);
        assert_eq!(outcome, (Err("http 429".to_string()), None));
    }

    #[test]
    fn cancel_makes_subsequent_try_take_return_nil_even_with_buffered_body() {
        // Race scenario: worker already enqueued a body before the
        // caller cancelled. `cancel()` must still look like a clean
        // disposal — the buffered body becomes unreachable from
        // `try_take`, regardless of timing.
        let (tx, job) = make_job();
        let lua = mlua::Lua::new();
        let ud = lua.create_userdata(job).expect("create_userdata");

        // Worker sends, then caller cancels — a tight race
        // collapsed onto a single thread for determinism.
        tx.send((Ok(Body::Text("late".to_string())), None)).unwrap();
        lua.load("select(1, ...):cancel()")
            .call::<()>(ud.clone())
            .expect("cancel");

        let result: Option<String> = lua
            .load("return select(1, ...):try_take()")
            .call(ud.clone())
            .expect("call");
        assert!(
            result.is_none(),
            "cancelled job must report no body even if buffered"
        );

        // Calling cancel twice is harmless.
        lua.load("select(1, ...):cancel()")
            .call::<()>(ud)
            .expect("second cancel");
    }

    /// Serve one `200` response with `body` on a local port.
    fn serve_once(body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/")
    }

    /// `ttymap.http.fetch(url, { json = true })` polled until it
    /// reports.
    fn fetch_json(lua: &mlua::Lua, url: &str) -> (mlua::Value, Option<String>) {
        let http = HttpClient::new("test");
        lua.globals()
            .set(
                "http",
                crate::api::ns::Namespace::build(
                    lua,
                    "http",
                    HostHttp {
                        http,
                        cache_root: None,
                    },
                    HostHttp::add_methods,
                )
                .unwrap(),
            )
            .unwrap();
        let job: mlua::AnyUserData = lua
            .load("return http.fetch(..., { json = true })")
            .call(url)
            .expect("fetch");
        let started = Instant::now();
        loop {
            let (value, err): (mlua::Value, Option<String>) =
                job.call_method("try_take", ()).expect("try_take");
            if !value.is_nil() || err.is_some() {
                return (value, err);
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no outcome");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn fetch_json_hands_lua_a_decoded_table() {
        let lua = mlua::Lua::new();
        let url = serve_once(br#"{"time":7,"states":[["a",null,1.5,true]],"name":"x"}"#.to_vec());
        let (value, err) = fetch_json(&lua, &url);
        assert_eq!(err, None);
        lua.globals().set("v", value).unwrap();
        let ok: bool = lua
            .load(
                r#"return v.time == 7 and v.name == "x" and #v.states == 1
                    and v.states[1][1] == "a" and v.states[1][2] == nil
                    and v.states[1][3] == 1.5 and v.states[1][4] == true"#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn fetch_json_reports_malformed_json_as_an_error() {
        let lua = mlua::Lua::new();
        let url = serve_once(br#"{"states":[1,2"#.to_vec());
        let (value, err) = fetch_json(&lua, &url);
        assert!(value.is_nil());
        assert!(
            err.as_deref().unwrap_or("").starts_with("json: "),
            "{err:?}"
        );
    }

    #[test]
    fn fetch_json_reports_a_null_document_as_an_error() {
        let lua = mlua::Lua::new();
        let (value, err) = fetch_json(&lua, &serve_once(b"null".to_vec()));
        assert!(value.is_nil());
        assert_eq!(err.as_deref(), Some("json: document is null"));
    }

    #[test]
    fn fetch_json_returns_a_scalar_document() {
        let lua = mlua::Lua::new();
        let (value, err) = fetch_json(&lua, &serve_once(b"42".to_vec()));
        assert_eq!(err, None);
        assert_eq!(value.as_integer(), Some(42));
    }

    #[test]
    fn fetch_json_decodes_a_large_body_completely() {
        let rows: Vec<String> = (0..20_000)
            .map(|i| format!(r#"["{i:06x}",{i},{}.5,null,false]"#, i % 90))
            .collect();
        let body = format!(r#"{{"states":[{}]}}"#, rows.join(","));
        let lua = mlua::Lua::new();
        let (value, err) = fetch_json(&lua, &serve_once(body.into_bytes()));
        assert_eq!(err, None);
        lua.globals().set("v", value).unwrap();
        let ok: bool = lua
            .load(
                r#"local s = v.states
                for i = 1, #s do
                    local r = s[i]
                    if r[1] ~= string.format("%06x", i - 1) or r[2] ~= i - 1
                        or r[3] ~= (i - 1) % 90 + 0.5 or r[4] ~= nil or r[5] ~= false then
                        return false
                    end
                end
                return #s == 20000"#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn decoder_stops_at_its_deadline_and_resumes_where_it_left_off() {
        let lua = mlua::Lua::new();
        let doc: serde_json::Value = serde_json::from_str(&format!(
            "[{}]",
            (0..5_000)
                .map(|i| format!(r#"{{"i":{i}}}"#))
                .collect::<Vec<_>>()
                .join(",")
        ))
        .unwrap();
        let mut decoder = LuaDecoder::new(doc);
        let mut slices = 0;
        let value = loop {
            slices += 1;
            if let Some(v) = decoder.step(&lua, Instant::now()).unwrap() {
                break v;
            }
        };
        assert!(
            slices > 10,
            "a passed deadline must stop each slice early: {slices}"
        );
        lua.globals().set("v", value).unwrap();
        let ok: bool = lua
            .load(
                "for i = 1, 5000 do if v[i].i ~= i - 1 then return false end end return #v == 5000",
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn cancel_while_decoding_drops_the_rest() {
        let (tx, job) = make_job();
        let lua = mlua::Lua::new();
        let ud = lua.create_userdata(job).expect("create_userdata");
        let big: serde_json::Value =
            serde_json::from_str(&format!("[{}]", vec!["[1,2,3]"; 200_000].join(","))).unwrap();
        tx.send((Ok(Body::Json(big)), None)).unwrap();
        let (first, _): (mlua::Value, Option<String>) =
            ud.call_method("try_take", ()).expect("try_take");
        assert!(first.is_nil(), "200k rows must not finish in one slice");
        ud.call_method::<()>("cancel", ()).expect("cancel");
        let (after, err): (mlua::Value, Option<String>) =
            ud.call_method("try_take", ()).expect("try_take");
        assert!(after.is_nil() && err.is_none());
    }
}
