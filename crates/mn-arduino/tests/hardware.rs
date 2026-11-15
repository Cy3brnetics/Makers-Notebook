//! Hardware-in-the-loop test against a real board. Ignored by default.
//!
//!   MN_TEST_PORT=/dev/ttyACM0 MN_TEST_FQBN=arduino:avr:uno \
//!     cargo test -p mn-arduino --test hardware -- --ignored --nocapture
//!
//! Proves: compile, upload, serial monitor with plotter parsing, writes to
//! the board, the upload handoff (release, upload, reclaim) and that the
//! newly uploaded firmware is the one running afterwards.

use mn_arduino::ArduinoCli;
use mn_serial::{EventSink, SerialEvent, SerialManager, SessionParams};
use std::path::Path;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn sketch(dir: &Path, build_id: u32) -> std::path::PathBuf {
    let d = dir.join(format!("mnhw{build_id}"));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join(format!("mnhw{build_id}.ino")),
        format!(
            r#"
unsigned long n = 0;
String inbuf;
void setup() {{
  Serial.begin(115200);
  Serial.println("BOOT {build_id}");
}}
void loop() {{
  while (Serial.available()) {{
    char c = Serial.read();
    if (c == '\n') {{
      inbuf.trim();
      if (inbuf == "PING") {{ Serial.print("PONG "); Serial.println(n); }}
      inbuf = "";
    }} else inbuf += c;
  }}
  static unsigned long last = 0;
  if (millis() - last >= 50) {{
    last = millis();
    Serial.print("n:"); Serial.print(n++);
    Serial.print(",a0:"); Serial.println(analogRead(A0));
  }}
}}
"#
        ),
    )
    .unwrap();
    d
}

fn wait_for(rx: &mpsc::Receiver<SerialEvent>, timeout: Duration, pred: impl Fn(&str) -> bool) -> Option<(String, Instant)> {
    let end = Instant::now() + timeout;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(SerialEvent::Line { text, .. }) if pred(&text) => return Some((text, Instant::now())),
            Ok(e) => {
                if std::env::var("MN_TEST_TRACE").is_ok() {
                    println!("  rx: {e:?}");
                }
            }
            Err(_) => return None,
        }
    }
    None
}

