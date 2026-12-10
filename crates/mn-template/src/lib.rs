//! Templating & Report Engine (roadmap §3.5, Phase 3).
//!
//! A sandboxed MiniJinja environment with:
//! - interactive inputs: `{{ input.board | prompt("Board name", default="Uno") }}`;
//!   a dry run collects the form fields, a second render fills them in;
//! - file transclusion: `{{ file.read("src/main.ino") }}` and
//!   `{% for f in files.match("docs/*.md") %}`, limited to the project root
//!   and to the context-boundary globs (deny wins);
//! - `{{ ai.prompt("...") }}` routed through the [`AiProvider`] trait. Until
//!   Phase 8 the default provider returns a "no AI provider configured"
//!   notice so templates still render;
//! - a token estimate for every AI call (4 characters per token, a rough
//!   heuristic until providers report real counts).
//!
//! Templates cannot touch the filesystem except through `file`/`files`,
//! cannot import other files, and run with a fuel limit so a runaway loop
//! stops instead of hanging the UI.

use minijinja::value::{Kwargs, Object, Value};
use minijinja::{Environment, Error, ErrorKind, State, UndefinedBehavior};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub mod builtin;

/// Hard limits for one render.
const FUEL: u64 = 2_000_000;
const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_MATCHES: usize = 500;

// ---------------------------------------------------------------- AI hook

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AiRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AiResponse {
    pub text: String,
    pub provider: String,
}

/// Implemented by the Phase 8 AI layer. Calls are synchronous from the
/// template's point of view; providers that stream must buffer.
pub trait AiProvider: Send + Sync {
    fn name(&self) -> &str;
    fn complete(&self, req: &AiRequest) -> Result<AiResponse, String>;
}

/// Default provider before Phase 8.
pub struct NoProvider;

pub const NO_PROVIDER_TEXT: &str = "[no AI provider configured]";

impl AiProvider for NoProvider {
    fn name(&self) -> &str {
        "none"
    }
    fn complete(&self, _req: &AiRequest) -> Result<AiResponse, String> {
        Ok(AiResponse { text: NO_PROVIDER_TEXT.into(), provider: "none".into() })
    }
}

pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as u32).div_ceil(4)
}

// ---------------------------------------------------------------- options

/// What a template may read. Globs are relative to the project root.
/// Shared with the privacy firewall (`mn-privacy`), which adds the
/// non-overridable hard denies (`.env*`, keys, credentials, `.git`, vault).
pub use mn_privacy::Boundary;

