//! Acceptance tests for the helpers the UI builder generator calls to add
//! container files to the projects it writes (backends, static sites, the
//! Tauri app's web part, and frontend + backend pairs).

use mn_containers::lint::{lint, Severity};
use mn_containers::uibuilder::{container_files, UiContainerRequest};

fn req(target: &str, backend: Option<&str>, out: &str) -> UiContainerRequest {
    UiContainerRequest { target: target.into(), backend: backend.map(Into::into), out_dir: out.into(), name: "parts-inventory".into(), rust_bin: Some("parts-inventory-server".into()) }
}

fn files(r: &UiContainerRequest) -> Vec<(String, String)> {
    container_files(r).unwrap_or_else(|e| panic!("{}: {e}", r.target)).into_iter().map(|f| (f.path, f.text)).collect()
}

fn get<'a>(fs: &'a [(String, String)], path: &str) -> &'a str {
    fs.iter().find(|(p, _)| p == path).map(|(_, t)| t.as_str()).unwrap_or_else(|| panic!("no {path} in {:?}", fs.iter().map(|f| &f.0).collect::<Vec<_>>()))
}

fn assert_clean(label: &str, dockerfile: &str) {
    let r = lint(dockerfile);
    let serious: Vec<_> = r.findings.iter().filter(|f| f.severity != Severity::Info && f.rule != "unpinned-image").collect();
    assert!(serious.is_empty(), "{label}: {serious:#?}\n{dockerfile}");
}

#[test]
fn express_backend_gets_a_node_image_with_data_dir_and_host() {
    let fs = files(&req("node-express", None, "ui-out/inv_node_express"));
    let paths: Vec<&str> = fs.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(paths, vec!["ui-out/inv_node_express/.dockerignore", "ui-out/inv_node_express/Dockerfile", "ui-out/inv_node_express/compose.yaml"]);
    let d = get(&fs, "ui-out/inv_node_express/Dockerfile");
    assert_clean("express", d);
    for want in ["nodejs-24", "EXPOSE 3001", "DB_PATH=\"/data/app.db\"", "HOST=\"0.0.0.0\"", "PORT=\"3001\"", "VOLUME [\"/data\"]", "\"/usr/bin/node\", \"server.js\"", "build-base", "allow-scripts=better-sqlite3"] {
        assert!(d.contains(want), "express Dockerfile lacks {want}\n{d}");
    }
}

#[test]
fn fastapi_backend_runs_uvicorn_on_all_interfaces_with_the_db_in_data() {
    let fs = files(&req("python-fastapi", None, "ui-out/inv_python_fastapi"));
    let d = get(&fs, "ui-out/inv_python_fastapi/Dockerfile");
    assert_clean("fastapi", d);
    for want in ["/opt/venv/bin/uvicorn", "\"--host\", \"0.0.0.0\"", "\"--port\", \"8000\"", "ln -s /data/app.db /app/app.db", "EXPOSE 8000", "/api/state"] {
        assert!(d.contains(want), "fastapi Dockerfile lacks {want}\n{d}");
    }
}

#[test]
fn axum_backend_is_a_static_binary_and_needs_the_crate_name() {
    let fs = files(&req("rust-axum", None, "ui-out/inv_rust_axum"));
    let d = get(&fs, "ui-out/inv_rust_axum/Dockerfile");
    assert_clean("axum", d);
    assert!(d.contains("--bin parts-inventory-server") && d.contains("+crt-static") && d.contains("EXPOSE 3002"), "{d}");
    assert!(d.contains("COPY seed.json /app/seed.json") && d.contains("WORKDIR /app"), "the server seeds from ./seed.json: {d}");
    let mut r = req("rust-axum", None, "x");
    r.rust_bin = None;
    assert!(container_files(&r).is_err(), "the binary name comes from the generator");
}

