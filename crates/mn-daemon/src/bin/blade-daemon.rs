//! `blade-daemon`: BLADE's always-on service. See `docs/integration.md` §33.

use mn_daemon::{settings, Config, Daemon};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static TERM: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    TERM.store(true, Ordering::SeqCst);
}

const USAGE: &str = "blade-daemon: BLADE's background service

USAGE:
  blade-daemon [options]       run in the foreground (systemd runs it like this)
  blade-daemon status          print the running daemon's status
  blade-daemon version

OPTIONS:
  --data DIR            app data folder (default: $BLADE_DATA or ~/.local/share/dev.makersnotebook.app)
  --project DIR         also watch this project (repeatable)
  --tick-ms N           main loop tick (default 1000)
  --heartbeat-ms N      heartbeat interval (default: config.json, 5 min)
  --flow-ms N           schedule check interval (default 20000)
  --catchup-secs N      at start, also run schedules due this far back (default 0)
  --telegram-api URL    Telegram API base (testing)

Stops cleanly on SIGTERM or SIGINT.";

fn num(v: Option<&String>, name: &str) -> Result<u64, String> {
    v.ok_or(format!("{name} needs a value"))?.parse().map_err(|_| format!("{name}: not a number"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config::new(&settings::default_data_dir());
    let mut cmd = None;
    let mut i = 0;
    let r: Result<(), String> = (|| {
        while i < args.len() {
            let a = args[i].as_str();
            let v = args.get(i + 1);
            match a {
                "--data" => cfg.data_dir = PathBuf::from(v.ok_or("--data needs a folder")?),
                "--project" => cfg.extra_projects.push(PathBuf::from(v.ok_or("--project needs a folder")?)),
                "--tick-ms" => cfg.tick_ms = num(v, a)?.max(10),
                "--heartbeat-ms" => cfg.heartbeat_ms = Some(num(v, a)?.max(10)),
                "--flow-ms" => cfg.flow_ms = num(v, a)?.max(10),
                "--catchup-secs" => cfg.schedule_catchup_secs = num(v, a)?,
                "--telegram-api" => cfg.telegram_base = Some(v.ok_or("--telegram-api needs a URL")?.clone()),
                "status" | "version" | "help" | "--help" | "-h" => {
                    cmd = Some(a.to_string());
                    i += 1;
                    continue;
                }
                other => return Err(format!("unknown option {other}\n\n{USAGE}")),
            }
            i += 2;
        }
        Ok(())
    })();
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(2);
    }
    match cmd.as_deref() {
        Some("version") => {
            println!("blade-daemon {}", mn_daemon::VERSION);
            return;
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("{USAGE}");
            return;
        }
        Some("status") => match mn_daemon::client::Client::discover(&cfg.data_dir) {
            Some(c) => {
                println!("{}", serde_json::to_string_pretty(&c.get("/status").unwrap_or_default()).unwrap_or_default());
                return;
            }
            None => {
                eprintln!("blade-daemon is not running for {}", cfg.data_dir.display());
                std::process::exit(1);
            }
        },
        _ => {}
    }
    // SAFETY: the handler only stores to an atomic (async-signal-safe).
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
    }
    let d = match Daemon::start(cfg) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("blade-daemon: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("blade-daemon {} listening on 127.0.0.1:{}", mn_daemon::VERSION, d.port());
    d.wait(&TERM);
    d.stop();
    eprintln!("blade-daemon stopped");
}
