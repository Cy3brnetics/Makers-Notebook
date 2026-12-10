//! Acceptance tests for the sandbox runner's pure parts: the docker argv it
//! builds, the copy-in workdir, the diff it reports, output caps and
//! validation. Tests that need a container runtime live in tests/docker.rs.

use mn_containers::runtime::{detect_runtime_in, RuntimeKind, RuntimeStatus};
use mn_containers::sandbox::output::CappedOutput;
use mn_containers::sandbox::workdir::{copy_project, diff_workdir, ChangeKind, CopyOptions, DiffOptions};
use mn_containers::sandbox::{cache_volume_name, image_tag, plan, run_argv, Flavor, Limits, Mount, SandboxProfile, SandboxRequest, SandboxStack, LABEL_PROJECT, LABEL_RUN, LABEL_SANDBOX};
use std::collections::BTreeMap;
use std::path::Path;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn docker() -> Flavor {
    Flavor { kind: RuntimeKind::Docker, selinux: false }
}

fn argv_for(req: &SandboxRequest) -> (Vec<String>, tempfile::TempDir, tempfile::TempDir) {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "main.py", "print(1)\n");
    let run_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(run_dir.path().join("work")).unwrap();
    let p = plan(project.path(), run_dir.path(), req, "r1234").unwrap();
    (run_argv(&p, &docker()), project, run_dir)
}

fn has_pair(argv: &[String], flag: &str, value: &str) -> bool {
    argv.windows(2).any(|w| w[0] == flag && w[1] == value) || argv.iter().any(|a| a == &format!("{flag}={value}"))
}

#[test]
fn argv_carries_every_hardening_flag() {
    let req = SandboxRequest::new(vec!["python".into(), "-c".into(), "print(1)".into()], SandboxProfile::for_stack(SandboxStack::Python));
    let (argv, _p, _r) = argv_for(&req);
    assert_eq!(argv[0], "run");
    assert!(has_pair(&argv, "--network", "none"), "{argv:?}");
    assert!(argv.iter().any(|a| a == "--read-only"));
    assert!(argv.iter().any(|a| a.starts_with("/tmp:") || a == "/tmp") && argv.iter().any(|a| a == "--tmpfs"), "{argv:?}");
    assert!(has_pair(&argv, "--user", "65532:65532"));
    assert!(has_pair(&argv, "--cap-drop", "ALL"));
    assert!(has_pair(&argv, "--security-opt", "no-new-privileges"));
    assert!(argv.iter().any(|a| a == "--pids-limit"));
    assert!(argv.iter().any(|a| a == "--memory"));
    assert!(argv.iter().any(|a| a == "--cpus"));
    assert!(has_pair(&argv, "--log-driver", "none"), "output never piles up in daemon logs");
    assert!(argv.iter().any(|a| a == "--rm"));
    assert!(argv.iter().any(|a| a == "--init"), "an init reaps zombies and forwards signals");
    assert!(has_pair(&argv, "--name", "mn-sbx-r1234"));
    assert!(has_pair(&argv, "--label", &format!("{LABEL_SANDBOX}=1")));
    assert!(has_pair(&argv, "--label", &format!("{LABEL_RUN}=r1234")));
    assert!(argv.iter().any(|a| a.starts_with(&format!("{LABEL_PROJECT}="))), "{argv:?}");
    assert!(has_pair(&argv, "--workdir", "/work"));
    for banned in ["--privileged", "--network=host", "host", "--pid", "--ipc=host", "--cap-add", "--device", "--userns=host", "-it", "-t", "--interactive"] {
        assert!(!argv.iter().any(|a| a == banned), "{banned} must never appear: {argv:?}");
    }
    assert!(!argv.iter().any(|a| a.contains("docker.sock")));
}

