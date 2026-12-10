//! `mn-server`: the optional self-hosted server (§3.2.3). It serves the
//! browser version (PWA), is the sync hub (ADR 0017) and proxies serial
//! ports. Plain HTTP: put TLS in front of it (reverse proxy, Tailscale,
//! WireGuard) for anything beyond localhost.

// Global allocator: mimalloc (speed-optimizations-roadmap.md, Phase 1).
// Faster small allocations and less fragmentation in the long-running
// process (serial streams, search indexing, many short-lived strings).
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod api;
mod auth;
mod relay;
mod serial;
mod state;
mod web;

use axum::extract::DefaultBodyLimit;
use axum::routing::{any, get, post};
use axum::{middleware, Router};
use state::{App, Config, Role};
use std::collections::HashMap;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const USAGE: &str = "mn-server: Maker's Notebook server

USAGE:
  mn-server [serve]                 run the server
  mn-server user add NAME --role admin|maker|guest
  mn-server user passwd NAME
  mn-server user list
  mn-server user remove NAME
  mn-server healthcheck             exit 0 if the server answers (for containers)
  mn-server version

ENVIRONMENT:
  MN_DATA            data folder (users, projects)      default ./data
  MN_WEB             web client folder                  default ./web
  MN_LISTEN          address to listen on               default 0.0.0.0:8080
  MN_PUBLIC_URL      address people open in a browser   default http://localhost:8080
                     (passkeys and OIDC need it to be exact)
  MN_OIDC_ISSUER, MN_OIDC_CLIENT_ID, MN_OIDC_CLIENT_SECRET
                     single sign-on with an OpenID Connect provider
  MN_OIDC_ROLE       role for first-time OIDC users     default guest
  MN_PASSWORD        password for `user add` / `user passwd` (else read from stdin)
  MN_SERIAL_EXTRA    extra serial device paths clients may open (comma-separated)
";

fn env(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string())
}

fn config() -> Config {
    Config {
        data: PathBuf::from(env("MN_DATA", "./data")),
        web: PathBuf::from(env("MN_WEB", "./web")),
        public_url: env("MN_PUBLIC_URL", "http://localhost:8080").trim_end_matches('/').to_string(),
        oidc_issuer: std::env::var("MN_OIDC_ISSUER").ok().filter(|v| !v.is_empty()),
        oidc_client_id: std::env::var("MN_OIDC_CLIENT_ID").ok().filter(|v| !v.is_empty()),
        oidc_client_secret: std::env::var("MN_OIDC_CLIENT_SECRET").ok().filter(|v| !v.is_empty()),
        oidc_default_role: env("MN_OIDC_ROLE", "guest").parse().unwrap_or(Role::Guest),
    }
}

fn read_password() -> String {
    if let Ok(p) = std::env::var("MN_PASSWORD") {
        return p;
    }
    eprint!("password: ");
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim_end_matches(['\r', '\n']).to_string()
}

