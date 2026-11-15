//! Path-based multi-VCS routing (`.maker/vcs_routing.json`, roadmap §3.10.1)
//! and coordinated commits across engines (§3.10.6).
//!
//! Each route is a separate repository rooted at `<project>/<path>`. The
//! most specific route owns a file. Parent engines are told to ignore child
//! route directories through local, untracked settings, so no engine ever
//! records another engine's files or metadata.
//!
//! A coordinated commit is not atomic across engines (no common transaction
//! exists). It preflights every route, then commits route by route and
//! reports each result; a failure stops nothing already committed.

use crate::adapter::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const FILE: &str = ".maker/vcs_routing.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// Directory relative to the project root; `""` is the root.
    pub path: String,
    pub engine: Engine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Routing {
    pub routes: Vec<Route>,
}

fn norm(p: &str) -> String {
    p.trim().trim_matches('/').replace('\\', "/")
}

impl Routing {
    /// Load the routing file, or infer one route from the root's own repo.
    pub fn load(root: &Path) -> Result<Self> {
        match std::fs::read_to_string(root.join(FILE)) {
            Ok(t) => {
                let r: Routing = serde_json::from_str(&t).map_err(|e| AdapterError::Invalid(format!("{FILE}: {e}")))?;
                r.validated()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Routing {
                routes: Engine::detect(root).map(|engine| Route { path: String::new(), engine }).into_iter().collect(),
            }),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let r = self.clone().validated()?;
        std::fs::create_dir_all(root.join(".maker"))?;
        let mut text = serde_json::to_string_pretty(&r).expect("serializes");
        text.push('\n');
        std::fs::write(root.join(FILE), text)?;
        Ok(())
    }

    pub fn validated(mut self) -> Result<Self> {
        for r in &mut self.routes {
            r.path = norm(&r.path);
            if !r.path.is_empty() {
                validate_paths(std::slice::from_ref(&r.path))?;
            }
            if r.path == ".maker" || r.path.starts_with(".maker/") {
                return Err(AdapterError::Invalid(".maker cannot be a route".into()));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for r in &self.routes {
            if !seen.insert(r.path.as_str()) {
                return Err(AdapterError::Invalid(format!("duplicate route {:?}", r.path)));
            }
        }
        // Most specific first.
        self.routes.sort_by(|a, b| b.path.len().cmp(&a.path.len()).then(a.path.cmp(&b.path)));
        Ok(self)
    }

    fn contains(dir: &str, file: &str) -> bool {
        dir.is_empty() || file == dir || file.starts_with(&format!("{dir}/"))
    }

    /// The route owning a project-relative file.
    pub fn route_for(&self, file: &str) -> Option<&Route> {
        let f = norm(file);
        self.routes.iter().find(|r| Self::contains(&r.path, &f))
    }

    /// Child routes nested inside `parent`, as paths relative to `parent`.
    fn children(&self, parent: &Route) -> Vec<String> {
        self.routes
            .iter()
            .filter(|c| c.path != parent.path && Self::contains(&parent.path, &c.path))
            .map(|c| {
                if parent.path.is_empty() {
                    c.path.clone()
                } else {
                    c.path[parent.path.len() + 1..].to_string()
                }
            })
            .collect()
    }

    pub fn dir(&self, root: &Path, r: &Route) -> PathBuf {
        if r.path.is_empty() { root.to_path_buf() } else { root.join(&r.path) }
    }

    /// Create missing repositories and write the isolation rules.
    pub fn ensure(&self, root: &Path) -> Result<()> {
        for r in &self.routes {
            let dir = self.dir(root, r);
            match Engine::detect(&dir) {
                Some(e) if e == r.engine => {}
                Some(e) => {
                    return Err(AdapterError::Invalid(format!("{} already has a {} repository", dir.display(), e.name())))
                }
                None => init(&dir, r.engine)?,
            }
        }
        for r in &self.routes {
            let kids = self.children(r);
            let dir = self.dir(root, r);
            match r.engine {
                Engine::Git => {
                    let mut pats: Vec<String> = kids.iter().map(|k| format!("/{k}/")).collect();
                    pats.extend([".jj/".to_string(), ".fslckout".into(), "_FOSSIL_".into(), "*.fossil".into(), ".hg/".into(), ".sl/".into()]);
                    crate::git::exclude(&dir, &pats)?;
                }
                Engine::Jj => {
                    let mut set = String::from("all()");
                    for k in &kids {
                        set.push_str(&format!(" ~ root:\"{}\"", k.replace('"', "\\\"")));
                    }
                    set.push_str(" ~ glob:\"**/*.fossil\" ~ root-glob:\".fslckout\"");
                    // `jj config set` takes a TOML value; a JSON string is valid TOML.
                    let value = serde_json::to_string(&set).expect("string serializes");
                    run_tool("jj", &dir, &["config", "set", "--repo", "snapshot.auto-track", &value])?;
                }
                Engine::Fossil => {
                    let mut globs: Vec<String> = kids.iter().map(|k| format!("{k}/*")).collect();
                    globs.extend([".jj/*".to_string(), ".git/*".into(), ".git".into(), ".hg/*".into(), ".sl/*".into()]);
                    run_tool("fossil", &dir, &["settings", "ignore-glob", &globs.join(",")])?;
                }
                Engine::Mercurial | Engine::Sapling => {
                    // Mercurial reads .hgignore; Sapling reads .gitignore. A
                    // managed block keeps the user's own patterns.
                    let mut pats: Vec<String> = kids.iter().map(|k| format!("{k}/")).collect();
                    pats.extend([".git/".to_string(), ".jj/".into(), ".fslckout".into(), "_FOSSIL_".into(), "*.fossil".into()]);
                    let (file, header) = if r.engine == Engine::Mercurial { (".hgignore", "syntax: glob\n") } else { (".gitignore", "") };
                    let path = dir.join(file);
                    let old = std::fs::read_to_string(&path).unwrap_or_default();
                    let keep: String = match (old.find("# >>> maker's notebook routes"), old.find("# <<< maker's notebook routes")) {
                        (Some(a), Some(b)) => format!("{}{}", &old[..a], old[b + "# <<< maker's notebook routes".len()..].trim_start_matches('\n')),
                        _ => old,
                    };
                    let block = format!("# >>> maker's notebook routes\n{header}{}\n# <<< maker's notebook routes\n", pats.join("\n"));
                    std::fs::write(&path, format!("{}{block}", if keep.is_empty() || keep.ends_with('\n') { keep } else { format!("{keep}\n") }))?;
                }
            }
        }
        Ok(())
    }

    pub fn open(&self, root: &Path, r: &Route) -> Result<Box<dyn Vcs>> {
        open_as(&self.dir(root, r), r.engine)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteChanges {
    pub route: Route,
    /// Paths are project-relative.
    pub changes: Vec<FileChange>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RouteResult {
    Committed { id: String },
    Skipped,
    Failed { error: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct CoordinatedCommit {
    pub route: Route,
    pub result: RouteResult,
}

fn project_path(r: &Route, p: &str) -> String {
    if r.path.is_empty() { p.to_string() } else { format!("{}/{}", r.path, p) }
}

pub fn changes_all(root: &Path, routing: &Routing) -> Vec<RouteChanges> {
    routing
        .routes
        .iter()
        .map(|r| match routing.open(root, r).and_then(|v| v.changes()) {
            Ok(ch) => RouteChanges {
                route: r.clone(),
                changes: ch
                    .into_iter()
                    .map(|mut c| {
                        c.path = project_path(r, &c.path);
                        c
                    })
                    // Belt and braces: drop anything a child route owns.
                    .filter(|c| routing.route_for(&c.path).is_some_and(|o| o.path == r.path))
                    .collect(),
                error: None,
            },
            Err(e) => RouteChanges { route: r.clone(), changes: vec![], error: Some(e.to_string()) },
        })
        .collect()
}

/// Commit every route that has changes, with the same message.
pub fn commit_all(root: &Path, routing: &Routing, message: &str) -> Result<Vec<CoordinatedCommit>> {
    if message.trim().is_empty() {
        return Err(AdapterError::Invalid("empty commit message".into()));
    }
    // Preflight: every route must open before anything is committed.
    let mut opened = Vec::new();
    for r in &routing.routes {
        opened.push((r.clone(), routing.open(root, r)?));
    }
    let mut out = Vec::new();
    for (r, v) in opened {
        let result = match v.changes() {
            Ok(ch) if ch.is_empty() => RouteResult::Skipped,
            Ok(_) => match v.commit(message, &CommitScope::All) {
                Ok(id) => RouteResult::Committed { id },
                Err(e) => RouteResult::Failed { error: e.to_string() },
            },
            Err(e) => RouteResult::Failed { error: e.to_string() },
        };
        out.push(CoordinatedCommit { route: r, result });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn tools() -> bool {
        Command::new("jj").arg("--version").output().is_ok() && Command::new("fossil").arg("version").output().is_ok()
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn git_files(dir: &Path) -> Vec<String> {
        let repo = git2::Repository::open(dir).unwrap();
        let tree = repo.head().unwrap().peel_to_tree().unwrap();
        let mut out = vec![];
        tree.walk(git2::TreeWalkMode::PreOrder, |base, e| {
            if e.kind() == Some(git2::ObjectType::Blob) {
                out.push(format!("{base}{}", e.name().unwrap()));
            }
            git2::TreeWalkResult::Ok
        })
        .unwrap();
        out
    }

    fn jj_files(dir: &Path) -> Vec<String> {
        let t = run_tool("jj", dir, &["--no-pager", "file", "list", "-r", "@-"]).unwrap();
        t.lines().map(String::from).collect()
    }

    fn fossil_files(dir: &Path) -> Vec<String> {
        let t = run_tool("fossil", dir, &["ls"]).unwrap();
        t.lines().map(|l| l.trim().to_string()).collect()
    }

    #[test]
    fn routing_matches_most_specific() {
        let r = Routing {
            routes: vec![
                Route { path: "".into(), engine: Engine::Git },
                Route { path: "fw/".into(), engine: Engine::Jj },
                Route { path: "fw/vendor".into(), engine: Engine::Fossil },
            ],
        }
        .validated()
        .unwrap();
        assert_eq!(r.route_for("fw/main.c").unwrap().engine, Engine::Jj);
        assert_eq!(r.route_for("fw/vendor/x.h").unwrap().engine, Engine::Fossil);
        assert_eq!(r.route_for("fwx/a").unwrap().engine, Engine::Git, "prefix must end at a path boundary");
        let mut kids = r.children(&r.routes[2]);
        kids.sort();
        assert_eq!(kids, vec!["fw", "fw/vendor"]);
        assert!(Routing { routes: vec![Route { path: "../x".into(), engine: Engine::Git }] }.validated().is_err());
        assert!(Routing { routes: vec![Route { path: ".maker".into(), engine: Engine::Git }] }.validated().is_err());
    }

    /// Git at the root, jj for firmware, Fossil for CAD. One coordinated
    /// commit; each engine's commit holds only its own files.
    #[test]
    fn git_root_with_jj_and_fossil_children() {
        crate::adapter::isolate_tool_config();
        if !tools() {
            eprintln!("jj/fossil not installed; skipping");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let routing = Routing {
            routes: vec![
                Route { path: "".into(), engine: Engine::Git },
                Route { path: "firmware".into(), engine: Engine::Jj },
                Route { path: "cad".into(), engine: Engine::Fossil },
            ],
        };
        routing.save(root).unwrap();
        let routing = Routing::load(root).unwrap();
        routing.ensure(root).unwrap();
        run_tool("jj", &root.join("firmware"), &["config", "set", "--repo", "user.name", "T"]).unwrap();
        run_tool("jj", &root.join("firmware"), &["config", "set", "--repo", "user.email", "t@x"]).unwrap();

        write(root, "notes/readme.md", "# notes\n");
        write(root, "firmware/main.ino", "void setup(){}\n");
        write(root, "cad/case.scad", "cube(10);\n");

        let ch = changes_all(root, &routing);
        let by = |e: Engine| ch.iter().find(|c| c.route.engine == e).unwrap();
        let paths = |e: Engine| by(e).changes.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
        assert!(ch.iter().all(|c| c.error.is_none()), "{ch:?}");
        assert!(paths(Engine::Git).iter().all(|p| !p.starts_with("firmware") && !p.starts_with("cad")), "{:?}", paths(Engine::Git));
        assert!(paths(Engine::Git).contains(&"notes/readme.md".to_string()));
        assert_eq!(paths(Engine::Jj), vec!["firmware/main.ino"]);
        assert_eq!(paths(Engine::Fossil), vec!["cad/case.scad"]);

        let res = commit_all(root, &routing, "coordinated").unwrap();
        assert!(res.iter().all(|r| matches!(r.result, RouteResult::Committed { .. })), "{res:?}");

        let g = git_files(root);
        assert!(g.iter().all(|f| !f.starts_with("firmware/") && !f.starts_with("cad/")), "git holds child files: {g:?}");
        assert!(g.contains(&".maker/vcs_routing.json".to_string()) && g.contains(&"notes/readme.md".to_string()));
        assert_eq!(jj_files(&root.join("firmware")), vec!["main.ino"]);
        assert_eq!(fossil_files(&root.join("cad")), vec!["case.scad"]);

        // Second round: nothing changed anywhere but firmware.
        write(root, "firmware/main.ino", "void setup(){}\nvoid loop(){}\n");
        let res = commit_all(root, &routing, "fw only").unwrap();
        let st = |e: Engine| &res.iter().find(|r| r.route.engine == e).unwrap().result;
        assert!(matches!(st(Engine::Git), RouteResult::Skipped));
        assert!(matches!(st(Engine::Fossil), RouteResult::Skipped));
        assert!(matches!(st(Engine::Jj), RouteResult::Committed { .. }));
    }

    /// jj at the root with a Git child: jj must not snapshot the child.
    #[test]
    fn jj_root_with_git_and_fossil_children() {
        crate::adapter::isolate_tool_config();
        if !tools() {
            eprintln!("jj/fossil not installed; skipping");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let routing = Routing {
            routes: vec![
                Route { path: "".into(), engine: Engine::Jj },
                Route { path: "pcb".into(), engine: Engine::Git },
                Route { path: "lab/notes".into(), engine: Engine::Fossil },
            ],
        }
        .validated()
        .unwrap();
        routing.ensure(root).unwrap();
        run_tool("jj", root, &["config", "set", "--repo", "user.name", "T"]).unwrap();
        run_tool("jj", root, &["config", "set", "--repo", "user.email", "t@x"]).unwrap();
        write(root, "src/a.c", "int a;\n");
        write(root, "pcb/board.kicad_pcb", "(kicad_pcb)\n");
        write(root, "lab/notes/day1.md", "day 1\n");
        write(root, "lab/other.md", "jj owns this\n");
        let res = commit_all(root, &routing, "init").unwrap();
        assert!(res.iter().all(|r| matches!(r.result, RouteResult::Committed { .. })), "{res:?}");
        let mut jf = jj_files(root);
        jf.sort();
        assert_eq!(jf, vec!["lab/other.md", "src/a.c"], "jj snapshotted a child route");
        assert_eq!(git_files(&root.join("pcb")), vec!["board.kicad_pcb"]);
        assert_eq!(fossil_files(&root.join("lab/notes")), vec!["day1.md"]);
    }
}