#[test]
fn network_is_off_unless_the_run_opts_in_and_never_host() {
    let mut req = SandboxRequest::new(vec!["node".into(), "-e".into(), "1".into()], SandboxProfile::for_stack(SandboxStack::Node));
    let (argv, _p, _r) = argv_for(&req);
    assert!(has_pair(&argv, "--network", "none"));
    req.allow_network = true;
    let (argv, _p, _r) = argv_for(&req);
    assert!(has_pair(&argv, "--network", "bridge"), "{argv:?}");
    assert!(!argv.iter().any(|a| a.contains("host")), "{argv:?}");
}

#[test]
fn the_command_is_passed_verbatim_after_the_image() {
    let cmd = vec!["sh".to_string(), "-c".to_string(), "echo \"$HOME\"; rm -rf / --no-preserve-root; $(id)".to_string(), "a b".to_string()];
    let req = SandboxRequest::new(cmd.clone(), SandboxProfile::for_stack(SandboxStack::Base));
    let (argv, _p, _r) = argv_for(&req);
    let image_at = argv.iter().position(|a| a == &image_tag(SandboxStack::Base)).expect("image in argv");
    assert_eq!(&argv[image_at + 1..], &cmd[..], "no host shell, no re-quoting");
}

#[test]
fn mounts_are_the_run_dir_and_named_cache_volumes_only() {
    let req = SandboxRequest::new(vec!["cargo".into(), "test".into()], SandboxProfile::for_stack(SandboxStack::Rust));
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "Cargo.toml", "[package]\nname = \"x\"\n");
    let run_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(run_dir.path().join("work")).unwrap();
    let p = plan(project.path(), run_dir.path(), &req, "r1").unwrap();
    let mut volumes = Vec::new();
    for m in &p.mounts {
        match m {
            Mount::Bind { source, target, read_only } => {
                assert!(source.starts_with(run_dir.path()), "bind source {source:?} outside the run dir");
                assert_eq!(target, "/work");
                assert!(!read_only);
            }
            Mount::Volume { name, target } => {
                assert!(name.starts_with("mn-cache-"), "{name}");
                assert!(target.starts_with("/cache/"), "{target}");
                volumes.push(name.clone());
            }
        }
    }
    assert!(volumes.iter().any(|v| v.ends_with("-cargo")), "{volumes:?}");
    assert!(volumes.iter().any(|v| v.ends_with("-target")), "{volumes:?}");
    // The real project is only mounted when asked, and then read-only.
    let mut ro = req.clone();
    ro.mount_project_readonly = true;
    let p = plan(project.path(), run_dir.path(), &ro, "r2").unwrap();
    let proj: Vec<_> = p.mounts.iter().filter(|m| matches!(m, Mount::Bind { target, .. } if target == "/project")).collect();
    assert_eq!(proj.len(), 1);
    assert!(matches!(proj[0], Mount::Bind { read_only: true, .. }));
}

#[test]
fn host_node_modules_are_mounted_read_only_when_present() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "package.json", "{}");
    write(project.path(), "node_modules/left-pad/index.js", "module.exports = 1;\n");
    let run_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(run_dir.path().join("work")).unwrap();
    let req = SandboxRequest::new(vec!["npm".into(), "test".into()], SandboxProfile::for_stack(SandboxStack::Node));
    let p = plan(project.path(), run_dir.path(), &req, "r3").unwrap();
    let nm: Vec<_> = p.mounts.iter().filter(|m| matches!(m, Mount::Bind { target, .. } if target == "/work/node_modules")).collect();
    assert_eq!(nm.len(), 1, "{:?}", p.mounts);
    match nm[0] {
        Mount::Bind { source, read_only, .. } => {
            assert!(read_only);
            assert_eq!(source, &project.path().join("node_modules"));
        }
        _ => unreachable!(),
    }
}

#[test]
fn selinux_hosts_relabel_the_private_run_dir_only() {
    let req = SandboxRequest::new(vec!["true".into()], SandboxProfile::for_stack(SandboxStack::Base));
    let project = tempfile::tempdir().unwrap();
    let run_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(run_dir.path().join("work")).unwrap();
    let p = plan(project.path(), run_dir.path(), &req, "r4").unwrap();
    let argv = run_argv(&p, &Flavor { kind: RuntimeKind::Docker, selinux: true });
    assert!(argv.iter().any(|a| a.ends_with(":/work:Z") || a.ends_with(":/work:rw,Z")), "{argv:?}");
}

