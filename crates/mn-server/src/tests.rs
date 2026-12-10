use super::*;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

struct T {
    _dir: tempfile::TempDir,
    app: Arc<App>,
}

async fn server() -> T {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data: dir.path().join("data"),
        web: dir.path().join("web"),
        public_url: "http://localhost:8080".into(),
        oidc_issuer: None,
        oidc_client_id: None,
        oidc_client_secret: None,
        oidc_default_role: Role::Guest,
    };
    std::fs::create_dir_all(&cfg.web).unwrap();
    std::fs::write(cfg.web.join("index.html"), "<!doctype html><title>t</title>").unwrap();
    let app = build_app(cfg).await.unwrap();
    T { _dir: dir, app }
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn cookie(&self) -> String {
        let c = self.headers.get("set-cookie").unwrap().to_str().unwrap();
        c.split(';').next().unwrap().to_string()
    }
}

async fn call(t: &T, method: &str, uri: &str, cookie: Option<&str>, extra: &[(&str, &str)], body: Option<Value>) -> Resp {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        b = b.header("cookie", c).header("x-mn-csrf", "1");
    }
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    let req = match body {
        Some(v) => b.header("content-type", "application/json").body(Body::from(v.to_string())).unwrap(),
        None => b.body(Body::empty()).unwrap(),
    };
    let r = router(t.app.clone()).oneshot(req).await.unwrap();
    let status = r.status();
    let headers = r.headers().clone();
    let body = r.into_body().collect().await.unwrap().to_bytes().to_vec();
    Resp { status, headers, body }
}

/// Set up the first admin and return their cookie.
async fn admin(t: &T) -> String {
    let code = t.app.setup_code.lock().unwrap().clone().unwrap();
    let r = call(t, "POST", "/api/setup", None, &[], Some(json!({ "code": code, "name": "ada", "password": "correct horse" }))).await;
    assert_eq!(r.status, 200, "{:?}", r.json());
    r.cookie()
}

async fn user(t: &T, adm: &str, name: &str, role: &str) -> String {
    let r = call(t, "POST", "/api/users", Some(adm), &[], Some(json!({ "name": name, "role": role, "password": "password-123" }))).await;
    assert_eq!(r.status, 200, "{:?}", r.json());
    let r = call(t, "POST", "/api/login", None, &[], Some(json!({ "name": name, "password": "password-123" }))).await;
    assert_eq!(r.status, 200);
    r.cookie()
}

#[tokio::test]
async fn setup_needs_the_logged_code_and_happens_once() {
    let t = server().await;
    let h = call(&t, "GET", "/api/health", None, &[], None).await;
    assert_eq!(h.json()["setup_needed"], true);
    assert_eq!(h.headers.get("cross-origin-embedder-policy").unwrap(), "require-corp");
    let bad = call(&t, "POST", "/api/setup", None, &[], Some(json!({ "code": "WRONG-CODE", "name": "x", "password": "password-1" }))).await;
    assert_eq!(bad.status, 403);
    let c = admin(&t).await;
    let again = call(&t, "POST", "/api/setup", None, &[], Some(json!({ "code": "x", "name": "y", "password": "password-1" }))).await;
    assert_eq!(again.status, 409);
    let me = call(&t, "GET", "/api/me", Some(&c), &[], None).await;
    assert_eq!(me.json()["role"], "admin");
}

