//! Payload assembly: the exact, inspectable thing a provider receives.

use crate::context::{context_slice, Radius};
use crate::policy::{has_encrypted_tag, Policy, Refusal};
use crate::scan::{Finding, Redactor};
use crate::estimate_tokens;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    File,
    Selection,
    Diff,
    SerialLog,
    Note,
    Text,
}

/// What the UI/orchestrator asks to include. Content is optional for `File`
/// (read from disk through the firewall); other kinds carry their own text.
#[derive(Debug, Clone, Deserialize)]
pub struct ItemRequest {
    pub kind: ItemKind,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    /// 1-based cursor line for `line`/`block` radius.
    #[serde(default)]
    pub cursor_line: Option<usize>,
    /// Overrides the project's default radius.
    #[serde(default)]
    pub radius: Option<Radius>,
    /// Open editor files, used when the radius is `open_files`.
    #[serde(default)]
    pub open_files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Escape,
    HardDeny,
    Denied,
    NotAllowed,
    Encrypted,
    Binary,
    TooLarge,
    Unreadable,
    /// The user clicked "block this item" in the inspector.
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockReason {
    pub kind: BlockKind,
    pub message: String,
}

impl From<Refusal> for BlockReason {
    fn from(r: Refusal) -> Self {
        let kind = match &r {
            Refusal::Escape(_) => BlockKind::Escape,
            Refusal::HardDeny(_) => BlockKind::HardDeny,
            Refusal::Denied(_) => BlockKind::Denied,
            Refusal::NotAllowed(_) => BlockKind::NotAllowed,
            Refusal::Encrypted(_) => BlockKind::Encrypted,
            Refusal::Binary(_) => BlockKind::Binary,
            Refusal::TooLarge(_) => BlockKind::TooLarge,
            Refusal::Io(_) => BlockKind::Unreadable,
        };
        BlockReason { kind, message: r.to_string() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PayloadItem {
    pub id: String,
    pub kind: ItemKind,
    /// Project-relative path, when the item came from a file.
    pub source: Option<String>,
    /// Masked text. Empty when `blocked` is set: blocked content is dropped, not hidden.
    pub content: String,
    pub tokens_estimate: u32,
    pub blocked: Option<BlockReason>,
    pub findings: Vec<Finding>,
    /// Matches a `local_only` rule: never eligible for a cloud destination.
    pub local_only: bool,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

/// Typed refusal used by the failover layer: a request that fails this check
/// for `Cloud` must never be replayed on any cloud provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrivacyError {
    #[error("cloud providers are disabled for this project (ai.cloud_allowed = false)")]
    CloudDisabled,
    #[error("local-only content cannot be sent to a cloud provider: {}", .items.join(", "))]
    LocalOnly { items: Vec<String> },
}

#[derive(Debug, Clone, Serialize)]
pub struct Payload {
    pub items: Vec<PayloadItem>,
    pub destination: Destination,
    pub total_tokens: u32,
    /// Whether this payload may go to a cloud provider (independent of `destination`).
    pub cloud_eligible: bool,
    pub cloud_error: Option<PrivacyError>,
    cloud_allowed: bool,
}

impl Payload {
    /// Run every request through the firewall: path policy, read, `#encrypted`
    /// refusal, radius slicing, secret masking. Blocked items stay in the list
    /// (with a reason and no content) so the inspector can show them.
    pub fn assemble(root: &Path, policy: &Policy, requests: &[ItemRequest], destination: Destination) -> Payload {
        let mut red = Redactor::new(policy.entropy_threshold);
        let mut items: Vec<PayloadItem> = Vec::new();
        for req in requests {
            let radius = req.radius.unwrap_or(policy.radius);
            items.push(build_item(root, policy, &mut red, req, radius, req.path.as_deref(), req.content.clone(), items.len()));
            if radius == Radius::OpenFiles && req.kind == ItemKind::File {
                let mut seen: Vec<String> = items.iter().filter_map(|i| i.source.clone()).collect();
                for f in &req.open_files {
                    let norm = f.replace('\\', "/");
                    let norm = norm.trim_start_matches("./").to_string();
                    if seen.contains(&norm) {
                        continue;
                    }
                    seen.push(norm);
                    let sub = ItemRequest { kind: ItemKind::File, path: Some(f.clone()), content: None, cursor_line: None, radius: Some(Radius::File), open_files: vec![] };
                    items.push(build_item(root, policy, &mut red, &sub, Radius::File, Some(f), None, items.len()));
                }
            }
        }
        let mut p = Payload { items, destination, total_tokens: 0, cloud_eligible: true, cloud_error: None, cloud_allowed: policy.cloud_allowed };
        p.refresh();
        p
    }

    fn refresh(&mut self) {
        self.total_tokens = self.items.iter().filter(|i| i.blocked.is_none()).map(|i| i.tokens_estimate).sum();
        self.cloud_error = self.eligibility(Destination::Cloud).err();
        self.cloud_eligible = self.cloud_error.is_none();
    }

    /// "Block this item" in the inspector. Returns false for an unknown id.
    pub fn drop_item(&mut self, id: &str) -> bool {
        let Some(it) = self.items.iter_mut().find(|i| i.id == id) else { return false };
        if it.blocked.is_none() {
            it.blocked = Some(BlockReason { kind: BlockKind::User, message: "blocked by user".into() });
        }
        it.content.clear();
        it.findings.clear();
        it.tokens_estimate = 0;
        self.refresh();
        true
    }

    pub fn set_destination(&mut self, destination: Destination) {
        self.destination = destination;
    }

    /// Can this payload go to `dest`? Only unblocked items count.
    pub fn eligibility(&self, dest: Destination) -> Result<(), PrivacyError> {
        if dest == Destination::Local {
            return Ok(());
        }
        if !self.cloud_allowed {
            return Err(PrivacyError::CloudDisabled);
        }
        let items: Vec<String> = self
            .items
            .iter()
            .filter(|i| i.blocked.is_none() && i.local_only)
            .map(|i| i.source.clone().unwrap_or_else(|| i.id.clone()))
            .collect();
        if items.is_empty() {
            Ok(())
        } else {
            Err(PrivacyError::LocalOnly { items })
        }
    }

    /// Final text for the provider at the payload's destination.
    pub fn render(&self) -> Result<String, PrivacyError> {
        self.render_for(self.destination)
    }

    /// Render for an explicit destination (the failover layer checks each candidate).
    pub fn render_for(&self, dest: Destination) -> Result<String, PrivacyError> {
        self.eligibility(dest)?;
        let mut out = String::new();
        for it in self.items.iter().filter(|i| i.blocked.is_none()) {
            if !out.is_empty() {
                out.push('\n');
            }
            let label = match (&it.source, it.start_line, it.end_line) {
                (Some(s), Some(a), Some(b)) => format!("{s}:{a}-{b}"),
                (Some(s), _, _) => s.clone(),
                _ => String::new(),
            };
            let kind = serde_json::to_value(it.kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            out.push_str(&format!("--- {kind} {label} ---\n{}\n", it.content));
        }
        Ok(out)
    }
}

fn blocked(id: String, kind: ItemKind, source: Option<String>, r: Refusal, local_only: bool) -> PayloadItem {
    PayloadItem { id, kind, source, content: String::new(), tokens_estimate: 0, blocked: Some(r.into()), findings: vec![], local_only, start_line: None, end_line: None }
}

#[allow(clippy::too_many_arguments)]
fn build_item(
    root: &Path,
    policy: &Policy,
    red: &mut Redactor,
    req: &ItemRequest,
    radius: Radius,
    path: Option<&str>,
    content: Option<String>,
    index: usize,
) -> PayloadItem {
    let id = format!("item-{}", index + 1);
    // 1. path policy (also for supplied content: an unsaved buffer of .env is still .env)
    let mut source = None;
    let mut local_only = false;
    let mut text = content;
    if let Some(p) = path {
        if text.is_some() {
            match policy.resolve(root, p) {
                Ok((norm, _)) => source = Some(norm),
                Err(r) => return blocked(id, req.kind, Some(p.to_string()), r, false),
            }
        } else {
            match policy.read_allowed(root, p) {
                Ok((norm, t)) => {
                    source = Some(norm);
                    text = Some(t);
                }
                Err(r) => return blocked(id, req.kind, Some(p.to_string()), r, policy.is_local_only(p)),
            }
        }
        local_only = source.as_deref().is_some_and(|s| policy.is_local_only(s));
    }
    let Some(text) = text else {
        let msg = format!("{:?} item has no content", req.kind);
        return blocked(id, req.kind, source, Refusal::Io(msg), local_only);
    };
    // 2. `#encrypted` anywhere in what we are about to send
    if has_encrypted_tag(&text) {
        let label = source.clone().unwrap_or_else(|| id.clone());
        return blocked(id, req.kind, source, Refusal::Encrypted(label), local_only);
    }
    // 3. radius (files only; selections/diffs/logs are sent as given)
    let (mut body, mut start, mut end) = (text, None, None);
    if req.kind == ItemKind::File && radius != Radius::File && radius != Radius::OpenFiles {
        if let Some(cur) = req.cursor_line {
            let s = context_slice(&body, cur, radius);
            start = Some(s.start_line);
            end = Some(s.end_line);
            body = s.content;
        }
    }
    // 4. mask secrets, then cap the size
    let scanned = red.scan(&body);
    let mut masked = scanned.masked;
    if masked.len() > policy.max_item_bytes {
        let mut cut = policy.max_item_bytes;
        while !masked.is_char_boundary(cut) {
            cut -= 1;
        }
        masked.truncate(cut);
        masked.push_str("\n[truncated]");
    }
    let tokens_estimate = estimate_tokens(&masked);
    PayloadItem { id, kind: req.kind, source, content: masked, tokens_estimate, blocked: None, findings: scanned.findings, local_only, start_line: start, end_line: end }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Boundary;
    use std::fs;

    fn proj() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let f = d.path().join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, c).unwrap();
        };
        w("src/main.c", "int a;\nvoid f() {\n  x();\n}\nconst char *k = \"AKIAIOSFODNN7EXAMPLE\";\n");
        w("src/other.c", "int o;\n");
        w(".env", "TOKEN=abc12345\n");
        w("notes/s.md", "wifi pw\n#encrypted\n");
        w("notes/private/diary.md", "dear diary\n");
        w("notes/ok.md", "# ok\n");
        d
    }

    fn file(p: &str) -> ItemRequest {
        ItemRequest { kind: ItemKind::File, path: Some(p.into()), content: None, cursor_line: None, radius: None, open_files: vec![] }
    }

    fn text(k: ItemKind, c: &str) -> ItemRequest {
        ItemRequest { kind: k, path: None, content: Some(c.into()), cursor_line: None, radius: None, open_files: vec![] }
    }

    #[test]
    fn assembles_masks_and_blocks() {
        let d = proj();
        let p = Payload::assemble(d.path(), &Policy::default(), &[file("src/main.c"), file(".env"), file("notes/s.md"), file("../x"), file("nope.c")], Destination::Local);
        assert_eq!(p.items.len(), 5);
        assert!(p.items[0].blocked.is_none());
        assert!(p.items[0].content.contains("[REDACTED:aws-key#1]") && !p.items[0].content.contains("AKIA"));
        assert_eq!((p.items[0].findings[0].line, p.items[0].findings[0].column), (5, 18));
        let kinds: Vec<_> = p.items[1..].iter().map(|i| i.blocked.as_ref().unwrap().kind).collect();
        assert_eq!(kinds, [BlockKind::HardDeny, BlockKind::Encrypted, BlockKind::Escape, BlockKind::Unreadable]);
        assert!(p.items[1..].iter().all(|i| i.content.is_empty() && i.tokens_estimate == 0));
        let r = p.render().unwrap();
        assert!(r.contains("--- file src/main.c ---") && !r.contains("abc12345") && !r.contains("AKIA") && !r.contains("wifi pw"));
        assert_eq!(p.total_tokens, p.items[0].tokens_estimate);
    }

    #[test]
    fn radius_slicing_and_open_files() {
        let d = proj();
        let mut r = file("src/main.c");
        r.cursor_line = Some(3);
        r.radius = Some(Radius::Block);
        let p = Payload::assemble(d.path(), &Policy::default(), &[r.clone()], Destination::Local);
        assert_eq!((p.items[0].start_line, p.items[0].end_line), (Some(2), Some(4)));
        assert!(p.items[0].content.starts_with("void f()"));
        assert!(p.render().unwrap().contains("src/main.c:2-4"));
        r.radius = Some(Radius::Line);
        let p = Payload::assemble(d.path(), &Policy::default(), &[r.clone()], Destination::Local);
        assert_eq!(p.items[0].content, "  x();");
        r.radius = Some(Radius::OpenFiles);
        r.open_files = vec!["src/other.c".into(), "./src/main.c".into(), ".env".into()];
        let p = Payload::assemble(d.path(), &Policy::default(), &[r], Destination::Local);
        let src: Vec<_> = p.items.iter().map(|i| (i.source.clone().unwrap(), i.blocked.is_some())).collect();
        assert_eq!(src, [("src/main.c".into(), false), ("src/other.c".into(), false), (".env".into(), true)]);
        // default radius comes from policy
        let mut pol = Policy::default();
        pol.radius = Radius::Line;
        let mut r = file("src/main.c");
        r.cursor_line = Some(1);
        assert_eq!(Payload::assemble(d.path(), &pol, &[r], Destination::Local).items[0].content, "int a;");
    }

    #[test]
    fn drop_item_removes_from_render() {
        let d = proj();
        let mut p = Payload::assemble(d.path(), &Policy::default(), &[file("src/other.c"), text(ItemKind::Note, "hello note")], Destination::Local);
        let before = p.total_tokens;
        assert!(p.drop_item("item-1"));
        assert!(!p.drop_item("nope"));
        assert_eq!(p.items[0].blocked.as_ref().unwrap().kind, BlockKind::User);
        assert!(p.items[0].content.is_empty());
        assert!(p.total_tokens < before);
        let r = p.render().unwrap();
        assert!(!r.contains("int o;") && r.contains("hello note"));
    }

    #[test]
    fn supplied_content_still_checked() {
        let d = proj();
        let mut env = text(ItemKind::Selection, "SECRET=1");
        env.path = Some(".env".into());
        let enc = text(ItemKind::Note, "private\n#encrypted");
        let log = text(ItemKind::SerialLog, "boot ok\nwifi password=hunter2xx\n");
        let p = Payload::assemble(d.path(), &Policy::default(), &[env, enc, log], Destination::Cloud);
        assert_eq!(p.items[0].blocked.as_ref().unwrap().kind, BlockKind::HardDeny);
        assert_eq!(p.items[1].blocked.as_ref().unwrap().kind, BlockKind::Encrypted);
        assert!(p.items[2].content.contains("[REDACTED:credential-assignment#1]") && !p.items[2].content.contains("hunter2xx"));
        assert_eq!(p.items[2].findings[0].line, 2);
        let empty = ItemRequest { kind: ItemKind::Text, path: None, content: None, cursor_line: None, radius: None, open_files: vec![] };
        assert!(Payload::assemble(d.path(), &Policy::default(), &[empty], Destination::Local).items[0].blocked.is_some());
    }

    #[test]
    fn local_only_blocks_cloud_not_local() {
        let d = proj();
        let pol = Policy::from_boundary(&Boundary::default()).unwrap().with_local_only(&["notes/private/**".into()]).unwrap();
        let reqs = [file("src/other.c"), file("notes/private/diary.md")];
        let p = Payload::assemble(d.path(), &pol, &reqs, Destination::Cloud);
        assert!(p.items[1].local_only && !p.cloud_eligible);
        assert_eq!(p.cloud_error, Some(PrivacyError::LocalOnly { items: vec!["notes/private/diary.md".into()] }));
        assert!(matches!(p.render(), Err(PrivacyError::LocalOnly { .. })));
        assert!(p.render_for(Destination::Local).unwrap().contains("dear diary"));
        // local destination always fine
        let l = Payload::assemble(d.path(), &pol, &reqs, Destination::Local);
        assert!(l.render().is_ok());
        // blocking the local-only item makes the payload cloud-eligible
        let mut p = p;
        assert!(p.drop_item("item-2"));
        assert!(p.cloud_eligible);
        let r = p.render().unwrap();
        assert!(!r.contains("diary"));
    }

    #[test]
    fn cloud_allowed_false() {
        let d = proj();
        let mut pol = Policy::default();
        pol.cloud_allowed = false;
        let p = Payload::assemble(d.path(), &pol, &[file("notes/ok.md")], Destination::Cloud);
        assert_eq!(p.render(), Err(PrivacyError::CloudDisabled));
        assert!(p.render_for(Destination::Local).is_ok());
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["destination"], "cloud");
        assert_eq!(j["cloud_eligible"], false);
    }

    #[test]
    fn truncates_large_items() {
        let d = proj();
        fs::write(d.path().join("big.txt"), "ab ".repeat(100)).unwrap();
        let mut pol = Policy::default();
        pol.max_item_bytes = 50;
        let p = Payload::assemble(d.path(), &pol, &[file("big.txt")], Destination::Local);
        assert!(p.items[0].content.ends_with("[truncated]") && p.items[0].content.len() < 70);
    }
}