#[test]
fn requests_are_validated() {
    let prof = SandboxProfile::for_stack(SandboxStack::Base);
    let ok = SandboxRequest::new(vec!["true".into()], prof.clone());
    ok.validate().unwrap();
    let bad = |f: &dyn Fn(&mut SandboxRequest)| {
        let mut r = ok.clone();
        f(&mut r);
        r.validate().is_err()
    };
    assert!(bad(&|r| r.command.clear()), "empty command");
    assert!(bad(&|r| r.command = vec!["a\0b".into()]), "NUL in argv");
    assert!(bad(&|r| r.env = BTreeMap::from([("A B".into(), "1".into())])), "env name");
    assert!(bad(&|r| r.env = BTreeMap::from([("HOME".into(), "/root".into())])), "reserved env");
    assert!(bad(&|r| r.workdir = Some("../outside".into())), "workdir escape");
    assert!(bad(&|r| r.workdir = Some("/abs".into())), "absolute workdir");
    assert!(bad(&|r| r.profile.limits.memory_mb = 64 * 1024 * 1024), "absurd memory");
    assert!(bad(&|r| r.profile.limits.timeout_secs = 0), "zero timeout");
    assert!(bad(&|r| r.profile.limits.pids = 0), "zero pids");
    assert!(bad(&|r| r.profile.image = "evil image; rm".into()), "image ref");
}

#[test]
fn limits_have_sane_defaults_per_stack() {
    for s in SandboxStack::all() {
        let p = SandboxProfile::for_stack(*s);
        p.limits.validate().unwrap();
        assert!(p.image.starts_with(&format!("mn-sandbox-{}:", s.as_str())), "{}", p.image);
        assert!(p.limits.timeout_secs >= 60 && p.limits.memory_mb >= 512);
    }
    let rust = SandboxProfile::for_stack(SandboxStack::Rust).limits;
    let base = SandboxProfile::for_stack(SandboxStack::Base).limits;
    assert!(rust.memory_mb > base.memory_mb && rust.timeout_secs > base.timeout_secs, "compiles get more room");
    let _ = Limits::default();
}

#[test]
fn profiles_carry_per_project_caches_and_offline_env() {
    let py = SandboxProfile::for_stack(SandboxStack::Python);
    assert!(py.caches.iter().any(|c| c.kind == "uv"), "{:?}", py.caches);
    assert_eq!(py.env.get("UV_CACHE_DIR").map(String::as_str), Some("/cache/uv"));
    let node = SandboxProfile::for_stack(SandboxStack::Node);
    assert_eq!(node.env.get("npm_config_cache").map(String::as_str), Some("/cache/npm"));
    let go = SandboxProfile::for_stack(SandboxStack::Go);
    assert_eq!(go.env.get("GOTOOLCHAIN").map(String::as_str), Some("local"), "never download toolchains");
    let rust = SandboxProfile::for_stack(SandboxStack::Rust);
    assert_eq!(rust.env.get("CARGO_HOME").map(String::as_str), Some("/cache/cargo"));
    // Offline runs tell package managers so they fail fast with clear errors.
    let req = SandboxRequest::new(vec!["cargo".into(), "test".into()], rust.clone());
    let project = tempfile::tempdir().unwrap();
    let run_dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(run_dir.path().join("work")).unwrap();
    let p = plan(project.path(), run_dir.path(), &req, "r5").unwrap();
    assert_eq!(p.env.get("CARGO_NET_OFFLINE").map(String::as_str), Some("true"));
    assert_eq!(p.env.get("HOME").map(String::as_str), Some("/tmp"));
    let mut online = req.clone();
    online.allow_network = true;
    let p = plan(project.path(), run_dir.path(), &online, "r6").unwrap();
    assert!(!p.env.contains_key("CARGO_NET_OFFLINE"));
}

