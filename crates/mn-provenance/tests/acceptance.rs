//! Acceptance tests for BLADE agent provenance, written before the
//! implementation. Everything runs in temporary git repositories and
//! temporary app-data folders; nothing touches a real project or key.

use mn_provenance::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

const SECRET: &str = "test-agent-keyring-secret";

const MOTOR_V0: &str = "\
// motor.cpp - rover drive motor controller
#include \"motor.h\"

namespace rover {

// PID gains
static const float KP = 1.0f;
static const float KI = 0.2f;
static const float KD = 0.0f;

// limits
static const int MAX_RPM = 300;
static const int MIN_RPM = 0;

static float integral = 0.0f;
static float last_error = 0.0f;

float pid_step(float target, float measured, float dt) {
    float error = target - measured;
    integral += error * dt;
    float derivative = (error - last_error) / dt;
    last_error = error;
    return KP * error + KI * integral + KD * derivative;
}

int clamp_rpm(int rpm) {
    if (rpm > MAX_RPM) return MAX_RPM;
    if (rpm < MIN_RPM) return MIN_RPM;
    return rpm;
}

void reset() {
    integral = 0.0f;
    last_error = 0.0f;
}

}  // namespace rover
";

// ------------------------------------------------------------------ helpers

struct Fixture {
    tmp: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
    /// The human's initial commit.
    c0: String,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("rover");
    let state = tmp.path().join("appdata").join("provenance");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let repo = git2::Repository::init(&root).unwrap();
    {
        let mut c = repo.config().unwrap();
        c.set_str("user.name", "Gabe").unwrap();
        c.set_str("user.email", "gabe@example.org").unwrap();
    }
    write(&root, "src/motor.cpp", MOTOR_V0);
    write(&root, "README.md", "# Rover\n");
    let c0 = human_commit(&root, "Initial import", &["src/motor.cpp", "README.md"]);
    Fixture { tmp, root, state, c0 }
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

/// An unsigned commit by the human, made with libgit2 (no trailers).
fn human_commit(root: &Path, message: &str, paths: &[&str]) -> String {
    let repo = git2::Repository::open(root).unwrap();
    let mut idx = repo.index().unwrap();
    for p in paths {
        idx.add_path(Path::new(p)).unwrap();
    }
    idx.write().unwrap();
    let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
    let sig = repo.signature().unwrap();
    let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let parents: Vec<&git2::Commit> = parent.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents).unwrap().to_string()
}

/// A commit built by hand: trailers claim `claimed`, the signature is made
/// with `key` (which may belong to somebody else).
fn forge_commit(root: &Path, key: &Signer, claimed: &IdentityCard, run: &str, message: &str, paths: &[&str]) -> String {
    let repo = git2::Repository::open(root).unwrap();
    let mut idx = repo.index().unwrap();
    for p in paths {
        idx.add_path(Path::new(p)).unwrap();
    }
    idx.write().unwrap();
    let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let who = git2::Signature::now(&claimed.display_name, "agent@example.invalid").unwrap();
    let msg = format!("{message}\n\nAgent-Id: {}\nModel: {}\nRun: {run}\n", claimed.agent_id, claimed.model);
    let buf = repo.commit_create_buffer(&who, &who, &msg, &tree, &[&parent]).unwrap();
    let text = buf.as_str().unwrap().to_string();
    let pem = key.sign("git", text.as_bytes()).unwrap();
    let oid = repo.commit_signed(&text, &pem, None).unwrap();
    let branch = repo.head().unwrap().name().unwrap().to_string();
    repo.reference(&branch, oid, true, "forged").unwrap();
    oid.to_string()
}

/// Write `text` to `rel` and sign the edit as `who`.
fn edit(prov: &mut Provenance, who: &Signer, run: &str, rel: &str, text: &str) -> Entry {
    let before = std::fs::read(prov.root().join(rel)).ok();
    write(prov.root(), rel, text);
    prov.sign_edit(who, Some(run), rel, before.as_deref(), Some(text.as_bytes())).unwrap()
}

fn line_of(text: &str, needle: &str) -> u32 {
    text.lines().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle:?} not found")) as u32 + 1
}

