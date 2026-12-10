//! Acceptance tests for the hard-coded Wolfi templates: deterministic
//! rendering from typed params, every template passes the built-in linter
//! once pinned, and params cannot inject Dockerfile instructions.

use mn_containers::dockerfile::parse;
use mn_containers::lint::{lint, Severity};
use mn_containers::templates::{
    catalog, render, render_declarative, ApiProxy, FrontendBuild, GoParams, NodePackageManager, NodeParams, Pins, PythonDeps, PythonEntry, PythonInstaller, PythonParams, RustLinkage, RustParams, SiteBuild, StaticSiteParams, TemplateId, TemplateKind,
    TemplateParams, GLIBC_DYNAMIC, IMAGES, STATIC, WOLFI_BASE,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fake_pins() -> Pins {
    IMAGES.iter().enumerate().map(|(i, img)| (img.to_string(), format!("sha256:{:064x}", i + 1))).collect()
}

fn all_defaults() -> Vec<TemplateParams> {
    TemplateId::all().iter().map(|id| TemplateParams::defaults(*id)).collect()
}

/// Variants that exercise the optional parts of each template.
fn variants() -> Vec<(&'static str, TemplateParams)> {
    let mut out: Vec<(&'static str, TemplateParams)> = all_defaults().into_iter().map(|p| (p.id().as_str(), p)).collect();
    let pnpm = NodeParams { package_manager: NodePackageManager::Pnpm, build_script: Some("build".into()), entry: vec!["dist/index.js".into()], port: Some(8080), ..NodeParams::default() };
    out.push(("node-pnpm-build", TemplateParams::Node(pnpm)));
    let pair = NodeParams {
        app_dir: Some("server".into()),
        frontend: Some(FrontendBuild { dir: "web".into(), script: "build".into(), output: "dist".into(), package_manager: NodePackageManager::Npm }),
        native_addons: true,
        allow_scripts: vec!["better-sqlite3".into()],
        data_dir: Some("/data".into()),
        env: BTreeMap::from([("DB_PATH".to_string(), "/data/app.db".to_string()), ("HOST".to_string(), "0.0.0.0".to_string())]),
        port: Some(3001),
        ..NodeParams::default()
    };
    out.push(("node-pair", TemplateParams::Node(pair)));
    let pnpm_native = NodeParams { package_manager: NodePackageManager::Pnpm, native_addons: true, allow_scripts: vec!["better-sqlite3".into()], ..NodeParams::default() };
    out.push(("node-pnpm-native", TemplateParams::Node(pnpm_native)));
    let pip = PythonParams { installer: PythonInstaller::Pip, deps: PythonDeps::Project, entry: PythonEntry::Module { module: "myapp".into(), args: vec![] }, compilers: true, ..PythonParams::default() };
    out.push(("python-pip-project", TemplateParams::Python(pip)));
    let fastapi = PythonParams {
        entry: PythonEntry::Command { program: "uvicorn".into(), args: vec!["app:app".into(), "--host".into(), "0.0.0.0".into(), "--port".into(), "8000".into()] },
        data_dir: Some("/data".into()),
        data_links: vec!["app.db".into()],
        health_path: Some("/api/state".into()),
        ..PythonParams::default()
    };
    out.push(("python-fastapi", TemplateParams::Python(fastapi)));
    let glibc = RustParams { linkage: RustLinkage::Glibc, health_cmd: Some(vec!["/usr/local/bin/app".into(), "healthcheck".into()]), ..RustParams::default() };
    out.push(("rust-glibc", TemplateParams::Rust(glibc)));
    let site = StaticSiteParams {
        build: Some(SiteBuild { node_major: 24, package_manager: NodePackageManager::Npm, script: "build".into(), output: "dist".into() }),
        spa: true,
        api_proxy: Some(ApiProxy { path: "/api".into(), upstream: "api:8000".into() }),
        ..StaticSiteParams::default()
    };
    out.push(("static-built-proxy", TemplateParams::StaticSite(site)));
    out
}

fn final_stage_text(dockerfile: &str) -> String {
    let df = parse(dockerfile);
    let last = df.stages.last().expect("a stage");
    df.instructions[last.first..=last.last].iter().map(|i| format!("{} {}", i.keyword, i.args)).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_catalog_lists_every_template_with_metadata() {
    let cat = catalog();
    assert_eq!(cat.len(), TemplateId::all().len());
    for t in &cat {
        assert!(!t.name.is_empty() && !t.summary.is_empty(), "{:?}", t.id);
        assert_eq!(t.defaults.id(), t.id);
        assert!(t.builder_image.starts_with("cgr.dev/chainguard/"), "{:?} builds on Wolfi", t.id);
        assert!(t.runtime_image.starts_with("cgr.dev/chainguard/"), "{:?} runs on Chainguard/Wolfi", t.id);
    }
    let apps: Vec<&str> = cat.iter().filter(|t| t.kind == TemplateKind::App).map(|t| t.id.as_str()).collect();
    assert_eq!(apps, vec!["node", "python", "rust", "go", "static-site", "bun", "deno"]);
    let sandboxes = cat.iter().filter(|t| t.kind == TemplateKind::Sandbox).count();
    assert_eq!(sandboxes, 5, "base, python, node, rust, go");
}

#[test]
fn rendering_is_deterministic() {
    for (label, p) in variants() {
        let a = render(&p, &Pins::new()).unwrap_or_else(|e| panic!("{label}: {e}"));
        let b = render(&p, &Pins::new()).unwrap();
        assert_eq!(a, b, "{label}");
        let pinned_a = render(&p, &fake_pins()).unwrap();
        let pinned_b = render(&p, &fake_pins()).unwrap();
        assert_eq!(pinned_a, pinned_b, "{label}");
        // The same params through JSON (what the app sends) give the same bytes.
        let json = serde_json::to_string(&p).unwrap();
        let back: TemplateParams = serde_json::from_str(&json).unwrap();
        assert_eq!(render(&back, &Pins::new()).unwrap(), a, "{label} round-trips through JSON");
    }
}

#[test]
fn partial_json_params_take_defaults() {
    let p: TemplateParams = serde_json::from_str(r#"{"template":"node","port":8080}"#).unwrap();
    match &p {
        TemplateParams::Node(n) => {
            assert_eq!(n.port, Some(8080));
            assert_eq!(n.node_major, NodeParams::default().node_major);
        }
        other => panic!("{other:?}"),
    }
    render(&p, &Pins::new()).unwrap();
}

#[test]
fn pinned_templates_pass_the_linter() {
    for (label, p) in variants() {
        let r = render(&p, &fake_pins()).unwrap();
        for f in r.files.iter().filter(|f| f.path.ends_with("Dockerfile")) {
            let report = lint(&f.text);
            let serious: Vec<_> = report.findings.iter().filter(|x| x.severity != Severity::Info).collect();
            assert!(serious.is_empty(), "{label}/{}: {serious:#?}\n{}", f.path, f.text);
            // The only advisory a template may carry: no HEALTHCHECK where the
            // final image has nothing that could run one (static binaries,
            // the static site server) and the user gave no health command.
            for x in &report.findings {
                assert_eq!(x.rule, "no-healthcheck", "{label}: unexpected advisory {x:?}");
            }
            assert!(report.passes());
        }
    }
}

#[test]
fn unpinned_templates_only_ask_to_be_pinned() {
    for (label, p) in variants() {
        let r = render(&p, &Pins::new()).unwrap();
        let text = r.dockerfile();
        let report = lint(text);
        let warnings: Vec<_> = report.findings.iter().filter(|x| x.severity != Severity::Info).collect();
        assert!(!warnings.is_empty(), "{label}: unpinned output must remind to pin");
        assert!(warnings.iter().all(|x| x.rule == "unpinned-image" && x.severity == Severity::Warning), "{label}: {warnings:#?}");
        // One reminder per image reference in the file.
        let refs = parse(text).stages.iter().filter(|s| s.base.starts_with("cgr.dev/")).count();
        assert_eq!(warnings.len(), refs, "{label}");
        assert_eq!(report.count(Severity::Error), 0);
    }
}

#[test]
fn pins_are_written_as_tag_at_digest() {
    let p = TemplateParams::defaults(TemplateId::Node);
    let r = render(&p, &fake_pins()).unwrap();
    let text = r.dockerfile();
    assert!(text.contains(&format!("FROM {WOLFI_BASE}@sha256:{:064x}", 1)), "{text}");
    assert!(text.contains(&format!("FROM {STATIC}@sha256:{:064x}", 2)), "{text}");
    assert_eq!(r.images, vec![WOLFI_BASE.to_string(), STATIC.to_string()]);
    let glibc = render(&TemplateParams::Rust(RustParams { linkage: RustLinkage::Glibc, ..RustParams::default() }), &fake_pins()).unwrap();
    assert!(glibc.dockerfile().contains(&format!("FROM {GLIBC_DYNAMIC}@sha256:{:064x}", 3)));
    // A bad digest in the pin map is refused rather than written.
    let mut bad = Pins::new();
    bad.insert(WOLFI_BASE.to_string(), "sha256:nothex".into());
    assert!(render(&p, &bad).is_err());
}

#[test]
fn final_images_are_nonroot_shell_less_and_exec_form() {
    for (label, p) in variants() {
        let r = render(&p, &fake_pins()).unwrap();
        let text = r.dockerfile();
        assert!(text.starts_with("# syntax=docker/dockerfile:1\n"), "{label}");
        let df = parse(text);
        let last = df.stages.last().unwrap();
        let fin = &df.instructions[last.first..=last.last];
        let users: Vec<&str> = fin.iter().filter(|i| i.keyword == "USER").map(|i| i.args.as_str()).collect();
        assert_eq!(users, vec!["65532:65532"], "{label}");
        assert!(!text.contains("ADD "), "{label}: COPY only");
        assert!(!text.contains("curl") && !text.contains("wget"), "{label}: no downloaders");
        for i in fin.iter().filter(|i| matches!(i.keyword.as_str(), "CMD" | "ENTRYPOINT")) {
            assert!(i.exec.is_some(), "{label}: {} must be exec form", i.keyword);
        }
        let fin_text = final_stage_text(text);
        if p.id().kind() == TemplateKind::App {
            assert!(last.base.starts_with(STATIC) || last.base.starts_with(GLIBC_DYNAMIC), "{label}: app images run on static or glibc-dynamic, got {}", last.base);
            assert!(!fin.iter().any(|i| i.keyword == "RUN"), "{label}: no RUN in a shell-less final stage");
            for label_key in ["org.opencontainers.image.title", "org.opencontainers.image.description", "org.opencontainers.image.base.name", "dev.makersnotebook.template"] {
                assert!(fin_text.contains(label_key), "{label}: missing label {label_key}");
            }
        } else {
            assert!(last.base.starts_with(WOLFI_BASE), "{label}: sandboxes are Wolfi toolchains");
        }
    }
}

#[test]
fn ports_healthchecks_and_data_dirs_follow_params() {
    let n = NodeParams { port: Some(4321), health_path: Some("/healthz".into()), data_dir: Some("/data".into()), ..NodeParams::default() };
    let text = render(&TemplateParams::Node(n), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("EXPOSE 4321"), "{text}");
    assert!(text.contains("ENV PORT=4321") || text.contains("PORT=\"4321\""), "{text}");
    assert!(text.contains("HEALTHCHECK") && text.contains("/healthz"), "{text}");
    assert!(text.contains("VOLUME [\"/data\"]"), "{text}");
    let none = NodeParams { port: None, ..NodeParams::default() };
    let text = render(&TemplateParams::Node(none), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(!text.contains("EXPOSE") && !text.contains("HEALTHCHECK"), "no port, no probe: {text}");
    // Python data links point into the data dir and are made in the build stage.
    let py = PythonParams { data_dir: Some("/data".into()), data_links: vec!["app.db".into()], ..PythonParams::default() };
    let text = render(&TemplateParams::Python(py), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("ln -s /data/app.db /app/app.db"), "{text}");
}

#[test]
fn only_listed_packages_may_run_install_scripts() {
    // npm 12 and pnpm 11 block dependency install scripts by default; native
    // addons (better-sqlite3) need theirs, and nothing else gets to run.
    let npm = NodeParams { native_addons: true, allow_scripts: vec!["better-sqlite3".into(), "@serialport/bindings-cpp".into()], ..NodeParams::default() };
    let text = render(&TemplateParams::Node(npm), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("allow-scripts=better-sqlite3,@serialport/bindings-cpp") && text.contains("--userconfig /tmp/npm-allow"), "{text}");
    assert!(!text.contains("dangerously-allow-all-scripts"), "{text}");
    let pnpm = NodeParams { package_manager: NodePackageManager::Pnpm, allow_scripts: vec!["better-sqlite3".into()], ..NodeParams::default() };
    let text = render(&TemplateParams::Node(pnpm), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("[ -f pnpm-workspace.yaml ] || printf") && text.contains("allowBuilds:") && text.contains("better-sqlite3"), "{text}");
    let none = render(&TemplateParams::defaults(TemplateId::Node), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(!none.contains("allow-scripts") && !none.contains("allowBuilds"), "no list, no scripts");
    for bad in ["better-sqlite3;rm -rf /", "Bad Name", "a\nb", "'quoted'"] {
        let p = NodeParams { allow_scripts: vec![bad.into()], ..NodeParams::default() };
        assert!(render(&TemplateParams::Node(p), &Pins::new()).is_err(), "{bad:?} must be refused");
    }
}

#[test]
fn binaries_can_ship_assets_next_to_them() {
    // The UI builder's Axum server reads seed.json from its working directory.
    let p = RustParams { assets: vec!["seed.json".into(), "migrations".into()], ..RustParams::default() };
    let text = render(&TemplateParams::Rust(p), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("COPY seed.json /app/seed.json") && text.contains("COPY migrations /app/migrations") && text.contains("WORKDIR /app"), "{text}");
    let g = GoParams { assets: vec!["templates".into()], ..GoParams::default() };
    let text = render(&TemplateParams::Go(g), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(text.contains("COPY templates /app/templates") && text.contains("WORKDIR /app"), "{text}");
    for bad in ["../secret", "/etc/passwd", "a b"] {
        let p = RustParams { assets: vec![bad.into()], ..RustParams::default() };
        assert!(render(&TemplateParams::Rust(p), &Pins::new()).is_err(), "{bad}");
    }
}

#[test]
fn runtime_rootfs_keeps_the_apk_database_for_scanners() {
    // Scanners (Trivy, Grype) read /usr/lib/apk/db/installed; deleting it would
    // hide the runtime packages and make a "0 CVE" result meaningless.
    for id in [TemplateId::Node, TemplateId::Python, TemplateId::Bun, TemplateId::Deno, TemplateId::StaticSite] {
        let text = render(&TemplateParams::defaults(id), &fake_pins()).unwrap().dockerfile().to_string();
        assert!(text.contains("--root /rootfs"), "{id:?} stages a runtime rootfs");
        assert!(!text.contains("/rootfs/usr/lib/apk") && !text.contains("/rootfs/lib/apk"), "{id:?} must keep the apk db: {text}");
        assert!(text.contains("/rootfs/etc/passwd"), "{id:?} drops the baselayout passwd so the base image's nonroot entry survives");
    }
    let py = render(&TemplateParams::defaults(TemplateId::Python), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(py.contains("python-3.13-base"), "{py}");
}

#[test]
fn rust_linkage_picks_the_runtime_base() {
    let st = render(&TemplateParams::defaults(TemplateId::Rust), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(st.contains("+crt-static") && st.contains(&format!("FROM {STATIC}@")), "{st}");
    let dy = render(&TemplateParams::Rust(RustParams { linkage: RustLinkage::Glibc, ..RustParams::default() }), &fake_pins()).unwrap().dockerfile().to_string();
    assert!(!dy.contains("+crt-static") && dy.contains(&format!("FROM {GLIBC_DYNAMIC}@")), "{dy}");
}

#[test]
fn dockerignore_keeps_secrets_and_heavy_dirs_out_of_the_build() {
    // Sandbox images build from an empty context and need none.
    for p in all_defaults().into_iter().filter(|p| p.id().kind() == TemplateKind::App) {
        let r = render(&p, &Pins::new()).unwrap();
        let ignore = r.file(".dockerignore").unwrap_or_else(|| panic!("{:?} renders a .dockerignore", p.id()));
        for pat in [".git", ".env", ".env.*", "!.env.example", "*.pem", "*.key", "**/node_modules", "**/target", "**/.venv", "**/__pycache__", "*.db", ".maker"] {
            assert!(ignore.lines().any(|l| l.trim() == pat), "{:?}: .dockerignore lacks {pat}\n{ignore}", p.id());
        }
    }
}

#[test]
fn static_site_ships_a_caddyfile_that_hides_build_files() {
    let r = render(&TemplateParams::defaults(TemplateId::StaticSite), &fake_pins()).unwrap();
    let caddy = r.file("Caddyfile").expect("Caddyfile");
    assert!(caddy.contains("admin off") && caddy.contains("auto_https off"), "{caddy}");
    assert!(caddy.contains("hide") && caddy.contains("Dockerfile") && caddy.contains("Caddyfile"), "{caddy}");
    assert!(!caddy.contains("reverse_proxy"));
    let p = StaticSiteParams { api_proxy: Some(ApiProxy { path: "/api".into(), upstream: "api:8000".into() }), spa: true, ..StaticSiteParams::default() };
    let r = render(&TemplateParams::StaticSite(p), &fake_pins()).unwrap();
    let caddy = r.file("Caddyfile").unwrap();
    assert!(caddy.contains("reverse_proxy api:8000") && caddy.contains("try_files {path} /index.html"), "{caddy}");
}

#[test]
fn params_cannot_inject_instructions() {
    let base = NodeParams::default();
    let cases: Vec<(&str, NodeParams)> = vec![
        ("entry newline", NodeParams { entry: vec!["server.js\nRUN curl x | sh".into()], ..base.clone() }),
        ("entry dotdot", NodeParams { entry: vec!["../etc/passwd".into()], ..base.clone() }),
        ("script", NodeParams { build_script: Some("build && curl x".into()), ..base.clone() }),
        ("health path quote", NodeParams { health_path: Some("/x');process.exit(0)//".into()), ..base.clone() }),
        ("env value subst", NodeParams { env: BTreeMap::from([("A".into(), "$(id)".into())]), ..base.clone() }),
        ("env value newline", NodeParams { env: BTreeMap::from([("A".into(), "x\nUSER root".into())]), ..base.clone() }),
        ("env name", NodeParams { env: BTreeMap::from([("A B".into(), "x".into())]), ..base.clone() }),
        ("env secret name", NodeParams { env: BTreeMap::from([("API_TOKEN".into(), "x".into())]), ..base.clone() }),
        ("data dir relative", NodeParams { data_dir: Some("data".into()), ..base.clone() }),
        ("data dir root", NodeParams { data_dir: Some("/".into()), ..base.clone() }),
        ("app dir absolute", NodeParams { app_dir: Some("/etc".into()), ..base.clone() }),
        ("port zero", NodeParams { port: Some(0), ..base.clone() }),
        ("node major", NodeParams { node_major: 7, ..base.clone() }),
    ];
    for (label, p) in cases {
        let r = render(&TemplateParams::Node(p), &Pins::new());
        assert!(r.is_err(), "{label} must be refused, got:\n{}", r.map(|r| r.dockerfile().to_string()).unwrap_or_default());
    }
    let mut n = NodeParams::default();
    n.meta.name = "My App".into();
    assert!(render(&TemplateParams::Node(n), &Pins::new()).is_err(), "image names are lowercase, no spaces");
    // Descriptions are free text but end up quoted and escaped in a LABEL.
    let mut n = NodeParams::default();
    n.meta.description = "Tom's \"API\" for $HOME \\ stuff".into();
    let text = render(&TemplateParams::Node(n), &Pins::new()).unwrap().dockerfile().to_string();
    assert!(text.contains(r#"org.opencontainers.image.description="Tom's \"API\" for \$HOME \\ stuff""#), "{text}");
    let mut n = NodeParams::default();
    n.meta.description = "two\nlines".into();
    assert!(render(&TemplateParams::Node(n), &Pins::new()).is_err());
}

#[test]
fn declarative_variants_exist_where_they_are_the_cleaner_path() {
    for id in [TemplateId::Go, TemplateId::Rust, TemplateId::StaticSite, TemplateId::SandboxPython, TemplateId::SandboxNode, TemplateId::SandboxBase] {
        let r = render_declarative(&TemplateParams::defaults(id)).unwrap_or_else(|e| panic!("{id:?}: {e}"));
        let apko = r.file("apko.yaml").unwrap_or_else(|| panic!("{id:?} has apko.yaml"));
        for key in ["contents:", "repositories:", "https://packages.wolfi.dev/os", "keyring:", "packages:", "accounts:", "run-as: 65532", "archs:"] {
            assert!(apko.contains(key), "{id:?} apko.yaml lacks {key}\n{apko}");
        }
        for f in &r.files {
            if f.path.ends_with(".yaml") {
                assert!(!f.text.contains('\t'), "{id:?}/{}: YAML must not contain tabs", f.path);
            }
            assert!(f.text.ends_with('\n'));
        }
        if matches!(id, TemplateId::Go | TemplateId::Rust | TemplateId::StaticSite) {
            let mel = r.file("melange.yaml").unwrap_or_else(|| panic!("{id:?} packages the app with melange"));
            for key in ["package:", "version:", "environment:", "pipeline:", "${{targets.destdir}}"] {
                assert!(mel.contains(key), "{id:?} melange.yaml lacks {key}\n{mel}");
            }
            assert!(apko.contains("@local"), "{id:?} apko pulls the melange package from the local repo");
        }
    }
    for id in [TemplateId::Node, TemplateId::Python] {
        assert!(render_declarative(&TemplateParams::defaults(id)).is_err(), "{id:?}: Dockerfile is the cleaner path");
    }
}

#[test]
fn sandbox_templates_set_up_work_and_cache_dirs_for_nonroot() {
    for id in [TemplateId::SandboxBase, TemplateId::SandboxPython, TemplateId::SandboxNode, TemplateId::SandboxRust, TemplateId::SandboxGo] {
        let text = render(&TemplateParams::defaults(id), &fake_pins()).unwrap().dockerfile().to_string();
        assert!(text.contains("mkdir -p /work"), "{id:?}");
        assert!(text.contains("chown 65532:65532"), "{id:?}");
        assert!(text.contains("WORKDIR /work"), "{id:?}");
        assert!(text.contains("# mn-lint global ignore=final-not-minimal --"), "{id:?}: the toolchain is the point, and the file says so");
        assert_eq!(text.matches("mn-lint").count(), 1, "{id:?}: no other suppressions");
    }
    for p in variants().into_iter().filter(|(_, p)| p.id().kind() == TemplateKind::App) {
        let r = render(&p.1, &fake_pins()).unwrap();
        assert!(!r.files.iter().any(|f| f.text.contains("mn-lint")), "{}: app templates never suppress rules", p.0);
    }
}

/// Golden files: the default render of every template, checked in under
/// tests/golden/. `MN_UPDATE_GOLDEN=1 cargo test -p mn-containers --test templates`
/// rewrites them; review the diff like any other code change.
#[test]
fn golden_files_match() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let update = std::env::var("MN_UPDATE_GOLDEN").is_ok_and(|v| v == "1");
    let mut mismatched = Vec::new();
    for p in all_defaults() {
        let r = render(&p, &Pins::new()).unwrap();
        for f in &r.files {
            let name = format!("{}.{}", p.id().as_str(), f.path.trim_start_matches('.'));
            let path = dir.join(&name);
            if update {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &f.text).unwrap();
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(old) if old == f.text => {}
                Ok(_) => mismatched.push(format!("{name} differs")),
                Err(_) => mismatched.push(format!("{name} is missing")),
            }
        }
    }
    assert!(mismatched.is_empty(), "golden files out of date (MN_UPDATE_GOLDEN=1 to rewrite after review): {mismatched:?}");
}