// ---------------------------------------------------------------- result

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Field {
    pub name: String,
    pub label: String,
    pub default: Option<serde_json::Value>,
    pub choices: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AiCall {
    pub prompt: String,
    pub model: Option<String>,
    pub estimated_input_tokens: u32,
    pub provider: String,
    /// True when the call was not sent (dry run).
    pub skipped: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Rendered {
    pub output: String,
    /// Fields declared with `| prompt(...)`, in first-use order.
    pub fields: Vec<Field>,
    pub files_read: Vec<String>,
    pub ai_calls: Vec<AiCall>,
    pub estimated_tokens: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct TemplateError {
    pub message: String,
    pub line: Option<usize>,
}

impl From<Error> for TemplateError {
    fn from(e: Error) -> Self {
        let mut message = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(s) = src {
            message.push_str(&format!(": {s}"));
            src = s.source();
        }
        TemplateError { message, line: e.line() }
    }
}

// ---------------------------------------------------------------- render

pub struct Options {
    pub root: PathBuf,
    pub boundary: Boundary,
    pub inputs: serde_json::Map<String, serde_json::Value>,
    /// Extra context, e.g. `project` (name, config).
    pub context: serde_json::Map<String, serde_json::Value>,
    pub provider: Arc<dyn AiProvider>,
    /// When true, AI calls are recorded and estimated but not sent.
    pub dry_run: bool,
}

impl Options {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Options {
            root: root.into(),
            boundary: Boundary::default(),
            inputs: Default::default(),
            context: Default::default(),
            provider: Arc::new(NoProvider),
            dry_run: false,
        }
    }
}

#[derive(Default)]
struct Log {
    fields: Vec<Field>,
    files: Vec<String>,
    ai: Vec<AiCall>,
}

struct Shared {
    root: PathBuf,
    policy: mn_privacy::Policy,
    provider: Arc<dyn AiProvider>,
    dry_run: bool,
    log: Mutex<Log>,
}

impl Shared {
    fn check_path(&self, rel: &str) -> Result<PathBuf, Error> {
        self.policy.resolve(&self.root, rel)
            .map(|(_, path)| path)
            .map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))
    }

    fn read(&self, rel: &str) -> Result<String, Error> {
        let full = self.check_path(rel)?;
        let len = std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
        if len > MAX_FILE_BYTES {
            return Err(Error::new(ErrorKind::InvalidOperation, format!("{rel} is over the 1 MiB transclusion limit")));
        }
        let text = std::fs::read_to_string(&full)
            .map_err(|e| Error::new(ErrorKind::InvalidOperation, format!("{rel}: {e}")))?;
        let mut log = self.log.lock().unwrap();
        if !log.files.iter().any(|f| f == rel) {
            log.files.push(rel.to_string());
        }
        Ok(text)
    }

    fn glob(&self, pattern: &str) -> Result<Vec<String>, Error> {
        let g = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))?
            .compile_matcher();
        let mut out = Vec::new();
        for e in walkdir::WalkDir::new(&self.root)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| e.file_name() != ".git" && e.file_name() != "node_modules" && e.file_name() != "target")
            .flatten()
        {
            if !e.file_type().is_file() {
                continue;
            }
            let Ok(rel) = e.path().strip_prefix(&self.root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if g.is_match(&rel) && self.policy.permits(&rel) {
                out.push(rel);
                if out.len() >= MAX_MATCHES {
                    break;
                }
            }
        }
        Ok(out)
    }
}

#[derive(Debug)]
struct FileApi(Arc<Shared>);
#[derive(Debug)]
struct FilesApi(Arc<Shared>);
#[derive(Debug)]
struct AiApi(Arc<Shared>);
#[derive(Debug)]
struct InputApi {
    values: serde_json::Map<String, serde_json::Value>,
}
/// Placeholder for an input with no value yet. Renders as empty; the
/// `prompt` filter turns it into a form field.
#[derive(Debug)]
struct MissingInput(String);

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Shared")
    }
}

impl Object for FileApi {
    fn call_method(self: &Arc<Self>, _: &State, method: &str, args: &[Value]) -> Result<Value, Error> {
        match method {
            "read" => {
                let (path,): (String,) = minijinja::value::from_args(args)?;
                Ok(Value::from(self.0.read(&path)?))
            }
            "exists" => {
                let (path,): (String,) = minijinja::value::from_args(args)?;
                Ok(Value::from(self.0.check_path(&path).is_ok_and(|p| p.is_file())))
            }
            _ => Err(Error::from(ErrorKind::UnknownMethod)),
        }
    }
}

impl Object for FilesApi {
    fn call_method(self: &Arc<Self>, _: &State, method: &str, args: &[Value]) -> Result<Value, Error> {
        match method {
            "match" => {
                let (pattern,): (String,) = minijinja::value::from_args(args)?;
                let items: Vec<Value> = self
                    .0
                    .glob(&pattern)?
                    .into_iter()
                    .map(|rel| {
                        let name = Path::new(&rel).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        Value::from_object(FileRef { shared: self.0.clone(), path: rel, name })
                    })
                    .collect();
                Ok(Value::from(items))
            }
            _ => Err(Error::from(ErrorKind::UnknownMethod)),
        }
    }
}