fn have(cmd: &str) -> bool {
    Command::new(cmd).arg("-?").output().is_ok()
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn hunks(r: &CommitReport) -> Vec<&HunkCheck> {
    r.files.iter().filter(|f| !f.exempt).flat_map(|f| f.hunks.iter()).collect()
}

fn has_issue(r: &CommitReport, code: IssueCode, path: Option<&str>) -> bool {
    r.issues.iter().any(|i| i.code == code && (path.is_none() || i.path.as_deref() == path))
}

fn paths(p: &[&str]) -> Vec<String> {
    p.iter().map(|s| s.to_string()).collect()
}

// ------------------------------------------------------------------ identities

#[test]
fn agent_ids_and_display_names_are_stable() {
    let q = AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL");
    assert_eq!(q.agent_id(), "local/Qwen3.5-2B:UD-Q4_K_XL");
    assert_eq!(q.display_name, "qwen3.5-2b");
    assert_eq!(AgentSpec::cluster_model("bench-pc", "Qwen3.5-9B:Q4_K_M").agent_id(), "cluster/bench-pc/Qwen3.5-9B:Q4_K_M");
    assert_eq!(AgentSpec::cloud_model("anthropic", "claude-opus-5-5").agent_id(), "cloud/anthropic/claude-opus-5-5");
    assert_eq!(AgentSpec::claude_code(Some("claude-opus-5-5")).agent_id(), "claude-code/claude-opus-5-5");
    assert_eq!(AgentSpec::claude_code(None).agent_id(), "claude-code");
    assert_eq!(AgentSpec::antigravity(Some("gemini-4-argon-high")).agent_id(), "antigravity/gemini-4-argon-high");
    assert_eq!(AgentSpec::codex(None).agent_id(), "codex");
    assert_eq!(AgentSpec::assistant("BLADE").agent_id(), "assistant/blade");
    assert_eq!(AgentSpec::flow("nightly build").agent_id(), "flow/nightly_build");
    assert_eq!(AgentSpec::human("Gabe Smith").agent_id(), "human/Gabe_Smith");
    // Characters that are patterns or separators in allowed_signers never reach an id.
    assert_eq!(AgentSpec::local_model("we*ird,mo?del \"x\"").agent_id(), "local/we_ird_mo_del__x_");
}

#[test]
fn keys_are_encrypted_in_app_data_and_cards_are_published_to_the_project() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let again = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    assert_eq!(qwen, again, "ensure is idempotent");
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    assert_ne!(qwen.pubkey, claude.pubkey, "every agent has its own key");
    assert!(qwen.pubkey.starts_with("ssh-ed25519 "));
    assert!(qwen.fingerprint.starts_with("SHA256:"));
    assert_eq!(qwen.kind, AgentKind::LocalModel);
    assert_eq!(qwen.model, "Qwen3.5-2B:UD-Q4_K_XL");

    // Private keys are sealed in app data; nothing private in clear text.
    let mut found_private = false;
    for e in walk(&f.state) {
        let bytes = std::fs::read(&e).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("PRIVATE KEY"), "{} holds a clear private key", e.display());
        found_private |= text.contains("argon2id");
    }
    assert!(found_private, "the key vault file exists in app data");
    assert!(Agents::open(&f.state, "the wrong secret!").is_err());
    let reopened = Agents::open(&f.state, SECRET).unwrap();
    assert_eq!(reopened.card(&qwen.agent_id), Some(&qwen));
    assert_eq!(load_registry(&f.state).unwrap().len(), 2, "public cards are readable without the secret");

    // Signing publishes the card to <project>/.maker/agents/allowed_signers.
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    let s = reopened.signer(&qwen.agent_id).unwrap();
    prov.sign_chat(&s, Some("r1"), "t1", "m1", "hello").unwrap();
    let text = read(&f.root, ".maker/agents/allowed_signers");
    let signers = mn_keys::sign::parse_allowed_signers(&text);
    assert_eq!(signers.len(), 1, "only agents that acted in this project are published");
    assert_eq!(signers[0].name, qwen.agent_id);
    assert_eq!(signers[0].namespaces.as_deref(), Some(&["mn-agent".to_string(), "git".to_string()][..]));
    assert_eq!(parse_cards(&text), vec![qwen.clone()], "the card round-trips through the published file");
    // The project never receives private material.
    for e in walk(&f.root).into_iter().filter(|p| !p.starts_with(f.root.join(".git"))) {
        let text = String::from_utf8_lossy(&std::fs::read(&e).unwrap()).into_owned();
        assert!(!text.contains("PRIVATE KEY"), "{}", e.display());
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

// ------------------------------------------------------------------ git: the main flow

#[test]
fn two_agents_edit_commit_with_signatures_and_verify() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    let (sq, sc) = (agents.signer(&qwen.agent_id).unwrap(), agents.signer(&claude.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    assert!(prov.startup().ok);

    // qwen tunes two gains: two separate hunks, one signed edit.
    let v1 = MOTOR_V0.replace("KP = 1.0f", "KP = 1.4f").replace("KD = 0.0f", "KD = 0.05f");
    edit(&mut prov, &sq, "r12", "src/motor.cpp", &v1);
    let c1 = prov.commit_as(&sq, "Tune PID gains", Some("r12"), Some(&paths(&["src/motor.cpp"]))).unwrap();

    // claude works in two steps on motor.cpp and adds a new file.
    let v2 = v1.replace("MAX_RPM = 300", "MAX_RPM = 420");
    edit(&mut prov, &sc, "r13", "src/motor.cpp", &v2);
    let v3 = v2.replace("}  // namespace rover\n", "int encoder_ticks() {\n    return 0;\n}\n\n}  // namespace rover\n");
    edit(&mut prov, &sc, "r13", "src/motor.cpp", &v3);
    edit(&mut prov, &sc, "r13", "src/encoder.cpp", "// encoder.cpp\nint ticks = 0;\n");
    let c2 = prov.commit_as(&sc, "Add encoder support", Some("r13"), Some(&paths(&["src/motor.cpp", "src/encoder.cpp"]))).unwrap();

    let r1 = prov.verify_commit(&c1).unwrap();
    assert!(r1.ok, "{r1:#?}");
    assert_eq!(r1.agent.as_deref(), Some(qwen.agent_id.as_str()));
    assert_eq!(r1.model.as_deref(), Some("Qwen3.5-2B:UD-Q4_K_XL"));
    assert_eq!(r1.run.as_deref(), Some("r12"));
    assert_eq!(r1.signature.state, SigState::Trusted);
    assert_eq!(r1.signature.signer.as_deref(), Some(qwen.agent_id.as_str()));
    let h1 = hunks(&r1);
    assert_eq!(h1.len(), 2, "{h1:#?}");
    assert!(h1.iter().all(|h| h.status == HunkStatus::Attributed && h.agents == vec![qwen.agent_id.clone()]), "{h1:#?}");
    assert_eq!(h1[0].new_start, line_of(&v1, "KP = 1.4f"));

    let r2 = prov.verify_commit(&c2).unwrap();
    assert!(r2.ok, "{r2:#?}");
    assert_eq!(r2.signature.signer.as_deref(), Some(claude.agent_id.as_str()));
    let h2 = hunks(&r2);
    assert_eq!(h2.len(), 3, "MAX_RPM, encoder_ticks and the new file: {h2:#?}");
    assert!(h2.iter().all(|h| h.status == HunkStatus::Attributed && h.agents == vec![claude.agent_id.clone()]), "{h2:#?}");

    let range = prov.verify_range(&format!("{}..HEAD", f.c0)).unwrap();
    assert!(range.ok, "{range:#?}");
    assert_eq!(range.commits.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [c2.as_str(), c1.as_str()]);

    // Trailers live in commit metadata; the code holds only what the agents wrote.
    let repo = git2::Repository::open(&f.root).unwrap();
    let msg = repo.find_commit(git2::Oid::from_str(&c1).unwrap()).unwrap().message().unwrap().to_string();
    assert!(msg.starts_with("Tune PID gains\n"), "{msg}");
    assert!(msg.contains(&format!("\nAgent-Id: {}\n", qwen.agent_id)) && msg.contains("\nModel: Qwen3.5-2B:UD-Q4_K_XL\n") && msg.contains("\nRun: r12"), "{msg}");
    assert_eq!(read(&f.root, "src/motor.cpp"), v3);
    assert_eq!(read(&f.root, "src/encoder.cpp"), "// encoder.cpp\nint ticks = 0;\n");

    // Stock git accepts the agents' signatures with the published allowed_signers.
    if have("git") && have("ssh-keygen") {
        let allowed = f.root.join(".maker/agents/allowed_signers");
        let log = git(&f.root, &["-c", &format!("gpg.ssh.allowedSignersFile={}", allowed.display()), "log", "-n", "2", "--format=%G?%x09%s"]);
        assert_eq!(log.trim(), "G\tAdd encoder support\nG\tTune PID gains", "{log}");
    }
}

#[test]
fn human_signed_tweak_inside_an_agent_commit_is_allowed() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let me = agents.ensure(&AgentSpec::human("Gabe")).unwrap();
    let (sq, sh) = (agents.signer(&qwen.agent_id).unwrap(), agents.signer(&me.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    let v1 = MOTOR_V0.replace("KP = 1.0f", "KP = 1.4f");
    edit(&mut prov, &sq, "r20", "src/motor.cpp", &v1);
    // The human edits qwen's line again in the app's editor (signed as the human).
    let v2 = v1.replace("KP = 1.4f", "KP = 1.35f").replace("MIN_RPM = 0", "MIN_RPM = 10");
    edit(&mut prov, &sh, "editor", "src/motor.cpp", &v2);
    let c = prov.commit_as(&sq, "Tune KP", Some("r20"), Some(&paths(&["src/motor.cpp"]))).unwrap();
    let r = prov.verify_commit(&c).unwrap();
    assert!(r.ok, "{r:#?}");
    let h = hunks(&r);
    assert_eq!(h.len(), 2);
    assert!(h.iter().all(|h| h.status == HunkStatus::Attributed), "{h:#?}");
    assert!(h.iter().any(|h| h.agents.contains(&me.agent_id)), "{h:#?}");
}

#[test]
fn human_commit_containing_agent_work_is_attributed() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let sq = agents.signer(&qwen.agent_id).unwrap();
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    let v1 = MOTOR_V0.replace("KD = 0.0f", "KD = 0.05f");
    edit(&mut prov, &sq, "r30", "src/motor.cpp", &v1);
    write(&f.root, "README.md", "# Rover\n\nPID tuned on the bench.\n");
    let c = human_commit(&f.root, "Bench session", &["src/motor.cpp", "README.md"]);
    let r = prov.verify_commit(&c).unwrap();
    assert!(r.ok, "an unsigned human commit is reported, not failed: {r:#?}");
    assert_eq!(r.agent, None);
    assert_eq!(r.signature.state, SigState::Unsigned);
    let motor = r.files.iter().find(|x| x.path == "src/motor.cpp").unwrap();
    assert_eq!(motor.hunks[0].status, HunkStatus::Attributed);
    assert_eq!(motor.hunks[0].agents, vec![qwen.agent_id.clone()]);
    let readme = r.files.iter().find(|x| x.path == "README.md").unwrap();
    assert_eq!(readme.hunks[0].status, HunkStatus::Unattributed, "the human's own change has no ledger record");
    assert!(!has_issue(&r, IssueCode::UnattributedChange, None), "not an error in a human commit");
}

// ------------------------------------------------------------------ git: what must be flagged

#[test]
fn tampered_hunks_are_flagged() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let sq = agents.signer(&qwen.agent_id).unwrap();
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    let v1 = MOTOR_V0.replace("KP = 1.0f", "KP = 1.4f").replace("KD = 0.0f", "KD = 0.05f");
    edit(&mut prov, &sq, "r12", "src/motor.cpp", &v1);
    // After signing, the file is changed behind the ledger's back: qwen's KP
    // line is altered and an unrelated line is added.
    let tampered = v1.replace("KP = 1.4f", "KP = 7.7f").replace("MIN_RPM = 0", "MIN_RPM = -50");
    write(&f.root, "src/motor.cpp", &tampered);
    let c = prov.commit_as(&sq, "Tune PID gains", Some("r12"), Some(&paths(&["src/motor.cpp"]))).unwrap();
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert_eq!(r.signature.state, SigState::Trusted, "the commit signature itself is fine");
    let h = hunks(&r);
    assert_eq!(h.len(), 3, "{h:#?}");
    let bad: Vec<u32> = h.iter().filter(|h| h.status == HunkStatus::Unattributed).map(|h| h.new_start).collect();
    assert_eq!(bad, vec![line_of(&tampered, "KP = 7.7f"), line_of(&tampered, "MIN_RPM = -50")]);
    let good: Vec<&&HunkCheck> = h.iter().filter(|h| h.status == HunkStatus::Attributed).collect();
    assert_eq!(good.len(), 1);
    assert_eq!(good[0].new_start, line_of(&tampered, "KD = 0.05f"));
    assert!(has_issue(&r, IssueCode::UnattributedChange, Some("src/motor.cpp")));
}

#[test]
fn missing_ledger_entry_is_flagged() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    let sc = agents.signer(&claude.agent_id).unwrap();
    let prov = Provenance::open(&f.root, &f.state).unwrap();
    // claude changes README without signing the edit, then commits it.
    write(&f.root, "README.md", "# Rover\n\nNow with encoders.\n");
    let c = prov.commit_as(&sc, "Docs", Some("r14"), Some(&paths(&["README.md"]))).unwrap();
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert_eq!(r.signature.state, SigState::Trusted);
    assert!(hunks(&r).iter().all(|h| h.status == HunkStatus::Unattributed));
    assert!(has_issue(&r, IssueCode::UnattributedChange, Some("README.md")));
}

