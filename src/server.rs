//! Ephemeral, private loopback HTTP transport. No browser JS bridge.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const MAX_REQUEST: usize = 24_576;
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'";
const GETS: &[&str] = &[
    "state",
    "state-lite",
    "stats",
    "detect",
    "gallery",
    "auth-status",
    "runner-list",
    "recovery-list",
];
const POSTS: &[&str] = &[
    "config",
    "setup-cancel",
    "backup",
    "restore",
    "import",
    "quit",
    "pick-folder",
    "pick-archive",
    "pick-export",
    "export-config",
    "photo-config",
    "push",
    "pull",
    "resolve",
    "auth-config",
    "auth-default",
    "auth-start",
    "auth-code",
    "auth-disconnect",
    "pick-oauth-config",
    "runner-preflight",
    "runner-transfer",
    "runner-backup",
    "runner-convert",
    "runner-publish",
    "recovery-preflight",
    "recovery-restore",
];

pub type ApiResult = Result<Value, ApiError>;
#[derive(Debug)]
pub struct ApiError {
    pub code: u16,
    pub message: String,
}
impl ApiError {
    pub fn bad(msg: impl Into<String>) -> Self {
        Self {
            code: 400,
            message: msg.into(),
        }
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            code: 409,
            message: msg.into(),
        }
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self {
            code: 503,
            message: msg.into(),
        }
    }
}
pub trait Backend: Send + Sync + 'static {
    fn get(&self, route: &str) -> ApiResult;
    fn post(&self, route: &str, body: Value) -> ApiResult;
}
/// Parse bounded JSON while rejecting duplicate map keys at every level.
pub fn strict_json(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    struct Strict(Value);
    impl<'de> Deserialize<'de> for Strict {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = Strict;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("JSON without duplicate keys")
                }
                fn visit_bool<E: de::Error>(self, b: bool) -> Result<Strict, E> {
                    Ok(Strict(json!(b)))
                }
                fn visit_i64<E: de::Error>(self, n: i64) -> Result<Strict, E> {
                    Ok(Strict(json!(n)))
                }
                fn visit_u64<E: de::Error>(self, n: u64) -> Result<Strict, E> {
                    Ok(Strict(json!(n)))
                }
                fn visit_f64<E: de::Error>(self, n: f64) -> Result<Strict, E> {
                    serde_json::Number::from_f64(n)
                        .map(|v| Strict(Value::Number(v)))
                        .ok_or_else(|| E::custom("Non-finite number"))
                }
                fn visit_str<E: de::Error>(self, s: &str) -> Result<Strict, E> {
                    Ok(Strict(json!(s)))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Strict, E> {
                    Ok(Strict(Value::Null))
                }
                fn visit_none<E: de::Error>(self) -> Result<Strict, E> {
                    Ok(Strict(Value::Null))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut out = vec![];
                    while let Some(Strict(v)) = a.next_element()? {
                        out.push(v)
                    }
                    Ok(Strict(Value::Array(out)))
                }
                fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Strict, A::Error> {
                    let mut out = serde_json::Map::new();
                    while let Some((key, Strict(v))) = a.next_entry::<String, Strict>()? {
                        if out.insert(key, v).is_some() {
                            return Err(de::Error::custom("Duplicate JSON key"));
                        }
                    }
                    Ok(Strict(Value::Object(out)))
                }
            }
            d.deserialize_any(V)
        }
    }
    let Strict(value) = serde_json::from_slice(bytes)?;
    Ok(value)
}
pub struct Session {
    pub origin: String,
    pub authority: String,
    pub url: String,
    token: String,
    pub stop: Arc<AtomicBool>,
    last_touch: std::sync::Mutex<Instant>,
    active: AtomicUsize,
}
impl Session {
    fn new(port: u16, stop: Arc<AtomicBool>) -> Self {
        let authority = format!("127.0.0.1:{port}");
        let origin = format!("http://{authority}");
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let url = format!("{origin}/#token={token}");
        Self {
            origin,
            authority,
            url,
            token,
            stop,
            last_touch: std::sync::Mutex::new(Instant::now()),
            active: AtomicUsize::new(0),
        }
    }
    pub fn idle(&self, duration: Duration) -> bool {
        self.active.load(Ordering::Acquire) == 0
            && self
                .last_touch
                .lock()
                .map(|t| t.elapsed() >= duration)
                .unwrap_or(false)
    }
    fn activity(&self) -> Activity<'_> {
        self.active.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut t) = self.last_touch.lock() {
            *t = Instant::now();
        }
        Activity(self)
    }
}
struct Activity<'a>(&'a Session);
impl Drop for Activity<'_> {
    fn drop(&mut self) {
        if let Ok(mut t) = self.0.last_touch.lock() {
            *t = Instant::now();
        }
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct LocalServer {
    server: Arc<Server>,
    pub session: Arc<Session>,
    workers: Vec<thread::JoinHandle<()>>,
}
impl LocalServer {
    pub fn start(backend: Arc<dyn Backend>, stop: Arc<AtomicBool>) -> Result<Self, String> {
        let server = Arc::new(
            Server::http(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
                .map_err(|_| "Could not open private loopback server.")?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .ok_or("Loopback address unavailable.")?
            .port();
        let session = Arc::new(Session::new(port, stop));
        let mut workers = vec![];
        for _ in 0..4 {
            let (s, c, b) = (server.clone(), session.clone(), backend.clone());
            workers.push(thread::spawn(move || {
                while !c.stop.load(Ordering::Acquire) {
                    match s.recv_timeout(Duration::from_secs(1)) {
                        Ok(Some(req)) => handle(req, &c, b.as_ref()),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            }));
        }
        Ok(Self {
            server,
            session,
            workers,
        })
    }
}
impl Drop for LocalServer {
    fn drop(&mut self) {
        self.session.stop.store(true, Ordering::Release);
        for _ in 0..self.workers.len() {
            self.server.unblock();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.workers.iter().any(|w| !w.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        for w in self.workers.drain(..) {
            if w.is_finished() {
                let _ = w.join();
            }
        }
    }
}
fn header_values<'a>(req: &'a Request, name: &'static str) -> Vec<&'a str> {
    req.headers()
        .iter()
        .filter(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
        .collect()
}
fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("constant valid header")
}
fn respond(req: Request, status: u16, data: Vec<u8>, mime: &str) {
    let mut res = Response::from_data(data).with_status_code(StatusCode(status));
    for (name, value) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
        ("Cross-Origin-Resource-Policy", "same-origin"),
        ("Cross-Origin-Opener-Policy", "same-origin"),
        ("Content-Security-Policy", CSP),
        ("Connection", "close"),
    ] {
        res.add_header(header(name, value));
    }
    let _ = req.respond(res);
}
fn error(req: Request, status: u16, msg: &str) {
    respond(
        req,
        status,
        serde_json::to_vec(&json!({"error":msg})).unwrap_or_default(),
        "application/json; charset=utf-8",
    )
}
fn static_asset(path: &str) -> Option<(&'static [u8], &'static str)> {
    Some(match path {
        "/" | "/index.html" => (
            include_bytes!("../web/index.html"),
            "text/html; charset=utf-8",
        ),
        "/app.js" => (
            include_bytes!("../web/app.js"),
            "text/javascript; charset=utf-8",
        ),
        "/style.css" => (
            include_bytes!("../web/style.css"),
            "text/css; charset=utf-8",
        ),
        "/coast.svg" => (include_bytes!("../web/coast.svg"), "image/svg+xml"),
        "/club-scene.webp" => (include_bytes!("../web/club-scene.webp"), "image/webp"),
        "/club-duo.webp" => (include_bytes!("../web/club-duo.webp"), "image/webp"),
        "/club-activities.webp" => (include_bytes!("../web/club-activities.webp"), "image/webp"),
        "/support-qr.png" => (include_bytes!("../web/support-qr.png"), "image/png"),
        _ => return None,
    })
}
fn auth(req: &Request, s: &Session, post: bool) -> Result<(), ApiError> {
    let origins = header_values(req, "Origin");
    if (post || !origins.is_empty()) && origins != [s.origin.as_str()] {
        return Err(ApiError {
            code: 403,
            message: "This operation must come from the app tab.".into(),
        });
    }
    let site = header_values(req, "Sec-Fetch-Site");
    if !site.is_empty() && site != ["same-origin"] && site != ["none"] {
        return Err(ApiError {
            code: 403,
            message: "Cross-site requests are not allowed.".into(),
        });
    }
    let expected = format!("Bearer {}", s.token);
    let auth = header_values(req, "Authorization");
    if auth.len() != 1 || !bool::from(auth[0].as_bytes().ct_eq(expected.as_bytes())) {
        return Err(ApiError {
            code: 401,
            message: "Open the session link from Save Vault.".into(),
        });
    }
    Ok(())
}
fn handle(mut req: Request, s: &Session, backend: &dyn Backend) {
    if header_values(&req, "Host") != [s.authority.as_str()] {
        return error(
            req,
            403,
            "This app is available on its private local address only.",
        );
    }
    let path = req.url().to_owned();
    let method = req.method().clone();
    if method == Method::Get || method == Method::Head {
        if let Some((bytes, mime)) = static_asset(&path) {
            return respond(req, 200, bytes.to_vec(), mime);
        }
    }
    let Some(route) = path.strip_prefix("/api/") else {
        return error(req, 404, "Resource not found.");
    };
    let post = method == Method::Post;
    if !(post && POSTS.contains(&route)
        || method == Method::Get && (GETS.contains(&route) || route.starts_with("photo/")))
    {
        return error(req, 404, "Operation not found.");
    }
    if let Err(e) = auth(&req, s, post) {
        return error(req, e.code, &e.message);
    }
    if s.stop.load(Ordering::Acquire) {
        return error(req, 409, "Save Vault is closing.");
    }
    let _activity = s.activity();
    let result = if post {
        let types = header_values(&req, "Content-Type");
        if types.len() != 1
            || !types[0]
                .split(';')
                .next()
                .is_some_and(|x| x.trim().eq_ignore_ascii_case("application/json"))
        {
            return error(req, 415, "Send JSON for this operation.");
        }
        let lengths = header_values(&req, "Content-Length");
        if lengths.len() != 1
            || !header_values(&req, "Transfer-Encoding").is_empty()
            || lengths[0].len() > 6
            || lengths[0].is_empty()
            || !lengths[0].bytes().all(|b| b.is_ascii_digit())
        {
            return error(req, 400, "Invalid request length.");
        }
        let len = lengths[0].parse::<usize>().unwrap_or(usize::MAX);
        if len == 0 || len > MAX_REQUEST {
            return error(req, 413, "Request too large.");
        }
        if req.body_length() != Some(len) {
            return error(req, 400, "Invalid request length.");
        }
        let mut data = vec![0u8; len];
        if req.as_reader().read_exact(&mut data).is_err() {
            return error(req, 400, "Incomplete request.");
        }
        let body = match strict_json(&data) {
            Ok(v) if v.is_object() => v,
            _ => return error(req, 400, "Send a JSON object."),
        };
        backend.post(route, body)
    } else {
        backend.get(route)
    };
    match result {
        Ok(v) => {
            match serde_json::to_vec(&v) {
                Ok(data) => respond(req, 200, data, "application/json; charset=utf-8"),
                Err(_) => return error(req, 500, "The operation could not be completed."),
            }
            if post && route == "quit" {
                s.stop.store(true, Ordering::Release);
            }
        }
        Err(e) => error(req, e.code, &e.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    struct TestBackend {
        stats: AtomicUsize,
        posts: AtomicUsize,
    }
    impl Backend for TestBackend {
        fn get(&self, route: &str) -> ApiResult {
            if route == "stats" {
                self.stats.fetch_add(1, Ordering::Relaxed);
            }
            Ok(json!({"route":route}))
        }
        fn post(&self, _route: &str, _body: Value) -> ApiResult {
            self.posts.fetch_add(1, Ordering::Relaxed);
            Ok(json!({"ok":true}))
        }
    }
    #[test]
    fn duplicate_values_fail_closed() {
        assert!(strict_json(br#"{"a":{"x":1,"x":2}}"#).is_err());
        assert_eq!(
            strict_json(br#"{"x":[null,false,2,"a"]}"#).unwrap(),
            json!({"x":[null,false,2,"a"]})
        );
    }
    #[test]
    fn actual_loopback_auth_csp_and_mutation() {
        let backend = Arc::new(TestBackend {
            stats: AtomicUsize::new(0),
            posts: AtomicUsize::new(0),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let srv = LocalServer::start(backend.clone(), stop.clone()).unwrap();
        let base = &srv.session.origin;
        let token = &srv.session.token;
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let root = client.get(base).send().unwrap();
        assert_eq!(root.status().as_u16(), 200);
        assert_eq!(root.headers()["content-security-policy"], CSP);
        assert_eq!(root.headers()["cache-control"], "no-store");
        assert_eq!(
            client
                .get(format!("{base}/api/state"))
                .send()
                .unwrap()
                .status()
                .as_u16(),
            401
        );
        assert_eq!(
            client
                .get(format!("{base}/api/state"))
                .header("Host", "evil.invalid")
                .bearer_auth(token)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            403
        );
        assert_eq!(
            client
                .get(format!("{base}/api/state"))
                .bearer_auth(token)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
        assert_eq!(backend.stats.load(Ordering::Relaxed), 0);
        assert_eq!(
            client
                .get(format!("{base}/api/stats"))
                .bearer_auth(token)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
        assert_eq!(backend.stats.load(Ordering::Relaxed), 1);
        let post = |origin: &str, payload: &str| {
            client
                .post(format!("{base}/api/config"))
                .bearer_auth(token)
                .header("Origin", origin)
                .header("Content-Type", "application/json")
                .body(payload.to_owned())
                .send()
                .unwrap()
        };
        assert_eq!(post("https://evil.invalid", "{}").status().as_u16(), 403);
        assert_eq!(post(base, r#"{"x":1,"x":2}"#).status().as_u16(), 400);
        assert_eq!(backend.posts.load(Ordering::Relaxed), 0);
        assert_eq!(post(base, "{}").status().as_u16(), 200);
        assert_eq!(backend.posts.load(Ordering::Relaxed), 1);
        assert_eq!(
            client
                .post(format!("{base}/api/quit"))
                .bearer_auth(token)
                .header("Origin", base)
                .header("Content-Type", "application/json")
                .body("{}")
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
        for _ in 0..10 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(stop.load(Ordering::Acquire));
    }
}
