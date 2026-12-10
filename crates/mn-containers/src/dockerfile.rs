//! A Dockerfile parser that is good enough for linting and pinning: parser
//! directives, line continuations (with comment and blank lines inside them),
//! BuildKit heredocs, flags, exec (JSON) form, stages and global `ARG`s.
//!
//! It never fails: problems (no `FROM`, an unknown instruction, an
//! unterminated heredoc) are collected in [`Dockerfile::issues`].

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;

/// Instructions Docker knows.
pub const KNOWN: &[&str] = &["ADD", "ARG", "CMD", "COPY", "ENTRYPOINT", "ENV", "EXPOSE", "FROM", "HEALTHCHECK", "LABEL", "MAINTAINER", "ONBUILD", "RUN", "SHELL", "STOPSIGNAL", "USER", "VOLUME", "WORKDIR"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Heredoc {
    pub name: String,
    pub body: String,
    /// `<<-EOF`: leading tabs are stripped from the body and the terminator.
    pub strip_tabs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instruction {
    /// 1-based line where the instruction starts.
    pub line: usize,
    /// 1-based last line, including continuations and heredoc bodies.
    pub end_line: usize,
    /// Upper case.
    pub keyword: String,
    /// Leading `--name[=value]` flags, in order.
    pub flags: Vec<(String, Option<String>)>,
    /// Everything after the flags, continuations joined.
    pub args: String,
    /// The JSON (exec) form, when the arguments are a JSON string array.
    /// For `HEALTHCHECK CMD [...]` this is the array after `CMD`.
    pub exec: Option<Vec<String>>,
    pub heredocs: Vec<Heredoc>,
    /// Rule ids from a `# mn-lint ignore=…` comment right before it.
    pub ignores: Vec<String>,
    /// Index into [`Dockerfile::stages`]; `None` before the first `FROM`.
    pub stage: Option<usize>,
}

impl Instruction {
    /// Value of the first `--name=value` flag.
    pub fn flag(&self, name: &str) -> Option<&str> {
        self.flags.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.as_deref())
    }

    /// Every value of a repeatable flag (`--mount`).
    pub fn flag_values(&self, name: &str) -> Vec<&str> {
        self.flags.iter().filter(|(n, _)| n == name).filter_map(|(_, v)| v.as_deref()).collect()
    }

    pub fn has_flag(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == name)
    }

    /// The command text a shell would see: the arguments (or the exec array
    /// joined with spaces) plus heredoc bodies.
    pub fn shell_text(&self) -> String {
        let mut s = match &self.exec {
            Some(v) => v.join(" "),
            None => self.args.clone(),
        };
        for h in &self.heredocs {
            s.push('\n');
            s.push_str(&h.body);
        }
        s
    }

    /// Whitespace-separated words of the arguments, honouring simple quotes.
    pub fn words(&self) -> Vec<String> {
        match &self.exec {
            Some(v) => v.clone(),
            None => split_words(&self.args),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stage {
    pub index: usize,
    /// Line of the `FROM`.
    pub line: usize,
    /// The image (or stage name) as written.
    pub base: String,
    /// `base` with global `ARG` defaults substituted.
    pub base_resolved: String,
    pub name: Option<String>,
    pub platform: Option<String>,
    /// Instruction indices: `first` is the `FROM`, `last` the stage's last instruction.
    pub first: usize,
    pub last: usize,
    /// When `base` names an earlier stage.
    pub from_stage: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParseIssue {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dockerfile {
    pub escape: char,
    /// Parser directives at the top (`syntax`, `escape`, `check`), keys lower case.
    pub directives: Vec<(String, String)>,
    /// `ARG`s before the first `FROM`, with their defaults.
    pub global_args: Vec<(String, Option<String>)>,
    pub instructions: Vec<Instruction>,
    pub stages: Vec<Stage>,
    /// Rule ids from `# mn-lint global ignore=…`.
    pub global_ignores: Vec<String>,
    pub issues: Vec<ParseIssue>,
}

impl Dockerfile {
    pub fn final_stage(&self) -> Option<&Stage> {
        self.stages.last()
    }

    pub fn stage_instructions(&self, s: &Stage) -> &[Instruction] {
        &self.instructions[s.first..=s.last]
    }

    /// Case-insensitive, like Docker.
    pub fn stage_by_name(&self, name: &str) -> Option<&Stage> {
        self.stages.iter().find(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }

    /// The stage and the stages it is built `FROM`, nearest first.
    pub fn chain<'a>(&'a self, s: &'a Stage) -> Vec<&'a Stage> {
        let mut out = vec![s];
        let mut cur = s;
        while let Some(p) = cur.from_stage {
            if out.iter().any(|x| x.index == p) {
                break;
            }
            cur = &self.stages[p];
            out.push(cur);
        }
        out
    }

    /// The external image at the root of a stage's chain (as resolved; may
    /// still contain `$VAR` when a variable has no default).
    pub fn root_image<'a>(&'a self, s: &'a Stage) -> &'a str {
        self.chain(s).last().map(|r| r.base_resolved.as_str()).unwrap_or("")
    }
}

static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#\s*([A-Za-z]+)\s*=\s*(\S.*?)\s*$").expect("regex"));
static IGNORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^#\s*mn-lint\s+(global\s+)?ignore\s*=\s*([A-Za-z0-9_,-]+)").expect("regex"));
static HEREDOC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<<(-?)(["']?)([A-Za-z_][A-Za-z0-9_]*)(["']?)"#).expect("regex"));
static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(?::?-([^}]*))?\}|\$([A-Za-z_][A-Za-z0-9_]*)").expect("regex"));

fn ends_with_escape(line: &str, escape: char) -> bool {
    line.trim_end_matches([' ', '\t']).ends_with(escape)
}

fn strip_escape(line: &str, escape: char) -> &str {
    let t = line.trim_end_matches([' ', '\t']);
    &t[..t.len() - escape.len_utf8()]
}

/// Split on whitespace, keeping quoted runs together (quotes removed).
pub fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c == '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    any = true;
                }
            }
            None if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            None => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `KEY=value KEY2="v 2"` pairs (ENV, LABEL, ARG); the legacy `ENV KEY value`
/// form gives one pair with the rest as the value.
pub fn key_values(args: &str) -> Vec<(String, Option<String>)> {
    let words = split_words(args);
    if words.is_empty() {
        return vec![];
    }
    if !words[0].contains('=') && words.len() > 1 && !words[1].contains('=') {
        // Legacy `ENV NAME value with spaces`.
        let first = words[0].clone();
        let rest = args.trim_start()[words[0].len()..].trim().trim_matches('"').to_string();
        return vec![(first, Some(rest))];
    }
    words
        .into_iter()
        .map(|w| match w.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (w, None),
        })
        .collect()
}

/// Substitute `$VAR`, `${VAR}`, `${VAR:-default}` from `vars`; unknown
/// variables use their inline default or stay as written.
pub fn substitute(s: &str, vars: &[(String, Option<String>)]) -> String {
    VAR.replace_all(s, |c: &regex::Captures| {
        let name = c.get(1).or_else(|| c.get(3)).map(|m| m.as_str()).unwrap_or("");
        match vars.iter().rev().find(|(k, _)| k == name).and_then(|(_, v)| v.clone()) {
            Some(v) => v,
            None => match c.get(2) {
                Some(d) => d.as_str().to_string(),
                None => c.get(0).map(|m| m.as_str().to_string()).unwrap_or_default(),
            },
        }
    })
    .into_owned()
}

fn parse_flags(rest: &str) -> (Vec<(String, Option<String>)>, &str) {
    let mut flags = Vec::new();
    let mut rest = rest.trim_start();
    while let Some(after) = rest.strip_prefix("--") {
        let end = after.find(char::is_whitespace).unwrap_or(after.len());
        let tok = &after[..end];
        if tok.is_empty() {
            break;
        }
        match tok.split_once('=') {
            Some((n, v)) => flags.push((n.to_string(), Some(v.to_string()))),
            None => flags.push((tok.to_string(), None)),
        }
        rest = after[end..].trim_start();
    }
    (flags, rest)
}

fn parse_exec(args: &str) -> Option<Vec<String>> {
    let t = args.trim();
    if !t.starts_with('[') {
        return None;
    }
    serde_json::from_str::<Vec<String>>(t).ok()
}

/// Split `HEALTHCHECK` arguments into (`NONE`?, the command after `CMD`).
pub fn healthcheck_parts(args: &str) -> (bool, &str) {
    let t = args.trim();
    if t.eq_ignore_ascii_case("none") {
        return (true, "");
    }
    let upper = t.to_ascii_uppercase();
    match upper.find("CMD") {
        Some(i) if i == 0 || t[..i].ends_with(char::is_whitespace) => (false, t[i + 3..].trim()),
        _ => (false, t),
    }
}

pub fn parse(text: &str) -> Dockerfile {
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut df = Dockerfile { escape: '\\', directives: vec![], global_args: vec![], instructions: vec![], stages: vec![], global_ignores: vec![], issues: vec![] };

    // Parser directives: only at the very top, before any blank line,
    // ordinary comment or instruction.
    let mut i = 0;
    while i < lines.len() {
        let Some(c) = DIRECTIVE.captures(lines[i].trim()) else { break };
        let key = c[1].to_ascii_lowercase();
        if !matches!(key.as_str(), "syntax" | "escape" | "check") {
            break;
        }
        let value = c[2].to_string();
        if key == "escape" {
            match value.as_str() {
                "`" => df.escape = '`',
                "\\" => df.escape = '\\',
                _ => df.issues.push(ParseIssue { line: i + 1, message: format!("escape must be \\ or `, not {value}") }),
            }
        }
        df.directives.push((key, value));
        i += 1;
    }

    let esc = df.escape;
    let mut pending: Vec<String> = Vec::new();
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            i += 1;
            continue;
        }
        if t.starts_with('#') {
            if let Some(c) = IGNORE.captures(t) {
                let ids = c[2].split(',').filter(|s| !s.is_empty()).map(str::to_string);
                if c.get(1).is_some() {
                    df.global_ignores.extend(ids);
                } else {
                    pending.extend(ids);
                }
            }
            i += 1;
            continue;
        }
        let start = i;
        let mut buf = String::new();
        let mut cur = line.to_string();
        let mut end = i;
        loop {
            if ends_with_escape(&cur, esc) {
                buf.push_str(strip_escape(&cur, esc));
                let mut j = end + 1;
                // Comment and empty lines inside a continuation are skipped.
                while j < lines.len() && (lines[j].trim().is_empty() || lines[j].trim_start().starts_with('#')) {
                    j += 1;
                }
                if j >= lines.len() {
                    end = lines.len() - 1;
                    break;
                }
                cur = lines[j].to_string();
                end = j;
            } else {
                buf.push_str(&cur);
                break;
            }
        }
        let body = buf.trim_start();
        let kw_end = body.find(char::is_whitespace).unwrap_or(body.len());
        let keyword = body[..kw_end].to_ascii_uppercase();
        let rest = &body[kw_end..];

        // Heredocs (BuildKit) for RUN, COPY and ADD.
        let mut heredocs = Vec::new();
        if matches!(keyword.as_str(), "RUN" | "COPY" | "ADD") {
            for c in HEREDOC.captures_iter(rest) {
                let m = c.get(0).expect("match");
                let before = &rest[..m.start()];
                let after = &rest[m.end()..];
                if before.ends_with('<') || after.starts_with('<') || c[2] != c[4] {
                    continue;
                }
                let strip_tabs = &c[1] == "-";
                let name = c[3].to_string();
                let mut body = Vec::new();
                let mut j = end + 1;
                let mut closed = false;
                while j < lines.len() {
                    let l = if strip_tabs { lines[j].trim_start_matches('\t') } else { lines[j] };
                    if l == name {
                        closed = true;
                        break;
                    }
                    body.push(l);
                    j += 1;
                }
                if closed {
                    end = j;
                } else {
                    df.issues.push(ParseIssue { line: start + 1, message: format!("heredoc <<{name} is never closed") });
                    end = lines.len().saturating_sub(1);
                }
                heredocs.push(Heredoc { name, body: body.join("\n"), strip_tabs });
            }
        }

        let (flags, after_flags) = parse_flags(rest);
        let args = after_flags.trim().to_string();
        let exec = if keyword == "HEALTHCHECK" { parse_exec(healthcheck_parts(&args).1) } else { parse_exec(&args) };
        if !KNOWN.contains(&keyword.as_str()) {
            df.issues.push(ParseIssue { line: start + 1, message: format!("unknown instruction {keyword}") });
        }
        df.instructions.push(Instruction { line: start + 1, end_line: end + 1, keyword, flags, args, exec, heredocs, ignores: std::mem::take(&mut pending), stage: None });
        i = end + 1;
    }

    // Stages.
    let mut seen_from = false;
    for idx in 0..df.instructions.len() {
        let ins = &df.instructions[idx];
        if ins.keyword == "FROM" {
            seen_from = true;
            let words = split_words(&ins.args);
            let base = words.first().cloned().unwrap_or_default();
            let name = match (words.get(1), words.get(2)) {
                (Some(a), Some(n)) if a.eq_ignore_ascii_case("as") => Some(n.clone()),
                _ => None,
            };
            let base_resolved = substitute(&base, &df.global_args);
            let from_stage = df.stages.iter().find(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&base_resolved))).map(|s| s.index);
            let platform = ins.flag("platform").map(str::to_string);
            if let Some(last) = df.stages.last_mut() {
                last.last = idx - 1;
            }
            let index = df.stages.len();
            df.stages.push(Stage { index, line: ins.line, base, base_resolved, name, platform, first: idx, last: idx, from_stage });
            df.instructions[idx].stage = Some(index);
        } else if seen_from {
            let s = df.stages.len() - 1;
            df.instructions[idx].stage = Some(s);
            df.stages[s].last = idx;
        } else if ins.keyword == "ARG" {
            let pairs = key_values(&ins.args);
            df.global_args.extend(pairs);
        } else {
            df.issues.push(ParseIssue { line: ins.line, message: format!("{} before the first FROM", ins.keyword) });
        }
    }
    if df.stages.is_empty() {
        df.issues.push(ParseIssue { line: 1, message: "no FROM instruction".into() });
    }
    df
}

