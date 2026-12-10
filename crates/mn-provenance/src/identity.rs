//! Agent identities: one Ed25519 key per model or agent that acts.
//!
//! * **Private keys** live only in the app's data folder, in their own
//!   `mn-keyvault` file (`agent-keys.vault.json`: AES-256-GCM under an
//!   Argon2id key). The secret that opens it is the caller's (the desktop app
//!   keeps a random one in the OS keychain). Keys are never written into a
//!   project and never leave the process except as signatures.
//! * **Public cards** (`{agent_id, display_name, kind, model, pubkey, created}`)
//!   are kept in `agents.json` next to the vault (readable without the secret;
//!   this machine's authoritative list) and published to
//!   `<project>/.maker/agents/allowed_signers` in OpenSSH's own format, so
//!   `ssh-keygen -Y verify` and `git log --show-signature` work without the app.

use crate::{ProvError, Result};
use mn_keys::sign::{fingerprint, key_line};
use mn_keys::ssh_key::{PrivateKey, PublicKey};
use mn_keyvault::{KeyKind, Vault};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// SSHSIG namespace of every ledger record and agent message.
pub const NAMESPACE: &str = "mn-agent";
/// Namespace git uses for commit signatures.
pub const GIT_NAMESPACE: &str = "git";
/// Project-relative file the agents' public keys are published to.
pub const AGENTS_FILE: &str = ".maker/agents/allowed_signers";
/// Public cards in the app's data folder.
pub const REGISTRY_FILE: &str = "agents.json";
/// Encrypted private keys in the app's data folder.
pub const KEYRING_FILE: &str = "agent-keys.vault.json";
const VAULT_TARGET: &str = "mn-agent:";
const REGISTRY_VERSION: u32 = 1;

const HEADER: &str = "\
# BLADE agent identities for this project (OpenSSH allowed_signers format).
# Ledger records (.maker/provenance/ledger.jsonl) are signed in namespace \"mn-agent\",
# agent commits in namespace \"git\". Check an exported ledger record with OpenSSH:
#   ssh-keygen -Y verify -f .maker/agents/allowed_signers -I <agent id> -n mn-agent -s rec.sig < rec.json
# Written by Maker's Notebook. Private keys never leave the app's data folder.
";

/// What kind of actor holds an identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// The user, through the app (editor saves, manual plan edits).
    Human,
    /// A model on the built-in engine, by model id.
    LocalModel,
    /// A model on a cluster node.
    ClusterModel,
    /// A cloud model, by provider and model.
    CloudModel,
    ClaudeCode,
    Antigravity,
    Codex,
    /// The assistant persona (BLADE).
    Assistant,
    /// An automated flow / workflow.
    Flow,
}

impl AgentKind {
    pub fn is_human(self) -> bool {
        self == AgentKind::Human
    }
}

/// Describes an agent before it has a key. [`AgentSpec::agent_id`] is the
/// stable principal used in allowed_signers, the ledger and commit trailers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub kind: AgentKind,
    /// Model id as its backend names it; empty when there is none.
    #[serde(default)]
    pub model: String,
    /// Node (cluster), provider (cloud), persona (assistant), flow id or the human's name.
    #[serde(default)]
    pub scope: String,
    pub display_name: String,
}

/// Keep characters that are safe in an allowed_signers principal (no
/// whitespace, quotes, commas or `*`/`?`/`!` patterns).
fn clean(s: &str) -> String {
    let out: String = s
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '@' | '+' | '-') { c } else { '_' })
        .collect();
    if out.is_empty() {
        "unnamed".into()
    } else {
        out
    }
}

/// `Qwen3.5-2B:UD-Q4_K_XL` -> `qwen3.5-2b`.
fn short_model(model: &str) -> String {
    model.split(':').next().unwrap_or(model).trim().to_lowercase()
}