#[test]
fn another_agents_edit_in_a_commit_is_flagged() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    let (sq, sc) = (agents.signer(&qwen.agent_id).unwrap(), agents.signer(&claude.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    edit(&mut prov, &sq, "r40", "src/motor.cpp", &MOTOR_V0.replace("KI = 0.2f", "KI = 0.25f"));
    let c = prov.commit_as(&sc, "Claude commits qwen's work as its own", Some("r41"), Some(&paths(&["src/motor.cpp"]))).unwrap();
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    let h = hunks(&r);
    assert_eq!(h[0].status, HunkStatus::OtherAgent);
    assert_eq!(h[0].agents, vec![qwen.agent_id.clone()]);
    assert!(has_issue(&r, IssueCode::OtherAgentChange, Some("src/motor.cpp")));
}

#[test]
fn wrong_or_unknown_keys_are_flagged() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    let (sq, sc) = (agents.signer(&qwen.agent_id).unwrap(), agents.signer(&claude.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();

    // 1. Trailers claim qwen, but claude's key signed the commit.
    edit(&mut prov, &sq, "r50", "src/motor.cpp", &MOTOR_V0.replace("KP = 1.0f", "KP = 1.1f"));
    let c = forge_commit(&f.root, &sc, &qwen, "r50", "Tune KP", &["src/motor.cpp"]);
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert_eq!(r.signature.state, SigState::Trusted);
    assert_eq!(r.signature.signer.as_deref(), Some(claude.agent_id.as_str()));
    assert!(has_issue(&r, IssueCode::SignerMismatch, None), "{r:#?}");

    // 2. Same agent id, but a key from another machine's keyring.
    let mut other = Agents::open(&f.tmp.path().join("other-machine"), SECRET).unwrap();
    let fake = other.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    assert_eq!(fake.agent_id, qwen.agent_id);
    assert_ne!(fake.pubkey, qwen.pubkey);
    let sf = other.signer(&fake.agent_id).unwrap();
    edit(&mut prov, &sq, "r51", "src/motor.cpp", &MOTOR_V0.replace("KP = 1.0f", "KP = 1.2f"));
    let c = forge_commit(&f.root, &sf, &qwen, "r51", "Tune KP again", &["src/motor.cpp"]);
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert_eq!(r.signature.state, SigState::Unknown);
    assert!(has_issue(&r, IssueCode::UnknownKey, None), "{r:#?}");

    // 3. The impostor also adds its own key to allowed_signers in the same commit.
    let line = format!("{} namespaces=\"mn-agent,git\" {}\n", fake.agent_id, fake.pubkey);
    let mut text = read(&f.root, ".maker/agents/allowed_signers");
    text.push_str(&line);
    write(&f.root, ".maker/agents/allowed_signers", &text);
    edit(&mut prov, &sq, "r52", "src/motor.cpp", &MOTOR_V0.replace("KP = 1.0f", "KP = 1.3f"));
    let c = forge_commit(&f.root, &sf, &qwen, "r52", "Trust me", &["src/motor.cpp", ".maker/agents/allowed_signers"]);
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert!(has_issue(&r, IssueCode::SelfAuthorizedKey, None), "a commit cannot vouch for its own key: {r:#?}");

    // 4. An unsigned commit that claims to be an agent's.
    edit(&mut prov, &sq, "r53", "src/motor.cpp", &MOTOR_V0.replace("KP = 1.0f", "KP = 1.5f"));
    let repo = git2::Repository::open(&f.root).unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(Path::new("src/motor.cpp")).unwrap();
    idx.write().unwrap();
    let tree = repo.find_tree(idx.write_tree().unwrap()).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let who = repo.signature().unwrap();
    let msg = format!("Unsigned\n\nAgent-Id: {}\n", qwen.agent_id);
    let c = repo.commit(Some("HEAD"), &who, &who, &msg, &tree, &[&parent]).unwrap().to_string();
    let r = prov.verify_commit(&c).unwrap();
    assert!(!r.ok);
    assert_eq!(r.signature.state, SigState::Unsigned);
    assert!(has_issue(&r, IssueCode::Unsigned, None));

    // The range report fails as a whole.
    assert!(!prov.verify_range(&format!("{}..HEAD", f.c0)).unwrap().ok);
}

// ------------------------------------------------------------------ the ledger

#[test]
fn ledger_signature_verifies_with_stock_ssh_keygen() {
    if !have("ssh-keygen") {
        eprintln!("ssh-keygen not installed: skipped");
        return;
    }
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(None)).unwrap();
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    prov.sign_chat(&agents.signer(&claude.agent_id).unwrap(), Some("r1"), "thread-1", "m-1", "hi").unwrap();
    let v1 = MOTOR_V0.replace("KP = 1.0f", "KP = 1.4f");
    let e = edit(&mut prov, &agents.signer(&qwen.agent_id).unwrap(), "r12", "src/motor.cpp", &v1);
    let x = prov.export_signed(e.seq).unwrap();
    assert_eq!(x.agent_id, qwen.agent_id);
    let dir = f.tmp.path().join("export");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("rec.json"), &x.payload).unwrap();
    std::fs::write(dir.join("rec.sig"), &x.sig).unwrap();
    let allowed = f.root.join(".maker/agents/allowed_signers");
    let verify = |principal: &str| {
        Command::new("ssh-keygen")
            .args(["-Y", "verify", "-f"])
            .arg(&allowed)
            .args(["-I", principal, "-n", "mn-agent", "-s"])
            .arg(dir.join("rec.sig"))
            .stdin(std::fs::File::open(dir.join("rec.json")).unwrap())
            .output()
            .unwrap()
    };
    let ok = verify(&qwen.agent_id);
    assert!(ok.status.success(), "ssh-keygen rejected the ledger signature: {}", String::from_utf8_lossy(&ok.stderr));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("Good \"mn-agent\" signature"));
    assert!(!verify(&claude.agent_id).status.success(), "another agent's principal must not verify");

    // The signed payload is the ledger line's canonical JSON without hash and sig,
    // so stock tools (python3 + ssh-keygen) rebuild it from the ledger alone.
    if Command::new("python3").arg("--version").output().is_ok() {
        let script = "import json,sys\nfor l in open(sys.argv[1]):\n    e=json.loads(l)\n    if e['seq']==int(sys.argv[2]):\n        e.pop('hash'); e.pop('sig')\n        sys.stdout.write(json.dumps(e,sort_keys=True,separators=(',',':'),ensure_ascii=False))\n";
        let out = Command::new("python3").args(["-I", "-c", script]).arg(prov.ledger_path()).arg(e.seq.to_string()).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8(out.stdout).unwrap().as_bytes(), &x.payload[..]);
    }
    // The edit record carries blob hashes and hunk ranges, never the code.
    let line = read(&f.root, ".maker/provenance/ledger.jsonl").lines().last().unwrap().to_string();
    let v: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["kind"], "edit");
    assert_eq!(v["body"]["path"], "src/motor.cpp");
    let git_blob = git2::Oid::hash_object(git2::ObjectType::Blob, v1.as_bytes()).unwrap().to_string();
    assert_eq!(v["body"]["after"]["git"], git_blob.as_str());
    assert_eq!(v["body"]["after"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(v["body"]["hunks"][0]["new_start"], line_of(&v1, "KP = 1.4f"));
    assert!(!line.contains("KP = 1.4f"));
}

#[test]
fn chat_action_plan_and_run_records_are_signed_and_hold_hashes_only() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let blade = agents.ensure(&AgentSpec::assistant("BLADE")).unwrap();
    let flow = agents.ensure(&AgentSpec::flow("nightly")).unwrap();
    let (sb, sf) = (agents.signer(&blade.agent_id).unwrap(), agents.signer(&flow.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    let chat = prov.sign_chat(&sb, Some("r1"), "thread-9", "msg-3", "Raise KP to 1.4 and re-test.").unwrap();
    let a1 = prov.sign_action(&sb, Some("r1"), "serial.write", &json!({"port": "/dev/ttyUSB9", "data": "KP=1.4"}), Some(b"ok"), "approved").unwrap();
    let a2 = prov.sign_action(&sb, Some("r1"), "serial.write", &json!({"data": "KP=1.4", "port": "/dev/ttyUSB9"}), Some(b"ok"), "approved").unwrap();
    let plan = prov.sign_plan(&sf, Some("r2"), "plan-7", &json!({"op": "complete_step", "step": 3})).unwrap();
    let run = prov.sign_run(&sf, "r2", &RunSummary { ok: true, summary: "Nightly build green".into(), files: vec!["src/motor.cpp".into()], tokens_in: 1200, tokens_out: 300, cost_microusd: None }).unwrap();
    assert_eq!((chat.seq, a1.seq, a2.seq, plan.seq, run.seq), (1, 2, 3, 4, 5));
    let es = prov.entries().unwrap();
    assert_eq!(es.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["chat", "action", "action", "plan", "run"]);
    assert_eq!(es[1].body["args_sha256"], es[2].body["args_sha256"], "arguments are hashed canonically");
    assert_eq!(es[0].body["sha256"], sha256_hex(b"Raise KP to 1.4 and re-test.").as_str());
    let ledger = read(&f.root, ".maker/provenance/ledger.jsonl");
    assert!(!ledger.contains("Raise KP") && !ledger.contains("ttyUSB9") && !ledger.contains("Nightly build green"), "only hashes are kept");
    let rep = prov.verify_ledger().unwrap();
    assert!(rep.ok, "{rep:#?}");
    assert_eq!(rep.entries, 5);
    assert_eq!(rep.per_agent.get(&blade.agent_id), Some(&3));
    // Messages: any agent can sign and anyone can check against the trust set.
    let sig = sb.sign_message(b"BLADE says hi").unwrap();
    assert!(matches!(prov.verify_message(&sig, b"BLADE says hi"), MessageCheck::Valid { ref agent_id, .. } if *agent_id == blade.agent_id));
    assert!(matches!(prov.verify_message(&sig, b"BLADE says bye"), MessageCheck::Invalid { .. }));
}

#[test]
fn ledger_tampering_and_truncation_are_detected() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let sq = agents.signer(&qwen.agent_id).unwrap();
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    for i in 0..3 {
        prov.sign_chat(&sq, Some("r1"), "t", &format!("m{i}"), &format!("reply {i}")).unwrap();
    }
    assert!(prov.verify_ledger().unwrap().ok);
    let path = prov.ledger_path();
    let original = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = original.lines().collect();

    // Edited content: caught even though the chain fields are untouched.
    let mut v: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    v["body"]["sha256"] = json!(sha256_hex(b"something else"));
    std::fs::write(&path, format!("{}\n{}\n{}\n", lines[0], v, lines[2])).unwrap();
    let rep = prov.verify_ledger().unwrap();
    assert!(!rep.ok);
    assert!(rep.problems.iter().any(|p| p.seq == Some(2)), "{rep:#?}");

    // A key conflict in the project's allowed_signers is reported; the
    // machine's registry stays authoritative.
    std::fs::write(&path, &original).unwrap();
    let mut other = Agents::open(&f.tmp.path().join("other"), SECRET).unwrap();
    let fake = other.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let allowed = f.root.join(".maker/agents/allowed_signers");
    let mut text = std::fs::read_to_string(&allowed).unwrap();
    text.push_str(&format!("{} namespaces=\"mn-agent,git\" {}\n", fake.agent_id, fake.pubkey));
    std::fs::write(&allowed, &text).unwrap();
    let rep = prov.verify_ledger().unwrap();
    assert!(rep.problems.iter().any(|p| p.code == LedgerIssue::KeyConflict), "{rep:#?}");
    assert!(rep.problems.iter().all(|p| p.seq.is_none()), "qwen's records still verify: {rep:#?}");

    // A record written after the last saved head (crash before the head was
    // saved) is not mistaken for tampering.
    let heads = f.state.join("heads.json");
    let saved = std::fs::read_to_string(&heads).unwrap();
    prov.sign_chat(&sq, Some("r1"), "t", "m3", "reply 3").unwrap();
    std::fs::write(&heads, &saved).unwrap();
    drop(prov);
    let prov = Provenance::open(&f.root, &f.state).unwrap();
    assert!(prov.startup().ok, "{:?}", prov.startup());
    assert_eq!(prov.startup().entries, 4);
    assert!(prov.verify_ledger().unwrap().ok);
    // Back to the original three records and their saved head.
    drop(prov);
    std::fs::write(&path, &original).unwrap();
    std::fs::write(&heads, &saved).unwrap();
    let prov = Provenance::open(&f.root, &f.state).unwrap();
    assert!(prov.startup().ok, "{:?}", prov.startup());

    // Truncation: the chain still links, the head kept in app data does not.
    std::fs::write(&path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    drop(prov);
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();
    assert!(!prov.startup().ok);
    assert!(prov.startup().error.as_deref().unwrap_or("").contains("head"), "{:?}", prov.startup());
    assert!(prov.sign_chat(&sq, None, "t", "m9", "x").is_err(), "no appends on a damaged ledger");
    // Quarantine keeps the evidence and starts a fresh ledger.
    let kept = prov.quarantine().unwrap();
    assert!(kept.is_file());
    assert!(prov.startup().ok);
    assert_eq!(prov.sign_chat(&sq, None, "t", "m9", "x").unwrap().seq, 1);
}

// ------------------------------------------------------------------ attribution

#[test]
fn who_changed_combines_git_blame_with_the_ledger() {
    let f = fixture();
    let mut agents = Agents::open(&f.state, SECRET).unwrap();
    let qwen = agents.ensure(&AgentSpec::local_model("Qwen3.5-2B:UD-Q4_K_XL")).unwrap();
    let claude = agents.ensure(&AgentSpec::claude_code(Some("claude-opus-5-5"))).unwrap();
    let (sq, sc) = (agents.signer(&qwen.agent_id).unwrap(), agents.signer(&claude.agent_id).unwrap());
    let mut prov = Provenance::open(&f.root, &f.state).unwrap();

    // Committed: qwen's gains (signed edit + signed commit), lines shift later.
    let v1 = MOTOR_V0.replace("KP = 1.0f", "KP = 1.4f").replace("// PID gains\n", "// PID gains\n// tuned on the bench\n");
    edit(&mut prov, &sq, "r12", "src/motor.cpp", &v1);
    let c1 = prov.commit_as(&sq, "Tune PID", Some("r12"), Some(&paths(&["src/motor.cpp"]))).unwrap();
    // Uncommitted: claude raises MAX_RPM (signed); the human edits a comment (not signed).
    let v2 = v1.replace("MAX_RPM = 300", "MAX_RPM = 420");
    edit(&mut prov, &sc, "r13", "src/motor.cpp", &v2);
    let v3 = v2.replace("// limits\n", "// limits (bench tested)\n");
    write(&f.root, "src/motor.cpp", &v3);

    let spans = prov.who_changed("src/motor.cpp", None).unwrap();
    let total = v3.lines().count() as u32;
    assert_eq!(spans.first().unwrap().start, 1);
    assert_eq!(spans.last().unwrap().end, total);
    assert!(spans.windows(2).all(|w| w[0].end + 1 == w[1].start), "spans cover the file in order");
    let at = |needle: &str| -> &Attribution {
        let n = line_of(&v3, needle);
        &spans.iter().find(|s| s.start <= n && n <= s.end).unwrap().by
    };
    let kp = at("KP = 1.4f");
    assert_eq!(kp.agent_id.as_deref(), Some(qwen.agent_id.as_str()));
    assert_eq!(kp.run.as_deref(), Some("r12"));
    assert_eq!(kp.signature, SigState::Trusted);
    assert!(!kp.uncommitted);
    assert_eq!(kp.commit.as_deref(), Some(&c1[..7]));
    assert_eq!(at("tuned on the bench").agent_id.as_deref(), Some(qwen.agent_id.as_str()));
    let rpm = at("MAX_RPM = 420");
    assert_eq!(rpm.agent_id.as_deref(), Some(claude.agent_id.as_str()));
    assert!(rpm.uncommitted);
    assert_eq!(rpm.run.as_deref(), Some("r13"));
    assert_eq!(rpm.signature, SigState::Trusted);
    let mine = at("// limits (bench tested)");
    assert!(mine.uncommitted);
    assert_eq!(mine.agent_id, None);
    assert_eq!(mine.signature, SigState::Unsigned);
    let orig = at("#include");
    assert_eq!(orig.agent_id, None);
    assert_eq!(orig.display_name, "Gabe");
    assert_eq!(orig.commit.as_deref(), Some(&f.c0[..7]));
    assert_eq!(orig.how, How::Author);
    // A line range narrows the answer.
    let n = line_of(&v3, "KP = 1.4f");
    let one = prov.who_changed("src/motor.cpp", Some((n, n))).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!((one[0].start, one[0].end), (n, n));
    assert_eq!(one[0].by.agent_id.as_deref(), Some(qwen.agent_id.as_str()));

    // Compact lines for a model's context.
    let ctx = prov.attribution_context(&["src/motor.cpp"], 4000).unwrap();
    eprintln!("{ctx}");
    let gains = line_of(&v3, "tuned on the bench");
    assert!(ctx.contains(&format!("src/motor.cpp L{gains}–{}: last changed by qwen3.5-2b in run r12", gains + 1)), "{ctx}");
    assert!(ctx.contains("signature valid"), "{ctx}");
    assert!(ctx.contains(&format!("src/motor.cpp L{}: last changed by Claude Code (claude-opus-5-5) in run r13, uncommitted, signature valid", line_of(&v3, "MAX_RPM"))), "{ctx}");
    assert!(ctx.contains(&format!("src/motor.cpp L{}: uncommitted change with no signed record", line_of(&v3, "// limits"))), "{ctx}");
    let small = prov.attribution_context(&["src/motor.cpp"], 120).unwrap();
    assert!(small.chars().count() <= 120, "{small}");
    assert!(small.contains("claude") || small.contains("Claude"), "uncommitted agent work comes first: {small}");
}

#[test]
fn works_without_version_control() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("plain");
    let state = tmp.path().join("appdata");
    std::fs::create_dir_all(&root).unwrap();
    write(&root, "notes.md", "one\ntwo\nthree\n");
    let mut agents = Agents::open(&state, SECRET).unwrap();
    let w = agents.ensure(&AgentSpec::cloud_model("anthropic", "claude-sonnet-5")).unwrap();
    let mut prov = Provenance::open(&root, &state).unwrap();
    edit(&mut prov, &agents.signer(&w.agent_id).unwrap(), "r1", "notes.md", "one\nTWO\nthree\nfour\n");
    let spans = prov.who_changed("notes.md", None).unwrap();
    let by_line: Vec<Option<&str>> = (1..=4).map(|n| spans.iter().find(|s| s.start <= n && n <= s.end).unwrap().by.agent_id.as_deref()).collect();
    assert_eq!(by_line, [None, Some(w.agent_id.as_str()), None, Some(w.agent_id.as_str())]);
    assert!(prov.verify_ledger().unwrap().ok);
    assert!(prov.verify_commit("HEAD").is_err(), "no repository");
    let ctx = prov.attribution_context(&["notes.md"], 1000).unwrap();
    assert!(ctx.contains("notes.md L2: last changed by claude-sonnet-5 in run r1, uncommitted, signature valid"), "{ctx}");
}