#[test]
fn cache_volume_names_are_stable_readable_and_valid() {
    let a = tempfile::tempdir().unwrap();
    let proj = a.path().join("My Cool_Project!");
    std::fs::create_dir_all(&proj).unwrap();
    let n1 = cache_volume_name(&proj, "npm");
    let n2 = cache_volume_name(&proj, "npm");
    assert_eq!(n1, n2);
    assert!(n1.starts_with("mn-cache-my-cool-project-"), "{n1}");
    assert!(n1.ends_with("-npm"));
    assert!(n1.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'), "{n1}");
    let other = a.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert_ne!(cache_volume_name(&other, "npm"), n1, "different projects never share caches");
}

#[test]
fn copy_leaves_out_secrets_git_heavy_dirs_and_escaping_symlinks() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "src/app.py", "print('hi')\n");
    write(root, "README.md", "# x\n");
    write(root, ".env", "API_KEY=sk-live\n");
    write(root, ".env.local", "X=1\n");
    write(root, ".env.example", "API_KEY=\n");
    write(root, "certs/server.pem", "-----BEGIN PRIVATE KEY-----\n");
    write(root, "id_ed25519", "key\n");
    write(root, "node_modules/x/index.js", "1\n");
    write(root, "target/debug/x", "bin\n");
    write(root, ".venv/bin/python", "#!\n");
    write(root, ".maker/cache/x", "1\n");
    write(root, "run.sh", "#!/bin/sh\necho hi\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", root.join("passwd-link")).unwrap();
        std::os::unix::fs::symlink("../../outside", root.join("src/escape")).unwrap();
        std::os::unix::fs::symlink("app.py", root.join("src/inside")).unwrap();
    }
    let dest = tempfile::tempdir().unwrap();
    let work = dest.path().join("work");
    let (manifest, summary) = copy_project(root, &work, &CopyOptions::default()).unwrap();
    let mut copied: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
    copied.sort();
    #[cfg(unix)]
    assert_eq!(copied, vec![".env.example", "README.md", "run.sh", "src/app.py", "src/inside"]);
    assert!(summary.skipped_secrets.contains(&".env".to_string()) && summary.skipped_secrets.contains(&".env.local".to_string()));
    assert!(summary.skipped_secrets.contains(&"certs/server.pem".to_string()) && summary.skipped_secrets.contains(&"id_ed25519".to_string()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert!(summary.skipped_symlinks.contains(&"passwd-link".to_string()) && summary.skipped_symlinks.contains(&"src/escape".to_string()));
        assert_eq!(std::fs::read_link(work.join("src/inside")).unwrap(), Path::new("app.py"), "safe symlinks stay symlinks");
        let mode = std::fs::metadata(work.join("run.sh")).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "exec bit kept");
        assert!(mode & 0o002 != 0, "the container user (65532) can write the copy");
        let dmode = std::fs::metadata(work.join("src")).unwrap().permissions().mode();
        assert_eq!(dmode & 0o777, 0o777);
    }
    assert!(!work.join(".env").exists() && !work.join("node_modules").exists() && !work.join(".maker").exists());
    assert_eq!(summary.source, "walk");
    // Secrets can be included on request (still never .git).
    let dest2 = tempfile::tempdir().unwrap();
    let opts = CopyOptions { include_env_files: true, ..CopyOptions::default() };
    let (m2, _) = copy_project(root, &dest2.path().join("work"), &opts).unwrap();
    assert!(m2.files.contains_key(".env"));
}

#[test]
fn copy_uses_git_to_respect_gitignore() {
    if std::process::Command::new("git").arg("--version").output().is_err() {
        eprintln!("git not installed; skipping");
        return;
    }
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git").args(args).current_dir(root).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").output().unwrap();
        assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    };
    git(&["init", "-q"]);
    write(root, ".gitignore", "build/\n*.log\n");
    write(root, "src/lib.rs", "pub fn x() {}\n");
    write(root, "build/out.bin", "x\n");
    write(root, "debug.log", "x\n");
    write(root, "new_untracked.txt", "x\n");
    git(&["add", ".gitignore", "src/lib.rs"]);
    let dest = tempfile::tempdir().unwrap();
    let (manifest, summary) = copy_project(root, &dest.path().join("work"), &CopyOptions::default()).unwrap();
    let mut files: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
    files.sort();
    assert_eq!(files, vec![".gitignore", "new_untracked.txt", "src/lib.rs"]);
    assert_eq!(summary.source, "git");
}

