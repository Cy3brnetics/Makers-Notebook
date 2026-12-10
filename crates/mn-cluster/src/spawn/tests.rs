use super::*;
use crate::probe::ProbeRawOutputs;

fn blob(alg: &str, fill: u8) -> String {
    let mut raw = Vec::new();
    raw.extend_from_slice(&(alg.len() as u32).to_be_bytes());
    raw.extend_from_slice(alg.as_bytes());
    raw.extend_from_slice(&32u32.to_be_bytes());
    raw.extend_from_slice(&[fill; 32]);
    base64::engine::general_purpose::STANDARD.encode(raw)
}

fn key(fill: u8) -> String {
    format!("ssh-ed25519 {} mn-spawn@laptop", blob("ssh-ed25519", fill))
}

const DIR: &str = "/home/alice/.local/share/makers-notebook-node";

fn probe() -> NodeProbe {
    let raw = ProbeRawOutputs {
        uname: "Linux x86_64".into(),
        ldd: "ldd (GNU libc) 2.39".into(),
        nproc: "8".into(),
        meminfo: "MemTotal: 16384000 kB\nMemAvailable: 12000000 kB\n".into(),
        vulkan: "/usr/lib64/libvulkan.so.1".into(),
        libgomp: "yes".into(),
        sudo: "no".into(),
        systemd_user: "yes".into(),
        wg: "no".into(),
        pkg_mgr: "dnf".into(),
        apt_lists: "yes".into(),
        home: "/home/alice".into(),
        ..Default::default()
    };
    NodeProbe::from_outputs_for_arch(&raw, "x86_64")
}

fn node() -> Node {
    let mut n = Node::new("n1", "Rocky", "h1");
    n.installed = true;
    n
}

#[test]
fn public_key_parsing_accepts_valid_and_refuses_hostile() {
    let k = parse_public_key(&key(1)).unwrap();
    assert_eq!(k.alg, "ssh-ed25519");
    assert_eq!(k.comment.as_deref(), Some("mn-spawn@laptop"));
    assert!(parse_public_key(&format!("ssh-ed25519 {}", blob("ssh-ed25519", 2))).is_ok());
    assert!(parse_public_key(&format!("{}\n", key(1))).is_ok());

    let b = blob("ssh-ed25519", 1);
    let hostile = [
        String::new(),
        format!("ssh-ed25519 {b} evil\nssh-ed25519 {b} second"),
        format!("ssh-ed25519 {b} evil\rcomment"),
        format!("ssh-ed25519 {b} \"quoted\""),
        format!("ssh-ed25519 {b} it's"),
        format!("ssh-ed25519 {b} a,command=x"),
        format!("ssh-ed25519 {b} two words"),
        format!("ssh-ed25519  {b}"),
        format!("ssh-ed25519\t{b}"),
        format!("command=\"/bin/sh\" ssh-ed25519 {b}"),
        format!("restrict ssh-ed25519 {b}"),
        format!("ssh-dss {b}"),
        format!("ssh-rsa {b}"),
        "ssh-ed25519 not*base64".to_string(),
        "ssh-ed25519 AAAA".to_string(),
        format!("ssh-ed25519 {b} caf\u{e9}"),
        format!("ssh-ed25519 {b} nul\0"),
        format!("ssh-ed25519 {b} {}", "c".repeat(65)),
    ];
    for h in &hostile {
        assert!(parse_public_key(h).is_err(), "should refuse {h:?}");
    }
}

#[test]
fn authorized_keys_line_has_the_exact_format() {
    let line = authorized_keys_line(&key(1), DIR, 18100..=18101, None).unwrap();
    assert_eq!(
        line,
        format!(
            "restrict,port-forwarding,permitlisten=\"127.0.0.1:1\",permitopen=\"127.0.0.1:18100\",permitopen=\"127.0.0.1:18101\",command=\"{DIR}/bin/mn-engine gate\" {}",
            key(1)
        )
    );
    let pinned = authorized_keys_line(&key(1), DIR, 18100..=18100, Some("192.0.2.7")).unwrap();
    assert!(pinned.contains(",from=\"192.0.2.7\",command="));
    assert!(authorized_keys_line(&key(1), DIR, 18100..=18100, Some("10.0.0.0/8")).is_ok());
    assert!(authorized_keys_line(&key(1), DIR, 18100..=18100, Some("fe80::1")).is_ok());

    let wg = authorized_keys_line_opts(&key(1), DIR, None, None).unwrap();
    assert_eq!(
        wg,
        format!("restrict,command=\"{DIR}/bin/mn-engine gate\" {}", key(1))
    );
    assert!(!wg.contains("port-forwarding") && !wg.contains("permitlisten"));

    let full = authorized_keys_line(&key(1), DIR, 18100..=18163, None).unwrap();
    assert_eq!(full.matches("permitopen=").count(), 64);
    assert!(!full.contains('\n'));
}

