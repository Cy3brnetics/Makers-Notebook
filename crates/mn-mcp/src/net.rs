//! Local transport between the running app and `mn-mcp-server` bridge
//! processes: loopback TCP, one token-authenticated MCP stream per
//! connection. The token lives in a user-only endpoint file.

use crate::tool::Session;
use crate::Gateway;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}

pub fn new_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

pub fn write_endpoint(path: &Path, ep: &Endpoint) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, serde_json::to_vec(ep).map_err(std::io::Error::other)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn read_endpoint(path: &Path) -> Result<Endpoint, String> {
    let t = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&t).map_err(|e| e.to_string())
}

/// Listen on 127.0.0.1 (ephemeral port). Each authenticated connection is an
/// attended MCP session; state-changing calls still go through the approver.
pub fn listen(gw: Arc<Gateway>, token: String) -> std::io::Result<Endpoint> {
    let l = TcpListener::bind(("127.0.0.1", 0))?;
    let port = l.local_addr()?.port();
    let tok = token.clone();
    std::thread::spawn(move || {
        for conn in l.incoming().flatten() {
            let (gw, tok) = (gw.clone(), tok.clone());
            std::thread::spawn(move || {
                let _ = handle(&gw, &tok, conn);
            });
        }
    });
    Ok(Endpoint { port, token })
}

fn handle(gw: &Gateway, token: &str, conn: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let given = serde_json::from_str::<serde_json::Value>(&first).ok().and_then(|v| v.get("auth").and_then(|a| a.as_str().map(str::to_string)));
    let mut w = conn;
    // Constant-time compare.
    let good = given.is_some_and(|g| g.len() == token.len() && g.bytes().zip(token.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0);
    if !good {
        writeln!(w, "{{\"ok\":false}}")?;
        return Ok(());
    }
    writeln!(w, "{{\"ok\":true}}")?;
    crate::server::serve(gw, &Session::attended("mcp-external"), reader, w)
}

/// Client side of the bridge: connect and authenticate.
pub fn connect(ep: &Endpoint) -> Result<TcpStream, String> {
    let mut s = TcpStream::connect(("127.0.0.1", ep.port)).map_err(|e| e.to_string())?;
    writeln!(s, "{}", serde_json::json!({"auth": ep.token})).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s.try_clone().map_err(|e| e.to_string())?).read_line(&mut line).map_err(|e| e.to_string())?;
    if line.contains("\"ok\":true") {
        Ok(s)
    } else {
        Err("the app rejected the connection token".into())
    }
}
