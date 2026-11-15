//! Sign-in (password, passkeys, OIDC), sessions, device tokens, users.

use crate::state::*;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential, Uuid};

pub type Shared = Arc<App>;

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

pub fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
pub fn forbidden(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::FORBIDDEN, msg.into())
}
fn unauthorized() -> ApiError {
    ApiError(StatusCode::UNAUTHORIZED, "sign in first".into())
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Who is calling.
#[derive(Debug, Clone)]
pub struct Principal {
    pub user: String,
    pub role: Role,
    pub session: Option<String>,
    /// Device name for sync logs: the token's device, or `web:<user>`.
    pub device: String,
}

impl Principal {
    pub fn need(&self, role: Role) -> ApiResult<()> {
        if self.role >= role {
            Ok(())
        } else {
            Err(forbidden(format!("needs the {role:?} role; you are {:?}", self.role)))
        }
    }
}

pub const COOKIE: &str = "mn_session";

pub fn cookie_value(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

/// Resolve the caller from a bearer token or the session cookie. Cookie
/// requests that change state must carry `X-MN-CSRF: 1` (a custom header a
/// cross-site form can't send).
pub fn principal(app: &App, h: &HeaderMap, method: &Method) -> ApiResult<Principal> {
    if let Some(tok) = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        let hash = sha256_hex(tok.trim());
        let u = app.users.lock().unwrap();
        let t = u.tokens.iter().find(|t| ct_eq(&t.hash, &hash)).ok_or_else(unauthorized)?;
        let user = u.users.iter().find(|x| x.name == t.user).ok_or_else(unauthorized)?;
        return Ok(Principal { user: user.name.clone(), role: user.role, session: None, device: t.device.clone() });
    }
    let sid = cookie_value(h, COOKIE).ok_or_else(unauthorized)?;
    let name = {
        let s = app.sessions.lock().unwrap();
        let sess = s.get(&sid).filter(|s| s.expires > Instant::now()).ok_or_else(unauthorized)?;
        sess.user.clone()
    };
    if !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) && h.get("x-mn-csrf").and_then(|v| v.to_str().ok()) != Some("1") {
        return Err(forbidden("missing X-MN-CSRF header"));
    }
    let u = app.users.lock().unwrap();
    let user = u.users.iter().find(|x| x.name == name).ok_or_else(unauthorized)?;
    Ok(Principal { user: user.name.clone(), role: user.role, session: Some(sid), device: format!("web:{}", user.name) })
}

fn session_cookie(app: &App, sid: &str, max_age: u64) -> HeaderValue {
    let secure = if app.cfg.public_url.starts_with("https://") { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")).expect("ascii cookie")
}

fn signed_in(app: &App, user: &User) -> Response {
    let sid = app.new_session(&user.name);
    let mut r = Json(json!({ "name": user.name, "role": user.role })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(app, &sid, SESSION_TTL.as_secs()));
    r
}

// ------------------------------------------------------------------ status

pub async fn health(State(app): State<Shared>) -> Json<Value> {
    let setup = app.users.lock().unwrap().users.is_empty();
    Json(json!({
        "name": "maker-notebook-server",
        "version": env!("CARGO_PKG_VERSION"),
        "setup_needed": setup,
        "auth": { "password": true, "passkey": app.webauthn.is_some(), "oidc": app.oidc_meta.is_some() },
    }))
}

pub async fn me(State(app): State<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::GET)?;
    let passkeys = app.users.lock().unwrap().users.iter().find(|u| u.name == p.user).map(|u| u.passkeys.len()).unwrap_or(0);
    Ok(Json(json!({ "name": p.user, "role": p.role, "passkeys": passkeys })))
}

#[derive(Deserialize)]
pub struct Creds {
    name: String,
    password: String,
    #[serde(default)]
    code: Option<String>,
}

