//! Server state: users and roles, sessions, device tokens, project stores.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mn_sync::Store;
use webauthn_rs::prelude::{Passkey, PasskeyAuthentication, PasskeyRegistration, Webauthn};

/// RBAC roles (§3.2.3), ordered by privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Read-only: browse and read project files, dashboards.
    Guest,
    /// Edit notes and files, sync, monitor serial ports.
    Maker,
    /// Everything: users, tokens of others, serial writes and resets.
    Admin,
}

impl std::str::FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Role, String> {
        match s.to_ascii_lowercase().as_str() {
            "guest" => Ok(Role::Guest),
            "maker" => Ok(Role::Maker),
            "admin" => Ok(Role::Admin),
            o => Err(format!("unknown role {o:?} (admin, maker or guest)")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    pub role: Role,
    /// Stable id for WebAuthn.
    pub id: String,
    /// Argon2id PHC string; `None` for OIDC-only users.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub passkeys: Vec<Passkey>,
    /// `issuer|subject` for OIDC sign-in.
    #[serde(default)]
    pub oidc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Token {
    pub id: String,
    pub user: String,
    pub device: String,
    /// SHA-256 of the token (the token itself is shown once).
    pub hash: String,
    pub created: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct UsersFile {
    pub users: Vec<User>,
    #[serde(default)]
    pub tokens: Vec<Token>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub user: String,
    pub expires: Instant,
    /// Project opened by `open_project` in this browser session.
    pub project: Option<String>,
}

pub const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

pub struct Config {
    pub data: PathBuf,
    pub web: PathBuf,
    pub public_url: String,
    pub oidc_issuer: Option<String>,
    pub oidc_client_id: Option<String>,
    pub oidc_client_secret: Option<String>,
    /// Role given to people the first time they sign in with OIDC.
    pub oidc_default_role: Role,
}

pub struct OidcPending {
    pub verifier: String,
    pub nonce: String,
    pub created: Instant,
}

pub struct App {
    pub cfg: Config,
    pub users: Mutex<UsersFile>,
    pub sessions: Mutex<HashMap<String, Session>>,
    pub projects: Mutex<HashMap<String, Arc<Mutex<Store>>>>,
    pub search: Mutex<HashMap<String, Arc<Mutex<mn_search::SearchIndex>>>>,
    pub setup_code: Mutex<Option<String>>,
    pub failures: Mutex<HashMap<String, (u32, Instant)>>,
    pub webauthn: Option<Webauthn>,
    pub pk_reg: Mutex<HashMap<String, PasskeyRegistration>>,
    pub pk_auth: Mutex<HashMap<String, (String, PasskeyAuthentication, Instant)>>,
    pub oidc_meta: Option<openidconnect::core::CoreProviderMetadata>,
    pub oidc_pending: Mutex<HashMap<String, OidcPending>>,
    pub serial_busy: Mutex<std::collections::HashSet<String>>,
}

pub fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn hash_password(pw: &str) -> Result<String, String> {
    if pw.chars().count() < 8 {
        return Err("passwords need at least 8 characters".into());
    }
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    Argon2::default().hash_password(pw.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| e.to_string())
}

pub fn verify_password(pw: &str, phc: &str) -> bool {
    PasswordHash::new(phc).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
}

/// A real Argon2 hash to verify against for unknown users (equal timing).
pub fn dummy_hash() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| hash_password("not-a-real-password").expect("hash"))
}

/// Constant-time string comparison (setup code).
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn valid_user_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_alphanumeric() || "._-@".contains(c))
}

impl App {
    pub fn users_path(&self) -> PathBuf {
        self.cfg.data.join("users.json")
    }

    pub fn load_users(path: &Path) -> UsersFile {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save_users(&self, u: &UsersFile) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(u).map_err(|e| e.to_string())?;
        mn_project::atomic_write(&self.users_path(), &bytes).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(self.users_path(), std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn new_session(&self, user: &str) -> String {
        let id = random_token(32);
        let mut s = self.sessions.lock().unwrap();
        let now = Instant::now();
        s.retain(|_, v| v.expires > now);
        s.insert(id.clone(), Session { user: user.into(), expires: now + SESSION_TTL, project: None });
        id
    }

    /// Too many failed sign-ins for this key (user name or address)?
    pub fn locked_out(&self, key: &str) -> bool {
        let f = self.failures.lock().unwrap();
        matches!(f.get(key), Some((n, t)) if *n >= 5 && t.elapsed() < Duration::from_secs(600))
    }

    pub fn note_failure(&self, key: &str) {
        let mut f = self.failures.lock().unwrap();
        let e = f.entry(key.to_string()).or_insert((0, Instant::now()));
        if e.1.elapsed() > Duration::from_secs(600) {
            *e = (0, Instant::now());
        }
        e.0 += 1;
        e.1 = Instant::now();
    }

    pub fn clear_failures(&self, key: &str) {
        self.failures.lock().unwrap().remove(key);
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.cfg.data.join("projects")
    }

    pub fn store(&self, id: &str) -> Result<Arc<Mutex<Store>>, String> {
        mn_sync::store::check_project_id(id).map_err(|e| e.to_string())?;
        let mut p = self.projects.lock().unwrap();
        if let Some(s) = p.get(id) {
            return Ok(s.clone());
        }
        let dir = self.projects_dir().join(id);
        if !dir.is_dir() {
            return Err(format!("no project {id:?} on this server"));
        }
        let s = Arc::new(Mutex::new(Store::open(&dir).map_err(|e| e.to_string())?));
        p.insert(id.to_string(), s.clone());
        Ok(s)
    }

    pub fn create_project(&self, id: &str) -> Result<(), String> {
        mn_sync::store::check_project_id(id).map_err(|e| e.to_string())?;
        let dir = self.projects_dir().join(id);
        if dir.exists() {
            return Err(format!("project {id:?} already exists"));
        }
        Store::open(&dir).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_projects(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.projects_dir())
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        v.retain(|id| mn_sync::store::check_project_id(id).is_ok());
        v.sort();
        v
    }
}
