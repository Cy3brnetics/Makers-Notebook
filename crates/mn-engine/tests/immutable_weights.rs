//! Acceptance tests for the immutable core: model weights are hashed and made
//! read-only once verified, checked before every load, refused when they
//! change until the user re-approves, and never writable by tools or agents.
//! Everything runs in temporary folders; no real model is touched.
#![cfg(unix)]

use mn_engine::integrity::{self, LoadVerdict};
use mn_engine::library;
use mn_engine::server::{ServerSupervisor, StartRequest};
use mn_engine::store::{self, ImportCandidate, ModelEntry, ModelSource};
use mn_engine::{EngineDir, ServerStatus};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

const MIB: usize = 1024 * 1024;

fn pattern(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + seed as usize) % 251) as u8).collect()
}

fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn put(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// What a tool or agent with write access would have to do to change sealed weights.
fn tamper(path: &Path, offset: usize) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut data = fs::read(path).unwrap();
    data[offset] ^= 0xff;
    fs::write(path, &data).unwrap();
}

#[test]
fn verified_install_is_hashed_sealed_and_checked_before_load() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let rel = "unsloth/Tiny-GGUF/Tiny-Q4_K_M.gguf";
    let path = dir.model_path(rel);
    let data = pattern(3 * MIB + 123, 1);
    put(&path, &data);

    let rec = integrity::record_install(&dir, library::DEFAULT_LIBRARY_ID, rel, &path, None, true).unwrap();
    assert_eq!(rec.sha256, sha(&data));
    assert_eq!(rec.bytes, data.len() as u64);
    assert!(rec.sealed);
    assert_eq!(mode(&path), 0o444, "weights in the app's own library become read-only");
    assert_eq!(integrity::check_before_load(&dir, library::DEFAULT_LIBRARY_ID, rel, &path).unwrap(), LoadVerdict::Verified);

    tamper(&path, 100);
    let err = integrity::check_before_load(&dir, library::DEFAULT_LIBRARY_ID, rel, &path).unwrap_err();
    assert!(err.contains("changed") && err.contains("re-approve"), "{err}");
    // The refusal names where the button lives: Models column, the model's Integrity row.
    assert!(err.contains("Models column") && err.contains("Integrity") && err.contains("Re-approve"), "{err}");
    assert!(integrity::check_before_load(&dir, library::DEFAULT_LIBRARY_ID, rel, &path).is_err(), "never silently re-recorded");

    let again = integrity::reapprove(&dir, library::DEFAULT_LIBRARY_ID, rel, &path).unwrap();
    assert_eq!(again.sha256, sha(&fs::read(&path).unwrap()));
    assert!(again.approved_ms.is_some());
    assert_eq!(mode(&path), 0o444, "re-approval seals again");
    assert_eq!(integrity::check_before_load(&dir, library::DEFAULT_LIBRARY_ID, rel, &path).unwrap(), LoadVerdict::Verified);
}

#[test]
fn files_in_libraries_the_app_does_not_own_are_hashed_but_never_chmodded() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let ext = tmp.path().join("lmstudio/models/acme/Model-GGUF/model-Q4.gguf");
    put(&ext, &pattern(2 * MIB, 2));
    fs::set_permissions(&ext, fs::Permissions::from_mode(0o640)).unwrap();
    let rec = integrity::record_install(&dir, "lmstudio", "acme/Model-GGUF/model-Q4.gguf", &ext, None, false).unwrap();
    assert!(!rec.sealed);
    assert_eq!(rec.sha256.len(), 64);
    assert_eq!(mode(&ext), 0o640, "external files keep their permissions");

    // A model indexed in place and never recorded: recorded on first load, not chmodded.
    let other = tmp.path().join("lmstudio/models/acme/Other-GGUF/other.gguf");
    put(&other, &pattern(MIB + 7, 3));
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    let v = integrity::check_before_load(&dir, "lmstudio", "acme/Other-GGUF/other.gguf", &other).unwrap();
    assert_eq!(v, LoadVerdict::FirstSeen);
    assert_eq!(mode(&other), 0o600);
    assert_eq!(integrity::check_before_load(&dir, "lmstudio", "acme/Other-GGUF/other.gguf", &other).unwrap(), LoadVerdict::Verified);
    tamper(&other, MIB + 3);
    assert!(integrity::check_before_load(&dir, "lmstudio", "acme/Other-GGUF/other.gguf", &other).is_err());
}

#[test]
fn a_touch_without_content_change_is_accepted_after_a_full_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let rel = "a/b/touched.gguf";
    let path = dir.model_path(rel);
    put(&path, &pattern(2 * MIB + 5, 4));
    integrity::record_install(&dir, "default", rel, &path, None, true).unwrap();
    let later = SystemTime::now() + Duration::from_secs(3600);
    fs::File::open(&path).unwrap().set_modified(later).unwrap();
    assert_eq!(integrity::check_before_load(&dir, "default", rel, &path).unwrap(), LoadVerdict::Verified);
    let rec = integrity::records(&dir).unwrap().into_iter().find(|r| r.rel == rel).unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
    assert_eq!(rec.mtime_ms, mtime, "the record follows the new timestamp");
}