/// First run: the setup code printed in the server log creates the first admin.
pub async fn setup(State(app): State<Shared>, Json(c): Json<Creds>) -> ApiResult<Response> {
    let mut code = app.setup_code.lock().unwrap();
    let mut users = app.users.lock().unwrap();
    if !users.users.is_empty() {
        return Err(ApiError(StatusCode::CONFLICT, "already set up".into()));
    }
    if app.locked_out("setup") {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many wrong codes; wait 10 minutes".into()));
    }
    let ok = matches!((code.as_deref(), c.code.as_deref()), (Some(want), Some(got)) if ct_eq(want, got.trim()));
    if !ok {
        app.note_failure("setup");
        return Err(forbidden("wrong setup code (it is printed in the server log)"));
    }
    if !valid_user_name(&c.name) {
        return Err(bad("user names use letters, digits and . _ - @"));
    }
    let user = User { name: c.name.clone(), role: Role::Admin, id: Uuid::new_v4().to_string(), password: Some(hash_password(&c.password).map_err(bad)?), passkeys: vec![], oidc: None };
    users.users.push(user.clone());
    app.save_users(&users).map_err(bad)?;
    *code = None;
    drop(users);
    Ok(signed_in(&app, &user))
}

pub async fn login(State(app): State<Shared>, Json(c): Json<Creds>) -> ApiResult<Response> {
    let key = format!("user:{}", c.name.to_lowercase());
    if app.locked_out(&key) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many failed sign-ins; wait 10 minutes".into()));
    }
    let user = app.users.lock().unwrap().users.iter().find(|u| u.name == c.name).cloned();
    // Verify even for unknown users so timing doesn't reveal which names exist.
    let phc = user.as_ref().and_then(|u| u.password.clone()).unwrap_or_else(|| dummy_hash().to_string());
    let pw = c.password.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, &phc)).await.unwrap_or(false);
    match user {
        Some(u) if ok => {
            app.clear_failures(&key);
            Ok(signed_in(&app, &u))
        }
        _ => {
            app.note_failure(&key);
            Err(ApiError(StatusCode::UNAUTHORIZED, "wrong user name or password".into()))
        }
    }
}

pub async fn logout(State(app): State<Shared>, h: HeaderMap) -> Response {
    if let Some(sid) = cookie_value(&h, COOKIE) {
        app.sessions.lock().unwrap().remove(&sid);
    }
    let mut r = Json(json!({})).into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, "", 0));
    r
}

#[derive(Deserialize)]
pub struct PwChange {
    old: String,
    new: String,
}

pub async fn change_password(State(app): State<Shared>, h: HeaderMap, Json(c): Json<PwChange>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::POST)?;
    let mut u = app.users.lock().unwrap();
    let user = u.users.iter_mut().find(|x| x.name == p.user).ok_or_else(unauthorized)?;
    if let Some(phc) = &user.password {
        if !verify_password(&c.old, phc) {
            return Err(forbidden("current password is wrong"));
        }
    }
    user.password = Some(hash_password(&c.new).map_err(bad)?);
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({})))
}

// ------------------------------------------------------------------ users

