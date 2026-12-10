//! A small GBNF (llama.cpp grammar) parser, checker and matcher.
//!
//! It exists to validate what [`crate::grammar`] generates: every referenced
//! rule is defined, there is a `root`, nothing is left-recursive (llama.cpp
//! rejects or hangs on that), and literals/classes only use the escapes
//! llama.cpp understands. The matcher lets tests (and debug assertions in the
//! caller) check that a sample string is accepted or rejected.
//!
//! It is deliberately strict where llama.cpp is strict: rule names are
//! `[a-zA-Z0-9-]+` (no underscore), and the only backslash escapes are
//! `\n \r \t \\ \" \[ \] \xHH \uHHHH \UHHHHHHHH`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Lit(Vec<char>),
    Class { negated: bool, ranges: Vec<(char, char)> },
    Ref(String),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    /// `node{min,max}`; `*` = (0, None), `+` = (1, None), `?` = (0, Some(1)).
    Repeat(Box<Node>, usize, Option<usize>),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum GbnfError {
    #[error("syntax error at char {pos}: {msg}")]
    Syntax { pos: usize, msg: String },
    #[error("rule `{0}` is referenced but never defined")]
    UndefinedRule(String),
    #[error("rule `{0}` is defined twice")]
    DuplicateRule(String),
    #[error("grammar has no `root` rule")]
    NoRoot,
    #[error("rule `{0}` is left-recursive")]
    LeftRecursion(String),
}

#[derive(Debug, Clone)]
pub struct Grammar {
    pub rules: Vec<(String, Node)>,
    index: HashMap<String, usize>,
}

/// Parse and check in one step.
pub fn check(src: &str) -> Result<Grammar, GbnfError> {
    let g = parse(src)?;
    g.check()?;
    Ok(g)
}

/// Parse GBNF text. Does not check references; see [`Grammar::check`].
pub fn parse(src: &str) -> Result<Grammar, GbnfError> {
    let mut p = Parser { s: src.chars().collect(), pos: 0 };
    let mut rules = Vec::new();
    let mut index = HashMap::new();
    loop {
        p.skip_ws();
        if p.pos >= p.s.len() {
            break;
        }
        let name = p.ident()?;
        p.skip_inline_ws();
        p.expect("::=")?;
        let node = p.alt()?;
        if index.insert(name.clone(), rules.len()).is_some() {
            return Err(GbnfError::DuplicateRule(name));
        }
        rules.push((name, node));
    }
    Ok(Grammar { rules, index })
}

struct Parser {
    s: Vec<char>,
    pos: usize,
}

