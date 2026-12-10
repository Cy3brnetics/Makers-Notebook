//! The table of language servers, how one is chosen for a file, where its
//! executable is looked for, and a pool that keeps one process per
//! (server, workspace root).
//!
//! To add a server, add an entry to [`SERVERS`]: nothing else in this crate
//! or in the app's commands is specific to one language.

use crate::{Client, DiagSink, LspError, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One way to start a server: executable name and its arguments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

pub struct Server {
    /// Stable identifier (`clangd`, `rust-analyzer`, ...), also used in the UI.
    pub id: &'static str,
    /// What the server is for, for display ("Rust").
    pub label: &'static str,
    /// (file extension without the dot, lower case; LSP `languageId`).
    pub languages: &'static [(&'static str, &'static str)],
    /// Tried in order; the first one found is used.
    pub candidates: &'static [Candidate],
    /// Also look in `node_modules/.bin` of the workspace and project roots.
    pub node: bool,
    /// Directories under the home directory to try after PATH (a desktop
    /// session often lacks the shell's PATH additions).
    pub home_dirs: &'static [&'static str],
    /// Files that mark a workspace root. The outermost directory inside the
    /// project that holds one becomes the server's root; without a match (or
    /// with no markers) it is the project root.
    pub root_markers: &'static [&'static str],
    /// `initializationOptions` for `initialize`.
    pub init_options: fn() -> Value,
    /// One line on how to get the server, shown when it is missing.
    pub install: &'static str,
}

fn no_options() -> Value {
    json!({})
}

pub const SERVERS: &[Server] = &[
    Server {
        id: "clangd",
        label: "C/C++",
        languages: &[("c", "c"), ("cc", "cpp"), ("cpp", "cpp"), ("cxx", "cpp"), ("h", "cpp"), ("hh", "cpp"), ("hpp", "cpp"), ("hxx", "cpp"), ("ino", "cpp"), ("pde", "cpp")],
        candidates: &[Candidate { program: "clangd", args: &["--background-index", "--header-insertion=never", "--log=error"] }],
        node: false,
        home_dirs: &[],
        // The project root, as before: the compile database decides the rest.
        root_markers: &[],
        init_options: || json!({"clangdFileStatus": false}),
        install: "install clangd (package clang or clang-tools)",
    },
    Server {
        id: "rust-analyzer",
        label: "Rust",
        languages: &[("rs", "rust")],
        candidates: &[Candidate { program: "rust-analyzer", args: &[] }],
        node: false,
        home_dirs: &[".cargo/bin"],
        root_markers: &["Cargo.toml", "rust-project.json"],
        init_options: no_options,
        install: "rustup component add rust-analyzer, or your distribution's rust-analyzer package",
    },
    Server {
        id: "typescript-language-server",
        label: "TypeScript/JavaScript",
        languages: &[("ts", "typescript"), ("mts", "typescript"), ("cts", "typescript"), ("tsx", "typescriptreact"), ("js", "javascript"), ("mjs", "javascript"), ("cjs", "javascript"), ("jsx", "javascriptreact")],
        candidates: &[Candidate { program: "typescript-language-server", args: &["--stdio"] }],
        node: true,
        home_dirs: &[],
        root_markers: &["tsconfig.json", "jsconfig.json", "package.json"],
        init_options: || json!({"hostInfo": "makers-notebook"}),
        install: "npm install -D typescript-language-server typescript (in the project), or install it globally",
    },
    Server {
        id: "svelte-language-server",
        label: "Svelte",
        languages: &[("svelte", "svelte")],
        candidates: &[Candidate { program: "svelteserver", args: &["--stdio"] }, Candidate { program: "svelte-language-server", args: &["--stdio"] }],
        node: true,
        home_dirs: &[],
        root_markers: &["svelte.config.js", "svelte.config.ts", "svelte.config.mjs", "package.json"],
        init_options: no_options,
        install: "npm install -D svelte-language-server (in the project), or install it globally",
    },
];

pub fn by_id(id: &str) -> Option<&'static Server> {
    SERVERS.iter().find(|s| s.id == id)
}

/// The server for a file and the `languageId` to open it with, by extension.
pub fn for_path(path: &str) -> Option<(&'static Server, &'static str)> {
    let name = path.rsplit(['/', '\\']).next()?;
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let ext = ext.to_lowercase();
    SERVERS.iter().find_map(|s| s.languages.iter().find(|(e, _)| *e == ext).map(|(_, lang)| (s, *lang)))
}