#[test]
fn authorized_keys_line_refuses_injection() {
    let b = blob("ssh-ed25519", 1);
    // Key comment carrying a newline and a second, unrestricted key.
    assert!(authorized_keys_line(
        &format!("ssh-ed25519 {b} x\nssh-ed25519 {b}"),
        DIR,
        18100..=18101,
        None
    )
    .is_err());
    // Install directory breaking out of command="…".
    for dir in [
        "/home/a\"/x",
        "/home/a\",permitopen=\"*:*",
        "/home/a b",
        "/home/a\nx",
        "relative/dir",
        "~/.local/x",
        "/home/a/../../etc",
        "/home/a/./x",
        "/home//a",
        "/home/a/",
        "/home/$USER",
        "/home/`id`",
        "/home/a;id",
        "/home/a'b",
        "/home/a\\b",
        "/",
    ] {
        assert!(
            authorized_keys_line(&key(1), dir, 18100..=18101, None).is_err(),
            "should refuse dir {dir:?}"
        );
    }
    // from= values.
    for from in ["*", "192.0.2.*", "a\"b", "192.0.2.7,10.0.0.1", "192.0.2.7/33", "host.example", "", "1.2.3.4/"] {
        assert!(
            authorized_keys_line(&key(1), DIR, 18100..=18101, Some(from)).is_err(),
            "should refuse from {from:?}"
        );
    }
    // Ports.
    assert!(authorized_keys_line(&key(1), DIR, 22..=22, None).is_err());
    #[allow(clippy::reversed_empty_ranges)]
    let reversed = 18101..=18100;
    assert!(authorized_keys_line(&key(1), DIR, reversed, None).is_err());
    assert!(authorized_keys_line(&key(1), DIR, 18000..=18200, None).is_err());
}

#[test]
fn add_and_remove_authorized_key_lines() {
    let line = authorized_keys_line(&key(1), DIR, 18100..=18101, None).unwrap();
    let existing = format!("# my keys\n{}\n\n", key(9));

    let added = add_authorized_key(&existing, &line).unwrap();
    assert!(added.starts_with("# my keys\n"));
    assert!(added.contains(&key(9)));
    assert!(added.ends_with(&format!("{line}\n")));
    // Idempotent.
    assert_eq!(add_authorized_key(&added, &line).unwrap(), added);
    // An older gate line for the same key is replaced.
    let newer = authorized_keys_line(&key(1), DIR, 18100..=18102, None).unwrap();
    let replaced = add_authorized_key(&added, &newer).unwrap();
    assert!(!replaced.contains(&line));
    assert_eq!(replaced.matches(&blob("ssh-ed25519", 1)).count(), 1);
    // The spawn key may not also be a normal login key.
    let login = format!("{}\n", key(1));
    assert!(add_authorized_key(&login, &line).is_err());
    let opts = format!("no-pty {}\n", key(1));
    assert!(add_authorized_key(&opts, &line).is_err());
    // Only gate lines are accepted.
    assert!(add_authorized_key("", &key(1)).is_err());
    assert!(add_authorized_key("", &format!("{line}\nssh-ed25519 AAAA")).is_err());

    let removed = remove_line(&added, &key(1));
    assert_eq!(removed, "# my keys\n".to_string() + &key(9) + "\n\n");
    assert_eq!(remove_line(&removed, &key(1)), removed);
    // Comment lines mentioning the blob are kept.
    let commented = format!("# {}\n", key(1));
    assert_eq!(remove_line(&commented, &key(1)), commented);
    // A bad key removes nothing.
    assert_eq!(remove_line(&added, "garbage"), added);
    assert_eq!(remove_line(&format!("{line}\n"), &key(1)), "");
}

