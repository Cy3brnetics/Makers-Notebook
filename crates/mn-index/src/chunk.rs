//! Search chunks: Markdown by heading section, code by top-level symbol,
//! other text by paragraph. Long pieces are windowed with a small overlap.

use crate::extract::Lang;
use crate::lex::doc_start;
use crate::{SymKind, Symbol};

/// About 300 tokens at ~4 chars/token.
pub const MAX_CHARS: usize = 1200;
/// A trailing paragraph this short is repeated at the start of the next piece.
const OVERLAP_PARA: usize = 300;
const OVERLAP_LINES: usize = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub start_line: u32,
    pub end_line: u32,
    pub title: String,
    pub text: String,
}

struct Ctx<'a> {
    lines: Vec<&'a str>,
    out: Vec<Draft>,
}

impl Ctx<'_> {
    fn len(&self, s: u32, e: u32) -> usize {
        (s..=e).map(|l| self.lines[l as usize - 1].len() + 1).sum()
    }

    fn emit(&mut self, mut s: u32, mut e: u32, title: &str) {
        while s <= e && self.lines[s as usize - 1].trim().is_empty() {
            s += 1;
        }
        while e >= s && self.lines[e as usize - 1].trim().is_empty() {
            e -= 1;
        }
        if s > e {
            return;
        }
        let text = self.lines[s as usize - 1..e as usize].join("\n");
        self.out.push(Draft { start_line: s, end_line: e, title: title.to_string(), text });
    }

    /// Fixed windows of lines up to `MAX_CHARS`, overlapping by a few lines.
    fn window(&mut self, s: u32, e: u32, title: &str) {
        let mut a = s;
        while a <= e {
            let mut len = 0;
            let mut b = a;
            while b <= e {
                len += self.lines[b as usize - 1].len() + 1;
                if len > MAX_CHARS && b > a {
                    break;
                }
                b += 1;
            }
            self.emit(a, b - 1, title);
            if b > e {
                break;
            }
            a = (a + 1).max(b.saturating_sub(OVERLAP_LINES as u32));
        }
    }

    /// Group paragraphs (runs of non-blank lines) up to `MAX_CHARS`.
    fn paragraphs(&mut self, s: u32, e: u32, title: &str) {
        let mut paras: Vec<(u32, u32)> = Vec::new();
        let mut cur: Option<u32> = None;
        for l in s..=e {
            let blank = self.lines[l as usize - 1].trim().is_empty();
            match (blank, cur) {
                (false, None) => cur = Some(l),
                (true, Some(ps)) => {
                    paras.push((ps, l - 1));
                    cur = None;
                }
                _ => {}
            }
        }
        if let Some(ps) = cur {
            paras.push((ps, e));
        }
        let mut group: Vec<(u32, u32)> = Vec::new();
        let mut glen = 0;
        for p in paras {
            let plen = self.len(p.0, p.1);
            if plen > MAX_CHARS {
                if let (Some(f), Some(l)) = (group.first(), group.last()) {
                    let (gs, ge) = (f.0, l.1);
                    self.emit(gs, ge, title);
                }
                group.clear();
                glen = 0;
                self.window(p.0, p.1, title);
                continue;
            }
            if glen + plen > MAX_CHARS && !group.is_empty() {
                let (gs, ge) = (group[0].0, group[group.len() - 1].1);
                self.emit(gs, ge, title);
                let last = group[group.len() - 1];
                let multi = group.len() > 1;
                group.clear();
                glen = 0;
                if multi && self.len(last.0, last.1) <= OVERLAP_PARA {
                    glen = self.len(last.0, last.1);
                    group.push(last);
                }
            }
            group.push(p);
            glen += plen;
        }
        if let (Some(f), Some(l)) = (group.first(), group.last()) {
            let (gs, ge) = (f.0, l.1);
            self.emit(gs, ge, title);
        }
    }
}

/// Title for a code symbol: `Container::name` (or `name`).
pub fn qualified(s: &Symbol) -> String {
    match &s.container {
        Some(c) if !c.is_empty() => format!("{c}::{}", s.name),
        _ => s.name.clone(),
    }
}

pub fn chunk(lang: Lang, rel: &str, src: &str, syms: &[Symbol]) -> Vec<Draft> {
    let lines: Vec<&str> = src.split('\n').collect();
    let n = lines.len() as u32;
    let fname = rel.rsplit('/').next().unwrap_or(rel).to_string();
    let mut cx = Ctx { lines, out: Vec::new() };
    if n == 0 {
        return Vec::new();
    }
    match lang {
        Lang::Markdown => {
            let heads: Vec<&Symbol> = syms.iter().filter(|s| s.kind == SymKind::Heading).collect();
            let first = heads.first().map_or(n + 1, |h| h.line);
            if first > 1 {
                cx.paragraphs(1, first - 1, &fname);
            }
            for (k, h) in heads.iter().enumerate() {
                let end = heads.get(k + 1).map_or(n, |nx| nx.line - 1);
                let title = match &h.container {
                    Some(c) => format!("{c} > {}", h.name),
                    None => h.name.clone(),
                };
                cx.paragraphs(h.line, end.max(h.line), &title);
            }
        }
        l if l.is_code() => {
            let mut units: Vec<&Symbol> = syms
                .iter()
                .filter(|s| {
                    !s.decl_only
                        && matches!(
                            s.kind,
                            SymKind::Function | SymKind::Method | SymKind::Class | SymKind::Struct | SymKind::Enum | SymKind::Module
                        )
                })
                .collect();
            units.sort_by_key(|s| (s.line, std::cmp::Reverse(s.end_line)));
            let mut pos = 1u32; // first line not yet covered
            let mut last_end = 0u32;
            for u in units {
                if u.line <= last_end {
                    continue; // nested in an earlier unit
                }
                let start = doc_start(&cx.lines, u.line, l.family()).unwrap_or(u.line).max(pos);
                if start > pos {
                    cx.paragraphs(pos, start - 1, &fname);
                }
                let end = u.end_line.min(n).max(u.line);
                cx.window(start, end, &qualified(u));
                pos = end + 1;
                last_end = end;
            }
            if pos <= n {
                cx.paragraphs(pos, n, &fname);
            }
        }
        _ => cx.paragraphs(1, n, &fname),
    }
    cx.out
}
