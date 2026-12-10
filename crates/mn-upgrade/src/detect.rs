//! Is self-upgrade offered? Only when the open project is the app's own
//! source checkout AND the running executable was built from it: the project
//! has `src-tauri/tauri.conf.json` with this app's identifier, and the
//! executable is `<project>/target/[<triple>/]{debug,release}/makers-notebook`.
//! An installed package, an AppImage or a bundle never qualifies, whatever
//! project is open.

use serde::Serialize;
use std::path::{Component, Path, PathBuf};

/// `identifier` in `src-tauri/tauri.conf.json`.
pub const APP_IDENTIFIER: &str = "dev.makersnotebook.app";
/// File name of the app binary (the Cargo package name).
pub const APP_BIN: &str = "makers-notebook";
/// File name of the MCP bridge binary agent runs need.
pub const BRIDGE_BIN: &str = "mn-mcp-server";
pub const TAURI_CONF: &str = "src-tauri/tauri.conf.json";

/// A source checkout the running executable was built from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checkout {
    pub root: PathBuf,
    /// The app binary inside `target/`.
    pub exe: PathBuf,
    /// Where the bridge binary is built to (it may not exist yet).
    pub bridge: PathBuf,
    /// `debug` or `release`.
    pub profile: String,
    /// The target triple directory, when the build used `--target`.
    pub triple: Option<String>,
}

/// Why self-upgrade is not offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOffered {
    /// Only Linux is supported.
    Platform,
    /// A self-test or live-reload instance: only the main instance upgrades.
    Guest,
    /// Running from a bundle inside the target folder. (An installed package
    /// or a mounted AppImage is outside the project: `ExeNotFromProject`. The
    /// `APPIMAGE` variable is not used: a development build started from a
    /// terminal of some AppImage application inherits it.)
    Packaged,
    /// The project has no `src-tauri/tauri.conf.json`.
    NotAppSource,
    /// The project is a Tauri app, but a different one (or its config is unreadable).
    OtherApp(String),
    /// The running executable was not built from this project.
    ExeNotFromProject,
}

impl std::fmt::Display for NotOffered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotOffered::Platform => write!(f, "self-upgrade works on Linux only"),
            NotOffered::Guest => write!(f, "this is a self-test or live-reload instance; upgrade from the main window"),
            NotOffered::Packaged => write!(f, "this is a packaged build; packaged installs never replace themselves"),
            NotOffered::NotAppSource => write!(f, "the open project is not the source of Maker's Notebook"),
            NotOffered::OtherApp(why) => write!(f, "the open project is not the source of Maker's Notebook ({why})"),
            NotOffered::ExeNotFromProject => write!(f, "the running app was not built from this project's target folder"),
        }
    }
}

/// Everything the decision depends on. Paths must be absolute and canonical.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub root: &'a Path,
    pub exe: &'a Path,
    /// Contents of `<root>/src-tauri/tauri.conf.json`, when it exists.
    pub tauri_conf: Option<&'a str>,
    pub linux: bool,
    /// Started as a self-test or live-reload instance.
    pub guest: bool,
}

