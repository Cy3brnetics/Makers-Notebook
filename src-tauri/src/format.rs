//! External formatters and minifiers for the editor's Format menu.
//!
//! Only tools in this allow-list run, with fixed arguments; the text goes in on
//! stdin and comes back on stdout. Built-in formatters live in the frontend
//! (`src/lib/format/`) so they also work in the browser version.

use super::{AppState, CmdResult};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tauri::State;

const TOOLS: &[&str] = &[
    "rustfmt", "clang-format", "shfmt", "xmllint", "prettier", "biome", "esbuild", "terser", "php", "ruff", "black", "gofmt", "taplo", "stylua", "sqlformat",
];
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_OUTPUT: usize = 16 << 20;

fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(program)).find(|p| p.is_file())
}

/// The fixed command line for a tool, or None if the tool cannot do this.
fn argv(tool: &str, action: &str, language: &str, path: &str) -> Option<Vec<String>> {
    let s = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect());
    let loader = match language {
        "javascript" => "js",
        "jsx" => "jsx",
        "typescript" => "ts",
        "tsx" => "tsx",
        "css" => "css",
        _ => "",
    };
    match (tool, action) {
        ("rustfmt", "beautify") => s(&["--edition", "2021"]),
        ("clang-format", "beautify") => Some(vec![format!("--assume-filename={path}"), "--fallback-style=LLVM".into()]),
        ("shfmt", "beautify") => Some(vec!["--filename".into(), path.into()]),
        ("shfmt", "minify") => s(&["-mn"]),
        ("xmllint", "beautify") => s(&["--format", "-"]),
        ("prettier", "beautify") => Some(vec!["--stdin-filepath".into(), path.into()]),
        ("biome", "beautify") => Some(vec!["format".into(), "--stdin-file-path".into(), path.into()]),
        ("esbuild", "minify") if !loader.is_empty() => Some(vec!["--minify".into(), format!("--loader={loader}")]),
        ("terser", "minify") if language == "javascript" => s(&["--compress", "--mangle"]),
        ("php", "minify") => s(&["-w"]),
        ("ruff", "beautify") => Some(vec!["format".into(), "--stdin-filename".into(), path.into(), "-".into()]),
        ("black", "beautify") => s(&["-q", "-"]),
        ("gofmt", "beautify") => s(&[]),
        ("taplo", "beautify") => s(&["fmt", "-"]),
        ("stylua", "beautify") => s(&["-"]),
        ("sqlformat", "beautify") => s(&["--reindent", "--keywords", "upper", "-"]),
        _ => None,
    }
}

/// Which allow-listed tools are installed.
#[tauri::command]
pub fn format_tools() -> Vec<String> {
    TOOLS.iter().filter(|t| which(t).is_some()).map(|t| t.to_string()).collect()
}

/// Run one external tool over `text`. `path` is project-relative (for config discovery and file-type hints).
#[tauri::command]
pub async fn format_external(tool: String, action: String, language: String, path: String, text: String, state: State<'_, AppState>) -> CmdResult<String> {
    if !TOOLS.contains(&tool.as_str()) {
        return Err(format!("{tool} is not an allowed formatter"));
    }
    let exe = which(&tool).ok_or_else(|| format!("{tool} is not installed"))?;
    let root = state.root().ok();
    let full = root.as_ref().map(|r| r.join(&path)).unwrap_or_else(|| PathBuf::from(&path));
    let args = argv(&tool, &action, &language, &full.to_string_lossy()).ok_or_else(|| format!("{tool} cannot {action} {language}"))?;
    let cwd = full.parent().filter(|p| p.is_dir()).map(Path::to_path_buf).or(root).unwrap_or_else(std::env::temp_dir);
    tauri::async_runtime::spawn_blocking(move || run(&exe, &args, &cwd, &text)).await.map_err(|e| e.to_string())?
}

fn run(exe: &Path, args: &[String], cwd: &Path, text: &str) -> CmdResult<String> {
    let mut child = Command::new(exe)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let input = text.to_string();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(MAX_OUTPUT as u64 + 1).read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stderr.by_ref().take(64 * 1024).read_to_string(&mut buf);
        buf
    });
    let started = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} took longer than {} s", exe.display(), TIMEOUT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if !status.success() {
        let msg = err.trim();
        return Err(if msg.is_empty() { format!("{} failed ({status})", exe.display()) } else { msg.chars().take(2000).collect() });
    }
    if out.len() > MAX_OUTPUT {
        return Err("the formatter's output is too large".into());
    }
    String::from_utf8(out).map_err(|_| "the formatter returned text that is not UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list_and_arguments() {
        assert!(argv("rustfmt", "minify", "rust", "a.rs").is_none());
        assert_eq!(argv("esbuild", "minify", "typescript", "a.ts").unwrap(), vec!["--minify", "--loader=ts"]);
        assert!(argv("esbuild", "minify", "php", "a.php").is_none());
        assert!(argv("rm", "beautify", "x", "x").is_none());
    }

    #[test]
    fn runs_a_tool_over_stdin() {
        let Some(exe) = which("cat") else { return };
        assert_eq!(run(&exe, &[], &std::env::temp_dir(), "hello\n").unwrap(), "hello\n");
        let Some(sh) = which("sh") else { return };
        let e = run(&sh, &["-c".into(), "echo boom >&2; exit 3".into()], &std::env::temp_dir(), "").unwrap_err();
        assert_eq!(e, "boom");
    }
}
