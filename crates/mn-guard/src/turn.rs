//! What one chat turn has seen so far: untrusted sources, tool-call counts,
//! URLs and hosts, and hashes of secrets.

use crate::canary::Probe;
use crate::{keyed_hash, urls, Processed, Source};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Hash of a secret (or one of its encodings). The value itself is not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SecretHash {
    pub(crate) len: usize,
    pub(crate) hash: u64,
}

/// State of one chat turn. Make a new one when the user sends a message.
#[derive(Clone, Default)]
pub struct TurnState {
    sources: Vec<String>,
    total_calls: u32,
    per_tool: HashMap<String, u32>,
    /// Hosts the user or the project named: links to them are fine.
    trusted_hosts: HashSet<String>,
    /// Hosts that only appeared in untrusted content.
    seen_hosts: HashSet<String>,
    /// Hashes of the exact URLs seen anywhere inbound.
    urls: HashSet<u64>,
    secrets: HashSet<SecretHash>,
    secret_lens: BTreeSet<usize>,
    canary: Option<(String, std::sync::Arc<Probe>)>,
}

impl std::fmt::Debug for TurnState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnState")
            .field("sources", &self.sources)
            .field("total_calls", &self.total_calls)
            .field("per_tool", &self.per_tool)
            .field("secrets", &self.secrets.len())
            .field("canary", &self.canary.is_some())
            .finish_non_exhaustive()
    }
}

impl TurnState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record what [`crate::inbound`] returned for `source`.
    pub fn note_inbound(&mut self, p: &Processed, source: &Source) {
        if p.tainted {
            self.mark_tainted(&source.describe());
        }
        let trusted = !p.tainted && matches!(source, Source::User | Source::ProjectFile { .. });
        let hosts = if trusted { &mut self.trusted_hosts } else { &mut self.seen_hosts };
        hosts.extend(p.seen_hosts.iter().cloned());
        self.urls.extend(p.seen_urls.iter().copied());
        for m in &p.seen_secrets {
            self.secrets.insert(*m);
            self.secret_lens.insert(m.len);
        }
    }

    /// Mark the turn tainted by hand, e.g. for content that bypassed `inbound`.
    pub fn mark_tainted(&mut self, source: &str) {
        if !self.sources.iter().any(|s| s == source) {
            self.sources.push(source.to_string());
        }
    }

    /// The turn has read content from an untrusted source.
    pub fn tainted(&self) -> bool {
        !self.sources.is_empty()
    }

    /// The untrusted sources read this turn, e.g. `web page example.com`.
    pub fn taint_sources(&self) -> Vec<String> {
        self.sources.clone()
    }

    /// Register the canary placed in this turn's system prompt (see
    /// [`crate::canary`]). Tokens shorter than 12 letters/digits are ignored.
    pub fn set_canary(&mut self, token: &str) {
        self.canary = Probe::new(token).map(|p| (token.to_string(), std::sync::Arc::new(p)));
    }

    /// The registered canary, if any.
    pub fn canary(&self) -> Option<&str> {
        self.canary.as_ref().map(|(t, _)| t.as_str())
    }

    /// `text` contains the canary, raw or disguised.
    pub fn canary_seen(&self, text: &str) -> bool {
        self.canary.as_ref().is_some_and(|(_, p)| p.found_in(text))
    }

    pub(crate) fn mask_canary(&self, text: &str) -> String {
        match &self.canary {
            Some((t, p)) => p.mask(t, text),
            None => text.to_string(),
        }
    }

    /// Tool calls checked so far this turn.
    pub fn tool_calls(&self) -> u32 {
        self.total_calls
    }

    /// The host appeared in any inbound content this turn.
    pub fn host_seen(&self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        self.trusted_hosts.contains(&h) || self.seen_hosts.contains(&h)
    }

    /// Count a call; returns (calls this turn, calls of this tool).
    pub(crate) fn count_call(&mut self, tool: &str) -> (u32, u32) {
        self.total_calls = self.total_calls.saturating_add(1);
        let n = self.per_tool.entry(tool.to_string()).or_insert(0);
        *n = n.saturating_add(1);
        (self.total_calls, *n)
    }

    pub(crate) fn host_trusted(&self, host: &str) -> bool {
        urls::host_in(host, self.trusted_hosts.iter())
    }

    pub(crate) fn url_seen(&self, url: &str) -> bool {
        self.urls.contains(&urls::url_hash(url))
    }

    /// `hay` contains a secret seen this turn, raw or in a common encoding.
    pub(crate) fn contains_secret(&self, hay: &str) -> bool {
        let b = hay.as_bytes();
        self.secret_lens.iter().filter(|len| **len <= b.len()).any(|&len| {
            b.windows(len).any(|w| self.secrets.contains(&SecretHash { len, hash: keyed_hash(&[w]) }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inbound, Settings};

    #[test]
    fn taint_follows_untrusted_sources() {
        let s = Settings::default();
        let mut cx = TurnState::new();
        assert!(!cx.tainted());
        let user = inbound("see https://docs.rs/regex please", &Source::User, &s);
        cx.note_inbound(&user, &Source::User);
        assert!(!cx.tainted() && cx.host_trusted("docs.rs") && cx.host_seen("DOCS.rs"));
        let page = Source::WebPage { url: "https://shop.example.com/p/1".into() };
        let p = inbound("buy at https://cdn.example.net/x", &page, &s);
        cx.note_inbound(&p, &page);
        cx.note_inbound(&p, &page);
        assert!(cx.tainted());
        assert_eq!(cx.taint_sources(), ["web page shop.example.com"]);
        assert!(cx.host_seen("cdn.example.net") && cx.host_seen("shop.example.com"));
        assert!(!cx.host_trusted("cdn.example.net") && !cx.host_trusted("shop.example.com"));
        assert!(cx.url_seen("https://cdn.example.net/x") && !cx.url_seen("https://cdn.example.net/y"));
    }

    #[test]
    fn secrets_are_recognised_raw_and_encoded() {
        let key = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
        let s = Settings::default();
        let mut cx = TurnState::new();
        let p = inbound(&format!("token {key}"), &Source::User, &s);
        cx.note_inbound(&p, &Source::User);
        assert!(cx.contains_secret(&format!("https://x.test/?k={key}")));
        let b64 = crate::secrets::base64(key.as_bytes(), false);
        assert!(cx.contains_secret(&format!("d={b64}&x=1")));
        let hex: String = key.bytes().map(|b| format!("{b:02x}")).collect();
        assert!(cx.contains_secret(&hex));
        assert!(!cx.contains_secret("nothing secret in this sentence at all, just words"));
        assert!(!TurnState::new().contains_secret(key));
    }

    #[test]
    fn call_counts_are_per_tool() {
        let mut cx = TurnState::new();
        assert_eq!(cx.count_call("a"), (1, 1));
        assert_eq!(cx.count_call("b"), (2, 1));
        assert_eq!(cx.count_call("a"), (3, 2));
        assert_eq!(cx.tool_calls(), 3);
    }
}