/// An entry from `files.match`: `f.path`, `f.name`, `f.content` (lazy).
#[derive(Debug)]
struct FileRef {
    shared: Arc<Shared>,
    path: String,
    name: String,
}

impl Object for FileRef {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        match key.as_str()? {
            "path" => Some(Value::from(self.path.clone())),
            "name" => Some(Value::from(self.name.clone())),
            "stem" => Some(Value::from(
                Path::new(&self.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            )),
            "content" => Some(match self.shared.read(&self.path) {
                Ok(t) => Value::from(t),
                Err(e) => Value::from(format!("[cannot read {}: {e}]", self.path)),
            }),
            _ => None,
        }
    }
    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.path)
    }
}

impl Object for AiApi {
    fn call_method(self: &Arc<Self>, _: &State, method: &str, args: &[Value]) -> Result<Value, Error> {
        if method != "prompt" {
            return Err(Error::from(ErrorKind::UnknownMethod));
        }
        let (prompt, kw): (String, Kwargs) = minijinja::value::from_args(args)?;
        let model: Option<String> = kw.get("model")?;
        let max_tokens: Option<u32> = kw.get("max_tokens")?;
        kw.assert_all_used()?;
        let s = &self.0;
        let mut call = AiCall {
            estimated_input_tokens: estimate_tokens(&prompt),
            prompt: prompt.clone(),
            model: model.clone(),
            provider: s.provider.name().to_string(),
            skipped: s.dry_run,
        };
        let text = if s.dry_run {
            format!("[AI: {} tokens, not sent in dry run]", call.estimated_input_tokens)
        } else {
            match s.provider.complete(&AiRequest { prompt, model, max_tokens }) {
                Ok(r) => {
                    call.provider = r.provider;
                    r.text
                }
                Err(e) => format!("[AI error: {e}]"),
            }
        };
        s.log.lock().unwrap().ai.push(call);
        Ok(Value::from(text))
    }
}

impl Object for InputApi {
    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let k = key.as_str()?;
        Some(match self.values.get(k) {
            Some(v) => Value::from_serialize(v),
            None => Value::from_object(MissingInput(k.to_string())),
        })
    }
}

