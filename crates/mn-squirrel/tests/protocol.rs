//! Part 1 acceptance: the hand-written HTTP/1.1 client, Docker's multiplexed
//! log stream, identifier validation, API version negotiation and local
//! socket detection. No Docker needed.

mod common;

use common::*;
use mn_squirrel::engine::{Engine, EngineKind, CLIENT_MAX_API, CLIENT_MIN_API};
use mn_squirrel::http::{self, Method, ReqBody, Request};
use mn_squirrel::mux::{LineSplitter, MuxDecoder, StreamKind};
use mn_squirrel::transport::{detect_local_socket_in, Dialer, SocketKind, UnixDialer};
use mn_squirrel::{validate, SquirrelError};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

/// Run `script` on the server end of an in-memory pipe; return the client end.
fn pipe<F, Fut>(script: F) -> http::BoxIo
where
    F: FnOnce(DuplexStream) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (client, server) = tokio::io::duplex(1 << 16);
    tokio::spawn(script(server));
    Box::new(client)
}

async fn read_head(s: &mut DuplexStream) -> String {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await.unwrap() == 0 {
            break;
        }
        buf.push(b[0]);
    }
    String::from_utf8(buf).unwrap()
}

const T: Duration = Duration::from_secs(5);

#[tokio::test]
async fn request_is_formatted_with_host_close_and_json_body() {
    let (tx, rx) = tokio::sync::oneshot::channel::<(String, Vec<u8>)>();
    let io = pipe(|mut s| async move {
        let head = read_head(&mut s).await;
        let len: usize = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).unwrap().trim().parse().unwrap();
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).await.unwrap();
        s.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").await.unwrap();
        let _ = tx.send((head, body));
    });
    let req = Request::new(Method::Post, "/v1.47/containers/abc/rename?name=new").json(&json!({"a": 1}));
    let resp = http::send(io, req, T).await.unwrap();
    assert_eq!(resp.status, 204);
    let (head, body) = rx.await.unwrap();
    assert!(head.starts_with("POST /v1.47/containers/abc/rename?name=new HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("\r\nHost: docker\r\n"), "{head}");
    assert!(head.contains("\r\nConnection: close\r\n"), "{head}");
    assert!(head.contains("\r\nContent-Type: application/json\r\n"), "{head}");
    assert!(head.contains("\r\nUser-Agent: mn-squirrel/"), "{head}");
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"a": 1}));
}

#[tokio::test]
async fn content_length_body_is_read_and_parsed() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        let body = br#"{"Id":"abc","Names":["/x"]}"#;
        s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        s.write_all(body).await.unwrap();
    });
    let resp = http::send(io, Request::new(Method::Get, "/containers/abc/json"), T).await.unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.header("content-type"), Some("application/json"));
    let v: Value = resp.json(1 << 20).await.unwrap();
    assert_eq!(v["Id"], "abc");
}

#[tokio::test]
async fn chunked_body_is_decoded_including_extensions_and_trailers() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        // Split mid-chunk on purpose.
        s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;ext=1\r\nhel").await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        s.write_all(b"lo\r\n6\r\n world\r\n0\r\nX-Trailer: y\r\n\r\n").await.unwrap();
    });
    let resp = http::send(io, Request::new(Method::Get, "/x"), T).await.unwrap();
    assert_eq!(resp.bytes(1 << 20).await.unwrap(), b"hello world");
}

#[tokio::test]
async fn chunks_are_delivered_incrementally_for_streams() {
    let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\none\n\r\n").await.unwrap();
        let _ = go_rx.await;
        s.write_all(b"4\r\ntwo\n\r\n0\r\n\r\n").await.unwrap();
    });
    let mut resp = http::send(io, Request::new(Method::Get, "/events"), T).await.unwrap();
    // The first chunk arrives before the server sends the second one.
    let first = tokio::time::timeout(Duration::from_secs(2), resp.chunk()).await.expect("first chunk without waiting for the rest").unwrap();
    assert_eq!(first.as_deref(), Some(&b"one\n"[..]));
    go_tx.send(()).unwrap();
    assert_eq!(resp.chunk().await.unwrap().as_deref(), Some(&b"two\n"[..]));
    assert_eq!(resp.chunk().await.unwrap(), None);
}

#[tokio::test]
async fn body_without_length_reads_to_eof() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        s.write_all(b"HTTP/1.0 200 OK\r\n\r\nall of it").await.unwrap();
    });
    let resp = http::send(io, Request::new(Method::Get, "/x"), T).await.unwrap();
    assert_eq!(resp.bytes(1024).await.unwrap(), b"all of it");
}

