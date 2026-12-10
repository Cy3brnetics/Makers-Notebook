//! Manual check of the approval route without the desktop app.
//!
//!   cargo run -p mn-claude --example permission_harness -- allow|deny [DIR]
//!
//! Serves a gateway holding only the permission tool on the same loopback
//! transport the app uses, writes `DIR/endpoint.json`, and prints the
//! `claude` arguments that route permission requests to it through
//! `mn-mcp-server --endpoint`. Every request is printed and answered with
//! the fixed answer. Stop it with Ctrl+C.

use mn_claude::args::{build_args, McpBridge, RunOptions};
use mn_mcp::{net, ApprovalRequest, Approver, Gateway};
use std::sync::Arc;

struct Fixed(bool);
impl Approver for Fixed {
    fn request(&self, req: &ApprovalRequest) -> bool {
        println!("ASKED {} by {}: {} -> {}", req.tool, req.origin, req.summary, if self.0 { "allow" } else { "deny" });
        self.0
    }
}

fn main() {
    let mut argv = std::env::args().skip(1);
    let allow = argv.next().as_deref() != Some("deny");
    let dir = argv.next().map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let gw = Arc::new(Gateway::new(Arc::new(mn_mcp::DenyAll)));
    gw.register(mn_claude::permission::tool(Arc::new(Fixed(allow))));
    let endpoint = dir.join("endpoint.json");
    let ep = net::listen(gw, net::new_token()).expect("listen");
    net::write_endpoint(&endpoint, &ep).expect("write endpoint");
    let bridge = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.parent()?.join("mn-mcp-server"))).expect("bridge path");
    let opts = RunOptions {
        bridge: Some(McpBridge { command: bridge.to_string_lossy().into_owned(), args: vec!["--endpoint".into(), endpoint.to_string_lossy().into_owned()] }),
        ask: true,
        ..Default::default()
    };
    for a in build_args(&opts).expect("args") {
        println!("ARG {a}");
    }
    println!("READY");
    loop {
        std::thread::park();
    }
}
