//! Unified-diff parser shared by every engine (Git patch text, `jj diff
//! --git`, `fossil diff`).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub binary: bool,
    pub added: u32,
    pub removed: u32,
    pub hunks: Vec<Hunk>,
}

fn strip_prefix(p: &str) -> Option<String> {
    let p = p.split('\t').next().unwrap_or(p).trim_end();
    if p == "/dev/null" {
        return None;
    }
    Some(p.strip_prefix("a/").or_else(|| p.strip_prefix("b/")).unwrap_or(p).to_string())
}

fn hunk_start(header: &str) -> (u32, u32) {
    // @@ -a,b +c,d @@
    let mut old = 0;
    let mut new = 0;
    for tok in header.split_whitespace() {
        if let Some(r) = tok.strip_prefix('-') {
            old = r.split(',').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        } else if let Some(r) = tok.strip_prefix('+') {
            new = r.split(',').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
    }
    (old, new)
}

pub fn parse(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut cur: Option<FileDiff> = None;
    let (mut o, mut n) = (0u32, 0u32);
    let mut pending_old: Option<Option<String>> = None;
    let new_file = |path: String| FileDiff { path, old_path: None, binary: false, added: 0, removed: 0, hunks: vec![] };

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            files.extend(cur.take());
            // "a/x b/x": take the b side (paths with spaces: split at " b/").
            let path = rest.rsplit_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_else(|| rest.to_string());
            cur = Some(new_file(path));
            pending_old = None;
        } else if let Some(rest) = line.strip_prefix("Index: ") {
            files.extend(cur.take());
            cur = Some(new_file(rest.trim().to_string()));
            pending_old = None;
        } else if let Some(rest) = line.strip_prefix("--- ") {
            if cur.as_ref().is_none_or(|c| !c.hunks.is_empty()) {
                files.extend(cur.take());
                cur = Some(new_file(String::new()));
            }
            pending_old = Some(strip_prefix(rest));
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            let newp = strip_prefix(rest);
            if let Some(c) = cur.as_mut() {
                let old = pending_old.take().flatten();
                match newp {
                    Some(p) => {
                        if old.as_ref().is_some_and(|o| *o != p) {
                            c.old_path = old;
                        }
                        c.path = p;
                    }
                    None => {
                        if let Some(o) = old {
                            c.path = o;
                        }
                    }
                }
            }
        } else if line.starts_with("@@") {
            if let Some(c) = cur.as_mut() {
                (o, n) = hunk_start(line);
                c.hunks.push(Hunk { header: line.to_string(), lines: vec![] });
            }
        } else if line.starts_with("Binary files") || line == "GIT binary patch" || line.starts_with("cannot compute difference between binary files") {
            if let Some(c) = cur.as_mut() {
                c.binary = true;
            }
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            if let Some(c) = cur.as_mut() {
                c.old_path = Some(rest.to_string());
            }
        } else if let Some(c) = cur.as_mut() {
            let Some(h) = c.hunks.last_mut() else { continue };
            let (kind, body) = match line.as_bytes().first() {
                Some(b'+') => (LineKind::Add, &line[1..]),
                Some(b'-') => (LineKind::Remove, &line[1..]),
                Some(b' ') => (LineKind::Context, &line[1..]),
                None => (LineKind::Context, ""),
                _ => continue, // "\ No newline at end of file", fossil separators
            };
            // Wrapping: a hunk header can claim any start line (fuzzing found
            // `@@ -4294967295` overflowing); the numbers are display only.
            let dl = match kind {
                LineKind::Add => {
                    c.added += 1;
                    n = n.wrapping_add(1);
                    DiffLine { kind, old: None, new: Some(n.wrapping_sub(1)), text: body.into() }
                }
                LineKind::Remove => {
                    c.removed += 1;
                    o = o.wrapping_add(1);
                    DiffLine { kind, old: Some(o.wrapping_sub(1)), new: None, text: body.into() }
                }
                LineKind::Context => {
                    o = o.wrapping_add(1);
                    n = n.wrapping_add(1);
                    DiffLine { kind, old: Some(o.wrapping_sub(1)), new: Some(n.wrapping_sub(1)), text: body.into() }
                }
            };
            h.lines.push(dl);
        }
    }
    files.extend(cur);
    files.retain(|f| !f.path.is_empty());
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_style() {
        let t = "diff --git a/src/m.c b/src/m.c\nindex 1..2 100644\n--- a/src/m.c\n+++ b/src/m.c\n@@ -1,3 +1,3 @@ fn\n a\n-b\n+B\n c\n\\ No newline at end of file\ndiff --git a/new file.txt b/new file.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new file.txt\n@@ -0,0 +1,1 @@\n+x\n";
        let f = parse(t);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].path, "src/m.c");
        assert_eq!((f[0].added, f[0].removed), (1, 1));
        let l = &f[0].hunks[0].lines;
        assert_eq!(l[1].old, Some(2));
        assert_eq!(l[2].new, Some(2));
        assert_eq!(l[3].old, Some(3));
        assert_eq!(f[1].path, "new file.txt");
    }

    #[test]
    fn fossil_style() {
        let t = "Index: x.txt\n==================================================================\n--- x.txt\t\n+++ x.txt\t\n@@ -1,1 +1,2 @@\n x\n+y\n";
        let f = parse(t);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].path, "x.txt");
        assert_eq!(f[0].added, 1);
    }

    #[test]
    fn deletion_rename_binary() {
        let t = "diff --git a/old.txt b/old.txt\ndeleted file mode 100644\n--- a/old.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\ndiff --git a/a.bin b/a.bin\nBinary files a/a.bin and b/a.bin differ\ndiff --git a/x b/y\nsimilarity index 100%\nrename from x\nrename to y\n";
        let f = parse(t);
        assert_eq!(f[0].path, "old.txt");
        assert_eq!(f[0].removed, 1);
        assert!(f[1].binary);
        assert_eq!((f[2].path.as_str(), f[2].old_path.as_deref()), ("y", Some("x")));
    }
}
