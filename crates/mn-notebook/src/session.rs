//! Running cells: one kernel/engine per (note, language), kept between runs.

use crate::caps::{self, Check};
use crate::cells::{self, Output};
use crate::embed::{self, Engine};
use crate::kernel::{self, Kernel};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

enum Runner {
    Kernel(Kernel),
    Engine(Engine),
}

#[derive(Default)]
pub struct Session {
    runners: HashMap<(String, String), Runner>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunResult {
    pub check: Check,
    pub output: Option<Output>,
    /// The note with the output written in (only when it ran).
    pub text: Option<String>,
    pub cell_id: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompiledCell {
    Javascript(String),
    Diagnostic(String),
}

pub const LANGS: &[&str] = &["python", "py", "python3", "bash", "sh", "shell", "js", "javascript", "ts", "typescript", "lua", "http", "@slider", "@knob", "@toggle", "@dropdown"];

impl Session {
    pub fn new() -> Session {
        Session::default()
    }

    /// Run cell `index` of `text` (the note at project-relative `note`).
    pub fn run_cell(&mut self, root: &Path, note: &str, text: &str, index: usize) -> Result<RunResult, String> {
        self.run_prepared_cell(root, note, text, index, None)
    }

    pub fn run_prepared_cell(&mut self, root: &Path, note: &str, text: &str, index: usize, compiled: Option<CompiledCell>) -> Result<RunResult, String> {
        let cells = cells::parse(text);
        let cell = cells.get(index).ok_or_else(|| format!("there is no runnable cell #{index}"))?;
        if !LANGS.contains(&cell.lang.as_str()) {
            return Err(format!("`{}` cells can't run (supported: python, bash, js, ts, lua, http, and @slider/@knob/@toggle/@dropdown widgets)", cell.lang));
        }
        let declared = cells::declared_caps(text);
        let check = caps::check(root, note, &declared, &cell.lang);
        if check != Check::Ok {
            return Ok(RunResult { check, output: None, text: None, cell_id: Some(cell.id.clone()) });
        }
        let mut code = if matches!(cell.lang.as_str(), "ts" | "typescript") {
            match compiled.ok_or("TypeScript cell requires compilation")? {
                // Block scope lets a cell redeclare its lexical bindings on rerun.
                CompiledCell::Javascript(js) => format!("{{\n{js}\n}}"),
                CompiledCell::Diagnostic(message) => {
                    let output = Output { ok: false, ms: 0, text: message };
                    let text = cells::set_output(text, index, &output);
                    return Ok(RunResult { check, output: Some(output), text, cell_id: Some(cell.id.clone()) });
                }
            }
        } else {
            cell.code.clone()
        };
        let mut request = None;
        let mut lua_prelude = None;
        if !cell.deps.is_empty() {
            let mut inputs = serde_json::Map::new();
            let lines: Vec<_> = text.split('\n').collect();
            for id in &cell.deps {
                let mut matching = cells.iter().filter(|c| &c.id == id);
                let source = matching.next().ok_or_else(|| format!("Unknown dependency {id}"))?;
                if matching.next().is_some() || source.index == index {
                    return Err(format!("Ambiguous or circular dependency {id}"));
                }
                let (start, end) = source.output.ok_or_else(|| format!("Run {id} first"))?;
                let header = lines[start].split_once('{').map(|(_, a)| a.trim_end().trim_end_matches('}')).unwrap_or("");
                if end <= start + 1 || !header.split_whitespace().any(|a| a == "ok=true") ||
                    !header.split_whitespace().any(|a| a == format!("of={id}")) {
                    return Err(format!("Run {id} successfully first"));
                }
                let raw = lines[start+1..end-1].join("\n");
                let payload = if source.lang == "http" { raw.split_once("\n\n").map_or("", |(_, body)| body) } else { &raw };
                inputs.insert(id.clone(), serde_json::from_str(payload).unwrap_or_else(|_| payload.into()));
            }
            let json = serde_json::to_string(&inputs).map_err(|e| e.to_string())?;
            let quoted = serde_json::to_string(&json).map_err(|e| e.to_string())?;
            code = match cell.lang.as_str() {
                "js" | "javascript" | "ts" | "typescript" => format!("var inputs = JSON.parse({quoted});\n{code}"),
                "python" | "python3" | "py" => format!("import json\ninputs = json.loads({quoted})\n{code}"),
                "http" => { request = Some(crate::http::with_inputs(&code, &inputs)?); code }
                // Shell: `$INPUTS` holds the JSON, `$INPUT_<ID>` each value (strings unquoted).
                "bash" | "sh" | "shell" => {
                    let mut pre = format!("export INPUTS={}\n", sh_quote(&json));
                    for (id, v) in &inputs {
                        let name: String = id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
                        let val = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                        pre.push_str(&format!("export INPUT_{name}={}\n", sh_quote(&val)));
                    }
                    format!("{pre}{code}")
                }
                // Lua has no JSON library in the sandbox: inputs arrive as a table literal.
                // Set as a global in its own chunk so the cell can still be a bare expression.
                "lua" => { lua_prelude = Some(format!("inputs = {}", lua_literal(&serde_json::Value::Object(inputs.clone())))); code }
                _ => return Err(format!("`{}` cells can't take data dependencies", cell.lang)),
            };
        }
        let limit = cell.timeout.map(Duration::from_secs).unwrap_or(DEFAULT_TIMEOUT);
        let t = Instant::now();
        let (ok, out) = if let Some(lang) = kernel::Lang::from_cell(&cell.lang) {
            let key = (note.to_string(), format!("{lang:?}"));
            let caps_key = declared.join(",");
            // A kernel started under other capabilities is replaced.
            let reuse = match self.runners.get_mut(&key) {
                Some(Runner::Kernel(k)) => k.alive() && k.grants_key == caps_key,
                _ => false,
            };
            if !reuse {
                self.runners.remove(&key);
                let k = Kernel::start(lang, root, &declared).map_err(|e| e.to_string())?;
                self.runners.insert(key.clone(), Runner::Kernel(k));
            }
            let Some(Runner::Kernel(k)) = self.runners.get_mut(&key) else { unreachable!() };
            match k.run(&code, limit) {
                Ok(r) => r,
                Err(e) => {
                    self.runners.remove(&key);
                    (false, e.to_string())
                }
            }
        } else if let Some(lang) = embed::Lang::from_cell(&cell.lang) {
            let key = (note.to_string(), format!("{lang:?}"));
            let r = self.runners.entry(key).or_insert_with(|| Runner::Engine(Engine::start(lang)));
            let Runner::Engine(e) = r else { unreachable!() };
            match lua_prelude.map(|p| e.run(&p, limit)) {
                Some((false, err)) => (false, err),
                _ => e.run(&code, limit),
            }
        } else if cell.lang.starts_with('@') {
            let config: serde_json::Value = serde_json::from_str(&code).map_err(|e| format!("Invalid widget configuration: {e}"))?;
            let value = config.get("value").ok_or("Widget needs a value")?;
            let valid = match cell.lang.as_str() {
                "@toggle" => value.is_boolean(),
                "@dropdown" => value.is_string() && config["options"].as_array().is_some_and(|opts| opts.contains(value)),
                _ => value.as_f64().is_some_and(|v| (config["min"].as_f64().unwrap_or(0.0)..=config["max"].as_f64().unwrap_or(100.0)).contains(&v)),
            };
            if !valid { return Err(format!("Invalid value for {}", cell.lang)); }
            (true, value.to_string())
        } else if let Some(req) = request {
            crate::http::send(req, limit)
        } else {
            crate::http::run(&cell.code, limit)
        };
        let output = Output { ok, ms: t.elapsed().as_millis() as u64, text: out };
        let new = cells::set_output(text, index, &output);
        Ok(RunResult { check, output: Some(output), text: new, cell_id: Some(cell.id.clone()) })
    }

    /// Forget a note's kernels and engines (variables are lost).
    pub fn restart(&mut self, note: &str) {
        self.runners.retain(|(n, _), _| n != note);
    }

    pub fn running(&self, note: &str) -> Vec<String> {
        let mut v: Vec<String> = self.runners.keys().filter(|(n, _)| n == note).map(|(_, l)| l.to_lowercase()).collect();
        v.sort();
        v
    }
}

/// Single-quote a value for the shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A JSON value as a Lua expression (null becomes nil).
fn lua_literal(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => lua_string(s),
        Value::Array(a) => format!("{{{}}}", a.iter().map(lua_literal).collect::<Vec<_>>().join(",")),
        Value::Object(o) => format!("{{{}}}", o.iter().map(|(k, v)| format!("[{}]={}", lua_string(k), lua_literal(v))).collect::<Vec<_>>().join(",")),
    }
}

fn lua_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_then_run_then_restart() {
        let d = tempfile::tempdir().unwrap();
        let note = "---\ncaps: [fs.read]\n---\n\n```js {run}\nvar n = (typeof n === 'undefined' ? 0 : n) + 1; n\n```\n";
        let mut s = Session::new();
        let r = s.run_cell(d.path(), "n.md", note, 0).unwrap();
        assert!(matches!(r.check, Check::NeedsApproval { .. }) && r.text.is_none());
        caps::approve(d.path(), "n.md", &["fs.read".into()]).unwrap();
        let r = s.run_cell(d.path(), "n.md", note, 0).unwrap();
        assert_eq!(r.output.as_ref().unwrap().text, "1\n");
        let r2 = s.run_cell(d.path(), "n.md", r.text.as_deref().unwrap(), 0).unwrap();
        assert_eq!(r2.output.unwrap().text, "2\n", "state persists");
        assert_eq!(r2.text.unwrap().matches("```output").count(), 1);
        s.restart("n.md");
        assert_eq!(s.run_cell(d.path(), "n.md", note, 0).unwrap().output.unwrap().text, "1\n");
    }

