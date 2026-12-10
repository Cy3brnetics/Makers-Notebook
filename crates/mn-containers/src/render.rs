//! A tiny, strict template engine for the hard-coded templates.
//!
//! - `{{name}}` is replaced by a value (an unknown name is an error).
//! - Lines that are only `{{#if name}}`, `{{#unless name}}`, `{{else}}`,
//!   `{{/if}}` or `{{/unless}}` control which lines are kept; a value is true
//!   when it is set and not empty.
//! - Lines that are only `{{! comment}}` are template notes, never output.
//! - `{{a.b}}` (a dotted name) is not a placeholder and passes through, so
//!   melange's `${{targets.destdir}}` can be written as-is.
//!
//! Values are inserted as-is: callers validate and quote them first. Runs of
//! blank lines collapse to one and the output ends with exactly one newline,
//! so the same values always give the same bytes.

use std::collections::BTreeMap;

pub type Vars = BTreeMap<&'static str, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderError(pub String);

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn truthy(vars: &Vars, name: &str) -> Result<bool, RenderError> {
    match vars.get(name) {
        Some(v) => Ok(!v.is_empty()),
        None => Err(RenderError(format!("condition on unknown variable {name}"))),
    }
}

pub fn render(template: &str, vars: &Vars) -> Result<String, RenderError> {
    // (keep this block?, already took the else branch?)
    let mut stack: Vec<(bool, bool, &'static str)> = Vec::new();
    let mut out = String::new();
    for (n, line) in template.lines().enumerate() {
        let t = line.trim();
        let active = stack.iter().all(|(on, _, _)| *on);
        if let Some(inner) = t.strip_prefix("{{").and_then(|x| x.strip_suffix("}}")) {
            if let Some(name) = inner.strip_prefix("#if ") {
                let v = truthy(vars, name.trim())?;
                stack.push((v, false, "if"));
                continue;
            }
            if let Some(name) = inner.strip_prefix("#unless ") {
                let v = truthy(vars, name.trim())?;
                stack.push((!v, false, "unless"));
                continue;
            }
            if inner == "else" {
                let top = stack.last_mut().ok_or_else(|| RenderError(format!("line {}: else without if", n + 1)))?;
                if top.1 {
                    return Err(RenderError(format!("line {}: two elses", n + 1)));
                }
                top.0 = !top.0;
                top.1 = true;
                continue;
            }
            if inner == "/if" || inner == "/unless" {
                let top = stack.pop().ok_or_else(|| RenderError(format!("line {}: {inner} without an opening tag", n + 1)))?;
                if top.2 != &inner[1..] {
                    return Err(RenderError(format!("line {}: {inner} closes #{}", n + 1, top.2)));
                }
                continue;
            }
            if inner.starts_with('!') {
                continue;
            }
        }
        if !active {
            continue;
        }
        out.push_str(&substitute(line, vars).map_err(|e| RenderError(format!("line {}: {}", n + 1, e.0)))?);
        out.push('\n');
    }
    if !stack.is_empty() {
        return Err(RenderError(format!("unclosed #{}", stack.last().map(|s| s.2).unwrap_or("if"))));
    }
    Ok(normalize(&out))
}

fn substitute(line: &str, vars: &Vars) -> Result<String, RenderError> {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or_else(|| RenderError("unclosed {{".into()))?;
        let raw = &after[..end];
        let name = raw.trim();
        if name.contains('.') {
            // Not ours: melange's `${{targets.destdir}}` and friends pass through.
            out.push_str("{{");
            out.push_str(raw);
            out.push_str("}}");
            rest = &after[end + 2..];
            continue;
        }
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(RenderError(format!("bad placeholder {{{{{name}}}}}")));
        }
        let v = vars.get(name).ok_or_else(|| RenderError(format!("unknown variable {name}")))?;
        out.push_str(v);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Trailing spaces trimmed, blank-line runs collapsed, one final newline.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = true;
    for line in s.lines() {
        let l = line.trim_end();
        if l.is_empty() {
            if !blank {
                out.push('\n');
            }
            blank = true;
        } else {
            out.push_str(l);
            out.push('\n');
            blank = false;
        }
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&'static str, &str)]) -> Vars {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn substitutes_and_branches() {
        let t = "A {{x}}\n{{#if y}}\nY\n{{else}}\nnot Y\n{{/if}}\n{{#unless y}}\nU\n{{/unless}}\n{{! note}}\n\n\n\nend\n";
        assert_eq!(render(t, &vars(&[("x", "1"), ("y", "on")])).unwrap(), "A 1\nY\n\nend\n");
        assert_eq!(render(t, &vars(&[("x", "1"), ("y", "")])).unwrap(), "A 1\nnot Y\nU\n\nend\n");
    }

    #[test]
    fn is_strict() {
        assert!(render("{{missing}}", &vars(&[])).is_err());
        assert!(render("{{#if missing}}\n{{/if}}", &vars(&[])).is_err());
        assert!(render("{{#if a}}\n", &vars(&[("a", "1")])).is_err());
        assert!(render("{{/if}}\n", &vars(&[])).is_err());
        assert!(render("{{#if a}}\n{{/unless}}\n", &vars(&[("a", "1")])).is_err());
        assert!(render("{{ bad-name }}", &vars(&[])).is_err());
    }
}
