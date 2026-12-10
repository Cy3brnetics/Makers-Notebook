//! Project symbol index (`mn-index`) for the open project at
//! `.maker/cache/index.db`: background incremental indexing after project
//! open and on `fs://changed` paths, read-only AI tools (group `code`) and
//! the `index_*` commands.
//!
//! Semantic search: when `embedding_model` is set in `local.json`, chunks
//! are embedded through the engine's second llama-server (`engine.rs`,
//! started lazily, stopped when idle) after keyword indexing, on every
//! change, and `project_answer` uses hybrid (keyword + vector) search.
//! Without it the index is keyword-only.

use super::{AppState, CmdResult};
use mn_index::{Filter, Index, IndexStats, SymKind, UpdateBudget};
use mn_mcp::{Gateway, Safety, ToolError, ToolSpec};
use mn_privacy::Policy;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

pub(crate) struct Slot {
    root: PathBuf,
    idx: Index,
}

/// One index for the open project. `Index` is not `Sync`; it lives behind a mutex.
#[derive(Default)]
pub struct IndexState {
    slot: Arc<Mutex<Option<Slot>>>,
    /// Bumped on every project switch / rebuild; background loops stop when it changes.
    generation: Arc<AtomicU64>,
    last_update: Arc<Mutex<Option<mn_index::UpdateStats>>>,
}

fn policy_of(app: &AppHandle) -> Result<(PathBuf, Policy), String> {
    let st = app.state::<AppState>();
    let guard = st.project.lock().unwrap();
    let p = guard.as_ref().ok_or("no project is open")?;
    let policy = Policy::from_ai_config(p.config.extra.get("ai")).map_err(|e| e.to_string())?;
    Ok((p.root.clone(), policy))
}

/// The configured embedder for the open project, connected (the server is
/// started if needed). `None`: not configured or it cannot start (logged).
pub fn embedder_for(app: &AppHandle, root: &Path) -> Option<Box<dyn mn_index::Embedder>> {
    let model = embedding_model(app, root)?;
    let em = app.try_state::<crate::engine::EngineManager>()?;
    match crate::engine::HttpEmbedder::connect(em.embed.clone(), em.dir().clone(), &model) {
        Ok(e) => Some(Box::new(e)),
        Err(e) => {
            eprintln!("symbol index: embeddings unavailable ({model}): {e}");
            None
        }
    }
}

/// The embedding model: `embedding_model` in `local.json`, else the model the
/// `role:embeddings` role resolves to when that is a local engine model.
fn embedding_model(app: &AppHandle, root: &Path) -> Option<String> {
    if let Some(m) = crate::ai::tuning::load_local(root).embedding_model.filter(|m| !m.trim().is_empty()) {
        return Some(m);
    }
    let r = crate::agents::role_model(app, "role:embeddings").ok()?;
    r.starts_with("engine/").then(|| crate::ai::tuning::model_name(&r).to_string())
}

fn embedding_configured(app: &AppHandle, root: &Path) -> bool {
    embedding_model(app, root).is_some()
}

/// Chunks still without a vector for the configured model (the server is
/// only started when there is something to embed).
fn needs_vectors(app: &AppHandle, slot: &Mutex<Option<Slot>>, root: &Path) -> bool {
    let model = embedding_model(app, root).unwrap_or_default();
    let g = slot.lock().unwrap();
    let Some(s) = g.as_ref().filter(|s| s.root == root) else { return false };
    match s.idx.stats() {
        Ok(st) => st.chunks > st.embedded_chunks || st.model_id.as_deref().is_some_and(|m| m != model),
        Err(_) => false,
    }
}