/// `image[:tag][@digest]` split into its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageName<'a> {
    pub repository: &'a str,
    pub tag: Option<&'a str>,
    pub digest: Option<&'a str>,
}

pub fn image_name(r: &str) -> ImageName<'_> {
    let (rest, digest) = match r.split_once('@') {
        Some((a, d)) => (a, Some(d)),
        None => (r, None),
    };
    // A ':' after the last '/' is a tag; before it, a registry port.
    let slash = rest.rfind('/').map(|i| i + 1).unwrap_or(0);
    match rest[slash..].rfind(':') {
        Some(c) => ImageName { repository: &rest[..slash + c], tag: Some(&rest[slash + c + 1..]), digest },
        None => ImageName { repository: rest, tag: None, digest },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_pairs() {
        assert_eq!(split_words(r#"a "b c" 'd e' f\ g"#), vec!["a", "b c", "d e", "f g"]);
        assert_eq!(key_values(r#"A=1 B="two words" C"#), vec![("A".into(), Some("1".into())), ("B".into(), Some("two words".into())), ("C".into(), None)]);
        assert_eq!(key_values("DB_PASSWORD changeme please"), vec![("DB_PASSWORD".into(), Some("changeme please".into()))]);
        assert_eq!(key_values("ONLY"), vec![("ONLY".into(), None)]);
    }

    #[test]
    fn image_names() {
        assert_eq!(image_name("cgr.dev/chainguard/static:latest@sha256:ab"), ImageName { repository: "cgr.dev/chainguard/static", tag: Some("latest"), digest: Some("sha256:ab") });
        assert_eq!(image_name("localhost:5000/x"), ImageName { repository: "localhost:5000/x", tag: None, digest: None });
        assert_eq!(image_name("node"), ImageName { repository: "node", tag: None, digest: None });
    }

    #[test]
    fn substitution() {
        let vars = vec![("A".to_string(), Some("x".to_string())), ("B".to_string(), None)];
        assert_eq!(substitute("$A/${A}:${B:-d}/${C-e}/$C", &vars), "x/x:d/e/$C");
    }

    #[test]
    fn healthcheck() {
        assert_eq!(healthcheck_parts("--interval=5s CMD [\"a\"]"), (false, "[\"a\"]"));
        assert_eq!(healthcheck_parts("NONE"), (true, ""));
    }
}