impl AgentSpec {
    fn new(kind: AgentKind, model: &str, scope: &str, display_name: String) -> Self {
        Self { kind, model: model.trim().to_string(), scope: scope.trim().to_string(), display_name }
    }

    pub fn human(name: &str) -> Self {
        Self::new(AgentKind::Human, "", name, name.trim().to_string())
    }

    pub fn local_model(model_id: &str) -> Self {
        Self::new(AgentKind::LocalModel, model_id, "", short_model(model_id))
    }

    pub fn cluster_model(node: &str, model_id: &str) -> Self {
        Self::new(AgentKind::ClusterModel, model_id, node, format!("{}@{}", short_model(model_id), node.trim()))
    }

    pub fn cloud_model(provider: &str, model: &str) -> Self {
        Self::new(AgentKind::CloudModel, model, provider, model.trim().to_string())
    }

    fn coding_agent(kind: AgentKind, label: &str, model: Option<&str>) -> Self {
        let m = model.map(str::trim).filter(|m| !m.is_empty()).unwrap_or("");
        let display = if m.is_empty() { label.to_string() } else { format!("{label} ({m})") };
        Self::new(kind, m, "", display)
    }

    pub fn claude_code(model: Option<&str>) -> Self {
        Self::coding_agent(AgentKind::ClaudeCode, "Claude Code", model)
    }

    pub fn antigravity(model: Option<&str>) -> Self {
        Self::coding_agent(AgentKind::Antigravity, "Antigravity", model)
    }

    pub fn codex(model: Option<&str>) -> Self {
        Self::coding_agent(AgentKind::Codex, "Codex", model)
    }

    /// The assistant persona, e.g. `assistant("BLADE")`.
    pub fn assistant(persona: &str) -> Self {
        Self::new(AgentKind::Assistant, "", persona, persona.trim().to_string())
    }

    pub fn flow(flow_id: &str) -> Self {
        Self::new(AgentKind::Flow, "", flow_id, format!("flow {}", flow_id.trim()))
    }

    /// Stable id: `local/<model>`, `cluster/<node>/<model>`, `cloud/<provider>/<model>`,
    /// `claude-code[/<model>]`, `antigravity[/<model>]`, `codex[/<model>]`,
    /// `assistant/<persona>`, `flow/<id>`, `human/<name>`.
    pub fn agent_id(&self) -> String {
        let with_model = |base: &str| if self.model.is_empty() { base.to_string() } else { format!("{base}/{}", clean(&self.model)) };
        match self.kind {
            AgentKind::Human => format!("human/{}", clean(&self.scope)),
            AgentKind::LocalModel => format!("local/{}", clean(&self.model)),
            AgentKind::ClusterModel => format!("cluster/{}/{}", clean(&self.scope), clean(&self.model)),
            AgentKind::CloudModel => format!("cloud/{}/{}", clean(&self.scope), clean(&self.model)),
            AgentKind::ClaudeCode => with_model("claude-code"),
            AgentKind::Antigravity => with_model("antigravity"),
            AgentKind::Codex => with_model("codex"),
            AgentKind::Assistant => format!("assistant/{}", clean(&self.scope.to_lowercase())),
            AgentKind::Flow => format!("flow/{}", clean(&self.scope)),
        }
    }
}

/// The public half of an identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityCard {
    pub agent_id: String,
    pub display_name: String,
    pub kind: AgentKind,
    #[serde(default)]
    pub model: String,
    /// `ssh-ed25519 AAAA…` (no comment).
    pub pubkey: String,
    /// `SHA256:…`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    /// Unix seconds.
    pub created: u64,
    /// SHA-256 of a local model's weights when the caller knows it (see `mn-engine` integrity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights_sha256: Option<String>,
    /// Earlier public keys (a lost keyring was replaced); still accepted for old signatures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired: Vec<String>,
}

impl IdentityCard {
    pub fn public_key(&self) -> Result<PublicKey> {
        mn_keys::sign::parse_key(&self.pubkey).map_err(ProvError::Key)
    }

