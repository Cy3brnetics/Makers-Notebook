//! Canonical JSON: the exact bytes that are hashed and signed.
//!
//! Object keys are sorted by byte order, there is no whitespace, strings use
//! serde_json's escaping (which matches Python's
//! `json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`),
//! and records only ever hold integers (no floats), so other tools can rebuild
//! the signed bytes from a ledger line.
//!
//! Keys are sorted here explicitly rather than relying on `serde_json::Map`
//! ordering, which changes when any crate in the build enables
//! `serde_json/preserve_order`.

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Canonical text of `v`.
pub fn canonical(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                write(&m[k.as_str()], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&serde_json::to_string(other).unwrap_or_default()),
    }
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// SHA-256 of the canonical text of `v` (used for tool arguments and plan ops).
pub fn hash_value(v: &Value) -> String {
    sha256_hex(canonical(v).as_bytes())
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sorted_compact_and_escaped() {
        let v = json!({"b": [1, {"z": null, "a": true}], "a": "x\"y\n\u{1}é/", "A": -3});
        assert_eq!(canonical(&v), r#"{"A":-3,"a":"x\"y\n\u0001é/","b":[1,{"a":true,"z":null}]}"#);
        assert_eq!(hash_value(&json!({"x": 1, "y": 2})), hash_value(&json!({"y": 2, "x": 1})));
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// The same bytes come out of Python's json module (skipped without python3).
    #[test]
    fn matches_python_json_dumps() {
        use std::process::Command;
        let v = json!({"path": "src/ä b.cpp", "n": 1795050301123u64, "s": "tab\there \\ \u{7f} \u{2028}", "e": [], "o": {}});
        let script = "import json,sys\nv=json.loads(sys.stdin.read())\nsys.stdout.write(json.dumps(v,sort_keys=True,separators=(',',':'),ensure_ascii=False))";
        let Ok(mut child) = Command::new("python3")
            .args(["-I", "-c", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            return;
        };
        use std::io::Write;
        child.stdin.take().unwrap().write_all(v.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8(out.stdout).unwrap(), canonical(&v));
    }
}
