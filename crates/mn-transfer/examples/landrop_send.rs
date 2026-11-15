//! Send files to a Lan-Drop receiver from the command line (used by the
//! end-to-end test, handy for scripting): `landrop_send <ip:port> <file>...`.
//! Prints `CODE <code>` as soon as the handshake completes.

use mn_transfer::landrop;
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((addr, files)) = args.split_first() else {
        eprintln!("usage: landrop_send <ip:port> <file>...");
        std::process::exit(2);
    };
    let id = landrop::Identity::generate();
    let files: Vec<std::path::PathBuf> = files.iter().map(Into::into).collect();
    let r = landrop::send(&id, "e2e-sender", addr.parse().expect("ip:port"), &files, |peer, code| println!("CODE {code} {}", peer.name), &CancellationToken::new(), &|_, _| {}).await;
    match r {
        Ok(r) => println!("RESULT accepted={} saved={}", r.accepted, r.saved.join(",")),
        Err(e) => {
            println!("ERROR {e}");
            std::process::exit(1);
        }
    }
}
