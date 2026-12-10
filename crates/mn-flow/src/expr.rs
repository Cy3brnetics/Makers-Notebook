//! A small, closed expression language for conditions, computed values,
//! templates (`"Fix {{ msg.file }}"`) and argument mapping.
//!
//! Parsed to an AST by recursive descent, then evaluated over JSON values.
//! There is no `eval`, no host access and no assignment: an expression can
//! read the names the executor puts in its [`Scope`] (`msg`, `vars`,
//! `trigger`, `run`, `nodes`, `loop`) and call the functions in [`FUNCS`].
//!
//! ```text
//! expr    := or
//! or      := and (("||" | "or") and)*
//! and     := cmp (("&&" | "and") cmp)*
//! cmp     := sum (("==" | "!=" | "<" | "<=" | ">" | ">=") sum)?
//! sum     := product (("+" | "-") product)*
//! product := unary (("*" | "/" | "%") unary)*
//! unary   := ("-" | "!" | "not") unary | postfix
//! postfix := atom ("." name | "[" expr "]")*
//! atom    := number | 'text' | "text" | true | false | null | name | name "(" args ")" | "(" expr ")" | "[" items "]"
//! ```
//!
//! Empty values (`null`, `false`, `0`, `""`, `[]`, `{}`) are false.
//! Arithmetic gives numbers (`+` also joins text and lists); a result that
//! is not a finite number is an error.

use crate::json::to_text;
use crate::names::unknown;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const MAX_LEN: usize = 2000;
const MAX_DEPTH: usize = 64;

/// The names an expression may read; the executor fills them per node.
pub const ROOTS: &[&str] = &["msg", "vars", "trigger", "run", "nodes", "loop"];

/// Function name, min args, max args, help.
pub const FUNCS: &[(&str, usize, usize, &str)] = &[
    ("len", 1, 1, "length of text, list or object"),
    ("contains", 2, 2, "text contains text / list contains value / object has key"),
    ("starts_with", 2, 2, "text starts with"),
    ("ends_with", 2, 2, "text ends with"),
    ("lower", 1, 1, "lower case"),
    ("upper", 1, 1, "upper case"),
    ("trim", 1, 1, "strip spaces"),
    ("replace", 3, 3, "replace(text, from, to)"),
    ("matches", 2, 2, "regex match: matches(text, '(?i)error')"),
    ("split", 2, 2, "split(text, sep) → list"),
    ("join", 2, 2, "join(list, sep) → text"),
    ("min", 1, 32, "smallest number (or of one list)"),
    ("max", 1, 32, "largest number (or of one list)"),
    ("sum", 1, 1, "sum of a list"),
    ("abs", 1, 1, "absolute value"),
    ("round", 1, 2, "round(x, digits)"),
    ("floor", 1, 1, "round down"),
    ("ceil", 1, 1, "round up"),
    ("num", 1, 1, "to number"),
    ("str", 1, 1, "to text"),
    ("bool", 1, 1, "to true/false"),
    ("json", 1, 1, "value as compact JSON text"),
    ("default", 2, 2, "default(x, fallback): fallback when x is null"),
    ("keys", 1, 1, "keys of an object"),
    ("values", 1, 1, "values of an object"),
    ("first", 1, 1, "first item"),
    ("last", 1, 1, "last item"),
    ("map", 2, 2, "map(list, 'field.path') → that field of each item (items that are not objects stay as they are)"),
    ("slug", 1, 1, "text as a file-name slug"),
];

/// Values an expression can read.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    vars: BTreeMap<String, Value>,
}

impl Scope {
    pub fn new() -> Self {
        Scope::default()
    }

    pub fn with(mut self, name: &str, v: Value) -> Self {
        self.vars.insert(name.into(), v);
        self
    }

    pub fn set(&mut self, name: &str, v: Value) {
        self.vars.insert(name.into(), v);
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.vars.get(name)
    }
}

// ------------------------------------------------------------------ lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    Id(String),
    Op(&'static str),
}

const OPS: &[&str] = &["==", "!=", "<=", ">=", "&&", "||", "+", "-", "*", "/", "%", "(", ")", "[", "]", ",", ".", "!", "<", ">"];