    #[test]
    fn typescript_uses_quickjs_and_replaces_output_on_rerun() {
        let dir = tempfile::tempdir().unwrap();
        for alias in ["ts", "typescript"] {
            let note = format!("```@slider {{run id=level}}\n{{\"value\":7}}\n```\n\n```{alias} {{run deps=level}}\nconst n: number = inputs.level; n + 1\n```\n");
            let mut session = Session::new();
            let mut text = session.run_cell(dir.path(), "bench.md", &note, 0).unwrap().text.unwrap();
            for _ in 0..2 {
                let compiled = CompiledCell::Javascript("const n = inputs.level; n + 1;".into());
                let result = session.run_prepared_cell(dir.path(), "bench.md", &text, 1, Some(compiled)).unwrap();
                let output = result.output.unwrap();
                assert!(output.ok, "{}", output.text);
                assert_eq!(output.text.trim(), "8");
                text = result.text.unwrap();
                assert!(text.contains("const n: number"));
                assert_eq!(text.matches("```output").count(), 2);
            }
            let error = CompiledCell::Diagnostic("cell.ts:1:7 Type expected".into());
            let result = session.run_prepared_cell(dir.path(), "bench.md", &text, 1, Some(error)).unwrap();
            assert!(!result.output.unwrap().ok);
            assert!(result.text.unwrap().contains("cell.ts:1:7 Type expected"));
        }
    }