/// The decision, from facts alone.
pub fn decide(f: &Facts<'_>) -> Result<Checkout, NotOffered> {
    if !f.linux {
        return Err(NotOffered::Platform);
    }
    if f.guest {
        return Err(NotOffered::Guest);
    }
    let conf = f.tauri_conf.ok_or(NotOffered::NotAppSource)?;
    let conf: serde_json::Value = serde_json::from_str(conf).map_err(|e| NotOffered::OtherApp(format!("{TAURI_CONF}: {e}")))?;
    match conf.get("identifier").and_then(|v| v.as_str()) {
        Some(APP_IDENTIFIER) => {}
        Some(other) => return Err(NotOffered::OtherApp(format!("identifier is {other:?}"))),
        None => return Err(NotOffered::OtherApp("no identifier".into())),
    }
    let rel = f.exe.strip_prefix(f.root.join("target")).map_err(|_| NotOffered::ExeNotFromProject)?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_str().ok_or(NotOffered::ExeNotFromProject)?),
            _ => return Err(NotOffered::ExeNotFromProject),
        }
    }
    // A bundle (`target/release/bundle/appimage/…/usr/bin/makers-notebook`) is a package.
    if parts.contains(&"bundle") {
        return Err(NotOffered::Packaged);
    }
    let (triple, profile, name) = match parts.as_slice() {
        [profile, name] => (None, *profile, *name),
        [triple, profile, name] => (Some(*triple), *profile, *name),
        _ => return Err(NotOffered::ExeNotFromProject),
    };
    if !matches!(profile, "debug" | "release") || name != APP_BIN {
        return Err(NotOffered::ExeNotFromProject);
    }
    let dir = f.exe.parent().ok_or(NotOffered::ExeNotFromProject)?;
    Ok(Checkout { root: f.root.to_path_buf(), exe: f.exe.to_path_buf(), bridge: dir.join(BRIDGE_BIN), profile: profile.to_string(), triple: triple.map(str::to_string) })
}

/// [`decide`] for a real project folder and executable path. `exe` is the
/// path the process was started from (captured at start: after a rebuild
/// `/proc/self/exe` no longer names a file).
pub fn detect(root: &Path, exe: &Path, guest: bool) -> Result<Checkout, NotOffered> {
    let root = root.canonicalize().map_err(|_| NotOffered::NotAppSource)?;
    // The file may be gone for a moment during a build: resolve its folder instead.
    let exe = match (exe.parent().and_then(|d| d.canonicalize().ok()), exe.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => return Err(NotOffered::ExeNotFromProject),
    };
    let conf = std::fs::read_to_string(root.join(TAURI_CONF)).ok();
    decide(&Facts { root: &root, exe: &exe, tauri_conf: conf.as_deref(), linux: cfg!(target_os = "linux"), guest })
}

/// The build this repository uses when `.maker/config.json` has no
/// `upgrade.commands`: the app with its frontend embedded, then the bridge.
pub fn default_commands(c: &Checkout) -> Vec<String> {
    let target = c.triple.as_ref().map(|t| format!(" --target {t}")).unwrap_or_default();
    let (tauri, cargo) = if c.profile == "release" { ("", " --release") } else { (" --debug", "") };
    vec![format!("npx tauri build{tauri} --no-bundle{target}"), format!("cargo build{cargo} -p mn-mcp{target}")]
}

/// Command line of a live-reload session when the config names none.
pub const DEFAULT_LIVE_COMMAND: &str = "npx tauri dev";

/// Files whose change can change the build or what the checks say. Notes and
/// lock files (which a check run may itself rewrite) are left out.
const SOURCE_EXT: [&str; 9] = ["rs", "ts", "js", "svelte", "css", "html", "json", "toml", "py"];
const SKIP_DIRS: [&str; 8] = ["target", "node_modules", "dist", "dist-web", "dist-packages", "gen", "out", "__pycache__"];
/// Entries looked at before giving up (a checkout has a few thousand).
const MAX_WALK: usize = 60_000;