#[test]
fn copy_refuses_projects_over_the_size_cap() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "a.bin", &"x".repeat(4096));
    write(project.path(), "b.bin", &"x".repeat(4096));
    let dest = tempfile::tempdir().unwrap();
    let opts = CopyOptions { max_total_bytes: 6000, ..CopyOptions::default() };
    let err = copy_project(project.path(), &dest.path().join("work"), &opts).unwrap_err();
    assert!(err.to_string().contains("too large"), "{err}");
}

#[test]
fn diff_reports_added_modified_and_deleted_with_text_for_review() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    write(root, "keep.txt", "same\n");
    write(root, "edit.py", "x = 1\n");
    write(root, "gone.txt", "bye\n");
    write(root, "logo.png", "\u{89}PNG\r\n\u{1a}\n\0\0\0");
    let dest = tempfile::tempdir().unwrap();
    let work = dest.path().join("work");
    let (manifest, _) = copy_project(root, &work, &CopyOptions::default()).unwrap();
    std::fs::write(work.join("edit.py"), "x = 2\n").unwrap();
    std::fs::remove_file(work.join("gone.txt")).unwrap();
    std::fs::write(work.join("added.md"), "# new\n").unwrap();
    std::fs::write(work.join("logo.png"), b"\x89PNG\r\n\x1a\n\0\0\x01").unwrap();
    std::fs::create_dir_all(work.join("node_modules/x")).unwrap();
    std::fs::write(work.join("node_modules/x/i.js"), "1").unwrap();
    std::fs::create_dir_all(work.join("__pycache__")).unwrap();
    std::fs::write(work.join("__pycache__/edit.cpython-313.pyc"), "1").unwrap();
    let diff = diff_workdir(root, &work, &manifest, &DiffOptions::default()).unwrap();
    let mut got: Vec<(&str, ChangeKind)> = diff.changes.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    got.sort_by(|a, b| a.0.cmp(b.0));
    assert_eq!(got, vec![("added.md", ChangeKind::Added), ("edit.py", ChangeKind::Modified), ("gone.txt", ChangeKind::Deleted), ("logo.png", ChangeKind::Modified)]);
    let edit = diff.changes.iter().find(|c| c.path == "edit.py").unwrap();
    assert_eq!(edit.before_text.as_deref(), Some("x = 1\n"));
    assert_eq!(edit.after_text.as_deref(), Some("x = 2\n"));
    assert_eq!(edit.before.as_ref().unwrap().sha256.len(), 64);
    let png = diff.changes.iter().find(|c| c.path == "logo.png").unwrap();
    assert!(png.binary && png.after_text.is_none());
    let gone = diff.changes.iter().find(|c| c.path == "gone.txt").unwrap();
    assert!(gone.after.is_none() && gone.before_text.as_deref() == Some("bye\n"));
    assert_eq!(diff.ignored_new, 2, "node_modules and __pycache__ are build noise");
    assert!(!diff.truncated);
}

#[test]
fn diff_notices_a_project_file_edited_during_the_run() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "a.txt", "one\n");
    let dest = tempfile::tempdir().unwrap();
    let work = dest.path().join("work");
    let (manifest, _) = copy_project(project.path(), &work, &CopyOptions::default()).unwrap();
    std::fs::write(work.join("a.txt"), "two\n").unwrap();
    std::fs::write(project.path().join("a.txt"), "user edit\n").unwrap();
    let diff = diff_workdir(project.path(), &work, &manifest, &DiffOptions::default()).unwrap();
    let c = &diff.changes[0];
    assert!(c.before_text.is_none(), "the pre-run text is gone; never show the user's new text as 'before'");
    assert!(diff.notes.iter().any(|n| n.contains("a.txt")), "{:?}", diff.notes);
}

