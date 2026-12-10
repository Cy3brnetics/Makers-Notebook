//! Persistent kernels for host interpreters, each inside the bwrap sandbox.
//!
//! - **python**: `python3 -I -u -c <kernel>` (or the project's `.venv` when
//!   the project is mounted). Cells run in one namespace, so variables
//!   persist; the value of a final expression is shown, as in Jupyter.
//! - **bash**: one `bash --norc` process; each cell is `eval`ed (base64 in
//!   transit, stdin from /dev/null), so variables and `cd` persist.
//!
//! A per-session random token marks the end of each cell's output, so what a
//! cell prints can't fake the protocol. A cell that runs past its time limit
//! kills the kernel (the next run starts a fresh one).

use crate::sandbox::{self, Grants};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

fn registry() -> &'static std::sync::Mutex<std::collections::HashSet<u32>> {
    static R: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u32>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// SIGKILL every running kernel (bwrap is PID 1 of its namespace with
/// --die-with-parent semantics, so its children go with it).
pub fn kill_all() -> usize {
    let pids: Vec<u32> = registry().lock().unwrap().drain().collect();
    for &p in &pids {
        let _ = std::process::Command::new("kill").args(["-KILL", &p.to_string()]).status();
    }
    pids.len()
}

/// Largest output kept per cell; the rest is cut with a note.
pub const MAX_OUTPUT: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Python,
    Bash,
}