/// The most recently modified source file of the checkout: `(unix ms, path
/// relative to the root)`. Used to say "changed since the checks last ran".
/// Build output, dependencies and dot-folders are not looked at.
pub fn latest_source_change(root: &Path) -> Option<(u64, String)> {
    let mut best: Option<(u64, PathBuf)> = None;
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_WALK {
                break;
            }
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_ref()) {
                    stack.push(e.path());
                }
            } else if ft.is_file() && Path::new(name.as_ref()).extension().and_then(|x| x.to_str()).is_some_and(|x| SOURCE_EXT.contains(&x)) {
                let Some(ms) = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64) else { continue };
                if best.as_ref().is_none_or(|(b, _)| ms > *b) {
                    best = Some((ms, e.path()));
                }
            }
        }
    }
    best.map(|(ms, p)| (ms, p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = r#"{"productName":"Maker's Notebook","identifier":"dev.makersnotebook.app"}"#;

    fn facts<'a>(root: &'a Path, exe: &'a Path) -> Facts<'a> {
        Facts { root, exe, tauri_conf: Some(CONF), linux: true, guest: false }
    }

    #[test]
    fn a_debug_build_run_from_its_own_checkout_qualifies() {
        let root = Path::new("/home/u/makers-notebook");
        let c = decide(&facts(root, Path::new("/home/u/makers-notebook/target/debug/makers-notebook"))).unwrap();
        assert_eq!(c.profile, "debug");
        assert_eq!(c.triple, None);
        assert_eq!(c.bridge, Path::new("/home/u/makers-notebook/target/debug/mn-mcp-server"));
        assert_eq!(default_commands(&c), ["npx tauri build --debug --no-bundle", "cargo build -p mn-mcp"]);

        let c = decide(&facts(root, Path::new("/home/u/makers-notebook/target/release/makers-notebook"))).unwrap();
        assert_eq!(default_commands(&c), ["npx tauri build --no-bundle", "cargo build --release -p mn-mcp"]);

        let c = decide(&facts(root, Path::new("/home/u/makers-notebook/target/x86_64-unknown-linux-gnu/debug/makers-notebook"))).unwrap();
        assert_eq!(c.triple.as_deref(), Some("x86_64-unknown-linux-gnu"));
        assert_eq!(default_commands(&c)[1], "cargo build -p mn-mcp --target x86_64-unknown-linux-gnu");
    }

    #[test]
    fn packaged_installs_are_never_offered() {
        let root = Path::new("/home/u/makers-notebook");
        // Installed binary, with the source open as the project.
        for exe in ["/usr/bin/makers-notebook", "/opt/makers-notebook/makers-notebook", "/tmp/.mount_MakersAbC/usr/bin/makers-notebook", "/home/u/.local/bin/makers-notebook"] {
            assert_eq!(decide(&facts(root, Path::new(exe))), Err(NotOffered::ExeNotFromProject), "{exe}");
        }
        // A bundle built inside the checkout is still a package.
        let bundle = "/home/u/makers-notebook/target/release/bundle/appimage/Makers.AppDir/usr/bin/makers-notebook";
        assert_eq!(decide(&facts(root, Path::new(bundle))), Err(NotOffered::Packaged));
        assert_eq!(decide(&facts(root, Path::new("/home/u/makers-notebook/target/bundle/release/makers-notebook"))), Err(NotOffered::Packaged));
    }

    #[test]
    fn the_executable_must_come_from_this_projects_target_folder() {
        let root = Path::new("/home/u/makers-notebook");
        for exe in [
            "/home/u/other-checkout/target/debug/makers-notebook",
            "/home/u/makers-notebook/makers-notebook",
            "/home/u/makers-notebook/target/makers-notebook",
            "/home/u/makers-notebook/target/debug/deps/makers-notebook",
            "/home/u/makers-notebook/target/debug/deps/makers_notebook_lib-0123456789abcdef",
            "/home/u/makers-notebook/target/debug/mn-mcp-server",
            "/home/u/makers-notebook/target/tmp/makers-notebook",
            "/home/u/makers-notebook/target/a/b/debug/makers-notebook",
            "/home/u/makers-notebook-2/target/debug/makers-notebook",
            "/home/u/makers-notebook/targets/debug/makers-notebook",
        ] {
            assert_eq!(decide(&facts(root, Path::new(exe))), Err(NotOffered::ExeNotFromProject), "{exe}");
        }
    }

    #[test]
    fn the_project_must_be_this_apps_source() {
        let root = Path::new("/home/u/blinky");
        let exe = Path::new("/home/u/blinky/target/debug/makers-notebook");
        assert_eq!(decide(&Facts { tauri_conf: None, ..facts(root, exe) }), Err(NotOffered::NotAppSource));
        let other = r#"{"identifier":"com.example.other"}"#;
        assert!(matches!(decide(&Facts { tauri_conf: Some(other), ..facts(root, exe) }), Err(NotOffered::OtherApp(_))));
        assert!(matches!(decide(&Facts { tauri_conf: Some("{}"), ..facts(root, exe) }), Err(NotOffered::OtherApp(_))));
        assert!(matches!(decide(&Facts { tauri_conf: Some("not json"), ..facts(root, exe) }), Err(NotOffered::OtherApp(_))));
        assert!(matches!(decide(&Facts { tauri_conf: Some(r#"{"identifier":7}"#), ..facts(root, exe) }), Err(NotOffered::OtherApp(_))));
    }

    #[test]
    fn other_platforms_and_guest_instances_are_refused_first() {
        let root = Path::new("/home/u/makers-notebook");
        let exe = Path::new("/home/u/makers-notebook/target/debug/makers-notebook");
        assert_eq!(decide(&Facts { linux: false, ..facts(root, exe) }), Err(NotOffered::Platform));
        assert_eq!(decide(&Facts { guest: true, ..facts(root, exe) }), Err(NotOffered::Guest));
        for n in [NotOffered::Platform, NotOffered::Guest, NotOffered::Packaged, NotOffered::NotAppSource, NotOffered::OtherApp("x".into()), NotOffered::ExeNotFromProject] {
            assert!(!n.to_string().is_empty());
        }
    }

    #[test]
    fn detect_reads_the_real_folder() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let exe = root.join("target/debug").join(APP_BIN);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"bin").unwrap();
        // No tauri.conf.json: any project that happens to have a target folder.
        assert_eq!(detect(&root, &exe, false), Err(NotOffered::NotAppSource));
        std::fs::create_dir_all(root.join("src-tauri")).unwrap();
        std::fs::write(root.join(TAURI_CONF), CONF).unwrap();
        if cfg!(target_os = "linux") {
            let c = detect(&root, &exe, false).unwrap();
            assert_eq!((c.root.as_path(), c.exe.as_path()), (root.as_path(), exe.as_path()));
            // The binary may be missing while a build replaces it.
            std::fs::remove_file(&exe).unwrap();
            assert!(detect(&root, &exe, false).is_ok());
            // Through a symlinked project path the answer is the same.
            #[cfg(unix)]
            {
                let link = d.path().join("link");
                std::os::unix::fs::symlink(&root, &link).unwrap();
                assert_eq!(detect(&link, &exe, false).unwrap().root, root);
                assert!(detect(&root, &link.join("target/debug").join(APP_BIN), false).is_ok());
            }
            assert_eq!(detect(&root, &exe, true), Err(NotOffered::Guest));
            assert_eq!(detect(&root, Path::new("/usr/bin/makers-notebook"), false), Err(NotOffered::ExeNotFromProject));
        } else {
            assert!(detect(&root, &exe, false).is_err());
        }
        assert_eq!(detect(&root.join("missing"), &exe, false), Err(NotOffered::NotAppSource));
    }

    #[test]
    fn latest_source_change_skips_build_output() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert_eq!(latest_source_change(root), None);
        for (rel, text) in [("src/a.ts", "a"), ("crates/x/src/lib.rs", "b"), ("target/debug/new.rs", "c"), ("node_modules/p/i.js", "d"), (".maker/cache/x.json", "e"), ("notes.bin", "f")] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for rel in ["src/a.ts", "notes.bin"] {
            std::fs::File::options().write(true).open(root.join(rel)).unwrap().set_modified(old).unwrap();
        }
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        for rel in ["target/debug/new.rs", "node_modules/p/i.js", ".maker/cache/x.json", "notes.bin"] {
            std::fs::File::options().write(true).open(root.join(rel)).unwrap().set_modified(newer).unwrap();
        }
        let (ms, path) = latest_source_change(root).unwrap();
        assert_eq!(path, "crates/x/src/lib.rs");
        assert!(ms > 0);
    }
}