/// Embed chunks without a vector, in slices, until done (or the generation changes).
pub fn embed_pending(slot: &Mutex<Option<Slot>>, generation: &AtomicU64, my_gen: u64, root: &Path, policy: &Policy, e: &dyn mn_index::Embedder, last: &Mutex<Option<mn_index::UpdateStats>>) {
    loop {
        if generation.load(Ordering::SeqCst) != my_gen {
            return;
        }
        let done = {
            let g = slot.lock().unwrap();
            let Some(s) = g.as_ref().filter(|s| s.root == root) else { return };
            let r = match s.idx.update(root, policy, Some(e), UpdateBudget::slice(200, 300, 64)) {
                Err(mn_index::Error::ModelMismatch { .. }) => s.idx.clear_vectors().and_then(|_| s.idx.update(root, policy, Some(e), UpdateBudget::slice(200, 300, 64))),
                r => r,
            };
            match r {
                Ok(st) => {
                    let stop = st.complete || st.embed_error.is_some();
                    if let Some(err) = &st.embed_error {
                        eprintln!("symbol index: embedding stopped: {err}");
                    }
                    *last.lock().unwrap() = Some(st);
                    stop
                }
                Err(err) => {
                    eprintln!("symbol index: embedding failed: {err}");
                    true
                }
            }
        };
        if done {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run the incremental update in bounded slices until complete.
pub fn run_background(slot: &Mutex<Option<Slot>>, generation: &AtomicU64, my_gen: u64, root: &Path, policy: &Policy, last: &Mutex<Option<mn_index::UpdateStats>>) {
    loop {
        if generation.load(Ordering::SeqCst) != my_gen {
            return;
        }
        let done = {
            let mut g = slot.lock().unwrap();
            if g.as_ref().is_none_or(|s| s.root != root) {
                match Index::open(&mn_index::default_index_path(root)) {
                    Ok(idx) => *g = Some(Slot { root: root.to_path_buf(), idx }),
                    Err(e) => {
                        eprintln!("symbol index: cannot open: {e}");
                        return;
                    }
                }
            }
            let s = g.as_ref().expect("opened");
            match s.idx.update(root, policy, None, UpdateBudget::slice(200, 150, 0)) {
                Ok(st) => {
                    let complete = st.complete;
                    *last.lock().unwrap() = Some(st);
                    complete
                }
                Err(e) => {
                    eprintln!("symbol index: update failed: {e}");
                    true
                }
            }
        };
        if done {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Start (or restart) background indexing for the open project.
pub fn start(app: &AppHandle) {
    let Some(st) = app.try_state::<IndexState>() else { return };
    let Ok((root, policy)) = policy_of(app) else { return };
    let my_gen = st.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let (slot, generation, last) = (st.slot.clone(), st.generation.clone(), st.last_update.clone());
    let app = app.clone();
    std::thread::spawn(move || {
        run_background(&slot, &generation, my_gen, &root, &policy, &last);
        if generation.load(Ordering::SeqCst) == my_gen && embedding_configured(&app, &root) && needs_vectors(&app, &slot, &root) {
            if let Some(e) = embedder_for(&app, &root) {
                embed_pending(&slot, &generation, my_gen, &root, &policy, &*e, &last);
            }
        }
    });
}

impl IndexState {
    /// The project closed: background loops stop (new generation) and the
    /// index database is released.
    pub fn close(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        *self.slot.lock().unwrap() = None;
        *self.last_update.lock().unwrap() = None;
    }
}

/// Stop indexing the project that is being closed.
pub fn stop(app: &AppHandle) {
    if let Some(st) = app.try_state::<IndexState>() {
        st.close();
    }
}

/// `fs://changed`: re-index those files (bounded).
pub fn on_changed(app: &AppHandle, paths: &[String]) {
    let Some(st) = app.try_state::<IndexState>() else { return };
    let Ok((root, policy)) = policy_of(app) else { return };
    let slot = st.slot.clone();
    let (generation, last) = (st.generation.clone(), st.last_update.clone());
    let paths: Vec<String> = paths.iter().take(200).cloned().collect();
    let app = app.clone();
    std::thread::spawn(move || {
        {
            let g = slot.lock().unwrap();
            if let Some(s) = g.as_ref().filter(|s| s.root == root) {
                for p in &paths {
                    let _ = s.idx.update_file(&root, p, &policy, None);
                }
            }
        }
        // Changed chunks get their vectors (the server starts if it is idle).
        if embedding_configured(&app, &root) && needs_vectors(&app, &slot, &root) {
            let my_gen = generation.load(Ordering::SeqCst);
            if let Some(e) = embedder_for(&app, &root) {
                embed_pending(&slot, &generation, my_gen, &root, &policy, &*e, &last);
            }
        }
    });
}

fn with_index<R>(app: &AppHandle, f: impl FnOnce(&Index) -> Result<R, String>) -> Result<R, String> {
    let (root, _) = policy_of(app)?;
    let st = app.state::<IndexState>();
    let g = st.slot.lock().unwrap();
    match g.as_ref().filter(|s| s.root == root) {
        Some(s) => f(&s.idx),
        None => Err("the symbol index is still being built; try search_project meanwhile".into()),
    }
}

#[tauri::command]
pub fn index_status(app: AppHandle) -> CmdResult<IndexStats> {
    with_index(&app, |i| i.stats().map_err(|e| e.to_string()))
}

/// Drop the index and build it again in the background.
#[tauri::command]
pub fn index_rebuild(app: AppHandle, st: State<'_, IndexState>) -> CmdResult<()> {
    let (root, _) = policy_of(&app)?;
    st.generation.fetch_add(1, Ordering::SeqCst);
    *st.slot.lock().unwrap() = None;
    let db = mn_index::default_index_path(&root);
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(PathBuf::from(format!("{}{ext}", db.display())));
    }
    start(&app);
    Ok(())
}

// ------------------------------------------------------------------ tools

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

fn need<'a>(a: &'a Value, k: &str) -> Result<&'a str, ToolError> {
    s(a, k).ok_or_else(|| ToolError::InvalidArgs(vec![format!("{k} is required")]))
}

fn fail(e: impl ToString) -> ToolError {
    ToolError::Failed(e.to_string())
}

/// Symbols as tool output; local-only files are dropped for cloud models.
pub fn symbols_json(syms: Vec<mn_index::Symbol>, cloud: bool, max: usize) -> Value {
    let hidden = syms.iter().filter(|x| cloud && x.local_only).count();
    let list: Vec<Value> = syms
        .into_iter()
        .filter(|x| !(cloud && x.local_only))
        .take(max)
        .map(|x| json!({ "name": x.name, "kind": x.kind.as_str(), "file": x.file, "line": x.line, "end_line": x.end_line, "signature": x.signature, "doc": x.doc, "container": x.container, "value": x.value }))
        .collect();
    let mut v = json!({ "symbols": list });
    if hidden > 0 {
        v["hidden_local_only"] = json!(hidden);
    }
    v
}

fn object(required: &[&str], props: Value) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

/// Register `find_symbol`, `symbol_definition`, `symbol_references`, `project_answer`.
pub fn register_tools(app: &AppHandle, gw: &Gateway) {
    let kinds: Vec<&str> = SymKind::ALL.iter().map(|k| k.as_str()).collect();
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "find_symbol",
            "Find functions, classes, constants, pins, headings, tasks and other symbols in the project by name (exact, case-insensitive, camel/snake parts, prefix, fuzzy). Much cheaper than reading files.",
            object(&["query"], json!({ "query": { "type": "string", "minLength": 1, "maxLength": 120 }, "kind": { "type": "string", "enum": kinds } })),
            Safety::ReadOnly,
            move |args| {
                let q = need(&args, "query")?.to_string();
                let kind = s(&args, "kind").and_then(SymKind::parse);
                let cloud = crate::tooldest::is_cloud();
                with_index(&a, |i| i.symbols(&q, kind, 30).map_err(|e| e.to_string())).map(|v| symbols_json(v, cloud, 20)).map_err(fail)
            },
        )
        .group("code"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "symbol_definition",
            "Where a symbol is defined: file, line, signature and doc comment. `Class::method` and `Class.method` narrow by container.",
            object(&["name"], json!({ "name": { "type": "string", "minLength": 1, "maxLength": 160 } })),
            Safety::ReadOnly,
            move |args| {
                let n = need(&args, "name")?.to_string();
                let cloud = crate::tooldest::is_cloud();
                with_index(&a, |i| i.definition(&n).map_err(|e| e.to_string())).map(|v| symbols_json(v, cloud, 10)).map_err(fail)
            },
        )
        .group("code"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "symbol_references",
            "Every place a symbol is used (file:line, the line, the enclosing function); comments and strings are ignored.",
            object(&["name"], json!({ "name": { "type": "string", "minLength": 1, "maxLength": 160 } })),
            Safety::ReadOnly,
            move |args| {
                let n = need(&args, "name")?.to_string();
                let cloud = crate::tooldest::is_cloud();
                let refs = with_index(&a, |i| i.references(&n, 80).map_err(|e| e.to_string())).map_err(fail)?;
                let hidden = refs.iter().filter(|r| cloud && r.local_only).count();
                let list: Vec<Value> = refs.into_iter().filter(|r| !(cloud && r.local_only)).take(50).map(|r| json!({ "file": r.file, "line": r.line, "text": r.text, "in": r.container })).collect();
                Ok(json!({ "references": list, "hidden_local_only": hidden }))
            },
        )
        .group("code"),
    );
    let a = app.clone();
    gw.register(
        ToolSpec::new(
            "project_answer",
            "Answer a question about the project from the symbol index: \"where is X defined\", \"which pin is the LED on\", \"what calls X\", \"signature of X\" get a direct answer; anything else returns the best matching sections of code and notes.",
            object(&["question"], json!({ "question": { "type": "string", "minLength": 2, "maxLength": 400 } })),
            Safety::ReadOnly,
            move |args| {
                let q = need(&args, "question")?.to_string();
                let cloud = crate::tooldest::is_cloud();
                // The question's vector first (outside the index lock): hybrid search when configured.
                let qvec: Option<Vec<f32>> = policy_of(&a).ok().filter(|(r, _)| embedding_configured(&a, r)).and_then(|(r, _)| embedder_for(&a, &r)).and_then(|e| e.embed(std::slice::from_ref(&q)).ok()).and_then(|mut v| v.pop());
                with_index(&a, |i| {
                    if let Some(ans) = i.answer_symbol_query(&q) {
                        return Ok(json!({ "answer": ans }));
                    }
                    let hits = match i.hybrid(&q, qvec.as_deref(), 8, Filter { exclude_local_only: cloud, ..Default::default() }) {
                        Ok(h) => h,
                        // A vector of another model (index not re-embedded yet): keyword only.
                        Err(_) if qvec.is_some() => i.hybrid(&q, None, 8, Filter { exclude_local_only: cloud, ..Default::default() }).map_err(|e| e.to_string())?,
                        Err(e) => return Err(e.to_string()),
                    };
                    let list: Vec<Value> = hits.into_iter().map(|h| json!({ "file": h.file, "lines": format!("{}-{}", h.start_line, h.end_line), "title": h.title, "text": h.text.chars().take(600).collect::<String>() })).collect();
                    Ok(json!({ "matches": list }))
                })
                .map_err(fail)
            },
        )
        .group("code"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_update_indexes_and_tools_filter_local_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::create_dir_all(d.path().join("secret")).unwrap();
        std::fs::write(d.path().join("src/config.h"), "#define LED_PIN 2\nvoid setServo(int a);\n").unwrap();
        std::fs::write(d.path().join("src/main.cpp"), "void setServo(int a) {\n}\nvoid loop() { setServo(3); }\n").unwrap();
        std::fs::write(d.path().join("secret/keys.h"), "#define SECRET_PIN 7\n").unwrap();
        let policy = Policy::from_ai_config(Some(&json!({"context_boundary":{"local_only":["secret/**"]}}))).unwrap();
        let slot = Mutex::new(None);
        let generation = AtomicU64::new(1);
        let last = Mutex::new(None);
        run_background(&slot, &generation, 1, d.path(), &policy, &last);
        assert!(last.lock().unwrap().as_ref().unwrap().complete);
        let g = slot.lock().unwrap();
        let idx = &g.as_ref().unwrap().idx;
        let def = idx.definition("setServo").unwrap();
        assert_eq!(def[0].file, "src/main.cpp");
        assert!(idx.answer_symbol_query("which pin is the LED on?").unwrap().contains("LED_PIN"));
        let secret = idx.symbols("SECRET_PIN", None, 5).unwrap();
        assert_eq!(symbols_json(secret.clone(), true, 5)["symbols"].as_array().unwrap().len(), 0, "cloud models never see local-only symbols");
        assert_eq!(symbols_json(secret, false, 5)["symbols"].as_array().unwrap().len(), 1);
        // A stale generation stops at once.
        drop(g);
        generation.store(2, Ordering::SeqCst);
        *last.lock().unwrap() = None;
        run_background(&slot, &generation, 1, d.path(), &policy, &last);
        assert!(last.lock().unwrap().is_none());
    }

    #[test]
    fn closing_the_project_stops_loops_and_frees_the_slot() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.c"), "int f(void) { return 1; }\n").unwrap();
        let policy = Policy::from_ai_config(None).unwrap();
        let st = IndexState::default();
        let my_gen = st.generation.fetch_add(1, Ordering::SeqCst) + 1;
        run_background(&st.slot, &st.generation, my_gen, d.path(), &policy, &st.last_update);
        assert!(st.slot.lock().unwrap().is_some());
        st.close();
        assert!(st.slot.lock().unwrap().is_none(), "the closed project's index is released");
        assert!(st.last_update.lock().unwrap().is_none());
        assert_ne!(st.generation.load(Ordering::SeqCst), my_gen, "running loops see a new generation and stop");
        // A loop that was still running for the old project does nothing.
        run_background(&st.slot, &st.generation, my_gen, d.path(), &policy, &st.last_update);
        assert!(st.slot.lock().unwrap().is_none());
    }
}
