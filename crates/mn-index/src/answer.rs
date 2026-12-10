//! Canned one- or two-line answers for common symbol questions, built from
//! the index, so a small model can quote them instead of reading files.

use crate::{chunk::qualified, Index, SymKind, Symbol};
use regex::Regex;
use std::sync::LazyLock;

const X: &str = r"`?([A-Za-z_$~][\w:.~$]*)(?:\(\))?`?";

static CALLERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:(?:what|who|which\s+functions?)\s+(?:calls|uses|invokes)\s+{X}|callers\s+of\s+{X}|where\s+(?:is|are)\s+{X}\s+(?:used|called|referenced|invoked)|(?:find\s+|show\s+)?(?:usages|references|uses|calls)\s+(?:of|to)\s+{X})$"
    ))
    .expect("static regex")
});
static PARAMS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:what\s+(?:does|do)\s+{X}\s+(?:take|accept|expect)|what\s+(?:are\s+)?(?:the\s+)?(?:params|parameters|arguments|args)\s+(?:of|for|to)\s+{X}|(?:what\s+is\s+the\s+)?(?:signature|prototype)\s+(?:of|for)\s+{X}|how\s+do\s+(?:i|you|we)\s+call\s+{X})$"
    ))
    .expect("static regex")
});
static DEFINED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:where\s+(?:is|are)\s+(?:the\s+)?(?:function\s+|method\s+|class\s+|struct\s+|macro\s+|module\s+|constant\s+)?{X}(?:\s+(?:defined|declared|implemented))?|where'?s\s+{X}(?:\s+(?:defined|declared|implemented))?|(?:find|show)\s+(?:me\s+)?(?:the\s+)?definition\s+of\s+{X}|go\s*to\s+(?:the\s+)?(?:definition\s+of\s+)?{X})$"
    ))
    .expect("static regex")
});
static PIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:which|what)\s+(?:gpio\s+)?pin\s+(?:is|are|does|do)\s+(?:the\s+|my\s+)?(.+?)(?:\s+(?:on|connected\s+to|attached\s+to|wired\s+to|using|use|uses|at))?|(?:the\s+|my\s+)?(.+?)\s+pin(?:\s+number)?|where\s+is\s+(?:the\s+)?(.+?)\s+(?:connected|wired|attached))$",
    )
    .expect("static regex")
});

fn cap(m: &regex::Captures) -> Option<String> {
    m.iter().skip(1).flatten().next().map(|g| g.as_str().trim().to_string())
}

fn loc(s: &Symbol) -> String {
    format!("{}:{}", s.file, s.line)
}

fn with_more(mut parts: Vec<String>, total: usize) -> String {
    let shown = parts.len();
    let mut s = std::mem::take(&mut parts).join("; ");
    if total > shown {
        s.push_str(&format!(" (+{} more)", total - shown));
    }
    s
}

impl Index {
    /// Answer "where is X defined", "which pin is X on", "what calls X" and
    /// "what does X take" from the index, or `None` when the question does
    /// not match a pattern (or the index has nothing relevant).
    pub fn answer_symbol_query(&self, question: &str) -> Option<String> {
        let q = question.trim().trim_end_matches(['?', '.', '!']).trim();
        if let Some(c) = CALLERS.captures(q) {
            return self.answer_callers(&cap(&c)?);
        }
        if let Some(c) = PARAMS.captures(q) {
            return self.answer_params(&cap(&c)?);
        }
        if let Some(c) = PIN.captures(q) {
            if let Some(a) = self.answer_pin(&cap(&c)?) {
                return Some(a);
            }
        }
        if let Some(c) = DEFINED.captures(q) {
            return self.answer_definition(&cap(&c)?);
        }
        None
    }

    fn answer_definition(&self, name: &str) -> Option<String> {
        let defs = self.definition(name).ok()?;
        if defs.is_empty() {
            let near = self.symbols(name, None, 1).ok()?.into_iter().next()?;
            return Some(format!("No definition of `{name}` in the index. Closest: `{}` at {}.", qualified(&near), loc(&near)));
        }
        if defs.len() == 1 {
            let d = &defs[0];
            return Some(format!("`{}` is defined at {}: `{}`", qualified(d), loc(d), d.signature));
        }
        let parts: Vec<String> = defs.iter().take(3).map(|d| format!("{} (`{}`)", loc(d), d.signature)).collect();
        Some(format!("`{name}` is defined in {} places: {}", defs.len(), with_more(parts, defs.len())))
    }

    fn answer_params(&self, name: &str) -> Option<String> {
        let defs = self.definition(name).ok()?;
        let d = defs
            .iter()
            .find(|d| matches!(d.kind, SymKind::Function | SymKind::Method | SymKind::Macro | SymKind::Module))
            .or(defs.first())?;
        let mut s = format!("`{}` ({})", d.signature, loc(d));
        if !d.doc.is_empty() {
            s.push_str(&format!("\n{}", d.doc));
        }
        Some(s)
    }

    fn answer_callers(&self, name: &str) -> Option<String> {
        let refs = self.references(name, 500).ok()?;
        if refs.is_empty() {
            return (!self.definition(name).ok()?.is_empty()).then(|| format!("Nothing in the index calls `{name}`."));
        }
        // one entry per calling function (first occurrence)
        let mut seen = std::collections::HashSet::new();
        let mut parts = Vec::new();
        for r in &refs {
            let key = r.container.clone().unwrap_or_else(|| format!("{}:{}", r.file, r.line));
            if seen.insert(key.clone()) {
                parts.push(match &r.container {
                    Some(c) => format!("{c} ({}:{})", r.file, r.line),
                    None => format!("{}:{}", r.file, r.line),
                });
            }
        }
        let total = parts.len();
        parts.truncate(5);
        Some(format!("`{name}` is used from {}", with_more(parts, total)))
    }

    fn answer_pin(&self, what: &str) -> Option<String> {
        let what = what.trim().trim_matches('`');
        if what.is_empty() || what.split_whitespace().count() > 4 {
            return None;
        }
        let joined = what.split_whitespace().collect::<Vec<_>>().join("_");
        let mut found: Vec<Symbol> = Vec::new();
        let mut queries = vec![joined.clone()];
        queries.extend(what.split_whitespace().filter(|w| w.len() > 2).map(str::to_string));
        for q in &queries {
            for s in self.symbols(q, Some(SymKind::Pin), 5).ok()? {
                if !found.iter().any(|f| f.file == s.file && f.line == s.line) {
                    found.push(s);
                }
            }
            if !found.is_empty() {
                break;
            }
        }
        if found.is_empty() {
            // `#define LED 13`: a constant whose value looks like a pin
            found = self
                .symbols(&joined, Some(SymKind::Const), 5)
                .ok()?
                .into_iter()
                .chain(self.symbols(&joined, Some(SymKind::Macro), 5).ok()?)
                .filter(|s| s.value.as_deref().is_some_and(|v| crate::is_pin("pin", Some(v))))
                .collect();
        }
        if found.is_empty() {
            return None;
        }
        let total = found.len();
        let parts: Vec<String> = found
            .iter()
            .take(3)
            .map(|s| match &s.value {
                Some(v) => format!("{} = {} ({}: `{}`)", s.name, v, loc(s), s.signature),
                None => format!("{} ({}: `{}`)", s.name, loc(s), s.signature),
            })
            .collect();
        Some(with_more(parts, total))
    }
}