#[tokio::test]
async fn login_failures_lock_out_and_csrf_header_required() {
    let t = server().await;
    let c = admin(&t).await;
    for _ in 0..5 {
        let r = call(&t, "POST", "/api/login", None, &[], Some(json!({ "name": "ada", "password": "nope-nope" }))).await;
        assert_eq!(r.status, 401);
    }
    let r = call(&t, "POST", "/api/login", None, &[], Some(json!({ "name": "ada", "password": "correct horse" }))).await;
    assert_eq!(r.status, 429, "locked out even with the right password");
    // Cookie request without the CSRF header is refused.
    let req = Request::builder().method("POST").uri("/api/projects").header("cookie", &c).header("content-type", "application/json").body(Body::from(r#"{"id":"p"}"#)).unwrap();
    let r = router(t.app.clone()).oneshot(req).await.unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn roles_gate_writes_and_admin_tasks() {
    let t = server().await;
    let adm = admin(&t).await;
    let maker = user(&t, &adm, "mo", "maker").await;
    let guest = user(&t, &adm, "gus", "guest").await;
    assert_eq!(call(&t, "POST", "/api/projects", Some(&guest), &[], Some(json!({ "id": "bench" }))).await.status, 403);
    assert_eq!(call(&t, "POST", "/api/projects", Some(&maker), &[], Some(json!({ "id": "bench" }))).await.status, 200);
    assert_eq!(call(&t, "GET", "/api/users", Some(&maker), &[], None).await.status, 403);
    for c in [&maker, &guest] {
        let r = call(&t, "POST", "/api/invoke/open_project", Some(c), &[], Some(json!({ "path": "bench" }))).await;
        assert_eq!(r.status, 200, "{:?}", r.json());
    }
    let w = json!({ "path": "notes/a.md", "text": "hello\n", "encoding": "utf-8", "lineEnding": "lf" });
    assert_eq!(call(&t, "POST", "/api/invoke/write_file", Some(&guest), &[], Some(w.clone())).await.status, 403);
    let r = call(&t, "POST", "/api/invoke/write_file", Some(&maker), &[], Some(w)).await;
    assert_eq!(r.status, 200, "{:?}", r.json());
    // The guest can read it, and the write became a sync revision.
    let r = call(&t, "POST", "/api/invoke/read_file", Some(&guest), &[], Some(json!({ "path": "notes/a.md", "encoding": null }))).await;
    assert_eq!(r.json()["text"], "hello\n");
    let m = call(&t, "GET", "/api/sync/bench/manifest", Some(&guest), &[], None).await.json();
    assert_eq!(m["files"]["notes/a.md"]["rev"], 1);
    assert_eq!(t.app.store("bench").unwrap().lock().unwrap().history()[0].device, "web:mo");
    // Escapes are refused.
    let r = call(&t, "POST", "/api/invoke/read_file", Some(&guest), &[], Some(json!({ "path": "../../users.json", "encoding": null }))).await;
    assert_eq!(r.status, 400);
    // Desktop-only commands say so.
    let r = call(&t, "POST", "/api/invoke/arduino_compile", Some(&maker), &[], Some(json!({}))).await;
    assert_eq!(r.status, 501);
    assert!(r.json()["error"].as_str().unwrap().contains("browser version"));
    // Can't demote the last admin.
    assert_eq!(call(&t, "POST", "/api/users/ada/role", Some(&adm), &[], Some(json!({ "role": "guest" }))).await.status, 400);
}

#[tokio::test]
async fn sync_endpoints_are_conditional() {
    let t = server().await;
    let adm = admin(&t).await;
    call(&t, "POST", "/api/projects", Some(&adm), &[], Some(json!({ "id": "p" }))).await;
    let tok = call(&t, "POST", "/api/tokens", Some(&adm), &[], Some(json!({ "device": "laptop" }))).await.json();
    let bearer = format!("Bearer {}", tok["token"].as_str().unwrap());
    let h1 = mn_sync::hash_bytes(b"one");
    let put = |hash: String, im: &'static str, data: &'static [u8]| {
        let b = bearer.clone();
        let app = t.app.clone();
        async move {
            let req = Request::builder().method("PUT").uri(format!("/api/sync/p/file?path=a%20b.txt&hash={hash}")).header("authorization", b).header("if-match", im).body(Body::from(data)).unwrap();
            let r = router(app).oneshot(req).await.unwrap();
            let s = r.status();
            (s, serde_json::from_slice::<Value>(&r.into_body().collect().await.unwrap().to_bytes()).unwrap())
        }
    };
    let (s, v) = put(h1.clone(), "*", b"one").await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = put(h1.clone(), "*", b"one").await;
    assert_eq!(s, 409);
    assert_eq!(v["current"], h1);
    let r = call(&t, "GET", "/api/sync/p/file?path=a%20b.txt", None, &[("authorization", &bearer)], None).await;
    assert_eq!(r.body, b"one");
    assert_eq!(t.app.store("p").unwrap().lock().unwrap().history()[0].device, "laptop");
    // Revoked tokens stop working.
    call(&t, "DELETE", &format!("/api/tokens/{}", tok["id"].as_str().unwrap()), Some(&adm), &[], None).await;
    let r = call(&t, "GET", "/api/sync/p/manifest", None, &[("authorization", &bearer)], None).await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn static_files_and_spa_fallback() {
    let t = server().await;
    let r = call(&t, "GET", "/some/client/route", None, &[], None).await;
    assert_eq!(r.status, 200);
    assert!(r.headers.get("content-security-policy").is_some());
    assert_eq!(call(&t, "GET", "/missing.js", None, &[], None).await.status, 404);
    assert_eq!(call(&t, "GET", "/../etc/passwd", None, &[], None).await.status, 400);
    assert_eq!(call(&t, "GET", "/api/nope", None, &[], None).await.status, 404);
}

/// Two desktop clients syncing through a real server socket.
#[tokio::test(flavor = "multi_thread")]
async fn two_clients_sync_over_http() {
    let t = server().await;
    let adm = admin(&t).await;
    call(&t, "POST", "/api/projects", Some(&adm), &[], Some(json!({ "id": "shared" }))).await;
    let tok = call(&t, "POST", "/api/tokens", Some(&adm), &[], Some(json!({ "device": "a" }))).await.json()["token"].as_str().unwrap().to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = t.app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let url = format!("http://{addr}");
    let dirs = tempfile::tempdir().unwrap();
    let (a, b) = (dirs.path().join("a"), dirs.path().join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("n.md"), "base\n\nx\ny\nz\n").unwrap();
    let res = tokio::task::spawn_blocking(move || {
        let sync = |root: &std::path::Path, dev: &str| {
            let rules = mn_sync::Rules::new(root, &Default::default()).unwrap();
            let mut r = mn_sync::http::HttpRemote::new(&url, "shared", &tok).unwrap();
            mn_sync::sync_once(root, &rules, &mut r, dev).unwrap()
        };
        sync(&a, "a");
        sync(&b, "b");
        std::fs::write(a.join("n.md"), "BASE\n\nx\ny\nz\n").unwrap();
        std::fs::write(b.join("n.md"), "base\n\nx\ny\nz\nend\n").unwrap();
        sync(&a, "a");
        let r = sync(&b, "b");
        assert_eq!(r.merged, vec!["n.md"]);
        sync(&a, "a");
        std::fs::read_to_string(a.join("n.md")).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(res, "BASE\n\nx\ny\nz\nend\n");
    // The server's own copy matches, as plain files.
    let on_server = std::fs::read_to_string(t.app.projects_dir().join("shared/files/n.md")).unwrap();
    assert_eq!(on_server, res);
}

/// A whole code-protected share through the relay: the server pairs the two
/// sides and copies ciphertext; a stranger can't open shares; a wrong number finds nothing.
#[tokio::test(flavor = "multi_thread")]
async fn relay_carries_a_code_protected_share() {
    use mn_transfer::share::{self, ReceiveOptions, Relay, SendOptions};
    let t = server().await;
    let adm = admin(&t).await;
    let tok = call(&t, "POST", "/api/tokens", Some(&adm), &[], Some(json!({ "device": "laptop" }))).await.json()["token"].as_str().unwrap().to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = t.app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let base = format!("http://{addr}");
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("x"), "x").unwrap();
    let anon = SendOptions { code: "5-zinc-tiger", nameplate: 5, my_name: "stranger", lan: false, relay: Some(Relay { base: base.clone(), token: None }), sign_offer: None, status: &|_| {}, listen: None };
    let e = share::send(anon, &[d.path().join("x")], &tokio_util::sync::CancellationToken::new(), &|_, _| {}).await.unwrap_err();
    assert!(e.to_string().contains("signed in"), "opening a share needs an account: {e}");
    let body: Vec<u8> = (0..150_000u32).map(|i| (i % 241) as u8).collect();
    std::fs::write(d.path().join("board.zip"), &body).unwrap();
    let files = vec![d.path().join("board.zip")];
    let cancel = tokio_util::sync::CancellationToken::new();
    let (b2, tok2) = (base.clone(), tok.clone());
    let sender = tokio::spawn(async move {
        let opts = SendOptions { code: "417-amber-falcon", nameplate: 417, my_name: "laptop", lan: false, relay: Some(Relay { base: b2, token: Some(tok2) }), sign_offer: None, status: &|_| {}, listen: None };
        share::send(opts, &files, &tokio_util::sync::CancellationToken::new(), &|_, _| {}).await
    });
    // A wrong number finds nothing (and doesn't disturb the waiting share).
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let miss = share::receive(ReceiveOptions { code: "418-amber-falcon", nameplate: 418, relay: Some(Relay { base: base.clone(), token: None }), status: &|_| {}, connect: Some("127.0.0.1:9".parse().unwrap()) }, d.path(), |_| async { true }, &cancel, &|_, _| {}).await;
    assert!(miss.unwrap_err().to_string().contains("no share with that number"));
    let inbox = d.path().join("shared");
    let got = share::receive(ReceiveOptions { code: "417-amber-falcon", nameplate: 417, relay: Some(Relay { base, token: None }), status: &|_| {}, connect: Some("127.0.0.1:9".parse().unwrap()) }, &inbox, |o| async move { o.via == "relay" }, &cancel, &|_, _| {}).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(std::fs::read(inbox.join("board.zip")).unwrap(), body);
    let sent = sender.await.unwrap().unwrap();
    assert!(sent.accepted);
    assert_eq!(sent.via, "relay");
}
