//! Service tests against a mock HTTP server and a real (cheap-KDF) vault.

use super::creds::SecretVault;
use super::service::*;
use super::testmock::*;
use mn_privacy::{ItemKind, ItemRequest, Policy};
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct TestVault {
    dir: std::path::PathBuf,
    v: Mutex<mn_vault::Vault>,
}

impl TestVault {
    fn new(dir: &Path) -> Arc<Self> {
        let (v, _rk) = mn_vault::Vault::create(dir, "correct horse battery", mn_vault::KdfParams::insecure_for_tests()).unwrap();
        Arc::new(Self { dir: dir.to_path_buf(), v: Mutex::new(v) })
    }
    fn lock(&self) {
        self.v.lock().unwrap().lock();
    }
    fn unlock(&self) {
        self.v.lock().unwrap().unlock("correct horse battery").unwrap();
    }
}

impl SecretVault for TestVault {
    fn configured(&self) -> bool {
        mn_vault::Vault::exists(&self.dir)
    }
    fn unlocked(&self) -> bool {
        self.v.lock().unwrap().is_unlocked()
    }
    fn put(&self, b: &[u8]) -> Result<String, String> {
        self.v.lock().unwrap().put(b).map_err(|e| e.to_string())
    }
    fn get(&self, id: &str) -> Result<Vec<u8>, String> {
        self.v.lock().unwrap().get(id).map(|s| s.as_bytes().to_vec()).map_err(|e| e.to_string())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.v.lock().unwrap().delete(id).map_err(|e| e.to_string())
    }
    fn list(&self) -> Result<Vec<String>, String> {
        self.v.lock().unwrap().list().map(|l| l.into_iter().map(|m| m.id).collect()).map_err(|e| e.to_string())
    }
}

struct Env {
    project: tempfile::TempDir,
    data: tempfile::TempDir,
    vault: Arc<TestVault>,
    svc: Arc<AiService>,
}

/// `local` = loopback mock (Local class), `cloud` = loopback mock forced to Cloud.
fn setup(local: &Mock, cloud: &Mock, fallback: serde_json::Value) -> Env {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault = TestVault::new(&data.path().join("vault"));
    let w = |p: &str, c: &str| {
        let f = project.path().join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, c).unwrap();
    };
    w(
        ".maker/ai/pool.json",
        &json!({
            "providers": [
                {"id":"local","kind":"openai_compat","base_url":local.base},
                {"id":"cloud","kind":"openai_compat","base_url":cloud.base,"force_cloud":true}
            ],
            "credentials": [{"id":"lc","provider":"local","priority":0}],
            "fallback": fallback
        })
        .to_string(),
    );
    w(".maker/ai/registry.json", r#"{"models":[{"id":"local/small","tier":"T2"},{"id":"cloud/big","tier":"T2"}]}"#);
    w("secret/notes.txt", "private wiring notes");
    w("src/main.c", "const char *k = \"AKIAIOSFODNN7EXAMPLE\";\nint main(){}\n");
    let svc = AiService::open(project.path(), data.path(), vault.clone()).unwrap();
    svc.credential_add("cloud", "cc", Some("sk-test-SECRETKEY123".into()), 0).unwrap();
    Env { project, data, vault, svc }
}

fn policy() -> Policy {
    Policy::from_ai_config(Some(&json!({"context_boundary":{"local_only":["secret/**"]}}))).unwrap()
}

fn file(p: &str) -> ItemRequest {
    ItemRequest { kind: ItemKind::File, path: Some(p.into()), content: None, cursor_line: None, radius: None, open_files: vec![] }
}

fn input(thread: &str, model: &str, text: &str, ctx: Vec<ItemRequest>) -> ChatInput {
    ChatInput {
        thread_id: thread.into(),
        model_ref: model.into(),
        messages: vec![UiMessage { role: "user".into(), text: text.into() }],
        context_items: ctx,
        blocked: vec![],
    }
}