#[test]
fn static_targets_get_a_caddy_image() {
    let fs = files(&req("website-static", None, "ui-out/site"));
    let d = get(&fs, "ui-out/site/Dockerfile");
    assert_clean("website-static", d);
    let caddy = get(&fs, "ui-out/site/Caddyfile");
    assert!(!caddy.contains("try_files"), "a multi-page site 404s properly");
    let fs = files(&req("react", None, "ui-out/app"));
    let d = get(&fs, "ui-out/app/Dockerfile");
    assert_clean("react", d);
    assert!(d.contains("npm run build") && d.contains("/app/dist"), "{d}");
    assert!(get(&fs, "ui-out/app/Caddyfile").contains("try_files {path} /index.html"));
    let fs = files(&req("sveltekit", None, "ui-out/kit"));
    assert!(get(&fs, "ui-out/kit/Dockerfile").contains("/app/build"), "adapter-static writes build/");
}

#[test]
fn the_tauri_web_part_is_a_static_site_with_an_honest_note() {
    let fs = files(&req("tauri-app", None, "ui-out/desk"));
    let d = get(&fs, "ui-out/desk/Dockerfile");
    assert_clean("tauri web part", d);
    assert!(d.contains("Tauri"), "the Dockerfile says what it does and does not run: {d}");
    assert!(!fs.iter().any(|(p, _)| p.contains("src-tauri")));
}

#[test]
fn an_express_pair_is_one_image_serving_the_built_frontend() {
    let fs = files(&req("react", Some("node-express"), "ui-out/app_react_node_express"));
    let d = get(&fs, "ui-out/app_react_node_express/Dockerfile");
    assert_clean("react+express", d);
    for want in ["/app/web/dist", "WORKDIR /app/server", "npm run build"] {
        assert!(d.contains(want), "lacks {want}\n{d}");
    }
    let compose = get(&fs, "ui-out/app_react_node_express/compose.yaml");
    assert!(compose.contains("3001:3001"), "{compose}");
}

#[test]
fn fastapi_and_axum_pairs_get_two_images_and_a_compose_file() {
    for (backend, port) in [("python-fastapi", 8000), ("rust-axum", 3002)] {
        let out = format!("ui-out/app_vue_{}", backend.replace('-', "_"));
        let fs = files(&req("vue", Some(backend), &out));
        let api = get(&fs, &format!("{out}/server/Dockerfile"));
        assert_clean(backend, api);
        let web = get(&fs, &format!("{out}/web/Dockerfile"));
        assert_clean("web", web);
        let caddy = get(&fs, &format!("{out}/web/Caddyfile"));
        assert!(caddy.contains(&format!("reverse_proxy api:{port}")), "{caddy}");
        let compose = get(&fs, &format!("{out}/compose.yaml"));
        assert!(compose.contains("build: ./server") && compose.contains("build: ./web"), "{compose}");
        assert!(compose.contains("8080:8080"), "{compose}");
    }
}

#[test]
fn compose_files_run_everything_hardened() {
    for (t, b) in [("node-express", None), ("python-fastapi", None), ("rust-axum", None), ("website-static", None), ("vue", Some("python-fastapi")), ("react", Some("node-express"))] {
        let fs = files(&req(t, b, "o"));
        let compose = get(&fs, "o/compose.yaml");
        for want in ["read_only: true", "cap_drop:", "- ALL", "no-new-privileges:true", "tmpfs:", "user: \"65532:65532\""] {
            assert!(compose.contains(want), "{t}+{b:?} compose lacks {want}\n{compose}");
        }
        assert!(!compose.contains("privileged") && !compose.contains("network_mode: host"));
    }
}

#[test]
fn device_targets_and_unknown_names_are_refused() {
    for t in ["esp32-arduino", "micropython", "lvgl", "nope"] {
        assert!(container_files(&req(t, None, "o")).is_err(), "{t}");
    }
    assert!(container_files(&req("react", Some("cobol-cgi"), "o")).is_err());
    assert!(container_files(&req("react", None, "../escape")).is_err(), "out_dir stays inside the project");
}
