//! A small, strict JSON Schema validator for tool inputs.
//!
//! Supported keywords: `type`, `enum`, `const`, `required`, `properties`,
//! `additionalProperties` (bool or schema), `items`, `minItems`, `maxItems`,
//! `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `minLength`,
//! `maxLength`, `pattern`, `anyOf`, `oneOf`. Other keywords are ignored.
//! A hand-written subset avoids pulling a large dependency tree into the
//! safety boundary; every built-in tool schema only uses these keywords.

use regex::Regex;
use serde_json::Value;

/// Validate `value` against `schema`. Returns every violation found.
pub fn validate(schema: &Value, value: &Value) -> Result<(), Vec<String>> {
    let mut errs = Vec::new();
    check(schema, value, "$", &mut errs);
    if errs.is_empty() {
        Ok(())
    } else {
        Err(errs)
    }
}

fn type_ok(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0 && f.is_finite()),
        _ => false,
    }
}

fn check(schema: &Value, v: &Value, path: &str, errs: &mut Vec<String>) {
    let Some(s) = schema.as_object() else {
        return; // `true` / absent schema accepts anything
    };
    if let Some(t) = s.get("type") {
        let ok = match t {
            Value::String(t) => type_ok(t, v),
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(|t| type_ok(t, v)),
            _ => true,
        };
        if !ok {
            errs.push(format!("{path}: expected {}, got {}", t, kind(v)));
            return;
        }
    }
    if let Some(Value::Array(options)) = s.get("enum") {
        if !options.contains(v) {
            errs.push(format!("{path}: must be one of {}", Value::Array(options.clone())));
        }
    }
    if let Some(c) = s.get("const") {
        if c != v {
            errs.push(format!("{path}: must equal {c}"));
        }
    }
    if let Some(n) = v.as_f64() {
        if let Some(m) = s.get("minimum").and_then(Value::as_f64) {
            if n < m {
                errs.push(format!("{path}: {n} is below the minimum {m}"));
            }
        }
        if let Some(m) = s.get("maximum").and_then(Value::as_f64) {
            if n > m {
                errs.push(format!("{path}: {n} is above the maximum {m}"));
            }
        }
        if let Some(m) = s.get("exclusiveMinimum").and_then(Value::as_f64) {
            if n <= m {
                errs.push(format!("{path}: {n} must be greater than {m}"));
            }
        }
        if let Some(m) = s.get("exclusiveMaximum").and_then(Value::as_f64) {
            if n >= m {
                errs.push(format!("{path}: {n} must be less than {m}"));
            }
        }
    }
    if let Some(st) = v.as_str() {
        let len = st.chars().count() as u64;
        if let Some(m) = s.get("minLength").and_then(Value::as_u64) {
            if len < m {
                errs.push(format!("{path}: shorter than {m} characters"));
            }
        }
        if let Some(m) = s.get("maxLength").and_then(Value::as_u64) {
            if len > m {
                errs.push(format!("{path}: longer than {m} characters"));
            }
        }
        if let Some(p) = s.get("pattern").and_then(Value::as_str) {
            match Regex::new(p) {
                Ok(re) if !re.is_match(st) => errs.push(format!("{path}: does not match pattern {p}")),
                Err(_) => errs.push(format!("{path}: schema has an invalid pattern {p}")),
                _ => {}
            }
        }
    }
    if let Some(arr) = v.as_array() {
        if let Some(m) = s.get("minItems").and_then(Value::as_u64) {
            if (arr.len() as u64) < m {
                errs.push(format!("{path}: needs at least {m} items"));
            }
        }
        if let Some(m) = s.get("maxItems").and_then(Value::as_u64) {
            if arr.len() as u64 > m {
                errs.push(format!("{path}: allows at most {m} items"));
            }
        }
        if let Some(item) = s.get("items") {
            for (i, x) in arr.iter().enumerate() {
                check(item, x, &format!("{path}[{i}]"), errs);
            }
        }
    }
    if let Some(obj) = v.as_object() {
        if let Some(Value::Array(req)) = s.get("required") {
            for r in req.iter().filter_map(Value::as_str) {
                if !obj.contains_key(r) {
                    errs.push(format!("{path}: missing required property \"{r}\""));
                }
            }
        }
        let props = s.get("properties").and_then(Value::as_object);
        for (k, x) in obj {
            let sub = format!("{path}.{k}");
            match props.and_then(|p| p.get(k)) {
                Some(ps) => check(ps, x, &sub, errs),
                None => match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => errs.push(format!("{path}: unknown property \"{k}\"")),
                    Some(ap @ Value::Object(_)) => check(ap, x, &sub, errs),
                    _ => {}
                },
            }
        }
    }
    if let Some(Value::Array(alts)) = s.get("anyOf") {
        if !alts.iter().any(|a| validate(a, v).is_ok()) {
            errs.push(format!("{path}: matches none of the allowed shapes"));
        }
    }
    if let Some(Value::Array(alts)) = s.get("oneOf") {
        if alts.iter().filter(|a| validate(a, v).is_ok()).count() != 1 {
            errs.push(format!("{path}: must match exactly one of the allowed shapes"));
        }
    }
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_bad_shapes() {
        let s = json!({"type":"object","required":["a"],"additionalProperties":false,
            "properties":{"a":{"type":"integer","minimum":1,"maximum":10},"b":{"type":"string","enum":["x","y"]}}});
        assert!(validate(&s, &json!({"a":5,"b":"x"})).is_ok());
        assert!(validate(&s, &json!({})).is_err());
        assert!(validate(&s, &json!({"a":11})).is_err());
        assert!(validate(&s, &json!({"a":1.5})).is_err());
        assert!(validate(&s, &json!({"a":"5"})).is_err());
        assert!(validate(&s, &json!({"a":1,"b":"z"})).is_err());
        assert!(validate(&s, &json!({"a":1,"zzz":1})).is_err());
        assert!(validate(&s, &json!([])).is_err());
    }
}