impl Lang {
    pub fn from_cell(lang: &str) -> Option<Lang> {
        match lang {
            "python" | "py" | "python3" => Some(Lang::Python),
            "bash" | "sh" | "shell" => Some(Lang::Bash),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum KernelError {
    #[error("the sandbox (bubblewrap, `bwrap`) is not installed; Python and shell cells only run inside it. Install `bubblewrap` from your package manager.")]
    NoSandbox,
    #[error("could not start the {0} kernel: {1}")]
    Start(&'static str, String),
    #[error("the kernel stopped unexpectedly{0}")]
    Died(String),
}

const PY_KERNEL: &str = r#"
import sys, os, io, json, ast, traceback
tok = os.environ.pop("MN_TOKEN")
real = sys.stdout
src = sys.stdin
sys.stdin = io.StringIO("")  # input() in a cell sees end-of-file, not our protocol
ns = {"__name__": "__main__"}
for line in src:
    req = json.loads(line)
    buf = io.StringIO()
    sys.stdout = sys.stderr = buf
    ok = True
    try:
        tree = ast.parse(req["code"], "<cell>", "exec")
        last = None
        if tree.body and isinstance(tree.body[-1], ast.Expr):
            last = ast.Expression(tree.body.pop().value)
        exec(compile(tree, "<cell>", "exec"), ns)
        if last is not None:
            v = eval(compile(last, "<cell>", "eval"), ns)
            if v is not None:
                print(repr(v))
    except SystemExit:
        pass
    except BaseException:
        ok = False
        traceback.print_exc()
    finally:
        sys.stdout, sys.stderr = real, sys.__stderr__
    real.write("\n" + tok + " " + json.dumps({"ok": ok, "out": buf.getvalue()}) + "\n")
    real.flush()
"#;

pub struct Kernel {
    lang: Lang,
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    token: String,
    pub grants_key: String,
}

fn token() -> String {
    let mut b = [0u8; 16];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        b[..16].copy_from_slice(&t.to_le_bytes());
    }
    format!("MNK-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

impl Kernel {
    pub fn start(lang: Lang, root: &Path, caps: &[String]) -> Result<Kernel, KernelError> {
        let bw = sandbox::bwrap().ok_or(KernelError::NoSandbox)?;
        let g = Grants::from_caps(caps);
        let token = token();
        let mut cmd = match lang {
            Lang::Python => {
                // The project's venv when the project is visible inside.
                let venv: Option<PathBuf> = (g.fs_read && root.join(".venv/bin/python").exists()).then(|| PathBuf::from(sandbox::WORK).join(".venv/bin/python"));
                let py = venv.map(|p| p.display().to_string()).unwrap_or_else(|| "python3".into());
                sandbox::command(&bw, root, &g, &py, &["-I", "-u", "-c", PY_KERNEL])
            }
            Lang::Bash => sandbox::command(&bw, root, &g, "bash", &["--norc", "--noprofile"]),
        };
        // bwrap clears the environment; pass the token in through --setenv.
        let mut args: Vec<std::ffi::OsString> = cmd.get_args().map(|a| a.to_owned()).collect();
        let at = args.iter().position(|a| a == "--").unwrap_or(args.len());
        args.splice(at..at, ["--setenv".into(), "MN_TOKEN".into(), token.clone().into()]);
        let program = cmd.get_program().to_owned();
        cmd = std::process::Command::new(program);
        cmd.args(args);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let name = if lang == Lang::Python { "Python" } else { "shell" };
        let mut child = cmd.spawn().map_err(|e| KernelError::Start(name, e.to_string()))?;
        registry().lock().unwrap().insert(child.id());
        let stdin = child.stdin.take().expect("piped");
        let out = child.stdout.take().expect("piped");
        let err = child.stderr.take().expect("piped");
        let (tx, lines) = mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines() {
                let Ok(l) = l else { break };
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        // Kernel-level stderr (bwrap errors, Python startup failures).
        std::thread::spawn(move || {
            for l in BufReader::new(err).lines() {
                let Ok(l) = l else { break };
                if tx2.send(format!("\u{0}ERR {l}")).is_err() {
                    break;
                }
            }
        });
        Ok(Kernel { lang, child, stdin, lines, token, grants_key: caps.join(",") })
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Run one cell. `Ok((ok, text))`; Err when the kernel died or timed out
    /// (it is killed, and the caller drops it).
    pub fn run(&mut self, code: &str, limit: Duration) -> Result<(bool, String), KernelError> {
        let msg = match self.lang {
            Lang::Python => format!("{}\n", serde_json::json!({ "code": code })),
            Lang::Bash => format!("eval \"$(printf %s '{}' | base64 -d)\" </dev/null 2>&1; printf '\\n%s %d\\n' \"$MN_TOKEN\" $?\n", b64(code.as_bytes())),
        };
        self.stdin.write_all(msg.as_bytes()).and_then(|_| self.stdin.flush()).map_err(|e| KernelError::Died(format!(": {e}")))?;
        let deadline = Instant::now() + limit;
        let mut out = String::new();
        let mut stderr = String::new();
        let mut cut = false;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    if let Some(e) = l.strip_prefix("\u{0}ERR ") {
                        if stderr.len() < 8192 {
                            stderr.push_str(e);
                            stderr.push('\n');
                        }
                        continue;
                    }
                    if let Some(rest) = l.strip_prefix(&self.token).and_then(|r| r.strip_prefix(' ')) {
                        // The marker starts on a fresh line: drop the one
                        // newline we added before it.
                        if out.ends_with('\n') {
                            out.pop();
                        }
                        return Ok(match self.lang {
                            Lang::Python => {
                                let v: serde_json::Value = serde_json::from_str(rest).map_err(|e| KernelError::Died(format!(": bad reply {e}")))?;
                                out.push_str(v["out"].as_str().unwrap_or(""));
                                (v["ok"].as_bool().unwrap_or(false), cap(out, cut))
                            }
                            Lang::Bash => {
                                let code: i32 = rest.trim().parse().unwrap_or(-1);
                                let mut t = cap(out, cut);
                                if code != 0 {
                                    t.push_str(&format!("{}exit status {code}", if t.is_empty() || t.ends_with('\n') { "" } else { "\n" }));
                                }
                                (code == 0, t)
                            }
                        });
                    }
                    if out.len() < MAX_OUTPUT {
                        out.push_str(&l);
                        out.push('\n');
                    } else {
                        cut = true;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.kill();
                    return Err(KernelError::Died(format!(": the cell ran longer than {} s and the kernel was stopped; its variables are lost", limit.as_secs())));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.kill();
                    let why = if stderr.trim().is_empty() { String::new() } else { format!(":\n{}", stderr.trim()) };
                    return Err(KernelError::Died(why));
                }
            }
        }
    }

    pub fn kill(&mut self) {
        registry().lock().unwrap().remove(&self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cap(mut s: String, cut: bool) -> String {
    if s.len() > MAX_OUTPUT {
        let mut i = MAX_OUTPUT;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
        s.push_str("\n… output cut at 1 MiB");
    } else if cut {
        s.push_str("… output cut at 1 MiB");
    }
    s
}

impl Drop for Kernel {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64("é'\n".as_bytes()), "w6knCg==");
    }

    fn sandbox_ok() -> bool {
        sandbox::bwrap().is_some() && std::env::var("MN_NO_BWRAP_TESTS").is_err()
    }

    #[test]
    fn python_state_persists_and_errors_are_reported() {
        if !sandbox_ok() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let mut k = Kernel::start(Lang::Python, d.path(), &[]).unwrap();
        assert_eq!(k.run("x = 6\nprint('hi')", Duration::from_secs(20)).unwrap(), (true, "hi\n".into()));
        assert_eq!(k.run("x * 7", Duration::from_secs(5)).unwrap(), (true, "42\n".into()));
        let (ok, t) = k.run("1/0", Duration::from_secs(5)).unwrap();
        assert!(!ok && t.contains("ZeroDivisionError"), "{t}");
        // Printing the token's prefix doesn't confuse the protocol.
        assert!(k.run("print('MNK-fake {}')", Duration::from_secs(5)).unwrap().1.contains("MNK-fake"));
    }

    #[test]
    fn python_sandbox_has_no_network_home_or_project_without_caps() {
        if !sandbox_ok() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("secret.txt"), "s3cret").unwrap();
        let mut k = Kernel::start(Lang::Python, d.path(), &[]).unwrap();
        let (_, t) = k.run("import os, socket\nprint(sorted(os.listdir('/work')))\nprint(os.path.exists(os.path.expanduser('~/.ssh')), os.environ.get('HOME'))\ntry:\n    socket.create_connection(('1.1.1.1', 53), timeout=2); print('net')\nexcept OSError as e:\n    print('no-net')", Duration::from_secs(20)).unwrap();
        assert_eq!(t, "[]\nFalse /tmp/home\nno-net\n");
        // fs.read: visible but not writable.
        let mut k = Kernel::start(Lang::Python, d.path(), &["fs.read".into()]).unwrap();
        let (_, t) = k.run("print(open('secret.txt').read())\ntry:\n    open('x','w'); print('wrote')\nexcept OSError:\n    print('ro')", Duration::from_secs(20)).unwrap();
        assert_eq!(t, "s3cret\nro\n");
    }

    #[test]
    fn fs_write_cannot_touch_approvals_or_git() {
        if !sandbox_ok() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".maker")).unwrap();
        std::fs::create_dir_all(d.path().join(".git/hooks")).unwrap();
        let mut k = Kernel::start(Lang::Bash, d.path(), &["fs.write".into(), "shell".into()]).unwrap();
        let (ok, t) = k.run("echo data > out.txt && cat out.txt\n{ echo x > .maker/notebook-approvals.json; } 2>/dev/null || echo maker-ro\n{ echo x > .git/hooks/post-commit; } 2>/dev/null || echo git-ro", Duration::from_secs(20)).unwrap();
        assert!(ok, "{t}");
        assert_eq!(t, "data\nmaker-ro\ngit-ro\n");
        assert_eq!(std::fs::read_to_string(d.path().join("out.txt")).unwrap(), "data\n");
        assert!(!d.path().join(".git/hooks/post-commit").exists());
    }

    #[test]
    fn bash_state_exit_codes_and_timeouts() {
        if !sandbox_ok() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let mut k = Kernel::start(Lang::Bash, d.path(), &["shell".into()]).unwrap();
        assert_eq!(k.run("A=5; cd /tmp", Duration::from_secs(10)).unwrap(), (true, String::new()));
        assert_eq!(k.run("echo $A $PWD", Duration::from_secs(5)).unwrap(), (true, "5 /tmp\n".into()));
        assert_eq!(k.run("echo 'quote \" and $(x'; false", Duration::from_secs(5)).unwrap(), (false, "quote \" and $(x\nexit status 1".into()));
        let e = k.run("sleep 30", Duration::from_secs(1)).unwrap_err();
        assert!(e.to_string().contains("longer than 1 s"), "{e}");
        assert!(!k.alive());
    }
}