impl Object for MissingInput {
    fn render(self: &Arc<Self>, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
    fn is_true(self: &Arc<Self>) -> bool {
        false
    }
}

fn to_json(v: &Value) -> Option<serde_json::Value> {
    if v.is_undefined() || v.is_none() {
        return None;
    }
    serde_json::to_value(v).ok()
}

fn input_field(shared: &Shared, value: Value, label: Option<String>, default: Option<Value>, choices: Option<Value>) -> Result<Value, Error> {
    let Some(missing) = value.downcast_object_ref::<MissingInput>() else {
        return Ok(value);
    };
    let name = missing.0.clone();
    let mut log = shared.log.lock().unwrap();
    if !log.fields.iter().any(|f| f.name == name) {
        log.fields.push(Field {
            label: label.unwrap_or_else(|| name.clone()),
            name,
            default: default.as_ref().and_then(to_json),
            choices: choices.as_ref().and_then(to_json).and_then(|v| v.as_array().cloned()),
        });
    }
    Ok(default.unwrap_or_else(|| Value::from("")))
}

fn environment(shared: Arc<Shared>) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_fuel(Some(FUEL));
    env.set_undefined_behavior(UndefinedBehavior::Lenient);
    env.set_keep_trailing_newline(true);
    // No loader: `include`/`import` of other files is not possible.
    let sh = shared.clone();
    env.add_filter("prompt", move |value: Value, label: Option<String>, kw: Kwargs| -> Result<Value, Error> {
        let default: Option<Value> = kw.get("default")?;
        let choices: Option<Value> = kw.get("choices")?;
        let kind: Option<String> = kw.get("type")?;
        kw.assert_all_used()?;
        let default = default.or_else(|| match kind.as_deref() {
            Some("number") => Some(Value::from(0)),
            Some("boolean") => Some(Value::from(false)),
            _ => None,
        });
        input_field(&sh, value, label, default, choices)
    });
    let sh = shared.clone();
    env.add_filter("toggle", move |value: Value, label: Option<String>, kw: Kwargs| {
        let default = kw.get::<Option<bool>>("default")?.unwrap_or(false);
        kw.assert_all_used()?;
        input_field(&sh, value, label, Some(Value::from(default)), None)
    });
    let sh = shared.clone();
    env.add_filter("select", move |state: &State, value: Value, args: minijinja::value::Rest<Value>| {
        if args.first().is_some_and(|choices| choices.kind() == minijinja::value::ValueKind::Seq) {
            let (choices, kw): (Vec<Value>, Kwargs) = minijinja::value::from_args(&args)?;
            let default: Option<Value> = kw.get("default")?;
            kw.assert_all_used()?;
            let default = default.or_else(|| choices.first().cloned());
            return input_field(&sh, value, None, default, Some(Value::from(choices)));
        }
        let (test, rest) = minijinja::value::from_args(&args)?;
        minijinja::filters::select(state, value, test, rest).map(Value::from)
    });
    env.add_filter("csv_rows", |text: String| -> Result<Value, Error> {
        let mut rd = csv::ReaderBuilder::new().flexible(true).trim(csv::Trim::All).from_reader(text.as_bytes());
        let headers = rd.headers().map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))?.clone();
        let mut rows = Vec::new();
        for rec in rd.records() {
            let rec = rec.map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))?;
            let row: BTreeMap<String, String> =
                headers.iter().zip(rec.iter()).map(|(h, v)| (h.to_string(), v.to_string())).collect();
            rows.push(Value::from_serialize(&row));
        }
        Ok(Value::from(rows))
    });
    // Split text into trimmed, non-empty lines.
    env.add_filter("lines", |text: Value| -> Vec<String> {
        text.as_str().unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
    });
    // Lenient number parse: "2.50" -> 2.5, "" or junk -> 0.
    env.add_filter("num", |v: Value| -> f64 {
        if let Some(s) = v.as_str() {
            s.trim().parse().unwrap_or(0.0)
        } else {
            f64::try_from(v).unwrap_or(0.0)
        }
    });
    env.add_filter("tokens", |s: String| estimate_tokens(&s));
    env.add_filter("code", |s: String, lang: Option<String>| {
        format!("```{}\n{}{}```", lang.unwrap_or_default(), s, if s.ends_with('\n') { "" } else { "\n" })
    });
    env.add_function("today", || {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let (y, m, d) = civil_from_days((secs / 86_400) as i64);
        format!("{y:04}-{m:02}-{d:02}")
    });
    env.add_global("file", Value::from_object(FileApi(shared.clone())));
    env.add_global("files", Value::from_object(FilesApi(shared.clone())));
    env.add_global("ai", Value::from_object(AiApi(shared)));
    env
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Render a template source string.
pub fn render(source: &str, opts: Options) -> Result<Rendered, TemplateError> {
    let policy = mn_privacy::Policy::from_boundary(&opts.boundary)
        .map_err(|e| TemplateError { message: e.to_string(), line: None })?;
    render_with_policy(source, opts, policy)
}

/// Render with the active project policy, including its configured allow and deny rules.
pub fn render_with_policy(source: &str, opts: Options, policy: mn_privacy::Policy) -> Result<Rendered, TemplateError> {
    let shared = Arc::new(Shared {
        root: opts.root,
        policy,
        provider: opts.provider,
        dry_run: opts.dry_run,
        log: Mutex::new(Log::default()),
    });
    let env = environment(shared.clone());
    let tmpl = env.template_from_str(source)?;
    let mut ctx: BTreeMap<String, Value> =
        opts.context.into_iter().map(|(k, v)| (k, Value::from_serialize(&v))).collect();
    ctx.insert("input".into(), Value::from_object(InputApi { values: opts.inputs }));
    let output = tmpl.render(Value::from(ctx))?;
    let log = std::mem::take(&mut *shared.log.lock().unwrap());
    let estimated_tokens = log.ai.iter().map(|c| c.estimated_input_tokens).sum();
    Ok(Rendered { output, fields: log.fields, files_read: log.files, ai_calls: log.ai, estimated_tokens })
}