fn lex(src: &str) -> Result<Vec<Tok>, String> {
    if src.len() > MAX_LEN {
        return Err(format!("expression too long ({} chars, at most {MAX_LEN})", src.len()));
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let mut float = false;
            if i < chars.len() && chars[i] == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                float = true;
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    float = true;
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text: String = chars[start..i].iter().collect();
            if float {
                out.push(Tok::Float(text.parse().map_err(|_| format!("bad number '{text}'"))?));
            } else {
                match text.parse::<i64>() {
                    Ok(n) => out.push(Tok::Int(n)),
                    Err(_) => out.push(Tok::Float(text.parse().map_err(|_| format!("bad number '{text}'"))?)),
                }
            }
            continue;
        }
        if c == '\'' || c == '"' {
            let q = c;
            i += 1;
            let mut s = String::new();
            loop {
                let Some(&ch) = chars.get(i) else { return Err("unclosed text (missing quote)".into()) };
                i += 1;
                if ch == q {
                    break;
                }
                if ch == '\\' {
                    let Some(&e) = chars.get(i) else { return Err("unclosed text (missing quote)".into()) };
                    i += 1;
                    s.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                } else {
                    s.push(ch);
                }
            }
            out.push(Tok::Str(s));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Id(chars[start..i].iter().collect()));
            continue;
        }
        let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
        if let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) {
            out.push(Tok::Op(op));
            i += op.chars().count();
            continue;
        }
        if c == '=' {
            return Err("use == to compare (expressions cannot assign)".into());
        }
        return Err(format!("unexpected '{c}'"));
    }
    Ok(out)
}

// ------------------------------------------------------------------ parser