impl Parser {
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, GbnfError> {
        Err(GbnfError::Syntax { pos: self.pos, msg: msg.into() })
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.pos).copied()
    }

    fn skip_inline_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    fn skip_ws(&mut self) {
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\n' | '\r') => self.pos += 1,
                Some('#') => {
                    while !matches!(self.peek(), None | Some('\n')) {
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn expect(&mut self, lit: &str) -> Result<(), GbnfError> {
        for c in lit.chars() {
            if self.peek() != Some(c) {
                return self.err(format!("expected `{lit}`"));
            }
            self.pos += 1;
        }
        Ok(())
    }

    fn is_word(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '-'
    }

    fn ident(&mut self) -> Result<String, GbnfError> {
        let start = self.pos;
        while self.peek().is_some_and(Self::is_word) {
            self.pos += 1;
        }
        if start == self.pos {
            return self.err("expected a rule name ([a-zA-Z0-9-]+)");
        }
        Ok(self.s[start..self.pos].iter().collect())
    }

    /// True when the cursor sits on `name ::=`, i.e. the next rule starts here.
    fn at_rule_start(&self) -> bool {
        let mut i = self.pos;
        let start = i;
        while self.s.get(i).copied().is_some_and(Self::is_word) {
            i += 1;
        }
        if i == start {
            return false;
        }
        while matches!(self.s.get(i), Some(' ' | '\t')) {
            i += 1;
        }
        self.s[i..].starts_with(&[':', ':', '='])
    }

    fn alt(&mut self) -> Result<Node, GbnfError> {
        let mut alts = vec![self.seq()?];
        while self.peek() == Some('|') {
            self.pos += 1;
            alts.push(self.seq()?);
        }
        Ok(if alts.len() == 1 { alts.pop().unwrap() } else { Node::Alt(alts) })
    }

    fn seq(&mut self) -> Result<Node, GbnfError> {
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            let item = match self.peek() {
                None | Some('|') | Some(')') => break,
                Some('"') => self.literal()?,
                Some('[') => self.class()?,
                Some('(') => {
                    self.pos += 1;
                    let inner = self.alt()?;
                    self.skip_ws();
                    if self.peek() != Some(')') {
                        return self.err("expected `)`");
                    }
                    self.pos += 1;
                    inner
                }
                Some(c) if Self::is_word(c) => {
                    if self.at_rule_start() {
                        break;
                    }
                    Node::Ref(self.ident()?)
                }
                Some(c) => return self.err(format!("unexpected `{c}`")),
            };
            items.push(self.postfix(item)?);
        }
        Ok(if items.len() == 1 { items.pop().unwrap() } else { Node::Seq(items) })
    }

    fn postfix(&mut self, mut node: Node) -> Result<Node, GbnfError> {
        loop {
            node = match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    Node::Repeat(Box::new(node), 0, None)
                }
                Some('+') => {
                    self.pos += 1;
                    Node::Repeat(Box::new(node), 1, None)
                }
                Some('?') => {
                    self.pos += 1;
                    Node::Repeat(Box::new(node), 0, Some(1))
                }
                Some('{') => {
                    self.pos += 1;
                    let min = self.number()?;
                    let max = if self.peek() == Some(',') {
                        self.pos += 1;
                        if self.peek() == Some('}') { None } else { Some(self.number()?) }
                    } else {
                        Some(min)
                    };
                    if self.peek() != Some('}') {
                        return self.err("expected `}`");
                    }
                    self.pos += 1;
                    Node::Repeat(Box::new(node), min, max)
                }
                _ => return Ok(node),
            };
        }
    }

    fn number(&mut self) -> Result<usize, GbnfError> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let text: String = self.s[start..self.pos].iter().collect();
        text.parse().or_else(|_| self.err("expected a number"))
    }

    fn escape(&mut self) -> Result<char, GbnfError> {
        // cursor is just past the backslash
        let Some(c) = self.peek() else { return self.err("dangling backslash") };
        self.pos += 1;
        let hex = |p: &mut Parser, n: usize| -> Result<char, GbnfError> {
            let mut v = 0u32;
            for _ in 0..n {
                let Some(d) = p.peek().and_then(|c| c.to_digit(16)) else {
                    return p.err("bad hex escape");
                };
                v = v * 16 + d;
                p.pos += 1;
            }
            char::from_u32(v).ok_or(GbnfError::Syntax { pos: p.pos, msg: "bad code point".into() })
        };
        match c {
            'n' => Ok('\n'),
            'r' => Ok('\r'),
            't' => Ok('\t'),
            '\\' | '"' | '[' | ']' => Ok(c),
            'x' => hex(self, 2),
            'u' => hex(self, 4),
            'U' => hex(self, 8),
            other => self.err(format!("unknown escape `\\{other}`")),
        }
    }

    fn literal(&mut self) -> Result<Node, GbnfError> {
        self.pos += 1; // opening quote
        let mut out = Vec::new();
        loop {
            match self.peek() {
                None => return self.err("unterminated literal"),
                Some('\n') => return self.err("raw newline inside literal"),
                Some('"') => {
                    self.pos += 1;
                    return Ok(Node::Lit(out));
                }
                Some('\\') => {
                    self.pos += 1;
                    out.push(self.escape()?);
                }
                Some(c) => {
                    self.pos += 1;
                    out.push(c);
                }
            }
        }
    }

    fn class_char(&mut self) -> Result<char, GbnfError> {
        match self.peek() {
            None => self.err("unterminated character class"),
            Some('\n') => self.err("raw newline inside character class"),
            Some('\\') => {
                self.pos += 1;
                self.escape()
            }
            Some(c) => {
                self.pos += 1;
                Ok(c)
            }
        }
    }

    fn class(&mut self) -> Result<Node, GbnfError> {
        self.pos += 1; // [
        let negated = self.peek() == Some('^');
        if negated {
            self.pos += 1;
        }
        let mut ranges = Vec::new();
        loop {
            if self.peek() == Some(']') {
                self.pos += 1;
                break;
            }
            let lo = self.class_char()?;
            if self.peek() == Some('-') && self.s.get(self.pos + 1) != Some(&']') {
                self.pos += 1;
                let hi = self.class_char()?;
                if hi < lo {
                    return self.err("reversed range in character class");
                }
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
        if ranges.is_empty() && !negated {
            return self.err("empty character class");
        }
        Ok(Node::Class { negated, ranges })
    }
}

fn walk_refs<'a>(node: &'a Node, out: &mut Vec<&'a str>) {
    match node {
        Node::Ref(n) => out.push(n),
        Node::Seq(xs) | Node::Alt(xs) => xs.iter().for_each(|x| walk_refs(x, out)),
        Node::Repeat(inner, _, _) => walk_refs(inner, out),
        Node::Lit(_) | Node::Class { .. } => {}
    }
}

impl Grammar {
    pub fn rule(&self, name: &str) -> Option<&Node> {
        self.index.get(name).map(|&i| &self.rules[i].1)
    }

