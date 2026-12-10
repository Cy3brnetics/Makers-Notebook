//! GBNF grammars that make a small model's output well-formed by
//! construction, plus the tolerant parsing/repair used when a grammar was not
//! (or could not be) applied.
//!
//! * [`tool_call_gbnf`] — free text or a tool call for exactly the offered
//!   tools, arguments following each tool's JSON schema.
//! * [`json_schema_gbnf`] — any JSON schema as a grammar.
//! * [`plan_outline_gbnf`] — a numbered list of at most N steps.
//! * [`parse_tool_calls`] — pull tool calls out of model text, repairing the
//!   usual small-model JSON mistakes and reporting each repair.
//! * [`repair_args`] — coerce parsed arguments towards the tool's schema.
//!
//! Note for the caller: llama-server refuses a request that carries both a
//! custom `grammar` and native `tools` ("Cannot use custom grammar constraints
//! with tools."). When you send one of these grammars, describe the tools in
//! the prompt instead (see `layout::Parts::inline_tools`) and parse the reply
//! with [`parse_tool_calls`].

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::util::{canonical_json, levenshtein};
use crate::{CallStyle, ToolSchema};

/// A tool call recovered from model text.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCall {
    pub name: String,
    pub arguments: Value,
    /// Human-readable list of what had to be fixed to read this call
    /// (empty when the model's output was already well-formed).
    pub repairs: Vec<String>,
}

// ---------------------------------------------------------------------------
// Grammar generation
// ---------------------------------------------------------------------------