#[test]
fn full_check_on_demand_catches_what_the_fast_check_cannot_see() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let rel = "a/b/middle.gguf";
    let path = dir.model_path(rel);
    put(&path, &pattern(4 * MIB, 5));
    integrity::record_install(&dir, "default", rel, &path, None, true).unwrap();
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    // Change one byte in the middle (outside the first and last MiB) and put the timestamp back.
    tamper(&path, 2 * MIB);
    fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(mtime).unwrap();
    assert_eq!(integrity::check_before_load(&dir, "default", rel, &path).unwrap(), LoadVerdict::Verified, "size, mtime and both ends match");
    let full = integrity::verify_full(&dir, "default", rel, &path).unwrap();
    assert!(!full.ok);
    assert_ne!(full.actual, full.recorded);
    let err = integrity::check_before_load(&dir, "default", rel, &path).unwrap_err();
    assert!(err.contains("re-approve"), "a failed full check sticks: {err}");
}

#[test]
fn tools_and_agents_can_never_write_engine_or_model_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let project = tmp.path().join("projects/rover");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::create_dir_all(project.join("models")).unwrap();
    fs::create_dir_all(dir.models_dir()).unwrap();
    // The user registered a model library that lives inside a project.
    let mut lib = library::default_library(&dir);
    lib.id = "project-models".into();
    lib.name = "Project models".into();
    lib.path = project.join("models").canonicalize().unwrap();
    lib.preferred_for_new = false;
    library::save_libraries(&dir, &[library::default_library(&dir), lib]).unwrap();

    let refused = [
        dir.model_path("unsloth/X-GGUF/x.gguf"),
        dir.root().join("settings.json"),
        dir.runtime_bin("b1", "vulkan"),
        project.join("models/new.gguf"),
        project.join("src/../models/sneaky.gguf"),
    ];
    for p in &refused {
        let e = integrity::check_agent_write(&dir, p).unwrap_err();
        assert!(e.contains("model") || e.contains("engine"), "{}: {e}", p.display());
    }
    std::os::unix::fs::symlink(dir.models_dir(), project.join("weights")).unwrap();
    assert!(integrity::check_agent_write(&dir, &project.join("weights/evil.gguf")).is_err(), "through a symlink");
    assert!(integrity::check_agent_write(&dir, &project.join("src/motor.cpp")).is_ok());
    assert!(integrity::check_agent_write(&dir, &project.join("src/new/deeper/file.cpp")).is_ok());
    let roots = integrity::protected_roots(&dir);
    assert!(roots.contains(&dir.root().canonicalize().unwrap()), "{roots:?}");
    assert!(roots.contains(&project.join("models").canonicalize().unwrap()), "{roots:?}");
}

#[test]
fn import_records_and_seals_and_reimport_and_delete_still_work() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let src = tmp.path().join("cache/acme/Tiny-GGUF/Tiny-Q4.gguf");
    let data = pattern(2 * MIB + 99, 6);
    put(&src, &data);
    let cand = ImportCandidate {
        id: "Tiny:Q4".into(),
        repo: "acme/Tiny-GGUF".into(),
        file: "Tiny-Q4.gguf".into(),
        path: src.clone(),
        bytes: data.len() as u64,
        mmproj_path: None,
        origin: "llama.cpp".into(),
    };
    let e = store::import_candidate(&dir, &cand, false).unwrap();
    let path = dir.model_path(&e.path);
    assert_eq!(mode(&path), 0o444);
    assert_eq!(mode(&src), 0o644, "the source cache is not ours");
    let rec = integrity::records(&dir).unwrap().into_iter().find(|r| r.rel == e.path).unwrap();
    assert_eq!(rec.sha256, sha(&data));
    store::import_candidate(&dir, &cand, false).expect("re-importing over a sealed copy works");
    store::delete_model(&dir, &e.id).unwrap();
    assert!(!path.exists());
    assert!(integrity::records(&dir).unwrap().iter().all(|r| r.rel != e.path), "deleting forgets the record");
}

#[test]
fn the_supervisor_refuses_to_load_changed_weights() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = EngineDir::new(tmp.path().join("engine"));
    let rel = "acme/Tiny-GGUF/Tiny-Q4.gguf";
    let path = dir.model_path(rel);
    let data = pattern(MIB + 1, 7);
    put(&path, &data);
    store::upsert_entry(
        &dir,
        ModelEntry {
            id: "Tiny:Q4".into(),
            path: rel.into(),
            bytes: data.len() as u64,
            sha256: sha(&data),
            source: ModelSource::Hf,
            repo: "acme/Tiny-GGUF".into(),
            file: "Tiny-Q4.gguf".into(),
            mmproj: None,
            added_ms: 0,
        },
    )
    .unwrap();
    integrity::record_install(&dir, library::DEFAULT_LIBRARY_ID, rel, &path, Some(&sha(&data)), true).unwrap();
    tamper(&path, 10);
    let sup = ServerSupervisor::new();
    let err = sup.start_request(&dir, &StartRequest::new("Tiny:Q4")).unwrap_err();
    assert!(err.contains("re-approve"), "{err}");
    assert!(matches!(sup.status(), ServerStatus::Failed { .. }));
}
