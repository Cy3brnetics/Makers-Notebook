use mn_cad::deps::collect_revision;
use mn_vcs::adapter::{self, CommitScope, Engine};
use std::fs;

#[test]
fn git_revision_dependencies() {
    fixture(Engine::Git);
}

#[test]
fn jj_revision_dependencies() {
    if std::process::Command::new("jj")
        .arg("--version")
        .output()
        .is_ok()
    {
        fixture(Engine::Jj);
    }
}

#[test]
fn fossil_revision_dependencies() {
    if std::process::Command::new("fossil")
        .arg("version")
        .output()
        .is_ok()
    {
        fixture(Engine::Fossil);
    }
}

fn fixture(engine: Engine) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    adapter::init(root, engine).unwrap();
    let vcs = adapter::open_as(root, engine).unwrap();
    fs::create_dir_all(root.join("cad/parts")).unwrap();
    fs::create_dir_all(root.join(".maker/libraries")).unwrap();
    for (path, text) in [
        ("cad/model.scad", "include <parts/outer.scad>"),
        (
            "cad/parts/outer.scad",
            "use <../old.scad>\ninclude <lib.scad>",
        ),
        ("cad/old.scad", "cube(1);"),
        (".maker/libraries/lib.scad", "sphere(1);"),
        ("missing.scad", "include <later.scad>"),
        ("escape.scad", "use <../outside.scad>"),
    ] {
        fs::write(root.join(path), text).unwrap();
    }
    if engine == Engine::Fossil {
        vcs.stage(&[".maker/libraries/lib.scad".into()]).unwrap();
    }
    let rev = vcs.commit("models", &CommitScope::All).unwrap();
    fs::write(root.join("cad/parts/outer.scad"), "cube(9);").unwrap();
    fs::remove_file(root.join("cad/old.scad")).unwrap();
    fs::write(root.join("later.scad"), "sphere(5);").unwrap();
    vcs.commit("changed dependencies", &CommitScope::All)
        .unwrap();
    let bundle = |main| {
        collect_revision(main, &[], |p| {
            vcs.file_at(p, Some(&rev)).map_err(|e| e.to_string())
        })
    };
    let old = bundle("cad/model.scad").unwrap();
    assert_eq!(old.files["/project/cad/old.scad"], b"cube(1);");
    assert_eq!(old.files["/lib0/lib.scad"], b"sphere(1);");
    assert!(bundle("missing.scad")
        .unwrap_err()
        .contains("missing revision dependency later.scad"));
    assert!(bundle("escape.scad").unwrap_err().contains("outside root"));
    assert_eq!(
        fs::read(root.join("cad/parts/outer.scad")).unwrap(),
        b"cube(9);"
    );
    assert!(!root.join("cad/old.scad").exists());
}

#[cfg(unix)]
#[test]
fn installed_library_cannot_follow_symlink_outside_its_root() {
    let lib = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), lib.path().join("part.scad")).unwrap();
    let result = collect_revision("model.scad", &[lib.path().into()], |p| {
        Ok((p == "model.scad").then(|| b"use <part.scad>".to_vec()))
    });
    assert!(result.unwrap_err().contains("library dependency outside root"));
}
