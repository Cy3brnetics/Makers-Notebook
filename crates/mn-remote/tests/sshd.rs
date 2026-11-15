//! Integration test against a private, unprivileged `sshd` on 127.0.0.1.
//! Uses throwaway host and client keys in a temp dir; never touches
//! ~/.ssh. Skips when `/usr/sbin/sshd` is not installed.

use mn_keyvault::{KeyKind, Vault};
use mn_remote::*;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SSHD: &str = "/usr/sbin/sshd";

struct Server {
    child: Child,
    port: u16,
    dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start(authorized: &str) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let st = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(d.join("host_key")).status().unwrap();
    assert!(st.success());
    std::fs::write(d.join("authorized_keys"), authorized).unwrap();
    let port = free_port();
    std::fs::write(
        d.join("sshd_config"),
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {hk}\nAuthorizedKeysFile {ak}\nPidFile {pid}\n\
             UsePAM no\nStrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
             PubkeyAuthentication yes\nAllowTcpForwarding yes\nSubsystem sftp internal-sftp\nLogLevel ERROR\n",
            hk = d.join("host_key").display(),
            ak = d.join("authorized_keys").display(),
            pid = d.join("sshd.pid").display(),
        ),
    )
    .unwrap();
    let mut child = Command::new(SSHD)
        .args(["-D", "-e", "-f"])
        .arg(d.join("sshd_config"))
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Server { child, port, dir };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("sshd did not start on {port}");
}

fn host_fingerprint(dir: &Path) -> String {
    let out = Command::new("ssh-keygen").arg("-lf").arg(dir.join("host_key.pub")).output().unwrap();
    String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).unwrap().to_string()
}