/// The directory the server is started in and given as `rootUri`: the
/// outermost directory from `project` down to the file's own that holds one
/// of the server's root markers (so a Cargo workspace root wins over a member
/// crate), else `project`.
pub fn workspace_root(server: &Server, file: &Path, project: &Path) -> PathBuf {
    let Ok(rel) = file.strip_prefix(project) else { return project.to_path_buf() };
    let mut dir = project.to_path_buf();
    let mut parts: Vec<_> = rel.components().collect();
    parts.pop(); // the file name
    let mut parts = parts.into_iter();
    loop {
        if server.root_markers.iter().any(|m| dir.join(m).is_file()) {
            return dir;
        }
        match parts.next() {
            Some(c) => dir.push(c),
            None => return project.to_path_buf(),
        }
    }
}

/// A server executable that exists, with the arguments to start it.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub program: PathBuf,
    pub args: Vec<String>,
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

fn in_dir(dir: &Path, program: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    exts.iter().map(|e| dir.join(format!("{program}{e}"))).find(|p| is_executable(p))
}

/// Look for the server: `node_modules/.bin` of each of `roots` (for servers
/// distributed through npm), then every directory of `path_var`, then the
/// server's `home_dirs` under `home`. `None` when it is not installed.
pub fn find_in(server: &Server, roots: &[&Path], path_var: Option<&OsStr>, home: Option<&Path>) -> Option<Found> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if server.node {
        dirs.extend(roots.iter().map(|r| r.join("node_modules").join(".bin")));
    }
    if let Some(p) = path_var {
        dirs.extend(std::env::split_paths(p).filter(|d| !d.as_os_str().is_empty()));
    }
    if let Some(h) = home {
        dirs.extend(server.home_dirs.iter().map(|d| h.join(d)));
    }
    server.candidates.iter().find_map(|c| dirs.iter().find_map(|d| in_dir(d, c.program)).map(|program| Found { program, args: c.args.iter().map(|a| a.to_string()).collect() }))
}

/// [`find_in`] with this process's PATH and home directory.
pub fn find(server: &Server, roots: &[&Path]) -> Option<Found> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    find_in(server, roots, std::env::var_os("PATH").as_deref(), home.as_deref())
}

/// After a failed start, wait this long before trying the same server again
/// (every keystroke would otherwise pay for another failed handshake).
pub const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Slot {
    client: Option<Arc<Client>>,
    failed: Option<(Instant, String)>,
}

