//! Acceptance tests for stack detection from project files.

use mn_containers::detect::{detect, StackKind};
use mn_containers::sandbox::SandboxStack;
use mn_containers::templates::{render, NodePackageManager, Pins, PythonDeps, PythonEntry, PythonInstaller, TemplateId, TemplateParams};
use std::path::Path;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn node_server_with_npm_lockfile() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "package.json", r#"{"name":"api","main":"server.js","scripts":{"start":"node server.js"},"dependencies":{"express":"^4"}}"#);
    write(d.path(), "package-lock.json", "{}");
    let det = detect(d.path());
    let s = det.primary().expect("a stack");
    assert_eq!(s.kind, StackKind::Node);
    assert_eq!(s.dir, "");
    assert_eq!(s.package_manager.as_deref(), Some("npm"));
    assert_eq!(s.entry.as_deref(), Some("server.js"));
    assert!(s.evidence.iter().any(|e| e == "package.json") && s.evidence.iter().any(|e| e == "package-lock.json"));
    assert_eq!(s.sandbox, Some(SandboxStack::Node));
    let params = s.suggested.clone().expect("a template suggestion");
    assert_eq!(params.id(), TemplateId::Node);
    render(&params, &Pins::new()).expect("the suggestion renders");
}

#[test]
fn pnpm_and_native_addons_are_noticed() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "package.json", r#"{"name":"api","scripts":{"start":"node dist/main.js","build":"tsc"},"dependencies":{"fastify":"^5","better-sqlite3":"^11"}}"#);
    write(d.path(), "pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
    let det = detect(d.path());
    let s = det.primary().unwrap();
    assert_eq!(s.package_manager.as_deref(), Some("pnpm"));
    match s.suggested.clone().unwrap() {
        TemplateParams::Node(n) => {
            assert_eq!(n.package_manager, NodePackageManager::Pnpm);
            assert_eq!(n.build_script.as_deref(), Some("build"));
            assert_eq!(n.entry, vec!["dist/main.js".to_string()]);
            assert!(n.native_addons, "better-sqlite3 needs a compiler fallback");
            assert_eq!(n.allow_scripts, vec!["better-sqlite3".to_string()], "and its install script, nothing else");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_vite_frontend_is_a_static_site_with_a_build() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "package.json", r#"{"name":"web","scripts":{"dev":"vite","build":"vite build"},"devDependencies":{"vite":"^6","react":"^19"}}"#);
    let det = detect(d.path());
    let s = det.primary().unwrap();
    assert_eq!(s.kind, StackKind::StaticSite);
    match s.suggested.clone().unwrap() {
        TemplateParams::StaticSite(p) => {
            let b = p.build.expect("built with node");
            assert_eq!((b.script.as_str(), b.output.as_str()), ("build", "dist"));
            assert!(p.spa);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(s.sandbox, Some(SandboxStack::Node), "tests of a frontend run with node");
}

#[test]
fn python_with_requirements_or_uv_lock() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "requirements.txt", "fastapi>=0.110\nuvicorn>=0.29\n");
    write(d.path(), "app.py", "from fastapi import FastAPI\napp = FastAPI()\n");
    let det = detect(d.path());
    let s = det.primary().unwrap();
    assert_eq!(s.kind, StackKind::Python);
    assert_eq!(s.package_manager.as_deref(), Some("pip"));
    assert_eq!(s.port, Some(8000), "FastAPI apps default to 8000");
    match s.suggested.clone().unwrap() {
        TemplateParams::Python(p) => {
            assert!(matches!(p.deps, PythonDeps::Requirements { ref file } if file == "requirements.txt"));
            assert!(matches!(p.entry, PythonEntry::Command { ref program, .. } if program == "uvicorn"), "{:?}", p.entry);
        }
        other => panic!("{other:?}"),
    }
    let u = tempfile::tempdir().unwrap();
    write(u.path(), "pyproject.toml", "[project]\nname = \"tool\"\nversion = \"0.1.0\"\n");
    write(u.path(), "uv.lock", "version = 1\n");
    let s = detect(u.path()).primary().cloned().unwrap();
    assert_eq!(s.package_manager.as_deref(), Some("uv"));
    match s.suggested.unwrap() {
        TemplateParams::Python(p) => {
            assert_eq!(p.installer, PythonInstaller::Uv);
            assert_eq!(p.deps, PythonDeps::Project);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(s.sandbox, Some(SandboxStack::Python));
}

#[test]
fn rust_reads_the_package_and_bin_names() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "Cargo.toml", "[package]\nname = \"inventory-server\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"inv\"\npath = \"src/main.rs\"\n");
    write(d.path(), "src/main.rs", "fn main() {}\n");
    let s = detect(d.path()).primary().cloned().unwrap();
    assert_eq!(s.kind, StackKind::Rust);
    assert_eq!(s.name.as_deref(), Some("inventory-server"));
    match s.suggested.unwrap() {
        TemplateParams::Rust(r) => assert_eq!(r.bin, "inv"),
        other => panic!("{other:?}"),
    }
    assert_eq!(s.sandbox, Some(SandboxStack::Rust));
}

#[test]
fn go_finds_the_main_package() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "go.mod", "module example.com/acme/svc\n\ngo 1.26\n");
    write(d.path(), "cmd/svc/main.go", "package main\nfunc main() {}\n");
    let s = detect(d.path()).primary().cloned().unwrap();
    assert_eq!(s.kind, StackKind::Go);
    match s.suggested.unwrap() {
        TemplateParams::Go(g) => {
            assert_eq!(g.main_package, "./cmd/svc");
            assert_eq!(g.bin, "svc");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn plain_html_is_a_static_site_without_a_build() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "index.html", "<!doctype html><title>x</title>");
    let s = detect(d.path()).primary().cloned().unwrap();
    assert_eq!(s.kind, StackKind::StaticSite);
    match s.suggested.unwrap() {
        TemplateParams::StaticSite(p) => assert!(p.build.is_none()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn platformio_recommends_the_host_toolchain() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "platformio.ini", "[env:esp32dev]\nplatform = espressif32\nboard = esp32dev\nframework = arduino\n");
    write(d.path(), "src/main.cpp", "void setup(){} void loop(){}\n");
    let s = detect(d.path()).primary().cloned().unwrap();
    assert_eq!(s.kind, StackKind::PlatformIO);
    assert!(s.suggested.is_none(), "no container template for firmware");
    assert!(s.sandbox.is_none(), "no default sandbox for firmware builds");
    let advice = s.advice.expect("explains why");
    assert!(advice.contains("host toolchain"), "{advice}");
}

#[test]
fn deno_and_bun_are_recognised() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "deno.json", r#"{"tasks":{"start":"deno run --allow-net main.ts"}}"#);
    write(d.path(), "main.ts", "Deno.serve(() => new Response('hi'));\n");
    assert_eq!(detect(d.path()).primary().unwrap().kind, StackKind::Deno);
    let b = tempfile::tempdir().unwrap();
    write(b.path(), "package.json", r#"{"name":"x","module":"index.ts","dependencies":{"hono":"^4"}}"#);
    write(b.path(), "bun.lock", "{}");
    let s = detect(b.path()).primary().cloned().unwrap();
    assert_eq!(s.kind, StackKind::Bun);
    assert_eq!(s.suggested.unwrap().id(), TemplateId::Bun);
}

#[test]
fn ui_builder_pairs_are_found_one_level_down() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "README.md", "# pair\n");
    write(d.path(), "web/package.json", r#"{"name":"web","scripts":{"build":"tsc --noEmit && vite build"},"devDependencies":{"vite":"^6"}}"#);
    write(d.path(), "server/package.json", r#"{"name":"x-server","type":"module","scripts":{"start":"node server.js"},"dependencies":{"express":"^4","better-sqlite3":"^11"}}"#);
    write(d.path(), "node_modules/junk/package.json", "{}");
    let det = detect(d.path());
    let mut found: Vec<(String, StackKind)> = det.stacks.iter().map(|s| (s.dir.clone(), s.kind)).collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(found, vec![("server".to_string(), StackKind::Node), ("web".to_string(), StackKind::StaticSite)]);
}

#[test]
fn an_empty_folder_falls_back_to_the_base_sandbox() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "notes.txt", "hello\n");
    let det = detect(d.path());
    assert!(det.primary().is_none());
    assert_eq!(det.sandbox_stack(), SandboxStack::Base);
}

#[test]
fn malformed_manifests_do_not_panic() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "package.json", "{not json");
    write(d.path(), "Cargo.toml", "[package\nname=");
    let det = detect(d.path());
    assert!(det.stacks.iter().any(|s| s.kind == StackKind::Node));
    assert!(det.stacks.iter().any(|s| s.kind == StackKind::Rust));
}