/// Collect form fields without sending AI calls.
pub fn fields(source: &str, root: impl Into<PathBuf>) -> Result<Vec<Field>, TemplateError> {
    let mut o = Options::new(root);
    o.dry_run = true;
    Ok(render(source, o)?.fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("docs/sub")).unwrap();
        std::fs::write(d.path().join("docs/a.md"), "Alpha\n").unwrap();
        std::fs::write(d.path().join("docs/b.md"), "Beta\n").unwrap();
        std::fs::write(d.path().join("docs/sub/c.md"), "Gamma\n").unwrap();
        std::fs::write(d.path().join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(d.path().join("key.pem"), "-----BEGIN").unwrap();
        d
    }

    #[test]
    fn plain_render() {
        let d = project();
        let mut o = Options::new(d.path());
        o.context.insert("project".into(), serde_json::json!({"name": "Rover"}));
        assert_eq!(render("# {{ project.name }}\n", o).unwrap().output, "# Rover\n");
    }

    #[test]
    fn prompt_fields_then_values() {
        let d = project();
        let src = r#"{{ input.board | prompt("Board name", default="Uno") }}/{{ input.baud | prompt("Baud", default=9600, choices=[9600, 115200]) }}/{{ input.board }}"#;
        let f = fields(src, d.path()).unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].name, "board");
        assert_eq!(f[0].label, "Board name");
        assert_eq!(f[1].default, Some(serde_json::json!(9600)));
        assert_eq!(f[1].choices.as_ref().unwrap().len(), 2);
        assert_eq!(render(src, Options::new(d.path())).unwrap().output, "Uno/9600/");
        let mut o = Options::new(d.path());
        o.inputs.insert("board".into(), "Mega".into());
        o.inputs.insert("baud".into(), 115200.into());
        let r = render(src, o).unwrap();
        assert_eq!(r.output, "Mega/115200/Mega");
        assert!(r.fields.is_empty());
    }

    #[test]
    fn typed_fields_and_standard_sequence_select() {
        let d = project();
        let source = r#"{{ input.mcu | select(["ESP", "Pico"]) }}/{{ input.on | toggle("Battery", default=true) }}/{{ input.v | prompt("Voltage", type="number", default=3.3) }}/{{ [0,1,2] | select | list | length }}"#;
        let result = render(source, Options::new(d.path())).unwrap();
        assert_eq!(result.output, "ESP/True/3.3/2");
        assert_eq!(result.fields[0].choices, Some(vec!["ESP".into(), "Pico".into()]));
        assert_eq!(result.fields[1].default, Some(true.into()));
    }

    #[test]
    fn transclusion_within_boundary() {
        let d = project();
        let r = render(r#"{{ file.read("docs/a.md") }}{% for f in files.match("docs/*.md") %}[{{ f.name }}:{{ f.content | trim }}]{% endfor %}"#, Options::new(d.path())).unwrap();
        assert_eq!(r.output, "Alpha\n[a.md:Alpha][b.md:Beta]");
        assert_eq!(r.files_read, vec!["docs/a.md", "docs/b.md"]);
        let all = render(r#"{{ files.match("**/*.md") | length }}"#, Options::new(d.path())).unwrap();
        assert_eq!(all.output, "3");
    }

    #[test]
    fn boundary_denies_secrets_and_escapes() {
        let d = project();
        for src in [r#"{{ file.read(".env") }}"#, r#"{{ file.read("key.pem") }}"#, r#"{{ file.read("../etc/passwd") }}"#, r#"{{ file.read("/etc/passwd") }}"#] {
            let e = render(src, Options::new(d.path())).unwrap_err();
            assert!(e.message.contains("outside"), "{src}: {}", e.message);
        }
        assert_eq!(render(r#"{{ files.match("*") | length }}"#, Options::new(d.path())).unwrap().output, "0");
        let mut o = Options::new(d.path());
        o.boundary.allow = vec!["docs/sub/**".into()];
        assert!(render(r#"{{ file.read("docs/a.md") }}"#, o).is_err());
        assert_eq!(render(r#"{{ file.exists("docs/a.md") }}|{{ file.exists("nope") }}"#, Options::new(d.path())).unwrap().output, "True|False");
    }

    #[cfg(unix)]
    #[test]
    fn project_policy_applies_to_resolved_paths() {
        let d = project();
        std::os::unix::fs::symlink("docs/a.md", d.path().join("alias.md")).unwrap();
        let ai = serde_json::json!({"context_boundary":{"blacklist":["docs/a.md"]}});
        let policy = mn_privacy::Policy::from_ai_config(Some(&ai)).unwrap();
        let result = render_with_policy(r#"{{ file.exists("alias.md") }}"#, Options::new(d.path()), policy).unwrap();
        assert_eq!(result.output, "False");
    }

    #[test]
    fn ai_stub_and_dry_run() {
        let d = project();
        let src = r#"{{ ai.prompt("Summarise the firmware", model="small") }}"#;
        let r = render(src, Options::new(d.path())).unwrap();
        assert_eq!(r.output, NO_PROVIDER_TEXT);
        assert_eq!(r.ai_calls[0].model.as_deref(), Some("small"));
        assert_eq!(r.estimated_tokens, 6);
        let mut o = Options::new(d.path());
        o.dry_run = true;
        let r = render(src, o).unwrap();
        assert!(r.ai_calls[0].skipped);
        assert!(r.output.contains("not sent"));
    }

    #[test]
    fn custom_provider() {
        struct Echo;
        impl AiProvider for Echo {
            fn name(&self) -> &str {
                "echo"
            }
            fn complete(&self, r: &AiRequest) -> Result<AiResponse, String> {
                Ok(AiResponse { text: r.prompt.to_uppercase(), provider: "echo".into() })
            }
        }
        let d = project();
        let mut o = Options::new(d.path());
        o.provider = Arc::new(Echo);
        assert_eq!(render(r#"{{ ai.prompt("hi") }}"#, o).unwrap().output, "HI");
    }

    #[test]
    fn sandbox_limits() {
        let d = project();
        let e = render("{% for i in range(100000) %}{% for j in range(100000) %}{% endfor %}{% endfor %}", Options::new(d.path())).unwrap_err();
        assert!(e.message.to_lowercase().contains("fuel"), "{}", e.message);
        assert!(render(r#"{% include "docs/a.md" %}"#, Options::new(d.path())).is_err());
        let e = render("{{ x(", Options::new(d.path())).unwrap_err();
        assert_eq!(e.line, Some(1));
    }

    #[test]
    fn csv_filter() {
        let d = project();
        let r = render(r#"{% for r in "ref, qty\nR1, 2\nC1, 3" | csv_rows %}{{ r.ref }}={{ r.qty }};{% endfor %}"#, Options::new(d.path())).unwrap();
        assert_eq!(r.output, "R1=2;C1=3;");
    }

    #[test]
    fn helper_filters() {
        let d = project();
        assert_eq!(render(r#"{{ "int x;" | code("cpp") }}"#, Options::new(d.path())).unwrap().output, "```cpp\nint x;\n```");
        assert_eq!(render(r#"{{ today() | length }}"#, Options::new(d.path())).unwrap().output, "10");
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
    }
}