pub async fn users_list(State(app): State<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::GET)?.need(Role::Admin)?;
    let u = app.users.lock().unwrap();
    Ok(Json(json!(u
        .users
        .iter()
        .map(|x| json!({ "name": x.name, "role": x.role, "password": x.password.is_some(), "passkeys": x.passkeys.len(), "oidc": x.oidc.is_some() }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub struct NewUser {
    name: String,
    role: Role,
    #[serde(default)]
    password: Option<String>,
}

pub async fn users_create(State(app): State<Shared>, h: HeaderMap, Json(n): Json<NewUser>) -> ApiResult<Json<Value>> {
    principal(&app, &h, &Method::POST)?.need(Role::Admin)?;
    if !valid_user_name(&n.name) {
        return Err(bad("user names use letters, digits and . _ - @"));
    }
    let password = match &n.password {
        Some(p) => Some(hash_password(p).map_err(bad)?),
        None => None,
    };
    let mut u = app.users.lock().unwrap();
    if u.users.iter().any(|x| x.name == n.name) {
        return Err(ApiError(StatusCode::CONFLICT, format!("{} already exists", n.name)));
    }
    u.users.push(User { name: n.name, role: n.role, id: Uuid::new_v4().to_string(), password, passkeys: vec![], oidc: None });
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct SetRole {
    role: Role,
}

pub async fn users_set_role(State(app): State<Shared>, h: HeaderMap, Path(name): Path<String>, Json(r): Json<SetRole>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::POST)?;
    p.need(Role::Admin)?;
    let mut u = app.users.lock().unwrap();
    let admins = u.users.iter().filter(|x| x.role == Role::Admin).count();
    let user = u.users.iter_mut().find(|x| x.name == name).ok_or_else(|| bad("no such user"))?;
    if user.role == Role::Admin && r.role != Role::Admin && admins == 1 {
        return Err(bad("can't demote the last admin"));
    }
    user.role = r.role;
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({})))
}

pub async fn users_delete(State(app): State<Shared>, h: HeaderMap, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::DELETE)?;
    p.need(Role::Admin)?;
    if p.user == name {
        return Err(bad("you can't delete yourself"));
    }
    let mut u = app.users.lock().unwrap();
    u.users.retain(|x| x.name != name);
    u.tokens.retain(|t| t.user != name);
    app.save_users(&u).map_err(bad)?;
    app.sessions.lock().unwrap().retain(|_, s| s.user != name);
    Ok(Json(json!({})))
}

// ------------------------------------------------------------------ tokens

#[derive(Deserialize)]
pub struct NewToken {
    device: String,
}

/// A device token for sync clients (shown once; stored as a hash).
pub async fn tokens_create(State(app): State<Shared>, h: HeaderMap, Json(n): Json<NewToken>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::POST)?;
    let device: String = n.device.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    if device.is_empty() {
        return Err(bad("name the device"));
    }
    let token = format!("mnt_{}", random_token(32));
    let id = random_token(9);
    let mut u = app.users.lock().unwrap();
    u.tokens.push(Token { id: id.clone(), user: p.user, device: device.clone(), hash: sha256_hex(&token), created: now_secs() });
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({ "id": id, "device": device, "token": token })))
}

pub async fn tokens_list(State(app): State<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::GET)?;
    let u = app.users.lock().unwrap();
    Ok(Json(json!(u
        .tokens
        .iter()
        .filter(|t| p.role == Role::Admin || t.user == p.user)
        .map(|t| json!({ "id": t.id, "user": t.user, "device": t.device, "created": t.created }))
        .collect::<Vec<_>>())))
}

pub async fn tokens_delete(State(app): State<Shared>, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::DELETE)?;
    let mut u = app.users.lock().unwrap();
    let before = u.tokens.len();
    u.tokens.retain(|t| !(t.id == id && (p.role == Role::Admin || t.user == p.user)));
    if u.tokens.len() == before {
        return Err(bad("no such token"));
    }
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({})))
}

// ------------------------------------------------------------------ passkeys

fn webauthn(app: &App) -> ApiResult<&webauthn_rs::prelude::Webauthn> {
    app.webauthn.as_ref().ok_or_else(|| bad("passkeys are not available: set MN_PUBLIC_URL to the address people use"))
}

pub async fn passkey_register_start(State(app): State<Shared>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::POST)?;
    let wa = webauthn(&app)?;
    let user = app.users.lock().unwrap().users.iter().find(|u| u.name == p.user).cloned().ok_or_else(unauthorized)?;
    let uid = Uuid::parse_str(&user.id).map_err(|e| bad(e.to_string()))?;
    let exclude = user.passkeys.iter().map(|k| k.cred_id().clone()).collect::<Vec<_>>();
    let (ccr, reg) = wa.start_passkey_registration(uid, &user.name, &user.name, Some(exclude)).map_err(|e| bad(e.to_string()))?;
    app.pk_reg.lock().unwrap().insert(p.session.clone().unwrap_or_default(), reg);
    Ok(Json(serde_json::to_value(ccr).map_err(|e| bad(e.to_string()))?))
}