#[tokio::test]
async fn oversized_body_is_refused() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n").await.unwrap();
        s.write_all(&vec![b'x'; 5000]).await.unwrap();
    });
    let resp = http::send(io, Request::new(Method::Get, "/x"), T).await.unwrap();
    let e = resp.bytes(1000).await.unwrap_err();
    assert!(matches!(e, SquirrelError::TooLarge { .. }), "{e}");
}

#[tokio::test]
async fn oversized_headers_are_refused() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        let mut big = String::from("HTTP/1.1 200 OK\r\n");
        for i in 0..5000 {
            big.push_str(&format!("X-Junk-{i}: {}\r\n", "y".repeat(20)));
        }
        big.push_str("\r\n");
        let _ = s.write_all(big.as_bytes()).await;
    });
    let e = http::send(io, Request::new(Method::Get, "/x"), T).await.unwrap_err();
    assert!(matches!(e, SquirrelError::TooLarge { .. } | SquirrelError::Protocol(_)), "{e}");
}

#[tokio::test]
async fn slow_server_times_out() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let t0 = Instant::now();
    let e = http::send(io, Request::new(Method::Get, "/x"), Duration::from_millis(200)).await.unwrap_err();
    assert!(matches!(e, SquirrelError::Timeout(_)), "{e}");
    assert!(t0.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn engine_errors_carry_status_and_message() {
    let io = pipe(|mut s| async move {
        read_head(&mut s).await;
        let body = br#"{"message":"No such container: nope"}"#;
        s.write_all(format!("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes()).await.unwrap();
        s.write_all(body).await.unwrap();
    });
    let resp = http::send(io, Request::new(Method::Get, "/containers/nope/json"), T).await.unwrap();
    match resp.error_for_status().await {
        Err(SquirrelError::Engine { status, message }) => {
            assert_eq!(status, 404);
            assert_eq!(message, "No such container: nope");
        }
        other => panic!("expected engine error, got {:?}", other.map(|r| r.status)),
    }
}

#[tokio::test]
async fn chunked_request_body_streams_from_a_reader() {
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let io = pipe(|mut s| async move {
        let head = read_head(&mut s).await;
        // Read the chunked body until the terminating chunk.
        let mut raw = Vec::new();
        let mut b = [0u8; 256];
        while !raw.ends_with(b"0\r\n\r\n") {
            let n = s.read(&mut b).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&b[..n]);
        }
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        let _ = tx.send(format!("{head}{}", String::from_utf8_lossy(&raw)));
    });
    let data = vec![b'a'; 100_000];
    let reader = std::io::Cursor::new(data);
    let req = Request::new(Method::Put, "/containers/x/archive?path=%2F").body(ReqBody::Stream { content_type: "application/x-tar".into(), reader: Box::new(reader) });
    let resp = http::send(io, req, T).await.unwrap();
    assert_eq!(resp.status, 200);
    let seen = rx.await.unwrap();
    assert!(seen.contains("Transfer-Encoding: chunked\r\n"), "{}", &seen[..300.min(seen.len())]);
    assert!(seen.contains("Content-Type: application/x-tar\r\n"));
    assert!(seen.ends_with("0\r\n\r\n"));
    // All 100 000 bytes arrived, in hex-sized chunks.
    let mut body = seen.split_once("\r\n\r\n").unwrap().1;
    let mut total = 0;
    loop {
        let (size, rest) = body.split_once("\r\n").unwrap();
        let n = usize::from_str_radix(size, 16).unwrap();
        if n == 0 {
            break;
        }
        assert!(rest[..n].bytes().all(|b| b == b'a'));
        total += n;
        body = &rest[n + 2..];
    }
    assert_eq!(total, 100_000);
}

#[tokio::test]
async fn upgrade_switches_to_a_raw_bidirectional_stream() {
    let io = pipe(|mut s| async move {
        let head = read_head(&mut s).await;
        assert!(head.contains("Connection: Upgrade\r\n") && head.contains("Upgrade: tcp\r\n"), "{head}");
        let len: usize = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).unwrap().trim().parse().unwrap();
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).await.unwrap();
        s.write_all(b"HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\nwelcome\n").await.unwrap();
        let mut b = [0u8; 64];
        let n = s.read(&mut b).await.unwrap();
        s.write_all(&b[..n].to_ascii_uppercase()).await.unwrap();
    });
    let req = Request::new(Method::Post, "/exec/abc/start").json(&json!({"Detach": false, "Tty": true})).upgrade();
    let resp = http::send(io, req, T).await.unwrap();
    assert_eq!(resp.status, 101);
    let mut raw = resp.upgraded().unwrap();
    let mut buf = vec![0u8; 8];
    raw.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"welcome\n");
    raw.write_all(b"ls -la\n").await.unwrap();
    let mut out = vec![0u8; 7];
    raw.read_exact(&mut out).await.unwrap();
    assert_eq!(&out, b"LS -LA\n");
}