async fn run(env: &Env, inp: ChatInput) -> (Result<(), String>, Vec<ChatEvent>) {
    let evs = Mutex::new(Vec::new());
    let r = env.svc.chat(inp, &policy(), &|e| evs.lock().unwrap().push(e)).await;
    (r, evs.into_inner().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn cloud_model_refused_for_local_only_payload() {
    let (l, c) = (start(vec![Script::sse(&openai_ok("x"))]).await, start(vec![Script::sse(&openai_ok("x"))]).await);
    let env = setup(&l, &c, json!([]));
    let (r, _) = run(&env, input("t1", "cloud/big", "explain", vec![file("secret/notes.txt")])).await;
    let e = r.unwrap_err();
    assert!(e.contains("secret/notes.txt") && e.contains("Nothing was sent"), "{e}");
    assert_eq!((l.count(), c.count()), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn local_only_payload_is_served_by_local_despite_cloud_fallback() {
    let l = start(vec![Script::sse(&openai_ok("from-local"))]).await;
    let c = start(vec![Script::sse(&openai_ok("from-cloud"))]).await;
    let env = setup(&l, &c, json!([{"credential":"cc","model":"cloud/big"}]));
    // Tier T2 resolves to both a local and a cloud model: cloud candidates are skipped, visibly.
    let (r, evs) = run(&env, input("t1", "T2", "explain", vec![file("secret/notes.txt")])).await;
    r.unwrap();
    assert_eq!(c.count(), 0, "cloud must never be contacted");
    assert_eq!(l.count(), 1);
    let done = evs.iter().find_map(|e| if let ChatEvent::Done { attribution } = e { Some(attribution.clone()) } else { None }).expect("done");
    assert_eq!((done.class.as_str(), done.provider.as_str()), ("local", "local"));
    assert!(evs.iter().any(|e| matches!(e, ChatEvent::Accepted { notices, .. } if notices.iter().any(|n| n.contains("Cloud candidates skipped")))));
    assert!(done.ttft_ms.is_some());

    // A later cloud pick in the same thread is refused: the thread carries local-only context.
    let (r2, _) = run(&env, input("t1", "cloud/big", "and now?", vec![])).await;
    assert!(r2.unwrap_err().contains("earlier messages"));
    assert_eq!(c.count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_failure_never_falls_back_to_cloud() {
    let l = start(vec![Script::json(500, "{}")]).await;
    let c = start(vec![Script::sse(&openai_ok("from-cloud"))]).await;
    let env = setup(&l, &c, json!([{"credential":"cc","model":"cloud/big"}]));
    let (_, evs) = run(&env, input("t1", "local/small", "hi", vec![])).await;
    assert_eq!(c.count(), 0);
    assert!(evs.iter().any(|e| matches!(e, ChatEvent::Error { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn secrets_never_reach_the_provider() {
    let l = start(vec![Script::sse(&openai_ok("ok"))]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    let (r, _) = run(&env, input("t1", "local/small", "my key is AKIAIOSFODNN7EXAMPLE ok?", vec![file("src/main.c")])).await;
    r.unwrap();
    let body = l.requests.lock().unwrap()[0].body.clone();
    assert!(!body.contains("AKIAIOSFODNN7EXAMPLE"), "raw secret leaked: {body}");
    assert!(body.contains("[REDACTED:aws-key"), "{body}");
    assert!(body.contains("path=src/main.cpp"), "system prompt convention missing");
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_persist_only_when_vault_unlocked() {
    let l = start(vec![Script::sse(&openai_ok("one")), Script::sse(&openai_ok("two"))]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    run(&env, input("persisted", "local/small", "TOPSECRETPROMPT alpha", vec![])).await.0.unwrap();
    assert!(env.svc.threads_list().threads.iter().any(|t| t.id == "persisted" && t.persisted));

    env.vault.lock();
    // Locked: decrypted threads are evicted, new ones are memory-only.
    assert!(env.svc.threads_list().threads.is_empty());
    run(&env, input("memory", "local/small", "TOPSECRETPROMPT beta", vec![])).await.0.unwrap();
    let list = env.svc.threads_list();
    assert!(list.threads.iter().any(|t| t.id == "memory" && !t.persisted));
    assert!(!list.vault_unlocked);

    env.vault.unlock();
    let ids: Vec<_> = env.svc.threads_list().threads.into_iter().map(|t| (t.id, t.persisted)).collect();
    assert!(ids.contains(&("persisted".to_string(), true)), "{ids:?}");

    // Nothing readable on disk, anywhere.
    for dir in [env.project.path(), env.data.path()] {
        assert!(grep_dir(dir, "TOPSECRETPROMPT").is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn api_keys_are_not_in_project_files() {
    let l = start(vec![]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    // setup() stored a key via credential_add
    let pool = std::fs::read_to_string(env.project.path().join(".maker/ai/pool.json")).unwrap();
    assert!(pool.contains("vault:cc"));
    assert!(grep_dir(env.project.path(), "sk-test-SECRETKEY123").is_empty());
    assert!(grep_dir(env.data.path(), "sk-test-SECRETKEY123").is_empty(), "key must be encrypted in the vault too");

    // Locked vault: cannot add keys, and the stored key cannot be resolved.
    env.vault.lock();
    let e = env.svc.credential_add("cloud", "c2", Some("sk-other-KEY456".into()), 1).unwrap_err();
    assert!(e.contains("locked"), "{e}");
    // Subscription tokens are refused outright.
    env.vault.unlock();
    assert!(env.svc.credential_add("cloud", "c3", Some("sk-ant-oat01-abcdef".into()), 1).unwrap_err().contains("OAuth"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unconfigured_service_reports_no_provider() {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault = TestVault::new(&data.path().join("vault"));
    let svc = AiService::open(project.path(), data.path(), vault).unwrap();
    assert!(!svc.configured());
    let r = svc.chat(input("t", "registry:fast", "hi", vec![]), &Policy::default(), &|_| {}).await;
    assert!(r.unwrap_err().contains("no provider configured"));
}

fn grep_dir(dir: &Path, needle: &str) -> Vec<String> {
    let mut hits = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(b) = std::fs::read(&p) {
                if b.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                    hits.push(p.display().to_string());
                }
            }
        }
    }
    hits
}

// ------------------------------------------------------- one-shot requests

fn shot(model: &str, ctx: Vec<ItemRequest>, strict: bool) -> OneShotInput {
    OneShotInput {
        slot: "test".into(),
        model_ref: model.into(),
        system: "sys".into(),
        context: ctx,
        instruction: "do it".into(),
        max_tokens: 32,
        temperature: None,
        timeout_ms: 5_000,
        strict,
    }
}

fn snippet(path: &str, content: &str) -> ItemRequest {
    ItemRequest { kind: ItemKind::Selection, path: Some(path.into()), content: Some(content.into()), cursor_line: None, radius: None, open_files: vec![] }
}

#[tokio::test(flavor = "multi_thread")]
async fn oneshot_masks_secrets_and_is_not_persisted() {
    let l = start(vec![Script::sse(&openai_ok("done"))]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    env.vault.unlock();
    let out = env.svc.oneshot(shot("local/small", vec![snippet("src/main.c", "k = \"AKIAIOSFODNN7EXAMPLE\";")], true), &policy()).await.unwrap().unwrap();
    assert_eq!(out.text, "done");
    assert_eq!((out.attribution.class.as_str(), out.redactions), ("local", 1));
    let body = l.requests.lock().unwrap()[0].body.clone();
    assert!(!body.contains("AKIAIOSFODNN7EXAMPLE") && body.contains("[REDACTED:aws-key"), "{body}");
    assert!(body.contains("\"max_tokens\":32"), "{body}");
    assert!(env.svc.threads_list().threads.is_empty(), "one-shot requests never create threads");
}

#[tokio::test(flavor = "multi_thread")]
async fn strict_oneshot_refuses_protected_and_encrypted_content() {
    let l = start(vec![Script::sse(&openai_ok("x"))]).await;
    let c = start(vec![Script::sse(&openai_ok("x"))]).await;
    let env = setup(&l, &c, json!([]));
    // A hard-denied path, even when the editor supplies the buffer text.
    let e = env.svc.oneshot(shot("local/small", vec![snippet(".env", "TOKEN=1")], true), &policy()).await.unwrap_err();
    assert!(e.contains(".env"), "{e}");
    // An unsaved buffer that carries the #encrypted tag.
    let e = env.svc.oneshot(shot("local/small", vec![snippet("notes/x.md", "wifi password\n#encrypted\n")], true), &policy()).await.unwrap_err();
    assert!(e.to_lowercase().contains("encrypted"), "{e}");
    // Local-only content with a cloud-only model.
    let e = env.svc.oneshot(shot("cloud/big", vec![snippet("secret/notes.txt", "wiring")], true), &policy()).await.unwrap_err();
    assert!(e.contains("Nothing was sent"), "{e}");
    assert_eq!((l.count(), c.count()), (0, 0), "nothing may be sent for a refused request");
}

#[tokio::test(flavor = "multi_thread")]
async fn lenient_oneshot_omits_blocked_items_and_reports_them() {
    let l = start(vec![Script::sse(&openai_ok("fix: x"))]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    let diffs = vec![snippet("src/main.c", "+int a;"), snippet(".env", "+TOKEN=hunter2hunter2")];
    let out = env.svc.oneshot(shot("local/small", diffs, false), &policy()).await.unwrap().unwrap();
    assert_eq!(out.omitted.len(), 1);
    assert!(out.omitted[0].starts_with(".env"), "{:?}", out.omitted);
    let body = l.requests.lock().unwrap()[0].body.clone();
    assert!(body.contains("int a;") && !body.contains("hunter2"), "{body}");
    // Everything blocked: refuse instead of sending an empty context.
    let e = env.svc.oneshot(shot("local/small", vec![snippet(".env", "+T=1")], false), &policy()).await.unwrap_err();
    assert!(e.contains("nothing to send"), "{e}");
    assert_eq!(l.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_oneshot_returns_none() {
    // The mock never answers the first connection in time: cancel while it is pending.
    let l = start(vec![]).await;
    let c = start(vec![]).await;
    let env = setup(&l, &c, json!([]));
    let svc = env.svc.clone();
    let h = tokio::spawn(async move { svc.oneshot(shot("local/small", vec![], true), &policy()).await });
    for _ in 0..200 {
        if env.svc.cancel_oneshot("test") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let r = h.await.unwrap();
    assert!(matches!(r, Ok(None) | Err(_)), "{r:?}");
    assert_eq!(env.svc.cancel_all_oneshots(), 0, "the slot is released");
}
