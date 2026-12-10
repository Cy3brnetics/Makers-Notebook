//! Code-protected sharing from a terminal (ADR 0028 §7), to test against the app:
//!   cargo run -p mn-transfer --example share -- recv 417-amber-falcon ./inbox
//!   cargo run -p mn-transfer --example share -- send file1 file2
use mn_transfer::share::{self, ReceiveOptions, SendOptions};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let status = |s: &str| eprintln!("[{s}]");
    let cancel = CancellationToken::new();
    match args.first().map(String::as_str) {
        Some("recv") => {
            let (np, code) = mn_keys_words(&args[1]);
            let dir = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_else(|| "inbox".into()));
            let opts = ReceiveOptions { code: &code, nameplate: np, relay: None, status: &status, connect: None };
            let r = share::receive(opts, &dir, |o| async move {
                eprintln!("offer from {} via {}: {} file(s), {} bytes, signed: {}", o.from, o.via, o.files.len(), o.total, o.signed_by.as_ref().map(|s| s.key.as_str()).unwrap_or("no"));
                true
            }, &cancel, &|_, _| {}).await;
            match r {
                Ok(saved) => saved.iter().for_each(|p| println!("saved {}", p.display())),
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some("send") => {
            let code = format!("{}-amber-falcon", 100 + std::process::id() % 800);
            let (np, code) = mn_keys_words(&code);
            println!("code: {code}");
            let files: Vec<_> = args[1..].iter().map(std::path::PathBuf::from).collect();
            let opts = SendOptions { code: &code, nameplate: np, my_name: "terminal", lan: true, relay: None, sign_offer: None, status: &status, listen: None };
            match share::send(opts, &files, &cancel, &|_, _| {}).await {
                Ok(r) => println!("accepted: {} saved: {:?}", r.accepted, r.saved),
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        _ => eprintln!("usage: share recv <code> [dir] | share send <files…>"),
    }
}

fn mn_keys_words(code: &str) -> (u16, String) {
    let parts: Vec<&str> = code.trim().split('-').collect();
    (parts[0].parse().expect("number first"), code.trim().to_lowercase())
}