#[test]
fn query_values_are_percent_encoded() {
    assert_eq!(http::query(&[("filters", r#"{"dangling":["true"]}"#), ("all", "1")]), "filters=%7B%22dangling%22%3A%5B%22true%22%5D%7D&all=1");
    assert_eq!(http::query(&[("path", "/etc/my file")]), "path=%2Fetc%2Fmy%20file");
    assert_eq!(http::query(&[]), "");
}

// ------------------------------------------------------------------- mux

#[test]
fn mux_frames_split_across_reads_are_reassembled() {
    let mut bytes = mux_frame(1, b"out one\n");
    bytes.extend(mux_frame(2, b"err one\n"));
    bytes.extend(mux_frame(1, b""));
    bytes.extend(mux_frame(1, b"out two\n"));
    let mut d = MuxDecoder::new(1 << 20);
    let mut frames = Vec::new();
    for piece in bytes.chunks(3) {
        frames.extend(d.push(piece).unwrap());
    }
    let got: Vec<(StreamKind, String)> = frames.into_iter().filter(|f| !f.data.is_empty()).map(|f| (f.stream, String::from_utf8(f.data).unwrap())).collect();
    assert_eq!(got, vec![(StreamKind::Stdout, "out one\n".into()), (StreamKind::Stderr, "err one\n".into()), (StreamKind::Stdout, "out two\n".into())]);
    assert!(d.is_idle());
}

#[test]
fn mux_refuses_huge_or_malformed_frames() {
    let mut d = MuxDecoder::new(1024);
    let mut head = vec![1u8, 0, 0, 0];
    head.extend_from_slice(&(10_000u32).to_be_bytes());
    assert!(d.push(&head).is_err());
    let mut d = MuxDecoder::new(1024);
    assert!(d.push(&[9, 0, 0, 0, 0, 0, 0, 1, b'x']).is_err(), "stream type 9 is not a docker stream");
}

#[test]
fn line_splitter_keeps_partial_lines_per_stream_and_parses_timestamps() {
    let mut s = LineSplitter::new(true, 64 * 1024);
    let mut lines = Vec::new();
    lines.extend(s.push(StreamKind::Stdout, b"2024-05-01T10:00:00.123456789Z hello\n2024-05-01T10:00:01Z wor"));
    lines.extend(s.push(StreamKind::Stderr, b"2024-05-01T10:00:02Z oops\n"));
    lines.extend(s.push(StreamKind::Stdout, b"ld\r\n"));
    lines.extend(s.finish());
    let got: Vec<(StreamKind, Option<i64>, String)> = lines.iter().map(|l| (l.stream, l.ts_ms, l.text.clone())).collect();
    assert_eq!(
        got,
        vec![
            (StreamKind::Stdout, Some(1_714_557_600_123), "hello".into()),
            (StreamKind::Stderr, Some(1_714_557_602_000), "oops".into()),
            (StreamKind::Stdout, Some(1_714_557_601_000), "world".into()),
        ]
    );
    assert_eq!(lines[0].ts.as_deref(), Some("2024-05-01T10:00:00.123456789Z"));
}

#[test]
fn line_splitter_without_timestamps_and_with_overlong_lines() {
    let mut s = LineSplitter::new(false, 10);
    let mut lines = s.push(StreamKind::Stdout, b"short\n0123456789abcdef\nend");
    lines.extend(s.finish());
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts[0], "short");
    assert!(texts[1].starts_with("0123456789") && texts[1].len() <= 12, "overlong line is cut: {:?}", texts[1]);
    assert_eq!(*texts.last().unwrap(), "end");
    assert!(lines.iter().all(|l| l.ts.is_none()));
}

// ------------------------------------------------------------- validate

#[test]
fn identifiers_are_validated_before_use() {
    for ok in ["abc123def456", "my-app_1", "web.1", &"a".repeat(64)] {
        assert!(validate::container_ref(ok).is_ok(), "{ok}");
    }
    for bad in ["", "-rm", "a b", "a;rm -rf /", "$(id)", "a\nb", "../x", "a/b", "`x`", &"a".repeat(300)] {
        assert!(validate::container_ref(bad).is_err(), "{bad:?} must be refused");
    }
    for ok in ["nginx", "nginx:1.27", "library/nginx:latest", "ghcr.io/org/app:v1.2.3", "localhost:5000/a/b:c", "cgr.dev/chainguard/wolfi-base:latest@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"] {
        assert!(validate::image_ref(ok).is_ok(), "{ok}");
    }
    for bad in ["", "-x", "Nginx Bad", "a b", "nginx;id", "nginx:$(x)", "a\n", "a//b", "a:b:c:d"] {
        assert!(validate::image_ref(bad).is_err(), "{bad:?} must be refused");
    }
    for ok in ["data", "my_vol.1", "mn-squirrel-test-vol"] {
        assert!(validate::volume_name(ok).is_ok());
    }
    for bad in ["", "-v", "a/b", "a b", ".hidden", "x;y"] {
        assert!(validate::volume_name(bad).is_err(), "{bad:?}");
    }
    for ok in ["web", "my-stack_2", "a"] {
        assert!(validate::project_name(ok).is_ok());
    }
    for bad in ["", "Web", "-x", "a b", "a.b", "a/b"] {
        assert!(validate::project_name(bad).is_err(), "{bad:?}");
    }
    for ok in ["/srv/app/compose.yaml", "/home/u/stack/docker-compose.yml", "/a/b/compose.override.yaml"] {
        assert!(validate::compose_path(ok).is_ok(), "{ok}");
    }
    for bad in ["compose.yaml", "/srv/../etc/compose.yaml", "/srv/app/compose.txt", "/srv/a\nb/compose.yaml", "/srv/-x/compose.yaml\0", "-f/compose.yaml"] {
        assert!(validate::compose_path(bad).is_err(), "{bad:?}");
    }
    for ok in ["SIGKILL", "KILL", "9", "SIGTERM", "HUP", "SIGUSR1"] {
        assert!(validate::signal(ok).is_ok(), "{ok}");
    }
    for bad in ["", "SIGFOO", "-9", "9; id", "100"] {
        assert!(validate::signal(bad).is_err(), "{bad:?}");
    }
    for ok in ["/bin/sh", "/bin/bash", "/busybox/sh", "/usr/bin/zsh"] {
        assert!(validate::shell(ok).is_ok(), "{ok}");
    }
    for bad in ["sh", "/bin/sh -c id", "/bin/../bin/sh", "/bin/sh;id"] {
        assert!(validate::shell(bad).is_err(), "{bad:?}");
    }
    for ok in ["/etc/hostname", "/var/log/app log.txt", "/"] {
        assert!(validate::container_path(ok).is_ok(), "{ok}");
    }
    for bad in ["etc/hostname", "/a\0b", "/a\nb", "/a/../../etc"] {
        assert!(validate::container_path(bad).is_err(), "{bad:?}");
    }
    assert_eq!(validate::since("1700000000").unwrap(), "1700000000");
    assert_eq!(validate::since("10m").unwrap(), "10m");
    assert_eq!(validate::since("2024-05-01T10:00:00Z").unwrap(), "2024-05-01T10:00:00Z");
    assert!(validate::since("yesterday; rm").is_err());
    assert_eq!(validate::tail(Some(0)), "0");
    assert_eq!(validate::tail(None), "all");
    assert_eq!(validate::tail(Some(5_000_000)), "100000", "tail is capped");
}

#[test]
fn shell_quoting_for_ssh_exec_is_posix_safe() {
    assert_eq!(validate::sh_quote("plain"), "'plain'");
    assert_eq!(validate::sh_quote("it's"), r"'it'\''s'");
    assert_eq!(validate::sh_join(&["docker".into(), "compose".into(), "-p".into(), "my stack".into()]).unwrap(), "'docker' 'compose' '-p' 'my stack'");
    assert!(validate::sh_join(&["a\nb".into()]).is_err(), "newlines are refused, not quoted");
    assert!(validate::sh_join(&["a\0b".into()]).is_err());
}

// --------------------------------------------------- version negotiation

#[tokio::test]
async fn api_version_is_negotiated_from_version_endpoint() {
    let fake = FakeEngine::start(|r| match r.route().as_str() {
        "/version" => json_ok(version_json("1.57", "1.40")),
        "/_ping" => Reply::Bytes(200, "text/plain", b"OK".to_vec()),
        "/info" => json_ok(json!({"Name": "box", "ServerVersion": "29.10.0"})),
        _ => not_found("no route"),
    })
    .await;
    let engine = Engine::connect(Arc::new(UnixDialer::new(&fake.socket))).await.unwrap();
    assert_eq!(engine.api_version(), CLIENT_MAX_API);
    assert_eq!(engine.kind(), EngineKind::Docker);
    assert_eq!(engine.server_version(), "29.10.0");
    let info: Value = engine.get_json("/info", 1 << 20).await.unwrap();
    assert_eq!(info["Name"], "box");
    // /version itself is asked unversioned; everything after carries the negotiated prefix.
    let reqs = fake.requests();
    assert_eq!(reqs[0].target, "/version");
    assert_eq!(reqs.last().unwrap().version().as_deref(), Some(CLIENT_MAX_API));
}

#[tokio::test]
async fn older_engines_and_podman_are_negotiated_down_and_ancient_ones_refused() {
    let fake = FakeEngine::start(|r| match r.route().as_str() {
        "/version" => json_ok(podman_version_json()),
        _ => not_found("x"),
    })
    .await;
    let engine = Engine::connect(Arc::new(UnixDialer::new(&fake.socket))).await.unwrap();
    assert_eq!(engine.api_version(), "1.41");
    assert_eq!(engine.kind(), EngineKind::Podman);

    let old = FakeEngine::start(|r| match r.route().as_str() {
        "/version" => json_ok(version_json("1.24", "1.12")),
        _ => not_found("x"),
    })
    .await;
    let e = Engine::connect(Arc::new(UnixDialer::new(&old.socket))).await.err().expect("1.24 is below the minimum");
    assert!(e.to_string().contains(CLIENT_MIN_API), "{e}");
}

#[tokio::test]
async fn missing_socket_fails_fast_with_a_clear_message() {
    let t0 = Instant::now();
    let d = UnixDialer::new(Path::new("/nonexistent/mn-squirrel/docker.sock"));
    let e = d.dial().await.err().unwrap();
    assert!(e.to_string().contains("/nonexistent/mn-squirrel/docker.sock"), "{e}");
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn local_socket_detection_order() {
    let dir = tempfile::tempdir().unwrap();
    let run = dir.path().join("run");
    std::fs::create_dir_all(run.join("podman")).unwrap();
    let rootless = run.join("docker.sock");
    let podman = run.join("podman/podman.sock");
    std::fs::write(&podman, "").unwrap();
    let env = |k: &str| match k {
        "XDG_RUNTIME_DIR" => Some(run.to_string_lossy().into_owned()),
        _ => None,
    };
    // No system socket, no rootless docker: podman's socket is picked.
    let exists = |p: &Path| p.exists();
    let got = detect_local_socket_in(&env, &exists, &[PathBuf::from("/nonexistent/docker.sock")]).unwrap();
    assert_eq!(got.path, podman);
    assert_eq!(got.kind, SocketKind::Podman);
    // Rootless docker wins over podman.
    std::fs::write(&rootless, "").unwrap();
    let got = detect_local_socket_in(&env, &exists, &[PathBuf::from("/nonexistent/docker.sock")]).unwrap();
    assert_eq!(got.path, rootless);
    assert_eq!(got.kind, SocketKind::Docker);
    // DOCKER_HOST=unix:// wins over everything.
    let custom = dir.path().join("custom.sock");
    std::fs::write(&custom, "").unwrap();
    let c2 = custom.clone();
    let env2 = move |k: &str| match k {
        "DOCKER_HOST" => Some(format!("unix://{}", c2.display())),
        _ => None,
    };
    let got = detect_local_socket_in(&env2, &exists, &[]).unwrap();
    assert_eq!(got.path, custom);
    // A tcp:// DOCKER_HOST is not used (plain-text TCP to the engine is refused); defaults apply.
    let env3 = |k: &str| match k {
        "DOCKER_HOST" => Some("tcp://10.0.0.1:2375".into()),
        _ => None,
    };
    let sys = dir.path().join("docker.sock");
    std::fs::write(&sys, "").unwrap();
    let got = detect_local_socket_in(&env3, &exists, std::slice::from_ref(&sys)).unwrap();
    assert_eq!(got.path, sys);
    assert!(got.note.as_deref().unwrap_or("").contains("tcp"), "{:?}", got.note);
}