    pub fn is_human(&self) -> bool {
        self.kind.is_human()
    }
}

#[derive(Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    agents: Vec<IdentityCard>,
}

/// This machine's public cards, without opening the key vault.
pub fn load_registry(state_dir: &Path) -> Result<Vec<IdentityCard>> {
    let p = state_dir.join(REGISTRY_FILE);
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let f: RegistryFile = serde_json::from_slice(&bytes)?;
    if f.version > REGISTRY_VERSION {
        return Err(ProvError::Invalid(format!("{} was written by a newer version (v{})", p.display(), f.version)));
    }
    Ok(f.agents)
}

fn save_registry(state_dir: &Path, cards: &[IdentityCard]) -> Result<()> {
    let text = serde_json::to_string_pretty(&RegistryFile { version: REGISTRY_VERSION, agents: cards.to_vec() })?;
    crate::write_atomic(&state_dir.join(REGISTRY_FILE), text.as_bytes())
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// One agent's key, unlocked. Signs ledger records, messages and commits.
pub struct Signer {
    card: IdentityCard,
    key: PrivateKey,
}

impl Signer {
    pub fn card(&self) -> &IdentityCard {
        &self.card
    }

    pub fn agent_id(&self) -> &str {
        &self.card.agent_id
    }

    pub fn public_key(&self) -> &PublicKey {
        self.key.public_key()
    }

    /// SSHSIG (PEM armour) over `data` in `namespace`.
    pub fn sign(&self, namespace: &str, data: &[u8]) -> Result<String> {
        mn_keys::sign::sign_bytes(&self.key, namespace, data).map_err(ProvError::Key)
    }

    /// Sign a free-form message in the `mn-agent` namespace.
    pub fn sign_message(&self, data: &[u8]) -> Result<String> {
        self.sign(NAMESPACE, data)
    }
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signer").field("agent_id", &self.card.agent_id).field("fingerprint", &self.card.fingerprint).finish_non_exhaustive()
    }
}

/// The agent keyring (private keys, encrypted) plus the public registry.
pub struct Agents {
    state: PathBuf,
    vault: Vault,
    cards: Vec<IdentityCard>,
}

impl Agents {
    /// Open (or create) the keyring in `state_dir` with `secret` (8+ characters).
    pub fn open(state_dir: &Path, secret: &str) -> Result<Self> {
        ensure_private_dir(state_dir)?;
        let vp = state_dir.join(KEYRING_FILE);
        let vault = if Vault::exists(&vp) { Vault::unlock(&vp, secret)? } else { Vault::create(&vp, secret)? };
        Ok(Self { state: state_dir.to_path_buf(), vault, cards: load_registry(state_dir)? })
    }

    /// The card for `spec`, creating its key on first use. A card whose key
    /// is missing from the vault (keyring reset) gets a new key; the old
    /// public key is kept in `retired`.
    pub fn ensure(&mut self, spec: &AgentSpec) -> Result<IdentityCard> {
        let id = spec.agent_id();
        let target = format!("{VAULT_TARGET}{id}");
        let key = match self.vault.key_for(&target)? {
            Some(info) => self.vault.private_key(&info.id)?,
            None => {
                let info = self.vault.generate(KeyKind::Ed25519, &id)?;
                self.vault.associate(&target, &info.id)?;
                self.vault.private_key(&info.id)?
            }
        };
        let pubkey = key_line(key.public_key());
        let fp = fingerprint(key.public_key());
        let card = match self.cards.iter_mut().find(|c| c.agent_id == id) {
            Some(c) if c.pubkey == pubkey => return Ok(c.clone()),
            Some(c) => {
                let old = std::mem::replace(&mut c.pubkey, pubkey);
                if !c.retired.contains(&old) {
                    c.retired.push(old);
                }
                c.fingerprint = fp;
                c.clone()
            }
            None => {
                let c = IdentityCard {
                    agent_id: id,
                    display_name: spec.display_name.clone(),
                    kind: spec.kind,
                    model: spec.model.clone(),
                    pubkey,
                    fingerprint: fp,
                    created: crate::now_secs(),
                    weights_sha256: None,
                    retired: Vec::new(),
                };
                self.cards.push(c.clone());
                c
            }
        };
        save_registry(&self.state, &self.cards)?;
        Ok(card)
    }