fn user() -> String {
    std::env::var("USER").unwrap_or_else(|_| String::from_utf8_lossy(&Command::new("whoami").output().unwrap().stdout).trim().to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_lab_end_to_end() {
    if !Path::new(SSHD).exists() {
        eprintln!("{SSHD} not installed; skipping");
        return;
    }
    // Client key lives in an encrypted vault, as in the app.
    let vd = tempfile::tempdir().unwrap();
    let mut vault = Vault::create(&vd.path().join("vault.json"), "integration test pass").unwrap();
    let key = vault.generate(KeyKind::Ed25519, "mn-test").unwrap();
    let other = vault.generate(KeyKind::Ed25519, "not-authorized").unwrap();
    let server = start(&format!("{}\n", key.public));
    let work: PathBuf = server.dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let w = work.to_string_lossy().to_string();

    let profile = HostProfile { id: "t".into(), name: "test".into(), host: "127.0.0.1".into(), port: server.port, user: user() };
    let known = KnownHosts::new(vd.path().join("known_hosts"));

    // 1. Unknown host is refused and reports the real fingerprint.
    let e = Client::connect(&profile, Auth::Key(Box::new(vault.private_key(&key.id).unwrap())), &known, None).await.err().unwrap();
    let fp = match e {
        RemoteError::UnknownHost { fingerprint, .. } => fingerprint,
        other => panic!("expected UnknownHost, got {other}"),
    };
    assert_eq!(fp, host_fingerprint(server.dir.path()), "fingerprint matches ssh-keygen -l");

    // 2. Accepting that fingerprint connects and records it.
    let c = Client::connect(&profile, Auth::Key(Box::new(vault.private_key(&key.id).unwrap())), &known, Some(&fp)).await.unwrap();
    assert!(known.lookup("127.0.0.1", server.port).is_some());
    c.disconnect().await;
    // Known now: no acceptance needed.
    let c = Arc::new(Client::connect(&profile, Auth::Key(Box::new(vault.private_key(&key.id).unwrap())), &known, None).await.unwrap());

    // 3. Wrong key fails authentication.
    let e = Client::connect(&profile, Auth::Key(Box::new(vault.private_key(&other.id).unwrap())), &known, None).await.err().unwrap();
    assert!(matches!(e, RemoteError::AuthFailed(_)), "{e}");

    // 4. exec: stdout, stderr and exit code.
    let o = c.exec("echo hi; echo err >&2; exit 3").await.unwrap();
    assert_eq!((o.stdout.as_str(), o.stderr.as_str(), o.code), ("hi\n", "err\n", Some(3)));

    // 5. Interactive shell with a PTY.
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let ended = Arc::new(Mutex::new(false));
    let (b2, e2) = (buf.clone(), ended.clone());
    let sh = c
        .shell(100, 30, move |d| match d {
            Some(d) => b2.lock().unwrap().extend(d),
            None => *e2.lock().unwrap() = true,
        })
        .await
        .unwrap();
    sh.write(b"echo MARK$((40+2)); stty size\n").await.unwrap();
    wait_until(|| String::from_utf8_lossy(&buf.lock().unwrap()).contains("MARK42")).await;
    assert!(String::from_utf8_lossy(&buf.lock().unwrap()).contains("30 100"), "pty size");
    sh.resize(120, 40).await.unwrap();
    sh.write(b"stty size\n").await.unwrap();
    wait_until(|| String::from_utf8_lossy(&buf.lock().unwrap()).contains("40 120")).await;
    sh.write(b"exit\n").await.unwrap();
    wait_until(|| *ended.lock().unwrap()).await;

    // 6. SFTP browse, atomic write, rename, remove.
    let sftp = c.sftp().await.unwrap();
    assert!(!sftp.home().await.unwrap().is_empty());
    sftp.mkdir(&format!("{w}/cfg")).await.unwrap();
    let cfg = format!("{w}/cfg/printer.cfg");
    sftp.write_atomic(&cfg, b"[stepper_x]\n").await.unwrap();
    std::fs::set_permissions(work.join("cfg/printer.cfg"), std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
    sftp.write_atomic(&cfg, b"[stepper_x]\nrotation_distance: 40\n").await.unwrap();
    assert_eq!(std::fs::read_to_string(work.join("cfg/printer.cfg")).unwrap(), "[stepper_x]\nrotation_distance: 40\n");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(work.join("cfg/printer.cfg")).unwrap().permissions().mode() & 0o777, 0o640, "mode kept");
    assert!(!work.join("cfg/printer.cfg.mn-tmp").exists());
    let ls = sftp.list(&format!("{w}/cfg")).await.unwrap();
    assert_eq!(ls.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["printer.cfg"]);
    assert_eq!(sftp.read(&cfg, 1 << 20).await.unwrap(), b"[stepper_x]\nrotation_distance: 40\n");
    assert!(sftp.read(&cfg, 10).await.is_err(), "size cap");
    sftp.rename(&cfg, &format!("{w}/cfg/old.cfg")).await.unwrap();
    sftp.remove(&format!("{w}/cfg/old.cfg")).await.unwrap();
    sftp.remove(&format!("{w}/cfg")).await.unwrap();

    // 7. Transfer queue: upload, download, resume, skip, rename.
    let local = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(local.path().join("fw.bin"), &data).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    let remote_fw = format!("{w}/fw.bin");
    let jobs = vec![
        TransferJob::Upload { local: local.path().join("fw.bin"), remote: remote_fw.clone() },
        TransferJob::Download { remote: remote_fw.clone(), local: local.path().join("back.bin") },
        TransferJob::Download { remote: format!("{w}/missing"), local: local.path().join("x") },
    ];
    sftp.run_queue(&jobs, Conflict::Overwrite, move |e| ev.lock().unwrap().push(e)).await;
    assert_eq!(std::fs::read(local.path().join("back.bin")).unwrap(), data);
    let evs = events.lock().unwrap().clone();
    assert!(evs.iter().any(|e| matches!(e, TransferEvent::Progress { index: 0, .. })));
    assert!(matches!(evs.last(), Some(TransferEvent::Failed { index: 2, .. })), "failed job reported, queue continued");

    // Resume an interrupted upload: remote holds the first 300 kB.
    std::fs::write(work.join("fw.bin"), &data[..300_000]).unwrap();
    let ev = Arc::new(Mutex::new(Vec::new()));
    let e3 = ev.clone();
    sftp.run_queue(&jobs[..1], Conflict::Resume, move |e| e3.lock().unwrap().push(e)).await;
    assert!(ev.lock().unwrap().iter().any(|e| matches!(e, TransferEvent::Done { resumed_from: 300_000, .. })));
    assert_eq!(std::fs::read(work.join("fw.bin")).unwrap(), data, "resumed upload is byte-identical");
    // Resume a download.
    std::fs::write(local.path().join("back.bin"), &data[..123_456]).unwrap();
    sftp.run_queue(&jobs[1..2], Conflict::Resume, |_| {}).await;
    assert_eq!(std::fs::read(local.path().join("back.bin")).unwrap(), data);
    let ev = Arc::new(Mutex::new(Vec::new()));
    let e4 = ev.clone();
    sftp.run_queue(&jobs[..1], Conflict::Skip, move |e| e4.lock().unwrap().push(e)).await;
    assert!(matches!(ev.lock().unwrap()[0], TransferEvent::Skipped { .. }));
    sftp.run_queue(&jobs[..1], Conflict::Rename, |_| {}).await;
    assert!(work.join("fw (1).bin").exists());

    // 8. ssh-copy-id into a test authorized_keys file.
    let ak = format!("{w}/authorized_keys");
    assert!(sftp.copy_id(&other.public, Some(&ak)).await.unwrap());
    assert!(!sftp.copy_id(&other.public, Some(&ak)).await.unwrap(), "idempotent");
    assert!(sftp.copy_id("not a key\nrm -rf /", Some(&ak)).await.is_err());
    assert_eq!(std::fs::read_to_string(work.join("authorized_keys")).unwrap().lines().count(), 1);
    assert_eq!(std::fs::metadata(work.join("authorized_keys")).unwrap().permissions().mode() & 0o777, 0o600);

    // 9. Local port forward to a TCP echo server reached from the server side.
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = echo.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 64];
                while let Ok(n) = s.read(&mut b).await {
                    if n == 0 || s.write_all(&b[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let fwd = c.forward_local(0, "127.0.0.1", echo_port).await.unwrap();
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", fwd.local_port)).await.unwrap();
    s.write_all(b"moonraker?").await.unwrap();
    let mut b = [0u8; 10];
    tokio::time::timeout(Duration::from_secs(5), s.read_exact(&mut b)).await.unwrap().unwrap();
    assert_eq!(&b, b"moonraker?");
    fwd.stop();

    // 10. A changed host key is refused even with a fingerprint offered.
    let fake = vault.private_key(&other.id).unwrap();
    known.add("127.0.0.1", server.port, fake.public_key()).unwrap();
    let e = Client::connect(&profile, Auth::Key(Box::new(vault.private_key(&key.id).unwrap())), &known, Some(&fp)).await.err().unwrap();
    assert!(matches!(e, RemoteError::HostKeyChanged { .. }), "{e}");
    c.disconnect().await;
}

async fn wait_until(f: impl Fn() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not met in 5 s");
}