#[test]
fn diff_caps_the_number_of_changes() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "seed.txt", "x");
    let dest = tempfile::tempdir().unwrap();
    let work = dest.path().join("work");
    let (manifest, _) = copy_project(project.path(), &work, &CopyOptions::default()).unwrap();
    for i in 0..30 {
        std::fs::write(work.join(format!("f{i:02}.txt")), "y").unwrap();
    }
    let diff = diff_workdir(project.path(), &work, &manifest, &DiffOptions { max_changes: 10, ..DiffOptions::default() }).unwrap();
    assert_eq!(diff.changes.len(), 10);
    assert!(diff.truncated);
}

#[test]
fn capped_output_keeps_the_head_and_the_tail() {
    let mut out = CappedOutput::new(1000);
    for i in 0..10_000 {
        out.push(format!("line {i}\n").as_bytes());
    }
    let o = out.finish();
    assert!(o.truncated);
    assert!(o.total_bytes > 50_000);
    assert!(o.text.starts_with("line 0\n"), "{}", &o.text[..40]);
    assert!(o.text.trim_end().ends_with("line 9999"), "{}", &o.text[o.text.len() - 40..]);
    assert!(o.text.contains("bytes omitted"));
    assert!(o.text.len() < 1200);
    let mut small = CappedOutput::new(1000);
    small.push(b"ok\n");
    let s = small.finish();
    assert_eq!((s.text.as_str(), s.truncated, s.total_bytes), ("ok\n", false, 3));
    // Invalid UTF-8 and colour codes do not break the text.
    let mut weird = CappedOutput::new(100);
    weird.push(b"\x1b[31mred\x1b[0m \xff\xfe end\n");
    let w = weird.finish();
    assert!(w.text.contains("red") && w.text.contains("end") && !w.text.contains('\u{1b}'), "{:?}", w.text);
}

#[test]
fn a_missing_runtime_is_explained() {
    let empty = tempfile::tempdir().unwrap();
    let status = detect_runtime_in(empty.path().as_os_str());
    match &status {
        RuntimeStatus::NotInstalled { explanation } => {
            assert!(explanation.contains("Docker") && explanation.contains("Podman"), "{explanation}");
        }
        other => panic!("expected NotInstalled, got {other:?}"),
    }
    assert!(status.explanation().is_some());
    assert!(status.runtime().is_none());
}

#[cfg(unix)]
#[test]
fn a_runtime_without_a_daemon_is_explained() {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let fake = bin.path().join("docker");
    std::fs::write(&fake, "#!/bin/sh\necho 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    match detect_runtime_in(bin.path().as_os_str()) {
        RuntimeStatus::NotRunning { explanation, .. } => assert!(explanation.contains("daemon"), "{explanation}"),
        other => panic!("expected NotRunning, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn the_scratch_dir_must_be_a_private_directory_we_own() {
    use mn_containers::sandbox::{private_dir, RunOptions};
    use std::os::unix::fs::PermissionsExt;
    let base = tempfile::tempdir().unwrap();
    let fresh = base.path().join("mn-sandbox-test");
    private_dir(&fresh).unwrap();
    assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o700);
    private_dir(&fresh).unwrap();
    // A symlink planted where the scratch dir should be (another user's
    // /tmp trick) is refused, not followed.
    let elsewhere = base.path().join("attacker-dir");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let planted = base.path().join("planted");
    std::os::unix::fs::symlink(&elsewhere, &planted).unwrap();
    let err = private_dir(&planted).unwrap_err();
    assert!(err.to_string().contains("not a private folder"), "{err}");
    // A plain file there is refused too.
    let file = base.path().join("file");
    std::fs::write(&file, "x").unwrap();
    assert!(private_dir(&file).is_err());
    // The default scratch dir is per user.
    let d = RunOptions::default().scratch_dir;
    assert!(d.file_name().unwrap().to_string_lossy().starts_with("mn-sandbox-"), "{d:?}");
}