    pub fn card(&self, agent_id: &str) -> Option<&IdentityCard> {
        self.cards.iter().find(|c| c.agent_id == agent_id)
    }

    pub fn cards(&self) -> &[IdentityCard] {
        &self.cards
    }

    /// The unlocked key of an agent created with [`Agents::ensure`].
    pub fn signer(&self, agent_id: &str) -> Result<Signer> {
        let card = self.card(agent_id).ok_or_else(|| ProvError::NotFound(format!("agent {agent_id}")))?.clone();
        let info = self.vault.key_for(&format!("{VAULT_TARGET}{agent_id}"))?.ok_or_else(|| ProvError::NotFound(format!("key of {agent_id}")))?;
        let key = self.vault.private_key(&info.id)?;
        if key_line(key.public_key()) != card.pubkey {
            return Err(ProvError::Key(format!("the key of {agent_id} does not match its card; call ensure() first")));
        }
        Ok(Signer { card, key })
    }

    /// Record the SHA-256 of a local model's weights on its card.
    pub fn set_weights(&mut self, agent_id: &str, sha256: Option<String>) -> Result<IdentityCard> {
        let c = self.cards.iter_mut().find(|c| c.agent_id == agent_id).ok_or_else(|| ProvError::NotFound(format!("agent {agent_id}")))?;
        c.weights_sha256 = sha256;
        let out = c.clone();
        save_registry(&self.state, &self.cards)?;
        Ok(out)
    }
}

// ------------------------------------------------------------------ allowed_signers

fn key_entry(agent_id: &str, pubkey: &str) -> String {
    format!("{agent_id} namespaces=\"{NAMESPACE},{GIT_NAMESPACE}\" {pubkey}\n")
}

/// The lines publishing one card: a `# card {json}` comment (the full card),
/// the key line, and one line per retired key.
pub fn card_block(card: &IdentityCard) -> String {
    let mut s = format!("# card {}\n", serde_json::to_string(card).unwrap_or_default());
    s.push_str(&key_entry(&card.agent_id, &card.pubkey));
    for old in &card.retired {
        s.push_str(&format!("# retired key of {}\n", card.agent_id));
        s.push_str(&key_entry(&card.agent_id, old));
    }
    s
}

fn principal_of(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    mn_keys::sign::parse_allowed_signers(t).into_iter().next().map(|s| s.name)
}

fn card_comment_agent(line: &str) -> Option<String> {
    let json = line.trim().strip_prefix("# card ")?;
    serde_json::from_str::<IdentityCard>(json).ok().map(|c| c.agent_id)
}