const PRIMITIVES: &[(&str, &str)] = &[
    // Bounded whitespace: an unbounded `ws` lets a small model emit newlines forever.
    ("ws", r#"[ \t\n]? [ \t\n]?"#),
    ("string", r#""\"" char* "\"""#),
    ("char", r#"[^"\\\x00-\x1F] | "\\" ( ["\\/bfnrt] | "u" hex hex hex hex )"#),
    ("hex", r#"[0-9a-fA-F]"#),
    ("integer", r#""-"? ( "0" | [1-9] [0-9]* )"#),
    ("number", r#"integer ( "." [0-9]+ )? ( [eE] [-+]? [0-9]+ )?"#),
    ("boolean", r#""true" | "false""#),
    ("null", r#""null""#),
    ("value", r#"object | array | string | number | boolean | null"#),
    ("object", r#""{" ws ( member ( ws "," ws member )* )? ws "}""#),
    ("member", r#"string ws ":" ws value"#),
    ("array", r#""[" ws ( value ( ws "," ws value )* )? ws "]""#),
];

/// Nesting beyond this degrades to a generic JSON value.
const MAX_SCHEMA_DEPTH: usize = 12;

/// Quote `s` as a GBNF literal using only escapes llama.cpp understands.
fn lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7F => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A GBNF literal matching the JSON encoding of the string `s`.
fn json_lit(s: &str) -> String {
    lit(&Value::String(s.to_string()).to_string())
}

/// One character inside a `[...]` class.
fn class_char(c: char) -> String {
    match c {
        '\\' => "\\\\".into(),
        '[' => "\\[".into(),
        ']' => "\\]".into(),
        '\n' => "\\n".into(),
        '\r' => "\\r".into(),
        '\t' => "\\t".into(),
        // `-` and `^` have no backslash escape in llama.cpp; use the hex form.
        c if c == '-' || c == '^' || (c as u32) < 0x20 => format!("\\x{:02X}", c as u32),
        c => c.to_string(),
    }
}

fn sanitize(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "x".into() } else { out }
}

struct Builder {
    rules: Vec<(String, String)>,
    names: HashSet<String>,
}

impl Builder {
    fn new() -> Self {
        let mut names: HashSet<String> = PRIMITIVES.iter().map(|(n, _)| n.to_string()).collect();
        names.insert("root".into());
        Self { rules: Vec::new(), names }
    }

    /// Add a rule under a unique name derived from `hint`; returns the name.
    fn add(&mut self, hint: &str, body: String) -> String {
        let base = sanitize(hint);
        let mut name = base.clone();
        let mut n = 2;
        while !self.names.insert(name.clone()) {
            name = format!("{base}-{n}");
            n += 1;
        }
        self.rules.push((name.clone(), body));
        name
    }

    /// Rule name matching JSON values that satisfy `schema`.
    fn schema(&mut self, schema: &Value, hint: &str, depth: usize) -> String {
        let Some(obj) = schema.as_object() else { return "value".into() };
        if depth > MAX_SCHEMA_DEPTH {
            return "value".into();
        }
        if let Some(options) = obj.get("enum").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            let body = options.iter().map(|v| lit(&canonical_json(v))).collect::<Vec<_>>().join(" | ");
            return self.add(hint, body);
        }
        if let Some(c) = obj.get("const") {
            return self.add(hint, lit(&canonical_json(c)));
        }
        for key in ["anyOf", "oneOf"] {
            if let Some(alts) = obj.get(key).and_then(Value::as_array).filter(|a| !a.is_empty()) {
                let names: Vec<String> =
                    alts.iter().enumerate().map(|(i, s)| self.schema(s, &format!("{hint}-alt{i}"), depth + 1)).collect();
                return self.add(hint, names.join(" | "));
            }
        }
        match obj.get("type") {
            Some(Value::String(t)) => self.typed(t, obj, hint, depth),
            Some(Value::Array(types)) => {
                let names: Vec<String> = types
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|t| self.typed(t, obj, &format!("{hint}-{t}"), depth))
                    .collect();
                if names.is_empty() { "value".into() } else { self.add(hint, names.join(" | ")) }
            }
            _ if obj.contains_key("properties") => self.typed("object", obj, hint, depth),
            _ if obj.contains_key("items") => self.typed("array", obj, hint, depth),
            _ => "value".into(),
        }
    }

    fn typed(&mut self, ty: &str, obj: &Map<String, Value>, hint: &str, depth: usize) -> String {
        match ty {
            "string" => "string".into(),
            "integer" => "integer".into(),
            "number" => "number".into(),
            "boolean" => "boolean".into(),
            "null" => "null".into(),
            "array" => {
                let item = match obj.get("items") {
                    Some(items) => self.schema(items, &format!("{hint}-item"), depth + 1),
                    None => "value".into(),
                };
                self.add(hint, format!(r#""[" ws ( {item} ( ws "," ws {item} )* )? ws "]""#))
            }
            "object" => self.object(obj, hint, depth),
            _ => "value".into(),
        }
    }

    fn object(&mut self, obj: &Map<String, Value>, hint: &str, depth: usize) -> String {
        let Some(props) = obj.get("properties").and_then(Value::as_object).filter(|p| !p.is_empty()) else {
            return "object".into();
        };
        let required: HashSet<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut req = Vec::new();
        let mut opt = Vec::new();
        // Alphabetical, whatever the Map's iteration order: matches the
        // canonical (sorted-key) JSON the tool list is rendered with.
        let mut keys: Vec<(&String, &Value)> = props.iter().collect();
        keys.sort_by(|a, b| a.0.cmp(b.0));
        for (key, sub) in keys {
            let value_rule = self.schema(sub, &format!("{hint}-{key}"), depth + 1);
            let kv = self.add(&format!("{hint}-{key}-kv"), format!(r#"{} ws ":" ws {value_rule}"#, json_lit(key)));
            if required.contains(key.as_str()) { req.push(kv) } else { opt.push(kv) }
        }
        const SEP: &str = r#" ws "," ws "#;
        let optional_tail = |from: usize| -> String { opt[from..].iter().map(|kv| format!(" ({SEP}{kv} )?")).collect() };
        let inner = if !req.is_empty() {
            format!("{}{}", req.join(SEP), optional_tail(0))
        } else {
            // No required keys: any optional key may come first, the rest keep their order.
            let firsts: Vec<String> = (0..opt.len()).map(|i| format!("{}{}", opt[i], optional_tail(i + 1))).collect();
            format!("( {} )?", firsts.join(" | "))
        };
        self.add(hint, format!(r#""{{" ws {inner} ws "}}""#))
    }

    /// Text that never contains `stop` (e.g. `<tool_call>`): one rule per
    /// matched-prefix length, i.e. the KMP automaton of `stop` written as a
    /// right-recursive grammar. Returns the entry rule.
    fn text_excluding(&mut self, stop: &str) -> String {
        let chars: Vec<char> = stop.chars().collect();
        let first = chars[0];
        debug_assert!(!chars[1..].contains(&first), "stop literal must not repeat its first char");
        let names: Vec<String> = (0..chars.len())
            .map(|i| {
                let hint = if i == 0 { "text".to_string() } else { format!("text-{i}") };
                // reserve the names first: the rules reference each other
                self.add(&hint, String::new())
            })
            .collect();
        let f = class_char(first);
        for i in 0..chars.len() {
            let body = if i == 0 {
                format!("( [^{f}] {} | {} {} )?", names[0], lit(&first.to_string()), names[1 % names.len()])
            } else {
                let next = chars[i];
                let mut alts = Vec::new();
                if i + 1 < chars.len() {
                    alts.push(format!("{} {}", lit(&next.to_string()), names[i + 1]));
                }
                alts.push(format!("{} {}", lit(&first.to_string()), names[1]));
                alts.push(format!("[^{f}{}] {}", class_char(next), names[0]));
                format!("( {} )?", alts.join(" | "))
            };
            let slot = self.rules.iter_mut().find(|(n, _)| *n == names[i]).expect("reserved above");
            slot.1 = body;
        }
        names[0].clone()
    }

    /// Emit `root` first, then only the rules it can reach.
    fn finish(self, root_body: &str) -> String {
        let mut all = vec![("root".to_string(), root_body.to_string())];
        all.extend(self.rules);
        all.extend(PRIMITIVES.iter().map(|(n, b)| (n.to_string(), b.to_string())));
        let render = |rules: &[(String, String)]| -> String {
            rules.iter().map(|(n, b)| format!("{n} ::= {b}\n")).collect()
        };
        let full = render(&all);
        match crate::gbnf::parse(&full) {
            Ok(g) => {
                let keep = g.reachable();
                all.retain(|(n, _)| keep.contains(n));
                render(&all)
            }
            Err(_) => full,
        }
    }
}

/// A llama.cpp GBNF grammar constraining output to a well-formed tool call
/// for exactly the offered `tools` — or, when `allow_text` is set, to free
/// text optionally followed by tool calls.
///
/// * `Hermes`: `<tool_call>{"name":"x","arguments":{…}}</tool_call>`, several
///   calls allowed; free text may precede them but can never contain the
///   opening tag, so a call can only be written in the well-formed way.
/// * `Mistral`: `[TOOL_CALLS][{…},{…}]`, same text rule.
/// * `Json`: exactly one object; with `allow_text`, anything not starting
///   with `{` counts as text.
///
/// Arguments follow each tool's schema (object/properties/required/enum/
/// const/string/integer/number/boolean/null/array/anyOf/oneOf, nested).
/// Required keys come first in alphabetical order (the order the canonical
/// tool JSON shows them), optional keys after them, also alphabetical, and unknown keywords (`$ref`, `pattern`, `format`, ...) degrade to
/// a generic JSON value. With no tools the grammar is free text only.
///
/// With `allow_text == false` a thinking model cannot emit `<think>` first —
/// turn reasoning off for forced calls.
pub fn tool_call_gbnf(tools: &[ToolSchema], style: CallStyle, allow_text: bool) -> String {
    let mut b = Builder::new();
    if tools.is_empty() {
        return b.finish(r#"[^\x00]*"#);
    }
    let mut calls = Vec::new();
    for tool in tools {
        let hint = sanitize(&tool.name);
        let args = if tool.parameters.as_object().is_some_and(|o| !o.is_empty()) {
            let rule = b.schema(&tool.parameters, &format!("{hint}-args"), 0);
            // A tool's arguments are always an object, whatever the schema says.
            if matches!(rule.as_str(), "value" | "string" | "integer" | "number" | "boolean" | "null") {
                "object".to_string()
            } else {
                rule
            }
        } else {
            "object".to_string()
        };
        let body = format!(
            r#""{{" ws "\"name\"" ws ":" ws {} ws "," ws "\"arguments\"" ws ":" ws {args} ws "}}""#,
            json_lit(&tool.name)
        );
        calls.push(b.add(&format!("call-{hint}"), body));
    }
    let call = b.add("call", calls.join(" | "));
    let root = match style {
        CallStyle::Hermes => {
            let wrapped = b.add("tool-call", format!(r#""<tool_call>" ws {call} ws "</tool_call>""#));
            if allow_text {
                let text = b.text_excluding("<tool_call>");
                format!("{text} ( {wrapped} ws )*")
            } else {
                format!("{wrapped} ( ws {wrapped} )*")
            }
        }
        CallStyle::Mistral => {
            let wrapped =
                b.add("tool-calls", format!(r#""[TOOL_CALLS]" ws "[" ws {call} ( ws "," ws {call} )* ws "]""#));
            if allow_text {
                let text = b.text_excluding("[TOOL_CALLS]");
                format!("{text} {wrapped}?")
            } else {
                wrapped
            }
        }
        CallStyle::Json => {
            if allow_text {
                let plain = b.add("plain", r#"[^{ \t\n] [^\x00]*"#.to_string());
                format!("{call} | {plain}")
            } else {
                call
            }
        }
    };
    b.finish(&root)
}

/// A GBNF grammar accepting JSON that follows `schema` (same coverage and
/// degradation rules as [`tool_call_gbnf`]).
pub fn json_schema_gbnf(schema: &Value) -> String {
    let mut b = Builder::new();
    let rule = b.schema(schema, "top", 0);
    b.finish(&rule)
}

/// A numbered outline: `1. …\n2. …\n` with between one and `max_steps`
/// single-line steps (clamped to 1..=20). Forces a small model to plan in
/// short steps instead of prose.
pub fn plan_outline_gbnf(max_steps: usize) -> String {
    let n = max_steps.clamp(1, 20);
    let mut body = String::new();
    for i in (1..=n).rev() {
        let step = format!("\"{i}. \" line");
        body = if body.is_empty() { step } else { format!("{step} ( {body} )?") };
    }
    format!("root ::= {body}\nline ::= [^ \\n] [^\\n]* \"\\n\"\n")
}

// ---------------------------------------------------------------------------
// Tolerant parsing
// ---------------------------------------------------------------------------

fn note(repairs: &mut Vec<String>, what: &str) {
    if !repairs.iter().any(|r| r == what) {
        repairs.push(what.to_string());
    }
}

/// Parse JSON, repairing common small-model mistakes: code fences, single
/// quotes, trailing commas, unquoted keys, Python literals, raw newlines in
/// strings, unclosed strings/braces, trailing junk. Returns the value and the
/// list of repairs (empty when the input was valid).
pub fn loose_json(src: &str) -> Option<(Value, Vec<String>)> {
    let trimmed = src.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some((v, Vec::new()));
    }
    let (fixed, repairs) = repair_json_text(trimmed);
    serde_json::from_str::<Value>(&fixed).ok().map(|v| (v, repairs))
}

fn repair_json_text(src: &str) -> (String, Vec<String>) {
    let mut repairs = Vec::new();
    let mut s = src.trim();
    if let Some(rest) = s.strip_prefix("```") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        s = rest.trim();
        s = s.strip_suffix("```").unwrap_or(s).trim();
        note(&mut repairs, "stripped code fence");
    }
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(s.len() + 8);
    let mut stack: Vec<char> = Vec::new();
    let mut i = 0;
    let mut started = false;
    let mut complete = false;

    fn drop_trailing_comma(out: &mut String) -> bool {
        let keep = out.trim_end().len();
        if out[..keep].ends_with(',') {
            out.truncate(keep - 1);
            true
        } else {
            false
        }
    }

    while i < n {
        let c = chars[i];
        if !started && c != '{' && c != '[' {
            // skip any prose before the value
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' => {
                let quote = c;
                if quote == '\'' {
                    note(&mut repairs, "single quotes");
                }
                out.push('"');
                i += 1;
                loop {
                    if i >= n {
                        out.push('"');
                        note(&mut repairs, "closed unterminated string");
                        break;
                    }
                    let ch = chars[i];
                    if ch == '\\' && i + 1 < n {
                        if chars[i + 1] == '\'' {
                            out.push('\'');
                        } else {
                            out.push('\\');
                            out.push(chars[i + 1]);
                        }
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if ch == quote {
                        out.push('"');
                        break;
                    }
                    match ch {
                        '"' => out.push_str("\\\""),
                        '\n' => {
                            out.push_str("\\n");
                            note(&mut repairs, "raw newline in string");
                        }
                        '\r' => {}
                        '\t' => out.push_str("\\t"),
                        other => out.push(other),
                    }
                }
            }
            '{' | '[' => {
                started = true;
                stack.push(c);
                out.push(c);
                i += 1;
            }
            '}' | ']' => {
                i += 1;
                let opener = if c == '}' { '{' } else { '[' };
                let Some(at) = stack.iter().rposition(|&o| o == opener) else {
                    note(&mut repairs, "dropped stray closer");
                    continue;
                };
                if drop_trailing_comma(&mut out) {
                    note(&mut repairs, "trailing comma");
                }
                while stack.len() > at + 1 {
                    let o = stack.pop().unwrap();
                    out.push(if o == '{' { '}' } else { ']' });
                    note(&mut repairs, "closed unclosed bracket");
                }
                stack.pop();
                out.push(c);
                if stack.is_empty() {
                    complete = true;
                    if chars[i..].iter().any(|c| !c.is_whitespace()) {
                        note(&mut repairs, "ignored text after JSON");
                    }
                    break;
                }
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < n && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let mut j = i;
                while j < n && chars[j].is_whitespace() {
                    j += 1;
                }
                let is_key = chars.get(j) == Some(&':') && stack.last() == Some(&'{');
                if is_key {
                    out.push_str(&Value::String(word).to_string());
                    note(&mut repairs, "unquoted key");
                } else {
                    match word.as_str() {
                        "true" | "false" | "null" => out.push_str(&word),
                        "True" | "TRUE" => {
                            out.push_str("true");
                            note(&mut repairs, "Python literal");
                        }
                        "False" | "FALSE" => {
                            out.push_str("false");
                            note(&mut repairs, "Python literal");
                        }
                        "None" | "nil" | "undefined" | "NULL" => {
                            out.push_str("null");
                            note(&mut repairs, "Python literal");
                        }
                        _ => {
                            out.push_str(&Value::String(word).to_string());
                            note(&mut repairs, "quoted bare word");
                        }
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    if !complete {
        if drop_trailing_comma(&mut out) {
            note(&mut repairs, "trailing comma");
        }
        // `{"a":` with nothing after the colon
        if out.trim_end().ends_with(':') {
            out.push_str("null");
            note(&mut repairs, "filled missing value");
        }
        while let Some(o) = stack.pop() {
            out.push(if o == '{' { '}' } else { ']' });
            note(&mut repairs, "closed unclosed bracket");
        }
    }
    (out, repairs)
}

/// Byte ranges of top-level `{…}` objects in `text` (an unbalanced object
/// runs to the end of the text).
fn find_json_objects(text: &str) -> Vec<(usize, usize)> {
    let bytes: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].1 != '{' {
            i += 1;
            continue;
        }
        let start = bytes[i].0;
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut prev_structural = true;
        let mut end = text.len();
        let mut j = i;
        while j < bytes.len() {
            let c = bytes[j].1;
            if let Some(q) = quote {
                if c == '\\' {
                    j += 1;
                } else if c == q {
                    quote = None;
                }
            } else {
                match c {
                    '"' => quote = Some('"'),
                    '\'' if prev_structural => quote = Some('\''),
                    '{' | '[' => depth += 1,
                    '}' | ']' => {
                        depth -= 1;
                        if depth <= 0 {
                            end = bytes[j].0 + c.len_utf8();
                            break;
                        }
                    }
                    _ => {}
                }
                if !c.is_whitespace() {
                    prev_structural = matches!(c, '{' | '[' | ',' | ':');
                }
            }
            j += 1;
        }
        out.push((start, end));
        i = j.max(i) + 1;
    }
    out
}

const NAME_KEYS: &[&str] = &["name", "tool", "tool_name", "function_name"];
const ARG_KEYS: &[&str] = &["arguments", "parameters", "args", "input", "params"];

/// Interpret a JSON value as one or more tool calls. `lenient` accepts a
/// call without an arguments key (used when the text was explicitly tagged).
fn value_to_calls(v: Value, base_repairs: &[String], lenient: bool) -> Vec<ParsedCall> {
    match v {
        Value::Array(items) => items.into_iter().flat_map(|x| value_to_calls(x, base_repairs, lenient)).collect(),
        Value::Object(mut map) => {
            let mut repairs = base_repairs.to_vec();
            // OpenAI shape: {"type":"function","function":{"name":…,"arguments":…}}
            if let Some(Value::Object(inner)) = map.get("function") {
                if inner.contains_key("name") {
                    note(&mut repairs, "unwrapped `function` object");
                    return value_to_calls(Value::Object(inner.clone()), &repairs, lenient);
                }
            }
            let mut name = None;
            for key in NAME_KEYS.iter().copied().chain(["function"]) {
                if let Some(Value::String(s)) = map.get(key) {
                    if key != "name" {
                        note(&mut repairs, &format!("`{key}` used for the tool name"));
                    }
                    name = Some(s.trim().to_string());
                    break;
                }
            }
            let Some(name) = name.filter(|n| !n.is_empty()) else { return Vec::new() };
            let mut arguments = None;
            for key in ARG_KEYS {
                if let Some(v) = map.remove(*key) {
                    if *key != "arguments" {
                        note(&mut repairs, &format!("`{key}` used for the arguments"));
                    }
                    arguments = Some(v);
                    break;
                }
            }
            let arguments = match arguments {
                Some(Value::String(s)) => match loose_json(&s) {
                    Some((v @ Value::Object(_), inner)) => {
                        note(&mut repairs, "arguments were a JSON string");
                        inner.iter().for_each(|r| note(&mut repairs, r));
                        v
                    }
                    _ => Value::String(s),
                },
                Some(Value::Null) => Value::Object(Map::new()),
                Some(v) => v,
                None if lenient => {
                    note(&mut repairs, "missing arguments");
                    Value::Object(Map::new())
                }
                None => return Vec::new(),
            };
            vec![ParsedCall { name, arguments, repairs }]
        }
        _ => Vec::new(),
    }
}

/// Remove `ranges` (sorted, non-overlapping byte ranges) from `text` and tidy
/// what is left (drops code fences that only wrapped a call).
fn remove_ranges(text: &str, ranges: &[(usize, usize)]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for &(s, e) in ranges {
        out.push_str(&text[at..s]);
        at = e;
    }
    out.push_str(&text[at..]);
    let fence = regex::Regex::new(r"```[A-Za-z_]*[ \t]*\r?\n?\s*```").expect("static regex");
    let out = fence.replace_all(&out, "");
    let blank = regex::Regex::new(r"\n{3,}").expect("static regex");
    blank.replace_all(out.trim(), "\n\n").into_owned()
}

fn fenced(text: &str, start: usize) -> bool {
    let before = text[..start].trim_end();
    before.ends_with("```") || before.ends_with("```json") || before.ends_with("```JSON")
}

/// Calls written as bare or fenced JSON objects, or `<function=name>{…}</function>`.
fn scan_loose_calls(text: &str, extra_note: Option<&str>) -> (Vec<(usize, usize)>, Vec<ParsedCall>) {
    let mut ranges = Vec::new();
    let mut calls = Vec::new();
    let func = regex::Regex::new(r"(?s)<function=([A-Za-z0-9_.\-]+)>(.*?)(?:</function>|$)").expect("static regex");
    for cap in func.captures_iter(text) {
        let whole = cap.get(0).unwrap();
        let body = cap.get(2).map_or("", |m| m.as_str());
        let (arguments, mut repairs) = match loose_json(body) {
            Some((v @ Value::Object(_), r)) => (v, r),
            _ if body.trim().is_empty() => (Value::Object(Map::new()), Vec::new()),
            _ => continue,
        };
        note(&mut repairs, "`<function=…>` syntax");
        ranges.push((whole.start(), whole.end()));
        calls.push(ParsedCall { name: cap[1].to_string(), arguments, repairs });
    }
    if !calls.is_empty() {
        return (ranges, calls);
    }
    for (s, e) in find_json_objects(text) {
        let Some((v, mut repairs)) = loose_json(&text[s..e]) else { continue };
        if fenced(text, s) {
            note(&mut repairs, "stripped code fence");
        }
        if let Some(extra) = extra_note {
            note(&mut repairs, extra);
        }
        let found = value_to_calls(v, &repairs, false);
        if !found.is_empty() {
            ranges.push((s, e));
            calls.extend(found);
        }
    }
    (ranges, calls)
}

/// Extract tool calls a model wrote as text. Returns the text left for the
/// user (calls removed) and the calls, each with the repairs it needed.
///
/// The primary syntax is chosen by `style`; when nothing in that syntax is
/// found the parser falls back to bare/fenced JSON objects carrying a tool
/// name and arguments, and to `<function=name>{…}</function>`. Tolerated:
/// a missing closing tag, code fences, single quotes, trailing commas,
/// unquoted keys, unclosed braces, arguments as a JSON string, `parameters`
/// instead of `arguments`, the OpenAI `{"function":{…}}` wrapper.
///
/// Text that looks like a call but cannot be read is left in the visible
/// text rather than silently dropped.
pub fn parse_tool_calls(text: &str, style: CallStyle) -> (String, Vec<ParsedCall>) {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut calls = Vec::new();
    match style {
        CallStyle::Hermes => {
            const OPEN: &str = "<tool_call>";
            const CLOSE: &str = "</tool_call>";
            let mut at = 0;
            while let Some(found) = text[at..].find(OPEN) {
                let start = at + found;
                let body_start = start + OPEN.len();
                let rest = &text[body_start..];
                let (body_end, end, closed) = match (rest.find(CLOSE), rest.find(OPEN)) {
                    (Some(c), Some(o)) if o < c => (body_start + o, body_start + o, false),
                    (Some(c), _) => (body_start + c, body_start + c + CLOSE.len(), true),
                    (None, Some(o)) => (body_start + o, body_start + o, false),
                    (None, None) => (text.len(), text.len(), false),
                };
                at = end.max(body_start);
                let Some((v, mut repairs)) = loose_json(&text[body_start..body_end]) else { continue };
                if !closed {
                    note(&mut repairs, "missing </tool_call>");
                }
                let found = value_to_calls(v, &repairs, true);
                if !found.is_empty() {
                    ranges.push((start, end));
                    calls.extend(found);
                }
            }
        }
        CallStyle::Mistral => {
            const TAG: &str = "[TOOL_CALLS]";
            if let Some(start) = text.find(TAG) {
                let body = &text[start + TAG.len()..];
                if let Some((v, repairs)) = loose_json(body) {
                    let found = value_to_calls(v, &repairs, true);
                    if !found.is_empty() {
                        ranges.push((start, text.len()));
                        calls.extend(found);
                    }
                }
            }
        }
        CallStyle::Json => {}
    }
    if calls.is_empty() {
        let extra = match style {
            CallStyle::Hermes => Some("tool call without <tool_call> tags"),
            CallStyle::Mistral => Some("tool call without [TOOL_CALLS]"),
            CallStyle::Json => None,
        };
        (ranges, calls) = scan_loose_calls(text, extra);
    }
    ranges.sort_unstable();
    (remove_ranges(text, &ranges), calls)
}

// ---------------------------------------------------------------------------
// Argument repair
// ---------------------------------------------------------------------------

fn norm_key(k: &str) -> String {
    k.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn type_names(schema: &Map<String, Value>) -> Vec<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ if schema.contains_key("properties") => vec!["object"],
        _ if schema.contains_key("items") => vec!["array"],
        _ => Vec::new(),
    }
}

fn type_matches(v: &Value, ty: &str) -> bool {
    match ty {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    }
}

fn repair_value(v: &Value, schema: &Value, path: &str, notes: &mut Vec<String>) -> Value {
    let Some(s) = schema.as_object() else { return v.clone() };
    if let Some(options) = s.get("enum").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        if options.contains(v) {
            return v.clone();
        }
        let text = match v {
            Value::String(t) => t.clone(),
            other => other.to_string(),
        };
        // a number given as a string, or the reverse
        if let Some(hit) = options.iter().find(|o| !o.is_string() && *o.to_string() == *text.trim()) {
            notes.push(format!("{path}: coerced \"{text}\" to {hit}"));
            return hit.clone();
        }
        let wanted = text.trim().to_lowercase();
        let strings: Vec<&str> = options.iter().filter_map(Value::as_str).collect();
        if let Some(hit) = strings.iter().find(|o| o.to_lowercase() == wanted) {
            notes.push(format!("{path}: \"{text}\" -> \"{hit}\" (enum, case)"));
            return Value::String(hit.to_string());
        }
        if let Some(hit) = strings.iter().find(|o| norm_key(o) == norm_key(&wanted)) {
            notes.push(format!("{path}: \"{text}\" -> \"{hit}\" (enum, punctuation)"));
            return Value::String(hit.to_string());
        }
        let mut best: Option<(usize, &str)> = None;
        let mut tie = false;
        for o in &strings {
            let d = levenshtein(&o.to_lowercase(), &wanted);
            match best {
                Some((bd, _)) if d == bd => tie = true,
                Some((bd, _)) if d > bd => {}
                _ => {
                    best = Some((d, o));
                    tie = false;
                }
            }
        }
        if let Some((d, hit)) = best {
            let limit = (wanted.chars().count() / 3).max(2);
            let prefix: Vec<&&str> = strings.iter().filter(|o| o.to_lowercase().starts_with(&wanted)).collect();
            if d <= limit && !tie {
                notes.push(format!("{path}: \"{text}\" -> \"{hit}\" (enum, closest)"));
                return Value::String(hit.to_string());
            }
            if !wanted.is_empty() && prefix.len() == 1 {
                notes.push(format!("{path}: \"{text}\" -> \"{}\" (enum, prefix)", prefix[0]));
                return Value::String(prefix[0].to_string());
            }
        }
        notes.push(format!("{path}: \"{text}\" is not one of the allowed values"));
        return v.clone();
    }
    let types = type_names(s);
    if types.is_empty() {
        return v.clone();
    }
    if let Some(ty) = types.iter().find(|t| type_matches(v, t)) {
        return match *ty {
            "object" => repair_object(v, s, path, notes),
            "array" => {
                let items = s.get("items");
                Value::Array(
                    v.as_array()
                        .unwrap()
                        .iter()
                        .enumerate()
                        .map(|(i, x)| items.map_or_else(|| x.clone(), |it| repair_value(x, it, &format!("{path}[{i}]"), notes)))
                        .collect(),
                )
            }
            _ => v.clone(),
        };
    }
    for ty in &types {
        let coerced = match (*ty, v) {
            ("integer", Value::String(t)) => {
                let t = t.trim();
                t.parse::<i64>().ok().map(Value::from).or_else(|| {
                    t.parse::<f64>().ok().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| Value::from(f as i64))
                })
            }
            ("integer", Value::Number(n)) => {
                n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| Value::from(f as i64))
            }
            ("integer" | "number", Value::Bool(_)) => None,
            ("number", Value::String(t)) => t.trim().parse::<f64>().ok().filter(|f| f.is_finite()).map(|f| {
                if f.fract() == 0.0 && f.abs() < 9e15 && !t.contains(['.', 'e', 'E']) {
                    Value::from(f as i64)
                } else {
                    Value::from(f)
                }
            }),
            ("boolean", Value::String(t)) => match t.trim().to_lowercase().as_str() {
                "true" | "yes" | "on" | "1" | "y" => Some(Value::Bool(true)),
                "false" | "no" | "off" | "0" | "n" => Some(Value::Bool(false)),
                _ => None,
            },
            ("boolean", Value::Number(n)) => match n.as_i64() {
                Some(0) => Some(Value::Bool(false)),
                Some(1) => Some(Value::Bool(true)),
                _ => None,
            },
            ("string", Value::Number(n)) => Some(Value::String(n.to_string())),
            ("string", Value::Bool(b)) => Some(Value::String(b.to_string())),
            ("array", Value::String(t)) if t.trim_start().starts_with('[') => {
                loose_json(t).map(|(v, _)| v).filter(Value::is_array)
            }
            ("object", Value::String(t)) if t.trim_start().starts_with('{') => {
                loose_json(t).map(|(v, _)| v).filter(Value::is_object)
            }
            _ => None,
        };
        if let Some(c) = coerced {
            notes.push(format!("{path}: coerced {v} to {ty}"));
            // the coerced value may itself need work (nested array/object)
            return if c.is_array() || c.is_object() { repair_value(&c, schema, path, notes) } else { c };
        }
    }
    if types.contains(&"array") && !v.is_null() {
        notes.push(format!("{path}: wrapped a single value into an array"));
        return repair_value(&Value::Array(vec![v.clone()]), schema, path, notes);
    }
    notes.push(format!("{path}: expected {}, got {v}", types.join(" or ")));
    v.clone()
}

fn repair_object(v: &Value, schema: &Map<String, Value>, path: &str, notes: &mut Vec<String>) -> Value {
    let Some(input) = v.as_object() else { return v.clone() };
    let Some(props) = schema.get("properties").and_then(Value::as_object) else { return v.clone() };
    let open = schema.get("additionalProperties").is_some_and(|a| a.as_bool() != Some(false));
    let at = |k: &str| if path.is_empty() { k.to_string() } else { format!("{path}.{k}") };
    let mut out = Map::new();
    let mut strays: Vec<(&String, &Value)> = Vec::new();
    for (k, val) in input {
        match props.get(k) {
            Some(sub) => {
                out.insert(k.clone(), repair_value(val, sub, &at(k), notes));
            }
            None => strays.push((k, val)),
        }
    }
    for (k, val) in strays {
        let free: Vec<&String> = props.keys().filter(|p| !out.contains_key(*p)).collect();
        let target = free
            .iter()
            .find(|p| norm_key(p) == norm_key(k))
            .or_else(|| {
                let close: Vec<&&String> =
                    free.iter().filter(|p| levenshtein(&p.to_lowercase(), &k.to_lowercase()) <= 2).collect();
                // a short key is within 2 edits of almost anything; require an unambiguous hit
                if close.len() == 1 && k.chars().count() > 2 { Some(close[0]) } else { None }
            })
            .copied();
        match target {
            Some(p) => {
                notes.push(format!("{}: renamed to `{p}`", at(k)));
                out.insert(p.clone(), repair_value(val, &props[p], &at(p), notes));
            }
            None if open => {
                out.insert(k.clone(), val.clone());
            }
            None => notes.push(format!("{}: dropped unknown key", at(k))),
        }
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if out.contains_key(key) {
                continue;
            }
            match props.get(key).and_then(|p| p.get("default")) {
                Some(default) => {
                    notes.push(format!("{}: filled with the schema default", at(key)));
                    out.insert(key.to_string(), default.clone());
                }
                None => notes.push(format!("{}: missing required key", at(key))),
            }
        }
    }
    Value::Object(out)
}

/// Nudge parsed arguments towards `schema` and report every change:
/// `"42"` → `42` (and the other scalar coercions), a scalar where an array is
/// expected is wrapped, unknown keys are dropped (unless the schema allows
/// additional properties), near-miss keys (case/punctuation or edit distance
/// ≤ 2, unambiguous) are renamed, enum values are matched case-insensitively
/// then by closest spelling, and missing required keys take the schema
/// `default` when there is one. What cannot be fixed is left as-is and
/// reported ("missing required key", "expected integer, got …") so the
/// message can be fed back to the model.
pub fn repair_args(args: &Value, schema: &Value) -> (Value, Vec<String>) {
    let mut notes = Vec::new();
    let start = match args {
        Value::Null => {
            notes.push("arguments were null; used {}".to_string());
            Value::Object(Map::new())
        }
        Value::String(s) => match loose_json(s) {
            Some((v @ Value::Object(_), _)) => {
                notes.push("arguments were a JSON string".to_string());
                v
            }
            _ => args.clone(),
        },
        other => other.clone(),
    };
    let fixed = repair_value(&start, schema, "", &mut notes);
    (fixed, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gbnf;
    use serde_json::json;

    fn tools() -> Vec<ToolSchema> {
        vec![
            ToolSchema::new(
                "read_file",
                "Read a file",
                json!({"type":"object","properties":{"path":{"type":"string"},"max_lines":{"type":"integer"}},"required":["path"]}),
            ),
            ToolSchema::new(
                "set_pin",
                "Set a GPIO pin",
                json!({"type":"object","properties":{
                    "pin":{"type":"integer"},
                    "mode":{"type":"string","enum":["input","output","pwm"]},
                    "opts":{"type":"object","properties":{"pullup":{"type":"boolean"},"duty":{"type":"number"}},"required":["pullup"]},
                    "tags":{"type":"array","items":{"type":"string"}}
                },"required":["pin","mode"]}),
            ),
            ToolSchema::new("list_notes", "List notes", json!({"type":"object","properties":{}})),
        ]
    }

    #[test]
    fn hermes_grammar_is_valid_and_accepts_calls() {
        let src = tool_call_gbnf(&tools(), CallStyle::Hermes, true);
        let g = gbnf::check(&src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        assert!(g.matches("Sure, here you go."));
        assert!(g.matches(""));
        assert!(g.matches(r#"<tool_call>{"name":"read_file","arguments":{"path":"a.txt"}}</tool_call>"#));
        assert!(g.matches("Let me look.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\", \"max_lines\": 20}}\n</tool_call>"));
        assert!(g.matches(r#"<tool_call>{"name":"list_notes","arguments":{}}</tool_call>"#));
        // two calls
        assert!(g.matches(
            "<tool_call>{\"name\":\"list_notes\",\"arguments\":{}}</tool_call>\n<tool_call>{\"name\":\"read_file\",\"arguments\":{\"path\":\"x\"}}</tool_call>"
        ));
        // text may contain look-alikes of the tag, and thinking tags
        assert!(g.matches("a < b, <<tool, <tool_cal> and <think>hm</think> are all fine"));
    }

    #[test]
    fn hermes_grammar_rejects_malformed_calls() {
        let g = gbnf::check(&tool_call_gbnf(&tools(), CallStyle::Hermes, true)).unwrap();
        // unknown tool
        assert!(!g.matches(r#"<tool_call>{"name":"delete_all","arguments":{}}</tool_call>"#));
        // missing required key
        assert!(!g.matches(r#"<tool_call>{"name":"read_file","arguments":{}}</tool_call>"#));
        // wrong type
        assert!(!g.matches(r#"<tool_call>{"name":"read_file","arguments":{"path":5}}</tool_call>"#));
        assert!(!g.matches(r#"<tool_call>{"name":"read_file","arguments":{"path":"a","max_lines":"20"}}</tool_call>"#));
        // unknown key
        assert!(!g.matches(r#"<tool_call>{"name":"read_file","arguments":{"path":"a","mode":"r"}}</tool_call>"#));
        // unclosed tag / trailing comma
        assert!(!g.matches(r#"<tool_call>{"name":"list_notes","arguments":{}}"#));
        assert!(!g.matches(r#"<tool_call>{"name":"list_notes","arguments":{},}</tool_call>"#));
        // text after the tag opener that is not a call
        assert!(!g.matches("<tool_call>read_file a.txt</tool_call>"));
    }

    #[test]
    fn nested_schema_and_enum() {
        let g = gbnf::check(&tool_call_gbnf(&tools(), CallStyle::Hermes, false)).unwrap();
        let call = |args: &str| format!(r#"<tool_call>{{"name":"set_pin","arguments":{args}}}</tool_call>"#);
        assert!(g.matches(&call(r#"{"mode":"output","pin":13}"#)));
        assert!(g.matches(&call(r#"{"mode":"pwm","pin":13,"opts":{"pullup":false,"duty":0.5}}"#)));
        assert!(g.matches(&call(r#"{"mode":"input","pin":-1,"opts":{"pullup":true},"tags":["a","b"]}"#)));
        assert!(g.matches(&call(r#"{"mode":"input","pin":2,"tags":[]}"#)));
        assert!(!g.matches(&call(r#"{"mode":"analog","pin":13}"#)), "enum value not offered");
        assert!(!g.matches(&call(r#"{"mode":"OUTPUT","pin":13}"#)));
        assert!(!g.matches(&call(r#"{"mode":"output","pin":13.5}"#)), "integer only");
        assert!(!g.matches(&call(r#"{"mode":"pwm","pin":13,"opts":{"duty":0.5}}"#)), "nested required");
        assert!(!g.matches(&call(r#"{"mode":"pwm","pin":13,"tags":[1]}"#)), "array item type");
        assert!(!g.matches(&call(r#"{"pin":13,"mode":"pwm"}"#)), "keys follow the canonical (alphabetical) order");
        // allow_text = false: free text is refused
        assert!(!g.matches("I think I should call set_pin"));
    }

    #[test]
    fn json_and_mistral_styles() {
        let g = gbnf::check(&tool_call_gbnf(&tools(), CallStyle::Json, true)).unwrap();
        assert!(g.matches(r#"{"name":"read_file","arguments":{"path":"a"}}"#));
        assert!(g.matches("The answer is 42."));
        assert!(!g.matches(r#"{"name":"nope","arguments":{}}"#));
        assert!(!g.matches(r#"{"answer": 42}"#));
        let strict = gbnf::check(&tool_call_gbnf(&tools(), CallStyle::Json, false)).unwrap();
        assert!(!strict.matches("The answer is 42."));

        let m = gbnf::check(&tool_call_gbnf(&tools(), CallStyle::Mistral, true)).unwrap();
        assert!(m.matches(r#"[TOOL_CALLS][{"name":"list_notes","arguments":{}}]"#));
        assert!(m.matches(r#"[TOOL_CALLS][{"name":"list_notes","arguments":{}}, {"name":"read_file","arguments":{"path":"p"}}]"#));
        assert!(m.matches("plain [TOOL] text [1, 2]"));
        assert!(!m.matches(r#"[TOOL_CALLS]{"name":"list_notes","arguments":{}}"#));
        assert!(!m.matches(r#"oops [TOOL_CALLS] not a call"#));
    }

    #[test]
    fn awkward_names_and_values_are_escaped() {
        let weird = vec![ToolSchema::new(
            "fs.read \"quoted\"\\path",
            "",
            json!({"type":"object","properties":{
                "we\"ird key\n":{"type":"string","enum":["a\"b","c\\d","line\nbreak","tab\there", 3, true, null]},
                "string":{"type":"string"},
                "root":{"type":"integer"}
            },"required":["string"]}),
        )];
        for style in [CallStyle::Hermes, CallStyle::Json, CallStyle::Mistral] {
            let src = tool_call_gbnf(&weird, style, true);
            gbnf::check(&src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        }
        let g = gbnf::check(&tool_call_gbnf(&weird, CallStyle::Json, false)).unwrap();
        let name = serde_json::to_string("fs.read \"quoted\"\\path").unwrap();
        let key = serde_json::to_string("we\"ird key\n").unwrap();
        let val = serde_json::to_string("line\nbreak").unwrap();
        assert!(g.matches(&format!(r#"{{"name":{name},"arguments":{{"string":"s","root":1,{key}:{val}}}}}"#)));
        assert!(g.matches(&format!(r#"{{"name":{name},"arguments":{{"string":"s",{key}:3}}}}"#)));
        assert!(!g.matches(&format!(r#"{{"name":{name},"arguments":{{"string":"s",{key}:"zzz"}}}}"#)));
    }

    #[test]
    fn empty_tools_and_schemaless_tools() {
        let g = gbnf::check(&tool_call_gbnf(&[], CallStyle::Hermes, true)).unwrap();
        assert!(g.matches("anything at all"));
        let loose = vec![ToolSchema::new("run", "", Value::Null), ToolSchema::new("run", "dup name", json!({"type":"string"}))];
        let g = gbnf::check(&tool_call_gbnf(&loose, CallStyle::Json, false)).unwrap();
        assert!(g.matches(r#"{"name":"run","arguments":{"anything":[1,{"x":null}]}}"#));
        assert!(!g.matches(r#"{"name":"run","arguments":"text"}"#));
    }

    #[test]
    fn json_schema_grammar_covers_keywords() {
        let schema = json!({
            "type":"object",
            "properties":{
                "kind":{"const":"part"},
                "qty":{"type":["integer","null"]},
                "size":{"anyOf":[{"type":"number"},{"type":"string","enum":["S","M"]}]},
                "meta":{"type":"object"},
                "ref":{"$ref":"#/defs/x"},
                "rows":{"type":"array","items":{"type":"array","items":{"type":"number"}}}
            },
            "required":["kind"]
        });
        let src = json_schema_gbnf(&schema);
        let g = gbnf::check(&src).unwrap_or_else(|e| panic!("{e}\n{src}"));
        assert!(g.matches(r#"{"kind":"part"}"#));
        assert!(g.matches(r#"{"kind":"part","meta":{"a":[1]},"qty":null,"ref":[true],"rows":[[1,2],[3]],"size":1.5e3}"#));
        assert!(g.matches(r#"{"kind":"part","size":"M"}"#));
        assert!(!g.matches(r#"{"kind":"tool"}"#));
        assert!(!g.matches(r#"{"kind":"part","size":"L"}"#));
        assert!(!g.matches(r#"{"kind":"part","rows":[1]}"#));
        assert!(!g.matches(r#"{"kind":"part","qty":"3"}"#));
        // only optional keys: any may come first, order preserved after that
        let opt = gbnf::check(&json_schema_gbnf(&json!({"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"},"c":{"type":"integer"}}}))).unwrap();
        for ok in ["{}", r#"{"a":1}"#, r#"{"b":1}"#, r#"{"a":1,"c":3}"#, r#"{"a":1,"b":2,"c":3}"#, r#"{"c":3}"#] {
            assert!(opt.matches(ok), "{ok}");
        }
        assert!(!opt.matches(r#"{"b":1,"a":2}"#));
        assert!(!opt.matches(r#"{"a":1,}"#));
        // top-level scalars and arrays
        assert!(gbnf::check(&json_schema_gbnf(&json!({"type":"array","items":{"type":"boolean"}}))).unwrap().matches("[true, false]"));
        assert!(gbnf::check(&json_schema_gbnf(&json!({}))).unwrap().matches(r#"{"free":"form"}"#));
    }

    #[test]
    fn generated_grammars_have_no_unused_rules() {
        let src = tool_call_gbnf(&tools()[..1], CallStyle::Json, false);
        let g = gbnf::check(&src).unwrap();
        let reachable = g.reachable();
        assert!(g.rules.iter().all(|(n, _)| reachable.contains(n)), "{src}");
        assert!(!src.contains("boolean ::="), "unused primitive should be pruned:\n{src}");
        assert!(src.starts_with("root ::="));
    }

    #[test]
    fn plan_outline() {
        let g = gbnf::check(&plan_outline_gbnf(3)).unwrap();
        assert!(g.matches("1. Read the sketch\n"));
        assert!(g.matches("1. Read the sketch\n2. Fix the pin\n3. Compile\n"));
        assert!(!g.matches("1. a\n2. b\n3. c\n4. d\n"));
        assert!(!g.matches("First, read the sketch\n"));
        assert!(!g.matches("1. a\n3. c\n"));
        assert!(!g.matches("1. \n"));
        assert!(gbnf::check(&plan_outline_gbnf(0)).unwrap().matches("1. only\n"));
        assert!(gbnf::check(&plan_outline_gbnf(500)).unwrap().matches("1. a\n2. b\n"));
    }

    #[test]
    fn parses_clean_hermes_calls() {
        let (text, calls) = parse_tool_calls(
            "I'll read it.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}\n</tool_call>",
            CallStyle::Hermes,
        );
        assert_eq!(text, "I'll read it.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].arguments, json!({"path":"a.txt"}));
        assert!(calls[0].repairs.is_empty());
    }

    #[test]
    fn repairs_broken_hermes_calls() {
        // trailing comma, single quotes, unclosed brace and tag
        let (text, calls) = parse_tool_calls(
            "<tool_call>{'name': 'set_pin', 'arguments': {'pin': 13, 'mode': 'output',}",
            CallStyle::Hermes,
        );
        assert_eq!(text, "");
        assert_eq!(calls[0].name, "set_pin");
        assert_eq!(calls[0].arguments, json!({"pin":13,"mode":"output"}));
        let r = calls[0].repairs.join("; ");
        for expected in ["single quotes", "trailing comma", "closed unclosed bracket", "missing </tool_call>"] {
            assert!(r.contains(expected), "{expected} not in {r}");
        }
        // two calls, second unterminated; python literals; unquoted keys
        let (_, calls) = parse_tool_calls(
            "<tool_call>{name: \"a\", arguments: {on: True, x: None}}</tool_call><tool_call>{\"name\":\"b\",\"arguments\":{\"s\":\"it's",
            CallStyle::Hermes,
        );
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, json!({"on":true,"x":null}));
        assert!(calls[0].repairs.contains(&"unquoted key".to_string()));
        assert!(calls[0].repairs.contains(&"Python literal".to_string()));
        assert_eq!(calls[1].arguments, json!({"s":"it's"}));
        assert!(calls[1].repairs.contains(&"closed unterminated string".to_string()));
    }

    #[test]
    fn falls_back_to_fenced_and_bare_json() {
        let reply = "Sure:\n```json\n{\"name\": \"read_file\", \"parameters\": {\"path\": \"a.txt\"}}\n```\nDone.";
        let (text, calls) = parse_tool_calls(reply, CallStyle::Hermes);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].arguments, json!({"path":"a.txt"}));
        assert_eq!(text, "Sure:\n\nDone.");
        let r = calls[0].repairs.join("; ");
        assert!(r.contains("code fence") && r.contains("without <tool_call> tags") && r.contains("`parameters`"), "{r}");

        // OpenAI wrapper with string arguments
        let (_, calls) = parse_tool_calls(
            r#"{"type":"function","function":{"name":"read_file","arguments":"{\"path\":\"b\"}"}}"#,
            CallStyle::Json,
        );
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].arguments, json!({"path":"b"}));
        assert!(calls[0].repairs.iter().any(|r| r.contains("JSON string")));

        // ordinary JSON in an answer is not a call and stays visible
        let (text, calls) = parse_tool_calls("Config: {\"baud\": 9600} works.", CallStyle::Json);
        assert!(calls.is_empty());
        assert_eq!(text, "Config: {\"baud\": 9600} works.");
        // unreadable tagged content stays visible too
        let (text, calls) = parse_tool_calls("<tool_call>read the file please</tool_call>", CallStyle::Hermes);
        assert!(calls.is_empty());
        assert!(text.contains("read the file please"));
    }

    #[test]
    fn parses_mistral_and_function_syntax() {
        let (text, calls) = parse_tool_calls(
            "ok [TOOL_CALLS][{\"name\":\"a\",\"arguments\":{\"x\":1}},{\"name\":\"b\",\"arguments\":{}}]",
            CallStyle::Mistral,
        );
        assert_eq!(text, "ok");
        assert_eq!(calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let (text, calls) = parse_tool_calls("<function=read_file>{\"path\": \"x\"}</function>", CallStyle::Json);
        assert_eq!(text, "");
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].arguments, json!({"path":"x"}));
    }

    #[test]
    fn loose_json_edge_cases() {
        assert_eq!(loose_json("[1, 2, 3,]").unwrap().0, json!([1, 2, 3]));
        assert_eq!(loose_json("{\"a\": [1, {\"b\": 2}").unwrap().0, json!({"a":[1,{"b":2}]}));
        assert_eq!(loose_json("{\"a\": \"x\"} trailing words").unwrap().0, json!({"a":"x"}));
        assert_eq!(loose_json("{\"a\": \"line1\nline2\"}").unwrap().0, json!({"a":"line1\nline2"}));
        assert_eq!(loose_json("{'say': 'he said \"hi\"'}").unwrap().0, json!({"say":"he said \"hi\""}));
        assert_eq!(loose_json("{\"a\":").unwrap().0, json!({"a":null}));
        assert!(loose_json("no json here").is_none());
        assert!(loose_json("{\"ok\": 1}").unwrap().1.is_empty());
    }

    #[test]
    fn repair_args_coerces_and_renames() {
        let schema = json!({"type":"object","properties":{
            "pin":{"type":"integer"},
            "duty":{"type":"number"},
            "enabled":{"type":"boolean"},
            "label":{"type":"string"},
            "mode":{"type":"string","enum":["input","output","pwm"]},
            "tags":{"type":"array","items":{"type":"integer"}},
            "retries":{"type":"integer","default":3}
        },"required":["pin","mode","retries"]});
        let args = json!({"Pin":"42","duty":"0.5","enabled":"yes","label":7,"mdoe":"Output","tags":"5","bogus":1});
        let (fixed, notes) = repair_args(&args, &schema);
        assert_eq!(
            fixed,
            json!({"pin":42,"duty":0.5,"enabled":true,"label":"7","mode":"output","tags":[5],"retries":3})
        );
        let all = notes.join("\n");
        for expected in ["Pin: renamed to `pin`", "mdoe: renamed to `mode`", "bogus: dropped unknown key", "wrapped a single value", "retries: filled", "(enum, case)"] {
            assert!(all.contains(expected), "{expected} not in:\n{all}");
        }
    }

    #[test]
    fn repair_args_enum_closest_and_reports_unfixable() {
        let schema = json!({"type":"object","properties":{"unit":{"enum":["millimeter","inch"]},"n":{"type":"integer"}},"required":["unit","n"]});
        let (fixed, notes) = repair_args(&json!({"unit":"milimeter"}), &schema);
        assert_eq!(fixed, json!({"unit":"millimeter"}));
        assert!(notes.iter().any(|n| n.contains("closest")));
        assert!(notes.iter().any(|n| n == "n: missing required key"));
        let (fixed, notes) = repair_args(&json!({"unit":"furlong","n":"many"}), &schema);
        assert_eq!(fixed, json!({"unit":"furlong","n":"many"}));
        assert!(notes.iter().any(|n| n.contains("not one of the allowed values")));
        assert!(notes.iter().any(|n| n.contains("expected integer")));
        // already valid: untouched and silent
        let (fixed, notes) = repair_args(&json!({"unit":"inch","n":2}), &schema);
        assert_eq!(fixed, json!({"unit":"inch","n":2}));
        assert!(notes.is_empty());
        // arguments delivered as a string; nested objects; open schemas keep extras
        let nested = json!({"type":"object","additionalProperties":true,"properties":{"o":{"type":"object","properties":{"k":{"type":"integer"}}}}});
        let (fixed, _) = repair_args(&json!("{\"o\": {\"k\": \"1\"}, \"extra\": true}"), &nested);
        assert_eq!(fixed, json!({"o":{"k":1},"extra":true}));
        assert_eq!(repair_args(&Value::Null, &nested).0, json!({}));
    }
}