    #[test]
    fn javascript_receives_typed_widget_output() {
        let dir = tempfile::tempdir().unwrap();
        let note = "```@slider {run id=level}\n{\"value\":7}\n```\n\n```js {run deps=level}\ninputs.level + 1\n```\n";
        let mut session = Session::new();
        assert!(session.run_cell(dir.path(), "bench.md", note, 1).unwrap_err().contains("Run level first"));
        let source = session.run_cell(dir.path(), "bench.md", note, 0).unwrap().text.unwrap();
        let result = session.run_cell(dir.path(), "bench.md", &source, 1).unwrap().output.unwrap();
        assert!(result.ok);
        assert_eq!(result.text.trim(), "8");
    }

    #[test]
    fn lua_receives_inputs_as_a_table() {
        let dir = tempfile::tempdir().unwrap();
        let note = "```@slider {run id=level}\n{\"value\":7}\n```\n\n```@dropdown {run id=mode}\n{\"value\":\"fast\",\"options\":[\"fast\",\"slow\"]}\n```\n\n```lua {run deps=level,mode}\ninputs.mode .. (inputs.level + 1)\n```\n";
        let mut session = Session::new();
        let text = session.run_cell(dir.path(), "l.md", note, 0).unwrap().text.unwrap();
        let text = session.run_cell(dir.path(), "l.md", &text, 1).unwrap().text.unwrap();
        let out = session.run_cell(dir.path(), "l.md", &text, 2).unwrap().output.unwrap();
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text.trim(), "fast8");
    }

    #[test]
    fn bash_receives_inputs_as_env_vars() {
        let dir = tempfile::tempdir().unwrap();
        let note = "---\ncaps: [shell]\n---\n```@slider {run id=level}\n{\"value\":7}\n```\n\n```@dropdown {run id=mode}\n{\"value\":\"it's\",\"options\":[\"it's\"]}\n```\n\n```bash {run deps=level,mode}\necho \"$INPUT_LEVEL|$INPUT_MODE|$INPUTS\"\n```\n";
        caps::approve(dir.path(), "b.md", &["shell".into()]).unwrap();
        let mut session = Session::new();
        let text = session.run_cell(dir.path(), "b.md", note, 0).unwrap().text.unwrap();
        let text = session.run_cell(dir.path(), "b.md", &text, 1).unwrap().text.unwrap();
        let out = session.run_cell(dir.path(), "b.md", &text, 2).unwrap().output.unwrap();
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text.trim(), r#"7|it's|{"level":7,"mode":"it's"}"#);
    }

    #[test]
    fn lua_table_literal_escapes_keys_and_strings() {
        let v = serde_json::json!({"a-b": "x\"]]\n", "n": [1, true, null], "o": {"k": 1.5}});
        assert_eq!(lua_literal(&v), r#"{["a-b"]="x\"]]\n",["n"]={1,true,nil},["o"]={["k"]=1.5}}"#);
    }

    #[test]
    fn unsupported_message_lists_widget_cells() {
        let d = tempfile::tempdir().unwrap();
        let err = Session::new().run_cell(d.path(), "n.md", "```ruby {run}\n1\n```\n", 0).unwrap_err();
        assert!(err.contains("@slider") && err.contains("lua"), "{err}");
    }

    #[test]
    fn http_receives_widget_payload_after_network_approval() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = listener.local_addr().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let note = format!("---\ncaps: [net]\n---\n```@slider {{run id=level}}\n{{\"value\":7}}\n```\n\n```http {{run deps=level}}\nPOST http://{url}/data\n\n{{{{inputs.level}}}}\n```\n");
        let mut session = Session::new();
        assert_ne!(session.run_cell(dir.path(), "demo.md", &note, 1).unwrap().check, Check::Ok);
        caps::approve(dir.path(), "demo.md", &["net".into()]).unwrap();
        let source = session.run_cell(dir.path(), "demo.md", &note, 0).unwrap().text.unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" { break; }
            }
            let mut body = [0];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(&body, b"7");
            socket.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
        });
        let output = session.run_cell(dir.path(), "demo.md", &source, 1).unwrap().output.unwrap();
        assert!(output.ok, "{}", output.text);
        server.join().unwrap();
    }

    #[test]
    fn rich_formats_survive_execution_and_rerun() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = Session::new();
        for (format, payload) in [("plot", "[2,4,1]"), ("image", "data:image/png;base64,YQ==")] {
            let note = format!("```js {{run format={format}}}\n'{payload}'\n```\n");
            let saved = session.run_cell(dir.path(), "rich.md", &note, 0).unwrap().text.unwrap();
            let rerun = session.run_cell(dir.path(), "rich.md", &saved, 0).unwrap().text.unwrap();
            assert_eq!(rerun.matches("```output").count(), 1);
            assert!(rerun.contains(&format!(" format={format}}}\n{payload}\n```")));
        }
    }

    #[test]
    fn unknown_language_and_missing_cell() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Session::new();
        assert!(s.run_cell(d.path(), "n.md", "```ruby {run}\n1\n```\n", 0).unwrap_err().contains("can't run"));
        assert!(s.run_cell(d.path(), "n.md", "nothing", 0).is_err());
    }
}