pub async fn passkey_register_finish(State(app): State<Shared>, h: HeaderMap, Json(cred): Json<RegisterPublicKeyCredential>) -> ApiResult<Json<Value>> {
    let p = principal(&app, &h, &Method::POST)?;
    let wa = webauthn(&app)?;
    let reg = app.pk_reg.lock().unwrap().remove(&p.session.clone().unwrap_or_default()).ok_or_else(|| bad("start the registration again"))?;
    let key = wa.finish_passkey_registration(&cred, &reg).map_err(|e| bad(format!("passkey not accepted: {e}")))?;
    let mut u = app.users.lock().unwrap();
    let user = u.users.iter_mut().find(|x| x.name == p.user).ok_or_else(unauthorized)?;
    user.passkeys.push(key);
    let n = user.passkeys.len();
    app.save_users(&u).map_err(bad)?;
    Ok(Json(json!({ "passkeys": n })))
}

#[derive(Deserialize)]
pub struct PkStart {
    name: String,
}

pub async fn passkey_login_start(State(app): State<Shared>, Json(s): Json<PkStart>) -> ApiResult<Json<Value>> {
    let wa = webauthn(&app)?;
    let keys = app.users.lock().unwrap().users.iter().find(|u| u.name == s.name).map(|u| u.passkeys.clone()).unwrap_or_default();
    if keys.is_empty() {
        return Err(bad("no passkey registered for that user"));
    }
    let (rcr, auth) = wa.start_passkey_authentication(&keys).map_err(|e| bad(e.to_string()))?;
    let id = random_token(16);
    let mut m = app.pk_auth.lock().unwrap();
    m.retain(|_, v| v.2.elapsed() < Duration::from_secs(300));
    m.insert(id.clone(), (s.name, auth, Instant::now()));
    Ok(Json(json!({ "id": id, "options": rcr })))
}

#[derive(Deserialize)]
pub struct PkFinish {
    id: String,
    credential: PublicKeyCredential,
}

pub async fn passkey_login_finish(State(app): State<Shared>, Json(f): Json<PkFinish>) -> ApiResult<Response> {
    let wa = webauthn(&app)?;
    let (name, auth, _) = app.pk_auth.lock().unwrap().remove(&f.id).ok_or_else(|| bad("start the sign-in again"))?;
    let key = format!("user:{}", name.to_lowercase());
    if app.locked_out(&key) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many failed sign-ins; wait 10 minutes".into()));
    }
    let res = match wa.finish_passkey_authentication(&f.credential, &auth) {
        Ok(r) => r,
        Err(e) => {
            app.note_failure(&key);
            return Err(ApiError(StatusCode::UNAUTHORIZED, format!("passkey not accepted: {e}")));
        }
    };
    let mut u = app.users.lock().unwrap();
    let user = u.users.iter_mut().find(|x| x.name == name).ok_or_else(unauthorized)?;
    for k in user.passkeys.iter_mut() {
        k.update_credential(&res);
    }
    let user = user.clone();
    app.save_users(&u).map_err(bad)?;
    drop(u);
    app.clear_failures(&key);
    Ok(signed_in(&app, &user))
}

// ------------------------------------------------------------------ OIDC

fn oidc_http() -> Result<openidconnect::reqwest::Client, String> {
    // No redirects: the OIDC spec forbids following them on these endpoints (SSRF).
    openidconnect::reqwest::ClientBuilder::new().redirect(openidconnect::reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())
}

pub async fn discover_oidc(issuer: &str) -> Result<openidconnect::core::CoreProviderMetadata, String> {
    let http = oidc_http()?;
    openidconnect::core::CoreProviderMetadata::discover_async(openidconnect::IssuerUrl::new(issuer.to_string()).map_err(|e| e.to_string())?, &http)
        .await
        .map_err(|e| format!("OIDC discovery for {issuer} failed: {e}"))
}

macro_rules! oidc_client {
    ($app:expr) => {{
        use openidconnect::{ClientId, ClientSecret, RedirectUrl};
        let meta = $app.oidc_meta.clone().ok_or_else(|| bad("OIDC is not configured"))?;
        openidconnect::core::CoreClient::from_provider_metadata(
            meta,
            ClientId::new($app.cfg.oidc_client_id.clone().unwrap_or_default()),
            $app.cfg.oidc_client_secret.clone().map(ClientSecret::new),
        )
        .set_redirect_uri(RedirectUrl::new(format!("{}/api/oidc/callback", $app.cfg.public_url.trim_end_matches('/'))).map_err(|e| bad(e.to_string()))?)
    }};
}