/// Add or replace one card in allowed_signers text. `None` when it is already there unchanged.
pub fn upsert_card(text: &str, card: &IdentityCard) -> Option<String> {
    let block = card_block(card);
    if text.contains(&block) {
        return None;
    }
    let id = &card.agent_id;
    let retired_marker = format!("# retired key of {id}");
    let mut out = String::new();
    if text.trim().is_empty() {
        out.push_str(HEADER);
    }
    for line in text.lines() {
        let mine = principal_of(line).as_deref() == Some(id.as_str())
            || card_comment_agent(line).as_deref() == Some(id.as_str())
            || line.trim() == retired_marker;
        if !mine {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(&block);
    Some(out)
}

/// Cards published in allowed_signers text (a `# card` comment followed by its matching key line).
pub fn parse_cards(text: &str) -> Vec<IdentityCard> {
    let mut out = Vec::new();
    let mut pending: Option<IdentityCard> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(json) = t.strip_prefix("# card ") {
            pending = serde_json::from_str(json).ok();
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(card) = pending.take() {
            if let Some(s) = mn_keys::sign::parse_allowed_signers(t).into_iter().next() {
                if s.name == card.agent_id && key_line(&s.key) == card.pubkey {
                    out.push(card);
                }
            }
        }
    }
    out
}

// ------------------------------------------------------------------ trust

/// Where a trusted agent key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeySource {
    /// This machine's registry (authoritative).
    Registry,
    /// The project's published allowed_signers (identities from elsewhere).
    Project,
}

#[derive(Debug, Clone)]
pub struct TrustedKey {
    pub agent_id: String,
    pub key: PublicKey,
    pub source: KeySource,
    pub retired: bool,
    pub card: Option<IdentityCard>,
}

/// Keys that count when checking signatures.
///
/// The registry wins: a published entry that gives a registry agent another
/// key, or reuses a key under another name, is a conflict and is ignored.
/// Only registry cards of kind `human` count as the human; identities known
/// only from a project file are always treated as agents.
#[derive(Debug, Clone, Default)]
pub struct TrustSet {
    pub keys: Vec<TrustedKey>,
    /// People who may sign the project (`.maker/allowed_signers`, ADR 0028).
    pub humans: Vec<mn_keys::sign::Signer>,
    /// `(agent id, explanation)` for ignored published entries.
    pub conflicts: Vec<(String, String)>,
}

impl TrustSet {
    pub fn from_registry(cards: &[IdentityCard]) -> Self {
        let mut t = TrustSet::default();
        for c in cards {
            if let Ok(key) = c.public_key() {
                t.keys.push(TrustedKey { agent_id: c.agent_id.clone(), key, source: KeySource::Registry, retired: false, card: Some(c.clone()) });
            }
            for old in &c.retired {
                if let Ok(key) = mn_keys::sign::parse_key(old) {
                    t.keys.push(TrustedKey { agent_id: c.agent_id.clone(), key, source: KeySource::Registry, retired: true, card: Some(c.clone()) });
                }
            }
        }
        t
    }

    /// Add the agents published in a project's `.maker/agents/allowed_signers`.
    pub fn add_published(&mut self, text: &str) {
        let cards = parse_cards(text);
        for s in mn_keys::sign::parse_allowed_signers(text) {
            if s.namespaces.as_ref().is_some_and(|ns| !ns.iter().any(|n| n == NAMESPACE || n == GIT_NAMESPACE)) {
                continue;
            }
            if let Some(k) = self.keys.iter().find(|k| k.key.key_data() == s.key.key_data()) {
                if k.agent_id != s.name {
                    self.conflicts.push((s.name.clone(), format!("{} is published with the key of {} ({})", s.name, k.agent_id, fingerprint(&s.key))));
                }
                continue;
            }
            if self.keys.iter().any(|k| k.agent_id == s.name && k.source == KeySource::Registry) {
                self.conflicts.push((
                    s.name.clone(),
                    format!("{} is published with key {} but this machine's registry has a different key; the published one is ignored", s.name, fingerprint(&s.key)),
                ));
                continue;
            }
            let line = key_line(&s.key);
            let card = cards.iter().find(|c| c.agent_id == s.name && c.pubkey == line).cloned();
            self.keys.push(TrustedKey { agent_id: s.name, key: s.key, source: KeySource::Project, retired: false, card });
        }
    }

    /// Add the people in a project's `.maker/allowed_signers`.
    pub fn add_humans(&mut self, text: &str) {
        self.humans.extend(mn_keys::sign::parse_allowed_signers(text));
    }

    pub fn agent_for_key(&self, key: &PublicKey) -> Option<&TrustedKey> {
        self.keys.iter().find(|k| k.key.key_data() == key.key_data())
    }

    pub fn human_for_key(&self, key: &PublicKey, namespace: &str) -> Option<&mn_keys::sign::Signer> {
        self.humans
            .iter()
            .find(|s| s.key.key_data() == key.key_data() && s.namespaces.as_ref().is_none_or(|n| n.iter().any(|x| x == namespace)))
    }

    /// Registry card first, then a published card.
    pub fn card(&self, agent_id: &str) -> Option<&IdentityCard> {
        let mut found = None;
        for k in self.keys.iter().filter(|k| k.agent_id == agent_id) {
            if let Some(c) = &k.card {
                if k.source == KeySource::Registry {
                    return Some(c);
                }
                found = found.or(Some(c));
            }
        }
        found
    }

    pub fn knows(&self, agent_id: &str) -> bool {
        self.keys.iter().any(|k| k.agent_id == agent_id)
    }

    /// A registry identity of kind `human`.
    pub fn is_human(&self, agent_id: &str) -> bool {
        self.keys.iter().any(|k| k.agent_id == agent_id && k.source == KeySource::Registry && k.card.as_ref().is_some_and(|c| c.is_human()))
    }

    /// How to show an agent: its card's display name, else the id.
    pub fn display_name(&self, agent_id: &str) -> String {
        self.card(agent_id).map(|c| c.display_name.clone()).unwrap_or_else(|| agent_id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, key: &str) -> IdentityCard {
        IdentityCard {
            agent_id: id.into(),
            display_name: id.into(),
            kind: AgentKind::LocalModel,
            model: "m".into(),
            pubkey: key.into(),
            fingerprint: "SHA256:x".into(),
            created: 1,
            weights_sha256: None,
            retired: vec![],
        }
    }

    const K1: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOHxgRZxRY1ly9rq0pk8s1uLGN6wMVEJSeWhV6WckDaR";
    const K2: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIL0f5rJ8B6mJzDNFhHn5s2V0gIhZsHnNbK1J8T9cGqAz";

    #[test]
    fn upsert_parse_and_replace() {
        let a = card("local/a", K1);
        let t = upsert_card("", &a).unwrap();
        assert!(t.starts_with("# BLADE agent identities"));
        assert_eq!(upsert_card(&t, &a), None, "unchanged");
        assert_eq!(parse_cards(&t), vec![a.clone()]);
        let b = card("cloud/x/y", K2);
        let t = upsert_card(&t, &b).unwrap();
        assert_eq!(parse_cards(&t), vec![a.clone(), b.clone()]);
        // A rotated key replaces the old block and keeps the old key as retired.
        let mut a2 = card("local/a", K2);
        a2.retired = vec![K1.into()];
        let t2 = upsert_card(&t, &a2).unwrap();
        assert_eq!(parse_cards(&t2), vec![b.clone(), a2.clone()]);
        assert_eq!(mn_keys::sign::parse_allowed_signers(&t2).len(), 3);
        // The published file uses stock OpenSSH syntax only.
        for line in t2.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            assert!(line.contains(" namespaces=\"mn-agent,git\" ssh-ed25519 "), "{line}");
        }
    }

    #[test]
    fn trust_prefers_the_registry_and_reports_conflicts() {
        let reg = vec![card("local/a", K1)];
        let mut t = TrustSet::from_registry(&reg);
        let published = format!("{}{}", key_entry("local/a", K2), key_entry("cloud/x/y", K1));
        t.add_published(&published);
        assert_eq!(t.keys.len(), 1, "both published lines are ignored");
        assert_eq!(t.conflicts.len(), 2);
        let mut t = TrustSet::from_registry(&reg);
        t.add_published(&key_entry("cloud/x/y", K2));
        assert_eq!(t.keys.len(), 2);
        assert_eq!(t.keys[1].source, KeySource::Project);
        assert!(!t.is_human("cloud/x/y"));
    }
}