#[derive(Debug, Clone)]
enum Ast {
    Lit(Value),
    Name(String),
    List(Vec<Ast>),
    Field(Box<Ast>, String),
    Index(Box<Ast>, Box<Ast>),
    Call(String, Vec<Ast>),
    Neg(Box<Ast>),
    Not(Box<Ast>),
    And(Box<Ast>, Box<Ast>),
    Or(Box<Ast>, Box<Ast>),
    Bin(&'static str, Box<Ast>, Box<Ast>),
}

struct Parser {
    toks: Vec<Tok>,
    p: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.p)
    }
    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Id(s)) if s == w)
    }
    fn expect(&mut self, op: &str) -> Result<(), String> {
        if self.is_op(op) {
            self.p += 1;
            Ok(())
        } else {
            Err(format!("expected '{op}'{}", self.near()))
        }
    }
    fn near(&self) -> String {
        match self.peek() {
            None => " at the end".into(),
            Some(t) => format!(" near {}", tok_text(t)),
        }
    }
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err("expression is nested too deeply".into())
        } else {
            Ok(())
        }
    }

    fn or(&mut self) -> Result<Ast, String> {
        let mut l = self.and()?;
        while self.is_op("||") || self.is_word("or") {
            self.p += 1;
            let r = self.and()?;
            l = Ast::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<Ast, String> {
        let mut l = self.cmp()?;
        while self.is_op("&&") || self.is_word("and") {
            self.p += 1;
            let r = self.cmp()?;
            l = Ast::And(Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn cmp(&mut self) -> Result<Ast, String> {
        let l = self.sum()?;
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.is_op(op) {
                self.p += 1;
                let r = self.sum()?;
                return Ok(Ast::Bin(op_static(op), Box::new(l), Box::new(r)));
            }
        }
        Ok(l)
    }
    fn sum(&mut self) -> Result<Ast, String> {
        let mut l = self.product()?;
        while self.is_op("+") || self.is_op("-") {
            let op = if self.is_op("+") { "+" } else { "-" };
            self.p += 1;
            let r = self.product()?;
            l = Ast::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn product(&mut self) -> Result<Ast, String> {
        let mut l = self.unary()?;
        while self.is_op("*") || self.is_op("/") || self.is_op("%") {
            let op = if self.is_op("*") {
                "*"
            } else if self.is_op("/") {
                "/"
            } else {
                "%"
            };
            self.p += 1;
            let r = self.unary()?;
            l = Ast::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }
    fn unary(&mut self) -> Result<Ast, String> {
        self.enter()?;
        let r = if self.is_op("-") {
            self.p += 1;
            Ast::Neg(Box::new(self.unary()?))
        } else if self.is_op("!") || self.is_word("not") {
            self.p += 1;
            Ast::Not(Box::new(self.unary()?))
        } else {
            self.postfix()?
        };
        self.depth -= 1;
        Ok(r)
    }
    fn postfix(&mut self) -> Result<Ast, String> {
        let mut e = self.atom()?;
        loop {
            if self.is_op(".") {
                self.p += 1;
                match self.peek().cloned() {
                    Some(Tok::Id(name)) => {
                        self.p += 1;
                        e = Ast::Field(Box::new(e), name);
                    }
                    Some(Tok::Int(n)) => {
                        self.p += 1;
                        e = Ast::Index(Box::new(e), Box::new(Ast::Lit(json!(n))));
                    }
                    _ => return Err(format!("expected a field name after '.'{}", self.near())),
                }
            } else if self.is_op("[") {
                self.p += 1;
                self.enter()?;
                let i = self.or()?;
                self.depth -= 1;
                self.expect("]")?;
                e = Ast::Index(Box::new(e), Box::new(i));
            } else {
                return Ok(e);
            }
        }
    }
    fn atom(&mut self) -> Result<Ast, String> {
        let Some(t) = self.peek().cloned() else { return Err("unexpected end of expression".into()) };
        self.p += 1;
        match t {
            Tok::Int(n) => Ok(Ast::Lit(json!(n))),
            Tok::Float(f) => Ok(Ast::Lit(json!(f))),
            Tok::Str(s) => Ok(Ast::Lit(Value::String(s))),
            Tok::Id(w) if w == "true" => Ok(Ast::Lit(json!(true))),
            Tok::Id(w) if w == "false" => Ok(Ast::Lit(json!(false))),
            Tok::Id(w) if w == "null" => Ok(Ast::Lit(Value::Null)),
            Tok::Id(w) if matches!(w.as_str(), "and" | "or" | "not") => Err(format!("'{w}' needs a value on each side")),
            Tok::Id(w) => {
                if self.is_op("(") {
                    self.p += 1;
                    self.enter()?;
                    let mut args = vec![];
                    if !self.is_op(")") {
                        args.push(self.or()?);
                        while self.is_op(",") {
                            self.p += 1;
                            args.push(self.or()?);
                        }
                    }
                    self.depth -= 1;
                    self.expect(")")?;
                    Ok(Ast::Call(w, args))
                } else {
                    Ok(Ast::Name(w))
                }
            }
            Tok::Op("(") => {
                self.enter()?;
                let e = self.or()?;
                self.depth -= 1;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Op("[") => {
                self.enter()?;
                let mut items = vec![];
                if !self.is_op("]") {
                    items.push(self.or()?);
                    while self.is_op(",") {
                        self.p += 1;
                        items.push(self.or()?);
                    }
                }
                self.depth -= 1;
                self.expect("]")?;
                Ok(Ast::List(items))
            }
            other => Err(format!("unexpected {}", tok_text(&other))),
        }
    }
}

fn op_static(op: &str) -> &'static str {
    OPS.iter().find(|o| **o == op).copied().unwrap_or("==")
}

fn tok_text(t: &Tok) -> String {
    match t {
        Tok::Int(n) => n.to_string(),
        Tok::Float(f) => f.to_string(),
        Tok::Str(s) => format!("'{s}'"),
        Tok::Id(s) => format!("'{s}'"),
        Tok::Op(o) => format!("'{o}'"),
    }
}

fn parse(src: &str) -> Result<Ast, String> {
    let toks = lex(src)?;
    if toks.is_empty() {
        return Err("empty expression".into());
    }
    let mut p = Parser { toks, p: 0, depth: 0 };
    let e = p.or()?;
    if p.p < p.toks.len() {
        return Err(format!("unexpected {} after the expression", tok_text(&p.toks[p.p])));
    }
    Ok(e)
}

// ------------------------------------------------------------------ static check

fn check_ast(a: &Ast) -> Result<(), String> {
    match a {
        Ast::Lit(_) => Ok(()),
        Ast::Name(n) => {
            if n == "$" || ROOTS.contains(&n.as_str()) {
                Ok(())
            } else {
                Err(unknown("name", n, ROOTS.iter().copied()))
            }
        }
        Ast::List(v) => v.iter().try_for_each(check_ast),
        Ast::Field(e, _) | Ast::Neg(e) | Ast::Not(e) => check_ast(e),
        Ast::Index(a, b) | Ast::And(a, b) | Ast::Or(a, b) | Ast::Bin(_, a, b) => {
            check_ast(a)?;
            check_ast(b)
        }
        Ast::Call(name, args) => {
            let Some((_, lo, hi, _)) = FUNCS.iter().find(|f| f.0 == name) else {
                return Err(unknown("function", name, FUNCS.iter().map(|f| f.0)));
            };
            if args.len() < *lo || args.len() > *hi {
                return Err(arity(name, *lo, *hi));
            }
            if name == "matches" {
                if let Ast::Lit(Value::String(re)) = &args[1] {
                    regex_of(re)?;
                }
            }
            args.iter().try_for_each(check_ast)
        }
    }
}

fn arity(name: &str, lo: usize, hi: usize) -> String {
    if lo == hi {
        format!("{name}() takes {lo} argument{}", if lo == 1 { "" } else { "s" })
    } else {
        format!("{name}() takes {lo} to {hi} arguments")
    }
}

/// Parse and check names and functions without evaluating (validation).
pub fn check(src: &str) -> Result<(), String> {
    check_ast(&parse(src)?)
}

// ------------------------------------------------------------------ evaluation

/// Empty values are false.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn number(v: &Value, what: &str) -> Result<f64, String> {
    v.as_f64().ok_or_else(|| format!("{what} needs a number, got {}", crate::json::one_line(v)))
}

fn finite(f: f64) -> Result<Value, String> {
    if f.is_finite() {
        Ok(json!(f))
    } else {
        Err("the result is not a finite number (division by zero?)".into())
    }
}

fn loose_eq(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) if a.is_number() && b.is_number() => x == y,
        _ => a == b,
    }
}

fn regex_of(re: &str) -> Result<regex::Regex, String> {
    regex::RegexBuilder::new(re).size_limit(1 << 16).build().map_err(|e| format!("bad regex: {}", e.to_string().lines().last().unwrap_or("invalid")))
}

/// File-name slug: lower case, words joined with `-`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(60).collect()
}

fn index(v: &Value, i: &Value) -> Value {
    match (v, i) {
        (Value::Array(a), Value::Number(n)) => {
            let Some(f) = n.as_f64() else { return Value::Null };
            if f.fract() != 0.0 {
                return Value::Null;
            }
            let k = f as i64;
            let k = if k < 0 { a.len() as i64 + k } else { k };
            if k < 0 {
                Value::Null
            } else {
                a.get(k as usize).cloned().unwrap_or(Value::Null)
            }
        }
        (Value::Object(o), Value::String(k)) => o.get(k).cloned().unwrap_or(Value::Null),
        (Value::String(s), Value::Number(n)) => n.as_u64().and_then(|k| s.chars().nth(k as usize)).map(|c| Value::String(c.to_string())).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn path_get(v: &Value, path: &str) -> Value {
    let mut cur = v.clone();
    for part in path.split('.').filter(|p| !p.is_empty()) {
        cur = match &cur {
            Value::Object(o) => o.get(part).cloned().unwrap_or(Value::Null),
            Value::Array(_) => part.parse::<i64>().map(|i| index(&cur, &json!(i))).unwrap_or(Value::Null),
            _ => Value::Null,
        };
    }
    cur
}

fn nums(args: &[Value], name: &str) -> Result<Vec<f64>, String> {
    let list: Vec<Value> = if args.len() == 1 { args[0].as_array().cloned().unwrap_or_else(|| vec![args[0].clone()]) } else { args.to_vec() };
    if list.is_empty() {
        return Err(format!("{name}() of an empty list"));
    }
    list.iter().map(|v| number(v, name)).collect()
}

fn call(name: &str, a: &[Value]) -> Result<Value, String> {
    let Some((_, lo, hi, _)) = FUNCS.iter().find(|f| f.0 == name) else {
        return Err(unknown("function", name, FUNCS.iter().map(|f| f.0)));
    };
    if a.len() < *lo || a.len() > *hi {
        return Err(arity(name, *lo, *hi));
    }
    let s = |i: usize| to_text(&a[i]);
    Ok(match name {
        "len" => json!(match &a[0] {
            Value::String(x) => x.chars().count(),
            Value::Array(x) => x.len(),
            Value::Object(x) => x.len(),
            Value::Null => 0,
            other => to_text(other).chars().count(),
        }),
        "contains" => json!(match &a[0] {
            Value::Array(x) => x.iter().any(|v| loose_eq(v, &a[1])),
            Value::Object(o) => o.contains_key(&s(1)),
            Value::Null => false,
            other => to_text(other).contains(&s(1)),
        }),
        "starts_with" => json!(s(0).starts_with(&s(1))),
        "ends_with" => json!(s(0).ends_with(&s(1))),
        "lower" => json!(s(0).to_lowercase()),
        "upper" => json!(s(0).to_uppercase()),
        "trim" => json!(s(0).trim()),
        "replace" => json!(s(0).replace(&s(1), &s(2))),
        "matches" => json!(regex_of(&s(1))?.is_match(&s(0))),
        "split" => {
            let sep = s(1);
            let t = s(0);
            if sep.is_empty() {
                json!(t.chars().map(|c| c.to_string()).collect::<Vec<_>>())
            } else {
                json!(t.split(sep.as_str()).collect::<Vec<_>>())
            }
        }
        "join" => match &a[0] {
            Value::Array(x) => json!(x.iter().map(to_text).collect::<Vec<_>>().join(&s(1))),
            other => json!(to_text(other)),
        },
        "min" => finite(nums(a, "min")?.into_iter().fold(f64::INFINITY, f64::min))?,
        "max" => finite(nums(a, "max")?.into_iter().fold(f64::NEG_INFINITY, f64::max))?,
        "sum" => finite(match &a[0] {
            Value::Array(x) => x.iter().map(|v| number(v, "sum")).sum::<Result<f64, String>>()?,
            other => number(other, "sum")?,
        })?,
        "abs" => finite(number(&a[0], "abs")?.abs())?,
        "round" => {
            let d = if a.len() > 1 { number(&a[1], "round")?.round().clamp(0.0, 12.0) } else { 0.0 };
            let k = 10f64.powi(d as i32);
            finite((number(&a[0], "round")? * k).round() / k)?
        }
        "floor" => finite(number(&a[0], "floor")?.floor())?,
        "ceil" => finite(number(&a[0], "ceil")?.ceil())?,
        "num" => match &a[0] {
            Value::Number(_) => a[0].clone(),
            Value::Bool(b) => json!(if *b { 1 } else { 0 }),
            other => finite(to_text(other).trim().parse::<f64>().map_err(|_| format!("num(): '{}' is not a number", to_text(other)))?)?,
        },
        "str" => json!(to_text(&a[0])),
        "bool" => json!(truthy(&a[0])),
        "json" => json!(a[0].to_string()),
        "default" => {
            if a[0].is_null() {
                a[1].clone()
            } else {
                a[0].clone()
            }
        }
        "keys" => json!(a[0].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()),
        "values" => json!(a[0].as_object().map(|o| o.values().cloned().collect::<Vec<_>>()).unwrap_or_default()),
        "first" => a[0].as_array().and_then(|x| x.first().cloned()).unwrap_or(Value::Null),
        "last" => a[0].as_array().and_then(|x| x.last().cloned()).unwrap_or(Value::Null),
        "map" => {
            let field = s(1);
            json!(a[0].as_array().map(|x| x.iter().map(|v| if v.is_object() || v.is_array() { path_get(v, &field) } else { v.clone() }).collect::<Vec<_>>()).unwrap_or_default())
        }
        "slug" => json!(slug(&s(0))),
        _ => return Err(unknown("function", name, FUNCS.iter().map(|f| f.0))),
    })
}

fn eval_ast(a: &Ast, scope: &Scope) -> Result<Value, String> {
    Ok(match a {
        Ast::Lit(v) => v.clone(),
        Ast::Name(n) => {
            let key = if n == "$" { "msg" } else { n.as_str() };
            match scope.get(key) {
                Some(v) => v.clone(),
                None => return Err(unknown("name", n, scope.vars.keys().map(String::as_str))),
            }
        }
        Ast::List(items) => Value::Array(items.iter().map(|i| eval_ast(i, scope)).collect::<Result<_, _>>()?),
        Ast::Field(e, k) => match eval_ast(e, scope)? {
            Value::Object(o) => o.get(k).cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        },
        Ast::Index(e, i) => index(&eval_ast(e, scope)?, &eval_ast(i, scope)?),
        Ast::Call(name, args) => {
            if !FUNCS.iter().any(|f| f.0 == name) {
                return Err(unknown("function", name, FUNCS.iter().map(|f| f.0)));
            }
            let vals: Vec<Value> = args.iter().map(|x| eval_ast(x, scope)).collect::<Result<_, _>>()?;
            call(name, &vals)?
        }
        Ast::Neg(e) => finite(-number(&eval_ast(e, scope)?, "-")?)?,
        Ast::Not(e) => json!(!truthy(&eval_ast(e, scope)?)),
        Ast::And(l, r) => json!(truthy(&eval_ast(l, scope)?) && truthy(&eval_ast(r, scope)?)),
        Ast::Or(l, r) => json!(truthy(&eval_ast(l, scope)?) || truthy(&eval_ast(r, scope)?)),
        Ast::Bin(op, l, r) => {
            let (x, y) = (eval_ast(l, scope)?, eval_ast(r, scope)?);
            match *op {
                "==" => json!(loose_eq(&x, &y)),
                "!=" => json!(!loose_eq(&x, &y)),
                "<" | "<=" | ">" | ">=" => {
                    let ord = match (&x, &y) {
                        (Value::Number(_), Value::Number(_)) => x.as_f64().partial_cmp(&y.as_f64()),
                        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
                        _ => return Err(format!("cannot compare {} with {}", crate::json::one_line(&x), crate::json::one_line(&y))),
                    };
                    let Some(o) = ord else { return Ok(json!(false)) };
                    json!(match *op {
                        "<" => o.is_lt(),
                        "<=" => o.is_le(),
                        ">" => o.is_gt(),
                        _ => o.is_ge(),
                    })
                }
                "+" => match (&x, &y) {
                    (Value::Number(_), Value::Number(_)) => finite(x.as_f64().unwrap_or(0.0) + y.as_f64().unwrap_or(0.0))?,
                    (Value::Array(a), Value::Array(b)) => Value::Array(a.iter().chain(b.iter()).cloned().collect()),
                    (Value::String(_), _) | (_, Value::String(_)) => json!(format!("{}{}", to_text(&x), to_text(&y))),
                    _ => return Err(format!("cannot add {} and {}", crate::json::one_line(&x), crate::json::one_line(&y))),
                },
                op => {
                    let (a, b) = (number(&x, op)?, number(&y, op)?);
                    finite(match op {
                        "-" => a - b,
                        "*" => a * b,
                        "/" => a / b,
                        _ => a % b,
                    })?
                }
            }
        }
    })
}

/// Evaluate an expression.
pub fn eval(src: &str, scope: &Scope) -> Result<Value, String> {
    eval_ast(&parse(src)?, scope)
}

/// Evaluate a condition: true/false by [`truthy`].
pub fn eval_bool(src: &str, scope: &Scope) -> Result<bool, String> {
    eval(src, scope).map(|v| truthy(&v))
}

// ------------------------------------------------------------------ templates

/// Split a template into literal text and `{{ expr }}` holes.
fn segments(t: &str) -> Result<Vec<(bool, String)>, String> {
    let mut out = vec![];
    let mut rest = t;
    while let Some(i) = rest.find("{{") {
        if i > 0 {
            out.push((false, rest[..i].to_string()));
        }
        let after = &rest[i + 2..];
        let j = after.find("}}").ok_or("unclosed {{ in template")?;
        out.push((true, after[..j].trim().to_string()));
        rest = &after[j + 2..];
    }
    if !rest.is_empty() {
        out.push((false, rest.to_string()));
    }
    Ok(out)
}

fn render_str(t: &str, scope: &Scope) -> Result<Value, String> {
    if !t.contains("{{") {
        return Ok(Value::String(t.to_string()));
    }
    let segs = segments(t)?;
    if segs.len() == 1 && segs[0].0 {
        // a lone expression keeps its JSON type
        return eval(&segs[0].1, scope);
    }
    let mut out = String::new();
    for (hole, s) in segs {
        if hole {
            out.push_str(&to_text(&eval(&s, scope)?));
        } else {
            out.push_str(&s);
        }
    }
    Ok(Value::String(out))
}

/// Render every string in `template` (recursively through lists and objects).
pub fn render(template: &Value, scope: &Scope) -> Result<Value, String> {
    Ok(match template {
        Value::String(s) => render_str(s, scope)?,
        Value::Array(a) => Value::Array(a.iter().map(|v| render(v, scope)).collect::<Result<_, _>>()?),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, v) in o {
                m.insert(k.clone(), render(v, scope)?);
            }
            Value::Object(m)
        }
        other => other.clone(),
    })
}

/// Render to text.
pub fn render_text(template: &str, scope: &Scope) -> Result<String, String> {
    render_str(template, scope).map(|v| to_text(&v))
}

/// Check every hole of every string in a template value.
pub fn check_template(template: &Value) -> Result<(), String> {
    match template {
        Value::String(s) if s.contains("{{") => segments(s)?.iter().filter(|(hole, _)| *hole).try_for_each(|(_, e)| check(e)),
        Value::Array(a) => a.iter().try_for_each(check_template),
        Value::Object(o) => o.values().try_for_each(check_template),
        _ => Ok(()),
    }
}

// ------------------------------------------------------------------ JSON path

#[derive(Debug)]
enum Seg {
    Key(String),
    Idx(i64),
    All,
}

fn parse_path(path: &str) -> Result<(String, Vec<Seg>), String> {
    let p = path.trim();
    let chars: Vec<char> = p.chars().collect();
    let mut i = 0;
    let read_name = |i: &mut usize| -> String {
        let s = *i;
        while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_' || chars[*i] == '-') {
            *i += 1;
        }
        chars[s..*i].iter().collect()
    };
    let root = if chars.first() == Some(&'$') {
        i = 1;
        "msg".to_string()
    } else {
        let r = read_name(&mut i);
        if r.is_empty() {
            return Err(format!("path '{path}' must start with msg, $, vars, trigger, nodes or run"));
        }
        r
    };
    let mut segs = vec![];
    while i < chars.len() {
        match chars[i] {
            '.' => {
                i += 1;
                let n = read_name(&mut i);
                if n.is_empty() {
                    return Err(format!("path '{path}': expected a name after '.'"));
                }
                segs.push(Seg::Key(n));
            }
            '[' => {
                let close = chars[i..].iter().position(|c| *c == ']').ok_or_else(|| format!("path '{path}': missing ']'"))? + i;
                let inner: String = chars[i + 1..close].iter().collect();
                let inner = inner.trim();
                segs.push(if inner == "*" {
                    Seg::All
                } else if let Ok(n) = inner.parse::<i64>() {
                    Seg::Idx(n)
                } else if (inner.starts_with('\'') && inner.ends_with('\'') || inner.starts_with('"') && inner.ends_with('"')) && inner.len() >= 2 {
                    Seg::Key(inner[1..inner.len() - 1].to_string())
                } else {
                    return Err(format!("path '{path}': [{inner}] must be a number, * or a quoted key"));
                });
                i = close + 1;
            }
            c => return Err(format!("path '{path}': unexpected '{c}'")),
        }
    }
    Ok((root, segs))
}

fn walk(v: &Value, segs: &[Seg]) -> Value {
    let Some((first, rest)) = segs.split_first() else { return v.clone() };
    match first {
        Seg::Key(k) => walk(&v.get(k.as_str()).cloned().unwrap_or(Value::Null), rest),
        Seg::Idx(i) => walk(&index(v, &json!(*i)), rest),
        Seg::All => match v {
            Value::Array(a) => Value::Array(a.iter().map(|x| walk(x, rest)).collect()),
            Value::Object(o) => Value::Array(o.values().map(|x| walk(x, rest)).collect()),
            _ => Value::Null,
        },
    }
}

/// Pick a value by path: `msg.errors[0].file`, `$.items[*].name`, `trigger.path`.
pub fn pick(path: &str, scope: &Scope) -> Result<Value, String> {
    let (root, segs) = parse_path(path)?;
    let base = scope.get(&root).ok_or_else(|| unknown("name", &root, scope.vars.keys().map(String::as_str)))?;
    Ok(walk(base, &segs))
}

/// Check a path's syntax and root name.
pub fn check_path(path: &str) -> Result<(), String> {
    let (root, _) = parse_path(path)?;
    if ROOTS.contains(&root.as_str()) {
        Ok(())
    } else {
        Err(unknown("name", &root, ROOTS.iter().copied()))
    }
}