pub async fn oidc_start(State(app): State<Shared>) -> ApiResult<Response> {
    use openidconnect::core::CoreAuthenticationFlow;
    use openidconnect::{CsrfToken, Nonce, PkceCodeChallenge, Scope};
    let client = oidc_client!(app);
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, csrf, nonce) = client
        .authorize_url(CoreAuthenticationFlow::AuthorizationCode, CsrfToken::new_random, Nonce::new_random)
        .add_scope(Scope::new("profile".into()))
        .add_scope(Scope::new("email".into()))
        .set_pkce_challenge(challenge)
        .url();
    let mut p = app.oidc_pending.lock().unwrap();
    p.retain(|_, v| v.created.elapsed() < Duration::from_secs(600));
    p.insert(csrf.secret().clone(), OidcPending { verifier: verifier.secret().clone(), nonce: nonce.secret().clone(), created: Instant::now() });
    Ok(Redirect::to(url.as_str()).into_response())
}

#[derive(Deserialize)]
pub struct OidcCallback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

pub async fn oidc_callback(State(app): State<Shared>, Query(q): Query<OidcCallback>) -> ApiResult<Response> {
    use openidconnect::{AuthorizationCode, Nonce, PkceCodeVerifier, TokenResponse};
    if let Some(e) = q.error {
        return Err(forbidden(format!("sign-in was refused: {e}")));
    }
    let pending = app.oidc_pending.lock().unwrap().remove(q.state.as_deref().unwrap_or_default()).ok_or_else(|| bad("sign-in expired; start again"))?;
    let client = oidc_client!(app);
    let http = oidc_http().map_err(bad)?;
    let tok = client
        .exchange_code(AuthorizationCode::new(q.code.unwrap_or_default()))
        .map_err(|e| bad(e.to_string()))?
        .set_pkce_verifier(PkceCodeVerifier::new(pending.verifier))
        .request_async(&http)
        .await
        .map_err(|e| forbidden(format!("token exchange failed: {e}")))?;
    let id = tok.id_token().ok_or_else(|| forbidden("the provider sent no ID token"))?;
    let claims = id.claims(&client.id_token_verifier(), &Nonce::new(pending.nonce)).map_err(|e| forbidden(format!("ID token rejected: {e}")))?;
    let key = format!("{}|{}", claims.issuer().as_str(), claims.subject().as_str());
    let wanted = claims
        .preferred_username()
        .map(|u| u.as_str().to_string())
        .or_else(|| claims.email().map(|e| e.as_str().to_string()))
        .unwrap_or_else(|| format!("oidc-{}", claims.subject().as_str().chars().take(8).collect::<String>()));
    let user = {
        let mut u = app.users.lock().unwrap();
        if let Some(x) = u.users.iter().find(|x| x.oidc.as_deref() == Some(&key)) {
            x.clone()
        } else {
            let mut name: String = wanted.chars().filter(|c| c.is_alphanumeric() || "._-@".contains(*c)).take(60).collect();
            if name.is_empty() {
                name = "oidc-user".into();
            }
            let base = name.clone();
            let mut n = 2;
            while u.users.iter().any(|x| x.name == name) {
                name = format!("{base}-{n}");
                n += 1;
            }
            let x = User { name, role: app.cfg.oidc_default_role, id: Uuid::new_v4().to_string(), password: None, passkeys: vec![], oidc: Some(key) };
            u.users.push(x.clone());
            app.save_users(&u).map_err(bad)?;
            x
        }
    };
    let sid = app.new_session(&user.name);
    let mut r = Redirect::to("/").into_response();
    r.headers_mut().insert(header::SET_COOKIE, session_cookie(&app, &sid, SESSION_TTL.as_secs()));
    Ok(r)
}