#[test]
fn install_and_remove_gate_plans() {
    let plan = plan_install_gate(&node(), &probe(), &key(1), &GateInstallOptions::default()).unwrap();
    assert!(plan.uploads.is_empty());
    assert_eq!(plan.edits.len(), 2);
    let gate_json = &plan.edits[0];
    assert_eq!(gate_json.path, format!("{DIR}/gate.json"));
    assert_eq!(gate_json.mode, 0o600);
    assert_eq!(gate_json.phase, EditPhase::BeforeCommands);
    let FileOp::Write { content } = &gate_json.op else { panic!() };
    let cfg: GateInstallConfig = serde_json::from_str(content).unwrap();
    assert_eq!(cfg.bind, "127.0.0.1");
    assert_eq!((cfg.port_min, cfg.port_max), (18100, 18163));
    assert!(!cfg.allow_root && !cfg.selftest);

    let ak = &plan.edits[1];
    assert_eq!(ak.path, "/home/alice/.ssh/authorized_keys");
    assert_eq!(ak.phase, EditPhase::AfterCommands);
    let FileOp::AddAuthorizedKey { line } = &ak.op else { panic!() };
    assert!(line.starts_with("restrict,port-forwarding,permitlisten=\"127.0.0.1:1\",permitopen=\"127.0.0.1:18100\""));
    assert!(plan.commands.iter().any(|c| c == &format!("{DIR}/bin/mn-engine gate-admin check")));
    // Applying the edits twice gives the same file.
    let once = ak.op.apply(Some("ssh-ed25519 AAAAother x\n")).unwrap();
    assert_eq!(ak.op.apply(Some(&once)).unwrap(), once);

    // WireGuard: bind to the VPN address, no forwarding.
    let mut wg = node();
    wg.transport = Transport::Wireguard;
    wg.wg_ip = Some("10.77.0.3".into());
    let wplan = plan_install_gate(&wg, &probe(), &key(1), &GateInstallOptions::default()).unwrap();
    let FileOp::Write { content } = &wplan.edits[0].op else { panic!() };
    assert!(content.contains("\"bind\": \"10.77.0.3\""));
    let FileOp::AddAuthorizedKey { line } = &wplan.edits[1].op else { panic!() };
    assert!(!line.contains("permitopen"));

    // Refusals.
    let mut fresh = node();
    fresh.installed = false;
    assert!(plan_install_gate(&fresh, &probe(), &key(1), &GateInstallOptions::default()).is_err());
    let mut nohome = probe();
    nohome.home_dir = None;
    assert!(plan_install_gate(&node(), &nohome, &key(1), &GateInstallOptions::default()).is_err());
    let mut evil = node();
    evil.install_dir = "~/x\" y".into();
    assert!(plan_install_gate(&evil, &probe(), &key(1), &GateInstallOptions::default()).is_err());
    let opts = GateInstallOptions { max_workers: 0, ..Default::default() };
    assert!(plan_install_gate(&node(), &probe(), &key(1), &opts).is_err());

    let rm = plan_remove_gate(&node(), &probe(), &key(1)).unwrap();
    assert_eq!(rm.edits.len(), 1);
    assert_eq!(rm.edits[0].phase, EditPhase::BeforeCommands);
    assert!(matches!(rm.edits[0].op, FileOp::RemoveAuthorizedKey { .. }));
    assert!(rm.commands[0].contains("gate-admin stop-all"));

    // Serde keeps old plans readable and hides empty edits.
    let old: Plan = serde_json::from_str(r#"{"commands":["x"],"uploads":[]}"#).unwrap();
    assert!(old.edits.is_empty());
    assert!(!serde_json::to_string(&old).unwrap().contains("edits"));
    let back: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
    assert_eq!(back, plan);
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn spawn_req(lease: u32) -> GateRequest {
    GateRequest::spawn(
        WorkerId::new("w1").unwrap(),
        ModelId::new("Qwen3.5-9B:UD-Q4_K_XL").unwrap(),
        8192,
        18100,
        lease,
    )
    .unwrap()
}

#[test]
fn reply_parsing_accepts_valid_and_refuses_hostile() {
    let ok = format!(r#"{{"v":1,"worker":"w1","port":18100,"token":"{TOKEN}","expires":1700000000000}}"#);
    let r = parse_reply(&ok).unwrap();
    assert_eq!(r.worker.as_str(), "w1");
    assert_eq!(r.token, TOKEN);
    assert!(parse_reply(&format!("{ok}\n")).is_ok());

    let upper = TOKEN.to_uppercase();
    let hostile = vec![
        String::new(),
        "\n".into(),
        format!("{ok}\n{ok}"),
        format!("{ok}\r\n"),
        format!("{ok}\nextra"),
        format!("{} {ok}", " ".repeat(2000)),
        ok.replace("\"v\":1", "\"v\":2"),
        ok.replace("w1", "W1"),
        ok.replace("w1", "../x"),
        ok.replace(TOKEN, "short"),
        ok.replace(TOKEN, &upper),
        ok.replace(TOKEN, &format!("{}zz", &TOKEN[..62])),
        ok.replace("18100", "22"),
        ok.replace("18100", "70000"),
        ok.replace("18100", "\"18100\""),
        ok.replace("}", ",\"cmd\":\"rm -rf ~\"}"),
        ok.replace(",\"expires\":1700000000000", ""),
        "[]".into(),
        "null".into(),
        "not json".into(),
    ];
    for h in &hostile {
        assert!(parse_reply(h).is_err(), "should refuse {h:?}");
    }
}

#[test]
fn reply_must_match_its_request() {
    let now = 1_700_000_000_000u64;
    let reply = SpawnReply {
        worker: WorkerId::new("w1").unwrap(),
        port: 18100,
        token: TOKEN.into(),
        expires_ms: now + 3_600_000,
    };
    assert!(reply.check_against(&spawn_req(3600), now, 0).is_ok());
    assert!(reply.check_against(&spawn_req(60), now, 0).is_err());
    let other = SpawnReply { port: 18101, ..reply.clone() };
    assert!(other.check_against(&spawn_req(3600), now, 0).is_err());
    let renamed = SpawnReply { worker: WorkerId::new("w2").unwrap(), ..reply.clone() };
    assert!(renamed.check_against(&spawn_req(3600), now, 0).is_err());
    assert!(reply.check_against(&GateRequest::Ping, now, 0).is_err());
}

#[test]
fn gate_output_by_exit_code_and_verb() {
    let status = r#"{"v":1,"workers":[{"worker":"w1","model":"m1","ctx":4096,"port":18100,"started":1,"expires":2}],"max_workers":2,"port_min":18100,"port_max":18163,"max_lease_s":3600,"now":5}"#;
    let all = GateRequest::Status { worker: None };
    match parse_gate_output(&all, Some(0), status, "").unwrap() {
        GateReply::Status(s) => {
            assert_eq!(s.workers.len(), 1);
            assert_eq!(s.workers[0].model.as_str(), "m1");
        }
        other => panic!("{other:?}"),
    }
    let only_w2 = GateRequest::Status { worker: Some(WorkerId::new("w2").unwrap()) };
    assert!(parse_gate_output(&only_w2, Some(0), status, "").is_err());
    assert!(parse_status(&status.replace("\"m1\"", "\"../m\"")).is_err());
    assert!(parse_status(&status.replace("18100,\"started\"", "9999,\"started\"")).is_err());
    assert!(parse_status(&status.replace("4096", "1")).is_err());

    let stop = GateRequest::Stop { worker: WorkerId::new("w1").unwrap() };
    assert_eq!(
        parse_gate_output(&stop, Some(0), r#"{"v":1,"worker":"w1","stopped":true}"#, "").unwrap(),
        GateReply::Stopped { worker: WorkerId::new("w1").unwrap(), stopped: true }
    );
    assert!(parse_gate_output(&stop, Some(0), r#"{"v":1,"worker":"w9","stopped":true}"#, "").is_err());

    assert_eq!(
        parse_gate_output(&GateRequest::Ping, Some(0), r#"{"v":1,"pong":true,"engine":"0.1.0-alpha.0"}"#, "").unwrap(),
        GateReply::Pong { engine: "0.1.0-alpha.0".into() }
    );
    assert!(parse_gate_output(&GateRequest::Ping, Some(0), r#"{"v":1,"pong":true,"engine":"<script>"}"#, "").is_err());

    let refused = parse_gate_output(&GateRequest::Ping, Some(2), "", "mn-gate: refused: bad\x1b[31m\nsecond line")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("refused"));
    assert!(!refused.contains('\x1b') && !refused.contains("second line"));
    assert!(parse_gate_output(&GateRequest::Ping, Some(3), "", "denied").unwrap_err().to_string().contains("denied"));
    assert!(parse_gate_output(&GateRequest::Ping, Some(1), "", "").is_err());
    assert!(parse_gate_output(&GateRequest::Ping, None, "", "").is_err());

    // A spawn reply promising a longer lease than asked for is refused.
    let far = format!(r#"{{"v":1,"worker":"w1","port":18100,"token":"{TOKEN}","expires":{}}}"#, now_ms() + 10 * 3_600_000);
    assert!(parse_gate_output(&spawn_req(3600), Some(0), &far, "").is_err());
    let near = format!(r#"{{"v":1,"worker":"w1","port":18100,"token":"{TOKEN}","expires":{}}}"#, now_ms() + 3_600_000);
    let reply = parse_gate_output(&spawn_req(3600), Some(0), &near, "");
    assert!(matches!(reply, Ok(GateReply::Spawned(_))));
    let text = outcome_text(&reply);
    assert!(!text.contains(TOKEN), "{text}");
}

fn active(node: &str, worker: &str, port: u16) -> ActiveWorker {
    ActiveWorker { node_id: node.into(), worker: worker.into(), model: "m".into(), port }
}

#[test]
fn policy_checks() {
    let policy = SpawnPolicy {
        max_workers_per_host: 2,
        max_total: 3,
        max_lease_s: 3600,
        allowed_models: vec!["Qwen3.5-9B:UD-Q4_K_XL".into()],
        require_user_approval: true,
    };
    assert!(policy.check("a", &spawn_req(3600), &[]).is_ok());
    assert!(policy.check("a", &spawn_req(3601), &[]).unwrap_err().contains("lease"));

    let other_model = GateRequest::spawn(
        WorkerId::new("w1").unwrap(),
        ModelId::new("Other:Q4").unwrap(),
        4096,
        18100,
        60,
    )
    .unwrap();
    assert!(policy.check("a", &other_model, &[]).unwrap_err().contains("not allowed"));
    assert!(SpawnPolicy::default().check("a", &spawn_req(60), &[]).is_err());

    let busy_name = [active("a", "w1", 18105)];
    assert!(policy.check("a", &spawn_req(60), &busy_name).unwrap_err().contains("already runs"));
    assert!(policy.check("b", &spawn_req(60), &busy_name).is_ok());
    let busy_port = [active("a", "x", 18100)];
    assert!(policy.check("a", &spawn_req(60), &busy_port).unwrap_err().contains("port"));
    let full_host = [active("a", "x", 18101), active("a", "y", 18102)];
    assert!(policy.check("a", &spawn_req(60), &full_host).unwrap_err().contains("this node"));
    let full_total = [active("b", "x", 18101), active("b", "y", 18102), active("c", "z", 18101)];
    assert!(policy.check("a", &spawn_req(60), &full_total).unwrap_err().contains("across"));

    // Non-spawn requests always pass.
    assert!(policy.check("a", &GateRequest::Ping, &full_total).is_ok());

    assert_eq!(free_port("a", 18100..=18102, &full_host), Some(18100));
    assert_eq!(free_port("a", 18101..=18102, &full_host), None);
}

#[test]
fn audit_records_only_the_request_text() {
    let e = audit_entry("n1", &spawn_req(60), "ok");
    assert_eq!(e.action, "gate_spawn");
    assert_eq!(e.commands, vec!["mn1 spawn w1 Qwen3.5-9B:UD-Q4_K_XL ctx=8192 port=18100 lease=60".to_string()]);
}