#[test]
#[ignore = "needs a board on MN_TEST_PORT"]
fn compile_upload_monitor_handoff() {
    let port = std::env::var("MN_TEST_PORT").unwrap_or_else(|_| "/dev/ttyACM0".into());
    let fqbn = std::env::var("MN_TEST_FQBN").unwrap_or_else(|_| "arduino:avr:uno".into());
    let cli = ArduinoCli::discover(None).expect("arduino-cli");
    let tmp = tempfile::tempdir().unwrap();
    let id1 = 1000 + (std::process::id() % 1000);
    let id2 = id1 + 1;

    // 1. Board detection.
    let boards = cli.board_list().unwrap();
    let found = boards.iter().find(|b| b.address == port).expect("port not listed by arduino-cli");
    println!("detected: {} {:?}", found.address, found.boards.iter().map(|b| &b.fqbn).collect::<Vec<_>>());

    // 2. Compile error produces a located diagnostic.
    let bad = tmp.path().join("mnbad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("mnbad.ino"), "void setup(){}\nvoid loop(){ oops(); }\n").unwrap();
    let r = cli.compile(&bad, &fqbn).unwrap();
    assert!(!r.success);
    let d = r.diagnostics.iter().find(|d| d.line.is_some()).expect("diagnostic with a line");
    assert_eq!(d.line, Some(2), "{d:?}");

    // 3. Compile and first upload.
    let s1 = sketch(tmp.path(), id1);
    let t = Instant::now();
    let r = cli.upload(&s1, &fqbn, &port).unwrap();
    assert!(r.success, "upload 1 failed: {:?} {}", r.error, r.stderr);
    println!("compile+upload 1: {:?}", t.elapsed());
    let r = cli.compile(&s1, &fqbn).unwrap();
    assert!(r.success);
    println!("sizes: {:?}", r.sizes.iter().map(|s| format!("{} {}/{}", s.name, s.size, s.max_size)).collect::<Vec<_>>());

    // 4. Monitor: boot line, plotter values, two-way traffic.
    let (tx, rx) = mpsc::channel();
    let sink: EventSink = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    let mgr = SerialManager::new(sink);
    let params = SessionParams { port: port.clone(), baud: 115200 };
    mgr.open(params.clone()).unwrap();
    // Opening the port toggles DTR and resets an Uno. Lines buffered from
    // before the open can arrive first, so collect until the reset settles.
    let mut boot_seen = false;
    let settle = Instant::now() + Duration::from_secs(3);
    while let Some(left) = settle.checked_duration_since(Instant::now()) {
        if let Ok(SerialEvent::Line { text, .. }) = rx.recv_timeout(left) {
            boot_seen |= text == format!("BOOT {id1}");
        }
    }
    assert!(boot_seen, "no boot line from firmware 1");
    // Count labelled plot lines for 2 s and check the counter has no gaps.
    let mut ns: Vec<f64> = Vec::new();
    let end = Instant::now() + Duration::from_secs(2);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Ok(SerialEvent::Line { plot, text, .. }) = rx.recv_timeout(left) {
            if std::env::var("MN_TEST_TRACE").is_ok() {
                println!("  line {text:?}");
            }
            if plot.len() == 2 && plot[0].label.as_deref() == Some("n") && plot[1].label.as_deref() == Some("a0") {
                ns.push(plot[0].value);
            }
        }
    }
    println!("plot lines in 2 s: {} (n {:?}..{:?})", ns.len(), ns.first(), ns.last());
    assert!(ns.len() >= 35, "expected ~40 labelled plot lines at 20 Hz, got {}", ns.len());
    assert!(ns.windows(2).all(|w| w[1] == w[0] + 1.0), "dropped or garbled lines: {ns:?}");
    mgr.write(b"PING\n").unwrap();
    wait_for(&rx, Duration::from_secs(2), |l| l.starts_with("PONG ")).expect("PONG reply");

    // 5. Handoff: release, upload firmware 2, reclaim, confirm firmware 2 runs.
    let held = mgr.release_for_upload(&port).expect("monitor held the port");
    let r = cli.upload(&sketch(tmp.path(), id2), &fqbn, &port).unwrap();
    assert!(r.success, "upload 2 failed: {:?} {}", r.error, r.stderr);
    let up_done = Instant::now();
    mgr.resume(held, Duration::from_secs(8)).expect("reclaim port");
    let reclaimed = up_done.elapsed();
    let (_, at) = wait_for(&rx, Duration::from_secs(5), |l| l == format!("BOOT {id2}")).expect("boot line from firmware 2");
    println!("handoff: port reclaimed {reclaimed:?} after upload returned; first line from new firmware {:?} after", at - up_done);
    assert!(reclaimed < Duration::from_millis(100), "reclaim took {reclaimed:?}, target 100 ms");
    mgr.close();
}

/// Reopening the monitor must never deliver a partial line. Needs the
/// firmware from `compile_upload_monitor_handoff` (or any sketch printing
/// `n:<int>,a0:<int>` lines) already on the board.
#[test]
#[ignore = "needs a board on MN_TEST_PORT"]
fn reopen_never_yields_fragments() {
    let port = std::env::var("MN_TEST_PORT").unwrap_or_else(|_| "/dev/ttyACM0".into());
    let ok = |l: &str| {
        l.starts_with("BOOT ")
            || l.strip_prefix("n:").and_then(|r| r.split_once(",a0:")).is_some_and(|(a, b)| {
                a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok()
            })
    };
    let mut bad = Vec::new();
    let mut total = 0;
    for round in 0..10 {
        let (tx, rx) = mpsc::channel();
        let sink: EventSink = Arc::new(move |e| {
            let _ = tx.send(e);
        });
        let mgr = SerialManager::new(sink);
        mgr.open(SessionParams { port: port.clone(), baud: 115200 }).unwrap();
        let end = Instant::now() + Duration::from_millis(2500);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Ok(SerialEvent::Line { text, .. }) = rx.recv_timeout(left) {
                total += 1;
                if !ok(&text) {
                    bad.push((round, text));
                }
            }
        }
        mgr.close();
    }
    println!("{total} lines over 10 opens; malformed: {bad:?}");
    assert!(bad.is_empty());
}