    /// Names of the rules reachable from `root`.
    pub fn reachable(&self) -> HashSet<String> {
        let mut seen = HashSet::new();
        let mut todo = vec!["root".to_string()];
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(node) = self.rule(&name) {
                let mut refs = Vec::new();
                walk_refs(node, &mut refs);
                todo.extend(refs.into_iter().map(str::to_string));
            }
        }
        seen
    }

    fn nullable_set(&self) -> HashSet<&str> {
        fn nullable(node: &Node, set: &HashSet<&str>) -> bool {
            match node {
                Node::Lit(l) => l.is_empty(),
                Node::Class { .. } => false,
                Node::Ref(n) => set.contains(n.as_str()),
                Node::Seq(xs) => xs.iter().all(|x| nullable(x, set)),
                Node::Alt(xs) => xs.iter().any(|x| nullable(x, set)),
                Node::Repeat(inner, min, _) => *min == 0 || nullable(inner, set),
            }
        }
        let mut set: HashSet<&str> = HashSet::new();
        loop {
            let before = set.len();
            for (name, node) in &self.rules {
                if nullable(node, &set) {
                    set.insert(name);
                }
            }
            if set.len() == before {
                return set;
            }
        }
    }

    /// Rules a node can begin with (before consuming any input).
    fn first_refs<'a>(node: &'a Node, nullable: &HashSet<&str>, out: &mut Vec<&'a str>) -> bool {
        // returns whether the node is nullable
        match node {
            Node::Lit(l) => l.is_empty(),
            Node::Class { .. } => false,
            Node::Ref(n) => {
                out.push(n);
                nullable.contains(n.as_str())
            }
            Node::Seq(xs) => {
                for x in xs {
                    if !Self::first_refs(x, nullable, out) {
                        return false;
                    }
                }
                true
            }
            Node::Alt(xs) => {
                let mut any = false;
                for x in xs {
                    any |= Self::first_refs(x, nullable, out);
                }
                any
            }
            Node::Repeat(inner, min, _) => Self::first_refs(inner, nullable, out) || *min == 0,
        }
    }

    /// Structural checks: `root` exists, every reference resolves, and no
    /// rule can reach itself without consuming input.
    pub fn check(&self) -> Result<(), GbnfError> {
        if !self.index.contains_key("root") {
            return Err(GbnfError::NoRoot);
        }
        for (_, node) in &self.rules {
            let mut refs = Vec::new();
            walk_refs(node, &mut refs);
            if let Some(missing) = refs.into_iter().find(|r| !self.index.contains_key(*r)) {
                return Err(GbnfError::UndefinedRule(missing.to_string()));
            }
        }
        let nullable = self.nullable_set();
        let firsts: Vec<Vec<usize>> = self
            .rules
            .iter()
            .map(|(_, node)| {
                let mut out = Vec::new();
                Self::first_refs(node, &nullable, &mut out);
                out.into_iter().map(|n| self.index[n]).collect()
            })
            .collect();
        // 0 = unvisited, 1 = on stack, 2 = done
        fn dfs(i: usize, firsts: &[Vec<usize>], state: &mut [u8]) -> Option<usize> {
            state[i] = 1;
            for &j in &firsts[i] {
                if state[j] == 1 {
                    return Some(j);
                }
                if state[j] == 0 {
                    if let Some(hit) = dfs(j, firsts, state) {
                        return Some(hit);
                    }
                }
            }
            state[i] = 2;
            None
        }
        let mut state = vec![0u8; self.rules.len()];
        for i in 0..self.rules.len() {
            if state[i] == 0 {
                if let Some(hit) = dfs(i, &firsts, &mut state) {
                    return Err(GbnfError::LeftRecursion(self.rules[hit].0.clone()));
                }
            }
        }
        Ok(())
    }

    /// Does the whole of `input` match `root`? Call [`Grammar::check`] first:
    /// a left-recursive grammar would not terminate here.
    pub fn matches(&self, input: &str) -> bool {
        let chars: Vec<char> = input.chars().collect();
        let Some(&root) = self.index.get("root") else { return false };
        let mut m = Matcher { g: self, input: &chars, memo: HashMap::new() };
        m.rule_ends(root, 0).contains(&chars.len())
    }
}

struct Matcher<'a> {
    g: &'a Grammar,
    input: &'a [char],
    memo: HashMap<(usize, usize), Rc<BTreeSet<usize>>>,
}

