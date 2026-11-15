//! stdio MCP server for external clients (Claude Desktop, IDEs, ...).
//!
//! Usage: mn-mcp-server [--endpoint FILE] [--project DIR]
//!
//! Preferred mode: bridge stdio to the running Maker's Notebook app over its
//! authenticated loopback socket (endpoint file, or $MN_MCP_ENDPOINT). The
//! app owns the serial port, toolchain, privacy policy and the approval UI.
//!
//! Fallback (app not running, `--project` given): serve read-only file tools
//! directly. State-changing tools are not registered and approvals are
//! always declined, because no approval UI exists in this process.

use mn_mcp::builtin::{register_file_tools, ProjectAccess};
use mn_mcp::{net, server, DenyAll, Gateway, Session};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::Arc;

struct Static {
    root: PathBuf,
}

impl ProjectAccess for Static {
    fn project_root(&self) -> Result<PathBuf, String> {
        Ok(self.root.clone())
    }
    fn privacy_policy(&self) -> Result<mn_privacy::Policy, String> {
        let cfg = std::fs::read_to_string(self.root.join(".maker").join("config.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        mn_privacy::Policy::from_ai_config(cfg.as_ref().and_then(|c| c.get("ai"))).map_err(|e| e.to_string())
    }
}

fn main() {
    let mut endpoint = std::env::var_os("MN_MCP_ENDPOINT").map(PathBuf::from);
    let mut project: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--endpoint" => endpoint = args.next().map(PathBuf::from),
            "--project" => project = args.next().map(PathBuf::from),
            _ => {
                eprintln!("usage: mn-mcp-server [--endpoint FILE] [--project DIR]");
                std::process::exit(2);
            }
        }
    }

    if let Some(ep) = endpoint.as_deref().and_then(|p| net::read_endpoint(p).ok()) {
        match net::connect(&ep) {
            Ok(sock) => return bridge(sock),
            Err(e) => eprintln!("mn-mcp-server: app not reachable ({e})"),
        }
    }
    let Some(root) = project else {
        eprintln!("mn-mcp-server: the Maker's Notebook app is not running and no --project was given");
        std::process::exit(1);
    };
    eprintln!("mn-mcp-server: standalone read-only mode (state-changing tools need the app)");
    let gw = Gateway::new(Arc::new(DenyAll));
    gw.set_project(std::fs::canonicalize(&root).ok());
    register_file_tools(&gw, Arc::new(Static { root: std::fs::canonicalize(&root).unwrap_or(root) }));
    let stdin = std::io::stdin();
    let _ = server::serve(&gw, &Session::attended("mcp-standalone"), stdin.lock(), std::io::stdout());
}

fn bridge(sock: std::net::TcpStream) {
    let mut up = sock.try_clone().expect("clone socket");
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if writeln!(up, "{line}").is_err() {
                break;
            }
        }
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    let mut out = std::io::stdout();
    for line in BufReader::new(sock).lines().map_while(Result::ok) {
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}
