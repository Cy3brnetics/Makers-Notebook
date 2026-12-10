//! Watch the open project for changes made outside the app (another editor,
//! `git checkout`, an agent, sync tools) and tell the UI (`fs://changed`), so
//! open editors without unsaved edits reload instead of later saving stale text
//! over the outside change, and the file tree shows new and removed files.

use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const DEBOUNCE: Duration = Duration::from_millis(300);
const MAX_PATHS: usize = 500;

/// Folders whose churn is never interesting to an open editor or the tree.
const SKIP: &[&str] = &[".git", ".hg", ".jj", ".svn", "node_modules", "target", "build", ".pio", ".venv", "__pycache__", ".maker/history", ".maker/snapshots", ".maker/cache", ".maker/search"];

#[derive(Default)]
pub struct WatchState {
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Changed {
    /// Project-relative paths whose content may have changed.
    pub paths: Vec<String>,
    /// Files or folders were created, removed or renamed.
    pub structure: bool,
}

fn skipped(rel: &str) -> bool {
    let rel = rel.trim_start_matches("./");
    SKIP.iter().any(|s| rel == *s || rel.starts_with(&format!("{s}/"))) || rel.ends_with('~') || rel.ends_with(".swp") || rel.ends_with(".part") || rel.ends_with(".tmp")
}

/// Turn raw events into what the UI needs (pure, for tests).
pub fn summarise(root: &Path, events: &[(notify::EventKind, Vec<PathBuf>)]) -> Option<Changed> {
    use notify::EventKind;
    let mut paths = BTreeSet::new();
    let mut structure = false;
    for (kind, ps) in events {
        let interesting = match kind {
            EventKind::Create(_) | EventKind::Remove(_) => {
                structure = true;
                true
            }
            EventKind::Modify(notify::event::ModifyKind::Name(_)) => {
                structure = true;
                true
            }
            EventKind::Modify(_) => true,
            _ => false,
        };
        if !interesting {
            continue;
        }
        for p in ps {
            let Ok(rel) = p.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() && !skipped(&rel) && paths.len() < MAX_PATHS {
                paths.insert(rel);
            }
        }
    }
    (!paths.is_empty()).then(|| Changed { paths: paths.into_iter().collect(), structure })
}

/// Start (or move) the watcher to `root`. Errors are logged, not fatal: the app works without it.
/// Stop watching (project closed).
pub fn unwatch(app: &AppHandle) {
    let st = tauri::Manager::state::<WatchState>(app);
    *st.watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn watch_project(app: &AppHandle, root: &Path) {
    use notify::Watcher;
    let st = tauri::Manager::state::<WatchState>(app);
    let (tx, rx) = mpsc::channel::<(notify::EventKind, Vec<PathBuf>)>();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let _ = tx.send((ev.kind, ev.paths));
        }
    });
    let mut watcher = match watcher {
        Ok(w) => w,
        Err(e) => {
            eprintln!("file watcher unavailable: {e}");
            return;
        }
    };
    if let Err(e) = watcher.watch(root, notify::RecursiveMode::Recursive) {
        eprintln!("cannot watch {}: {e}", root.display());
        return;
    }
    // Replacing the old watcher drops it, which closes its channel and ends its thread.
    *st.watcher.lock().unwrap() = Some(watcher);
    let app = app.clone();
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            let until = Instant::now() + DEBOUNCE;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(ev) => batch.push(ev),
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if let Some(c) = summarise(&root, &batch) {
                // Backend caches first: symbol index and smart context.
                super::symindex::on_changed(&app, &c.paths);
                super::ai::on_files_changed(&app, &c.paths);
                let _ = app.emit("fs://changed", c);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, ModifyKind, RenameMode};
    use notify::EventKind;

    #[test]
    fn summarises_and_skips_noise() {
        let r = Path::new("/p");
        let ev = |k, p: &str| (k, vec![PathBuf::from(p)]);
        let c = summarise(r, &[
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/notes/a.md"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/notes/a.md"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/.git/index"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/target/debug/x"),
            ev(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/p/src/main.cpp.swp"),
        ])
        .unwrap();
        assert_eq!(c, Changed { paths: vec!["notes/a.md".into()], structure: false });
        let c = summarise(r, &[ev(EventKind::Create(CreateKind::File), "/p/b.md"), ev(EventKind::Modify(ModifyKind::Name(RenameMode::Both)), "/p/c.md")]).unwrap();
        assert!(c.structure);
        assert_eq!(c.paths, vec!["b.md".to_string(), "c.md".to_string()]);
        assert!(summarise(r, &[ev(EventKind::Access(notify::event::AccessKind::Read), "/p/a.md")]).is_none());
        assert!(summarise(r, &[ev(EventKind::Modify(ModifyKind::Any), "/elsewhere/x")]).is_none());
    }
}