impl Matcher<'_> {
    fn rule_ends(&mut self, rule: usize, pos: usize) -> Rc<BTreeSet<usize>> {
        if let Some(hit) = self.memo.get(&(rule, pos)) {
            return hit.clone();
        }
        let g = self.g;
        let ends = Rc::new(self.ends(&g.rules[rule].1, pos));
        self.memo.insert((rule, pos), ends.clone());
        ends
    }

    fn ends(&mut self, node: &Node, pos: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::new();
        match node {
            Node::Lit(l) => {
                if self.input[pos..].starts_with(l) {
                    out.insert(pos + l.len());
                }
            }
            Node::Class { negated, ranges } => {
                if let Some(&c) = self.input.get(pos) {
                    let inside = ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi);
                    if inside != *negated {
                        out.insert(pos + 1);
                    }
                }
            }
            Node::Ref(name) => {
                if let Some(&i) = self.g.index.get(name) {
                    out = (*self.rule_ends(i, pos)).clone();
                }
            }
            Node::Seq(items) => {
                out.insert(pos);
                for item in items {
                    let mut next = BTreeSet::new();
                    for p in out {
                        next.extend(self.ends(item, p));
                    }
                    out = next;
                    if out.is_empty() {
                        break;
                    }
                }
            }
            Node::Alt(alts) => {
                for a in alts {
                    out.extend(self.ends(a, pos));
                }
            }
            Node::Repeat(inner, min, max) => {
                let mut cur = BTreeSet::from([pos]);
                if *min == 0 {
                    out.insert(pos);
                }
                let mut count = 0usize;
                while max.is_none_or(|m| count < m) {
                    let mut next = BTreeSet::new();
                    for &p in &cur {
                        next.extend(self.ends(inner, p));
                    }
                    count += 1;
                    if next.is_empty() {
                        break;
                    }
                    let grew = if count >= *min {
                        let before = out.len();
                        out.extend(next.iter().copied());
                        out.len() != before
                    } else {
                        true
                    };
                    // A nullable body can repeat forever without progress.
                    if !grew || (count > self.input.len() + min) {
                        break;
                    }
                    cur = next;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_matches_basic_grammar() {
        let g = check(
            r#"
            # a comment
            root ::= greeting " " name "!"?
            greeting ::= "hello" | "hi"
            name ::= [A-Z] [a-z]{1,5}
            "#,
        )
        .unwrap();
        assert!(g.matches("hello World!"));
        assert!(g.matches("hi Bob"));
        assert!(!g.matches("hey Bob"));
        assert!(!g.matches("hi bob"));
        assert!(!g.matches("hi Bobbbbbbb"));
    }

    #[test]
    fn multi_line_alternatives_and_groups() {
        let g = check("root ::= (\"a\" |\n \"b\")+\n  | \"c\"\n").unwrap();
        assert!(g.matches("abba"));
        assert!(g.matches("c"));
        assert!(!g.matches("ca"));
        assert!(!g.matches(""));
    }

    #[test]
    fn rejects_structural_problems() {
        assert_eq!(check("a ::= \"x\"").unwrap_err(), GbnfError::NoRoot);
        assert_eq!(check("root ::= missing").unwrap_err(), GbnfError::UndefinedRule("missing".into()));
        assert_eq!(check("root ::= \"a\"\nroot ::= \"b\"").unwrap_err(), GbnfError::DuplicateRule("root".into()));
        assert!(matches!(check("root ::= root \"a\" | \"a\"").unwrap_err(), GbnfError::LeftRecursion(_)));
        // indirect, through a nullable prefix
        assert!(matches!(
            check("root ::= opt b\nopt ::= \"x\"?\nb ::= root \"y\" | \"z\"").unwrap_err(),
            GbnfError::LeftRecursion(_)
        ));
        // right recursion is fine
        assert!(check("root ::= \"a\" root | \"\"").is_ok());
    }

    #[test]
    fn rejects_bad_terminals() {
        assert!(matches!(check("root ::= \"abc").unwrap_err(), GbnfError::Syntax { .. }));
        assert!(matches!(check("root ::= \"a\nb\"").unwrap_err(), GbnfError::Syntax { .. }));
        assert!(matches!(check(r#"root ::= "a\qb""#).unwrap_err(), GbnfError::Syntax { .. }));
        assert!(matches!(check("root ::= my_rule\nmy_rule ::= \"a\"").unwrap_err(), GbnfError::Syntax { .. }));
        assert!(matches!(check("root ::= [abc").unwrap_err(), GbnfError::Syntax { .. }));
    }

    #[test]
    fn escapes_in_literals_and_classes() {
        let g = check(r#"root ::= "\"" [^"\\\x00-\x1F]* "\"" "\n""#).unwrap();
        assert!(g.matches("\"hi there\"\n"));
        assert!(!g.matches("\"hi\tthere\"\n"));
        assert!(!g.matches("\"hi\"there\"\n"));
    }

    #[test]
    fn nullable_repeat_terminates() {
        let g = check("root ::= (\"a\"?)* \"b\"").unwrap();
        assert!(g.matches("aab"));
        assert!(g.matches("b"));
        assert!(!g.matches("aa"));
    }
}