type Key = (&'static str, PathBuf);

/// Running servers, one per (server id, workspace root).
#[derive(Default)]
pub struct Pool {
    slots: Mutex<HashMap<Key, Arc<Mutex<Slot>>>>,
}

fn stop(c: Arc<Client>) {
    std::thread::spawn(move || c.shutdown());
}

impl Pool {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(&self, server: &Server, root: &Path) -> Arc<Mutex<Slot>> {
        self.slots.lock().unwrap().entry((server.id, root.to_path_buf())).or_default().clone()
    }

    /// The running client for this server and root, if there is one.
    pub fn get(&self, server: &Server, root: &Path) -> Option<Arc<Client>> {
        let slot = self.slots.lock().unwrap().get(&(server.id, root.to_path_buf())).cloned()?;
        let g = slot.lock().unwrap();
        g.client.clone().filter(|c| c.alive())
    }

    /// The running client, or a new one started from `found` (plus
    /// `extra_args`). Only the slot of this server and root is locked while
    /// the server starts, so other languages are not held up.
    pub fn get_or_start(&self, server: &Server, root: &Path, found: &Found, extra_args: &[String], sink: DiagSink) -> Result<Arc<Client>> {
        let slot = self.slot(server, root);
        let mut g = slot.lock().unwrap();
        if let Some(c) = g.client.as_ref().filter(|c| c.alive()) {
            return Ok(c.clone());
        }
        if let Some(dead) = g.client.take() {
            stop(dead);
        }
        if let Some((at, msg)) = &g.failed {
            if at.elapsed() < RETRY_AFTER {
                return Err(LspError::Server(msg.clone()));
            }
        }
        let args: Vec<String> = found.args.iter().chain(extra_args).cloned().collect();
        match Client::start_with(&found.program, &args, root, (server.init_options)(), sink) {
            Ok(c) => {
                g.failed = None;
                g.client = Some(c.clone());
                Ok(c)
            }
            Err(e) => {
                g.failed = Some((Instant::now(), format!("{} did not start: {e}", server.id)));
                Err(e)
            }
        }
    }

    /// Every running client of one server.
    pub fn clients(&self, server: &Server) -> Vec<Arc<Client>> {
        let slots: Vec<_> = self.slots.lock().unwrap().iter().filter(|(k, _)| k.0 == server.id).map(|(_, s)| s.clone()).collect();
        slots.iter().filter_map(|s| s.try_lock().ok().and_then(|g| g.client.clone())).filter(|c| c.alive()).collect()
    }

    /// Workspace roots with a running process of this server.
    pub fn running(&self, server: &Server) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = self.clients(server).iter().map(|c| c.root.clone()).collect();
        roots.sort();
        roots
    }

    /// Why the last start of this server failed, if it did and has not worked since.
    pub fn last_error(&self, server: &Server) -> Option<String> {
        let slots: Vec<_> = self.slots.lock().unwrap().iter().filter(|(k, _)| k.0 == server.id).map(|(_, s)| s.clone()).collect();
        slots.iter().find_map(|s| s.try_lock().ok().and_then(|g| g.failed.as_ref().map(|f| f.1.clone())))
    }

    /// Stop (in the background) and forget every server for which `keep` is
    /// false. Start failures of the dropped entries are forgotten too.
    pub fn retain(&self, keep: impl Fn(&str, &Path) -> bool) {
        let dropped: Vec<_> = {
            let mut slots = self.slots.lock().unwrap();
            let gone: Vec<Key> = slots.keys().filter(|k| !keep(k.0, &k.1)).cloned().collect();
            gone.iter().filter_map(|k| slots.remove(k)).collect()
        };
        for slot in dropped {
            // A slot that is busy starting is owned by that call: its client
            // is dropped (and killed) when the caller is done with it.
            if let Ok(mut g) = slot.try_lock() {
                if let Some(c) = g.client.take() {
                    stop(c);
                }
            }
        }
    }

    pub fn stop_all(&self) {
        self.retain(|_, _| false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc::channel;

    fn touch_exe(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn exe(name: &str) -> String {
        if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() }
    }

    fn quiet() -> DiagSink {
        Arc::new(|_, _| {})
    }

    #[test]
    fn table_is_consistent() {
        let mut ids = std::collections::HashSet::new();
        let mut exts = std::collections::HashSet::new();
        for s in SERVERS {
            assert!(ids.insert(s.id), "duplicate id {}", s.id);
            assert!(!s.candidates.is_empty() && !s.languages.is_empty() && !s.install.is_empty(), "{}", s.id);
            for (e, lang) in s.languages {
                assert!(exts.insert(*e), "extension {e} is claimed twice");
                assert!(*e == e.to_lowercase() && !e.starts_with('.') && !lang.is_empty());
            }
            assert!((s.init_options)().is_object(), "{}", s.id);
            assert_eq!(by_id(s.id).map(|x| x.id), Some(s.id));
        }
        assert!(by_id("gopls").is_none());
    }

    #[test]
    fn picks_the_server_and_language_id() {
        let pick = |p: &str| for_path(p).map(|(s, l)| (s.id, l));
        assert_eq!(pick("src/main.c"), Some(("clangd", "c")));
        assert_eq!(pick("src/Blink.ino"), Some(("clangd", "cpp")));
        assert_eq!(pick("include/util.H"), Some(("clangd", "cpp")));
        assert_eq!(pick("src-tauri/src/ai.rs"), Some(("rust-analyzer", "rust")));
        assert_eq!(pick("src/lib/lsp.ts"), Some(("typescript-language-server", "typescript")));
        assert_eq!(pick("src/App.tsx"), Some(("typescript-language-server", "typescriptreact")));
        assert_eq!(pick("vite.config.js"), Some(("typescript-language-server", "javascript")));
        assert_eq!(pick("scripts/build.mjs"), Some(("typescript-language-server", "javascript")));
        assert_eq!(pick("src/Widget.jsx"), Some(("typescript-language-server", "javascriptreact")));
        assert_eq!(pick("src/App.svelte"), Some(("svelte-language-server", "svelte")));
        assert_eq!(pick("C:\\proj\\src\\main.RS"), Some(("rust-analyzer", "rust")));
        // Only the last extension counts: a .svelte.ts module is TypeScript.
        assert_eq!(pick("src/lib/state.svelte.ts"), Some(("typescript-language-server", "typescript")));
        assert_eq!(pick("notes/todo.md"), None);
        assert_eq!(pick("Makefile"), None);
        assert_eq!(pick("some.dir/rs"), None);
        assert_eq!(pick(".rs"), None);
    }

    #[test]
    fn workspace_root_is_the_outermost_marker() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("src-tauri/src")).unwrap();
        fs::create_dir_all(p.join("firmware/app/src")).unwrap();
        fs::create_dir_all(p.join("web/src")).unwrap();
        fs::write(p.join("src-tauri/Cargo.toml"), "").unwrap();
        fs::write(p.join("firmware/app/Cargo.toml"), "").unwrap();
        fs::write(p.join("web/package.json"), "{}").unwrap();
        let ra = by_id("rust-analyzer").unwrap();
        let ts = by_id("typescript-language-server").unwrap();
        let clangd = by_id("clangd").unwrap();
        // No marker at the project root: the nearest directory that has one.
        assert_eq!(workspace_root(ra, &p.join("src-tauri/src/ai.rs"), p), p.join("src-tauri"));
        assert_eq!(workspace_root(ra, &p.join("firmware/app/src/main.rs"), p), p.join("firmware/app"));
        assert_eq!(workspace_root(ts, &p.join("web/src/a.ts"), p), p.join("web"));
        // No marker anywhere above the file: the project root.
        assert_eq!(workspace_root(ts, &p.join("src-tauri/src/x.ts"), p), p);
        // A Cargo workspace at the project root wins over the member crate.
        fs::write(p.join("Cargo.toml"), "[workspace]").unwrap();
        assert_eq!(workspace_root(ra, &p.join("src-tauri/src/ai.rs"), p), p);
        // clangd has no markers, and files outside the project use the project root.
        assert_eq!(workspace_root(clangd, &p.join("firmware/app/src/main.c"), p), p);
        assert_eq!(workspace_root(ra, Path::new("/elsewhere/lib.rs"), p), p);
    }

    #[test]
    fn finds_executables_on_path_and_in_node_modules() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let (bin, other, home, proj) = (p.join("bin"), p.join("other"), p.join("home"), p.join("proj"));
        fs::create_dir_all(&other).unwrap();
        fs::create_dir_all(&proj).unwrap();
        let path_var = std::env::join_paths([&other, &bin]).unwrap();
        let ra = by_id("rust-analyzer").unwrap();
        let ts = by_id("typescript-language-server").unwrap();
        let svelte = by_id("svelte-language-server").unwrap();
        let clangd = by_id("clangd").unwrap();
        let look = |s: &Server| find_in(s, &[&proj], Some(path_var.as_os_str()), Some(&home));

        // Nothing installed: not an error, just absent.
        for s in SERVERS {
            assert_eq!(look(s), None, "{}", s.id);
        }
        assert_eq!(find_in(ra, &[], None, None), None);

        // On PATH, with the candidate's arguments.
        touch_exe(&bin.join(exe("clangd")));
        touch_exe(&bin.join(exe("typescript-language-server")));
        assert_eq!(look(clangd), Some(Found { program: bin.join(exe("clangd")), args: vec!["--background-index".into(), "--header-insertion=never".into(), "--log=error".into()] }));
        assert_eq!(look(ts), Some(Found { program: bin.join(exe("typescript-language-server")), args: vec!["--stdio".into()] }));

        // The project's own copy wins over PATH; non-node servers never look there.
        touch_exe(&proj.join("node_modules/.bin").join(exe("typescript-language-server")));
        touch_exe(&proj.join("node_modules/.bin").join(exe("rust-analyzer")));
        assert_eq!(look(ts).unwrap().program, proj.join("node_modules/.bin").join(exe("typescript-language-server")));
        assert_eq!(look(ra), None);

        // Home fallback (~/.cargo/bin) for rust-analyzer.
        touch_exe(&home.join(".cargo/bin").join(exe("rust-analyzer")));
        assert_eq!(look(ra), Some(Found { program: home.join(".cargo/bin").join(exe("rust-analyzer")), args: vec![] }));

        // Second candidate name, and a file that is not executable does not count.
        touch_exe(&proj.join("node_modules/.bin").join(exe("svelte-language-server")));
        assert_eq!(look(svelte).unwrap().program, proj.join("node_modules/.bin").join(exe("svelte-language-server")));
        #[cfg(unix)]
        {
            fs::write(bin.join("svelteserver"), "").unwrap();
            assert_eq!(look(svelte).unwrap().program, proj.join("node_modules/.bin/svelte-language-server"));
            touch_exe(&bin.join("svelteserver"));
            assert_eq!(look(svelte).unwrap().program, bin.join("svelteserver"));
        }
    }

    #[test]
    fn a_failed_start_is_remembered_and_not_retried_at_once() {
        let d = tempfile::tempdir().unwrap();
        let pool = Pool::new();
        let ra = by_id("rust-analyzer").unwrap();
        let missing = Found { program: d.path().join("no-such-server"), args: vec![] };
        assert!(matches!(pool.get_or_start(ra, d.path(), &missing, &[], quiet()), Err(LspError::NotInstalled(_))));
        assert!(pool.last_error(ra).unwrap().contains("rust-analyzer did not start"));
        // Within the back-off the stored message comes back without another spawn.
        assert!(matches!(pool.get_or_start(ra, d.path(), &missing, &[], quiet()), Err(LspError::Server(m)) if m.contains("did not start")));
        assert!(pool.get(ra, d.path()).is_none() && pool.running(ra).is_empty());
        assert!(pool.last_error(by_id("clangd").unwrap()).is_none());
        pool.stop_all();
        assert!(pool.last_error(ra).is_none());
    }

    /// A program that is not a language server: the handshake fails with
    /// "stopped", not a hang.
    #[cfg(unix)]
    #[test]
    fn a_program_that_exits_is_reported_as_closed() {
        let d = tempfile::tempdir().unwrap();
        let pool = Pool::new();
        let ts = by_id("typescript-language-server").unwrap();
        let fake = Found { program: PathBuf::from("/bin/sh"), args: vec!["-c".into(), "exit 0".into()] };
        assert!(matches!(pool.get_or_start(ts, d.path(), &fake, &[], quiet()), Err(LspError::Closed)));
        assert!(pool.last_error(ts).is_some());
    }

    #[test]
    fn pool_reuses_one_clangd_per_root() {
        let clangd = by_id("clangd").unwrap();
        let Some(found) = find(clangd, &[]) else {
            eprintln!("clangd not installed; skipped");
            return;
        };
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let (ra, rb) = (a.path().canonicalize().unwrap(), b.path().canonicalize().unwrap());
        let pool = Pool::new();
        let c1 = pool.get_or_start(clangd, &ra, &found, &[], quiet()).unwrap();
        let c2 = pool.get_or_start(clangd, &ra, &found, &[], quiet()).unwrap();
        assert!(Arc::ptr_eq(&c1, &c2), "one process per (server, root)");
        let c3 = pool.get_or_start(clangd, &rb, &found, &[], quiet()).unwrap();
        assert!(!Arc::ptr_eq(&c1, &c3));
        let mut want = vec![ra.clone(), rb.clone()];
        want.sort();
        assert_eq!(pool.running(clangd), want);
        assert!(pool.running(by_id("rust-analyzer").unwrap()).is_empty());
        // Leaving project A stops its server only.
        pool.retain(|_, root| root.starts_with(&rb));
        assert!(pool.get(clangd, &ra).is_none());
        assert!(Arc::ptr_eq(&pool.get(clangd, &rb).unwrap(), &c3));
        // A server that died is replaced on the next use.
        c3.shutdown();
        assert!(pool.get(clangd, &rb).is_none());
        let c4 = pool.get_or_start(clangd, &rb, &found, &[], quiet()).unwrap();
        assert!(!Arc::ptr_eq(&c3, &c4) && c4.alive());
        pool.stop_all();
        assert!(pool.running(clangd).is_empty());
        c4.shutdown();
        c1.shutdown();
    }

    /// Open a file, wait for a diagnostic mentioning `needle`, then check
    /// hover, definition and completion at the given positions.
    #[allow(clippy::too_many_arguments)]
    fn round_trip(server_id: &str, root: &Path, file: &str, needle: &str, hover_at: (u32, u32), hover_has: &str, def_at: (u32, u32), def_file: &str, complete_at: (u32, u32), prefix: &str, complete_has: &str) {
        let server = by_id(server_id).unwrap();
        let (picked, lang) = for_path(file).unwrap();
        assert_eq!(picked.id, server_id);
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(found) = find(server, &[root, &repo]) else {
            eprintln!("{server_id} not installed; skipped");
            return;
        };
        let path = root.join(file);
        let text = fs::read_to_string(&path).unwrap();
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let sink: DiagSink = Arc::new(move |p, d| {
            let _ = tx.lock().unwrap().send((p, d));
        });
        let pool = Pool::new();
        let ws = workspace_root(server, &path, root);
        assert_eq!(ws, root);
        let c = pool.get_or_start(server, &ws, &found, &[], sink).unwrap_or_else(|e| panic!("{server_id} ({}) did not start: {e}", found.program.display()));
        c.sync(&path, lang, &text).unwrap();
        c.saved(&path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((p, d)) => {
                    if p == path && d.iter().any(|x| x.message.contains(needle)) {
                        break;
                    }
                    seen.push((p, d));
                }
                Err(_) => panic!("{server_id}: no diagnostic containing {needle:?}; got {seen:?}"),
            }
        }
        // Servers answer "not ready" (null / empty) while they load: retry for a while.
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(90);
            while !f() {
                assert!(Instant::now() < end, "{server_id}: {what} never arrived");
                std::thread::sleep(Duration::from_millis(500));
            }
        };
        until("hover", &|| c.hover(&path, hover_at.0, hover_at.1).ok().flatten().is_some_and(|h| h.contains(hover_has)));
        until("definition", &|| c.definition(&path, def_at.0, def_at.1).is_ok_and(|l| l.iter().any(|l| l.path.ends_with(def_file))));
        until("completion", &|| c.completion_for(&path, complete_at.0, complete_at.1, prefix).is_ok_and(|l| l.iter().any(|i| i.insert.starts_with(complete_has))));
        c.close(&path).unwrap();
        pool.stop_all();
    }

    /// Needs `rust-analyzer` and `cargo`. Run with
    /// `cargo test -p mn-lsp -- --ignored real_rust_analyzer`.
    #[test]
    #[ignore = "needs rust-analyzer; slow"]
    fn real_rust_analyzer() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n").unwrap();
        fs::write(root.join("src/util.rs"), "pub fn add_numbers(a: i32, b: i32) -> i32 {\n    a + b\n}\n").unwrap();
        fs::write(root.join("src/main.rs"), "mod util;\nfn main() {\n    let r = util::add_numbers(1, 2);\n    let s: i32 = \"text\";\n    println!(\"{r} {s}\");\n    util::add_n\n}\n").unwrap();
        round_trip("rust-analyzer", &root, "src/main.rs", "mismatched types", (2, 20), "add_numbers", (2, 20), "util.rs", (5, 15), "add_n", "add_numbers");
    }

    /// Needs `typescript-language-server` (on PATH or in this repository's
    /// `node_modules/.bin`) and a `typescript` it can load. Run with
    /// `cargo test -p mn-lsp -- --ignored real_typescript`.
    #[test]
    #[ignore = "needs typescript-language-server"]
    fn real_typescript_language_server() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::write(root.join("tsconfig.json"), "{\"compilerOptions\":{\"strict\":true,\"noEmit\":true},\"include\":[\"*.ts\"]}").unwrap();
        fs::write(root.join("util.ts"), "export function addNumbers(a: number, b: number): number {\n  return a + b;\n}\n").unwrap();
        fs::write(root.join("main.ts"), "import { addNumbers } from \"./util\";\nconst r: number = addNumbers(1, 2);\nconst s: number = \"text\";\nconsole.log(r, s, addNu);\n").unwrap();
        round_trip("typescript-language-server", &root, "main.ts", "not assignable", (1, 20), "addNumbers", (1, 20), "util.ts", (3, 23), "addNu", "addNumbers");
    }

    /// Needs `svelteserver`. Run with `cargo test -p mn-lsp -- --ignored real_svelte`.
    #[test]
    #[ignore = "needs svelte-language-server"]
    fn real_svelte_language_server() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        fs::write(root.join("package.json"), "{\"name\":\"probe\",\"type\":\"module\"}").unwrap();
        fs::write(root.join("util.ts"), "export function addNumbers(a: number, b: number): number {\n  return a + b;\n}\n").unwrap();
        fs::write(root.join("App.svelte"), "<script lang=\"ts\">\n  import { addNumbers } from \"./util\";\n  const r: number = addNumbers(1, 2);\n  const s: number = \"text\";\n  console.log(r, s, addNu);\n</script>\n\n<p>{r}</p>\n").unwrap();
        round_trip("svelte-language-server", &root, "App.svelte", "not assignable", (2, 22), "addNumbers", (2, 22), "util.ts", (4, 25), "addNu", "addNumbers");
    }
}