fn user_cmd(args: &[String]) -> Result<(), String> {
    let cfg = config();
    std::fs::create_dir_all(&cfg.data).map_err(|e| e.to_string())?;
    let path = cfg.data.join("users.json");
    let mut u = App::load_users(&path);
    let save = |u: &state::UsersFile| -> Result<(), String> {
        mn_project::atomic_write(&path, &serde_json::to_vec_pretty(u).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    };
    match args.first().map(String::as_str) {
        Some("add") => {
            let name = args.get(1).ok_or("user add NAME --role ROLE")?.clone();
            let role: Role = args.iter().position(|a| a == "--role").and_then(|i| args.get(i + 1)).map(|r| r.parse()).transpose()?.unwrap_or(Role::Maker);
            if !state::valid_user_name(&name) {
                return Err("user names use letters, digits and . _ - @".into());
            }
            if u.users.iter().any(|x| x.name == name) {
                return Err(format!("{name} already exists"));
            }
            let pw = state::hash_password(&read_password())?;
            u.users.push(state::User { name: name.clone(), role, id: webauthn_rs::prelude::Uuid::new_v4().to_string(), password: Some(pw), passkeys: vec![], oidc: None });
            save(&u)?;
            println!("added {name} ({role:?})");
        }
        Some("passwd") => {
            let name = args.get(1).ok_or("user passwd NAME")?;
            let pw = state::hash_password(&read_password())?;
            let x = u.users.iter_mut().find(|x| &x.name == name).ok_or("no such user")?;
            x.password = Some(pw);
            save(&u)?;
            println!("password changed for {name}");
        }
        Some("list") => {
            for x in &u.users {
                println!("{}\t{:?}\tpasskeys={}\toidc={}", x.name, x.role, x.passkeys.len(), x.oidc.is_some());
            }
        }
        Some("remove") => {
            let name = args.get(1).ok_or("user remove NAME")?;
            u.users.retain(|x| &x.name != name);
            u.tokens.retain(|t| &t.user != name);
            save(&u)?;
            println!("removed {name}");
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

/// Minimal HTTP probe so scratch images need no curl.
fn healthcheck() -> i32 {
    use std::io::{Read, Write};
    let listen = env("MN_LISTEN", "0.0.0.0:8080");
    let port = listen.rsplit(':').next().unwrap_or("8080");
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().expect("addr"), Duration::from_secs(3)) else { return 1 };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.write_all(b"GET /api/health HTTP/1.0\r\nHost: localhost\r\n\r\n");
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap_or(0);
    if buf[..n].starts_with(b"HTTP/1.1 200") || buf[..n].starts_with(b"HTTP/1.0 200") {
        0
    } else {
        1
    }
}

pub fn router(app: Arc<App>) -> Router {
    use api::*;
    use auth::*;
    Router::new()
        .route("/api/health", get(health))
        .route("/api/setup", post(setup))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/me/password", post(change_password))
        .route("/api/users", get(users_list).post(users_create))
        .route("/api/users/{name}", axum::routing::delete(users_delete))
        .route("/api/users/{name}/role", post(users_set_role))
        .route("/api/tokens", get(tokens_list).post(tokens_create))
        .route("/api/tokens/{id}", axum::routing::delete(tokens_delete))
        .route("/api/passkey/register/start", post(passkey_register_start))
        .route("/api/passkey/register/finish", post(passkey_register_finish))
        .route("/api/passkey/login/start", post(passkey_login_start))
        .route("/api/passkey/login/finish", post(passkey_login_finish))
        .route("/api/oidc/start", get(oidc_start))
        .route("/api/oidc/callback", get(oidc_callback))
        .route("/api/projects", get(projects_list).post(projects_create))
        .route("/api/sync/{project}/manifest", get(sync_manifest))
        .route("/api/sync/{project}/file", get(sync_get).put(sync_put).delete(sync_delete))
        .route("/api/sync/{project}/blob/{hash}", get(sync_blob))
        .route("/api/sync/{project}/history", get(sync_history))
        .route("/api/invoke/{cmd}", post(invoke))
        .route("/api/serial", get(serial::serial_ws))
        .route("/api/relay/{nameplate}", get(relay::relay_ws))
        .route("/api/{*rest}", any(|| async { auth::ApiError(axum::http::StatusCode::NOT_FOUND, "no such API".into()) }))
        .fallback(get(web::files))
        .layer(DefaultBodyLimit::max(300 * 1024 * 1024))
        .layer(middleware::from_fn(web::headers))
        .with_state(app)
}

pub async fn build_app(cfg: Config) -> Result<Arc<App>, String> {
    std::fs::create_dir_all(cfg.data.join("projects")).map_err(|e| format!("{}: {e}", cfg.data.display()))?;
    let users = App::load_users(&cfg.data.join("users.json"));
    let setup_code = users.users.is_empty().then(|| {
        let t = state::random_token(9).to_uppercase().replace(['-', '_'], "X");
        format!("{}-{}", &t[..4], &t[4..8])
    });
    let webauthn = url_host(&cfg.public_url).and_then(|host| {
        let origin = webauthn_rs::prelude::Url::parse(&cfg.public_url).ok()?;
        webauthn_rs::WebauthnBuilder::new(&host, &origin).ok()?.rp_name("Maker's Notebook").build().ok()
    });
    let oidc_meta = match (&cfg.oidc_issuer, &cfg.oidc_client_id) {
        (Some(iss), Some(_)) => match auth::discover_oidc(iss).await {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("OIDC disabled: {e}");
                None
            }
        },
        _ => None,
    };
    Ok(Arc::new(App {
        cfg,
        users: Mutex::new(users),
        sessions: Mutex::new(HashMap::new()),
        projects: Mutex::new(HashMap::new()),
        search: Mutex::new(HashMap::new()),
        setup_code: Mutex::new(setup_code),
        failures: Mutex::new(HashMap::new()),
        webauthn,
        pk_reg: Mutex::new(HashMap::new()),
        pk_auth: Mutex::new(HashMap::new()),
        oidc_meta,
        oidc_pending: Mutex::new(HashMap::new()),
        serial_busy: Mutex::new(Default::default()),
    }))
}

fn url_host(u: &str) -> Option<String> {
    let rest = u.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = if host.starts_with('[') { host.split(']').next()?.trim_start_matches('[') } else { host.split(':').next()? };
    (!host.is_empty()).then(|| host.to_string())
}

async fn serve() -> Result<(), String> {
    let listen = env("MN_LISTEN", "0.0.0.0:8080");
    let app = build_app(config()).await?;
    if let Some(code) = app.setup_code.lock().unwrap().clone() {
        eprintln!("First run: open {} and create the admin account with setup code {code}", app.cfg.public_url);
    }
    if !app.cfg.public_url.starts_with("https://") && !app.cfg.public_url.contains("://localhost") && !app.cfg.public_url.contains("://127.0.0.1") {
        eprintln!("warning: {} is plain HTTP. Passwords and files cross the network unencrypted; put TLS in front (reverse proxy, Tailscale, WireGuard).", app.cfg.public_url);
    }
    // Prune old versions hourly (ADR 0017: 20 versions or 30 days).
    let pruner = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            for id in pruner.list_projects() {
                if let Ok(s) = pruner.store(&id) {
                    let _ = s.lock().unwrap().prune(state::now_secs());
                }
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(&listen).await.map_err(|e| format!("{listen}: {e}"))?;
    eprintln!("mn-server {} listening on {listen} (data {}, web {})", env!("CARGO_PKG_VERSION"), app.cfg.data.display(), app.cfg.web.display());
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            #[cfg(unix)]
            {
                let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        None | Some("serve") => serve().await,
        Some("user") => user_cmd(&args[1..]),
        Some("healthcheck") => std::process::exit(healthcheck()),
        Some("version" | "--version" | "-V") => {
            println!("mn-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.into()),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
