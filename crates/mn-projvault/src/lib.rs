//! Project Vault (roadmap §3.4.6): finished projects packed into one
//! dynamically expanding VHDX file, browsed and searched without mounting
//! and without elevation.
//!
//! ```text
//! vault.vhdx                 dynamic VHDX (mn-vhdx)
//! └── FAT32 volume (fatfs)
//!     ├── MNVAULT.JSN        header: format, layout, compression, crypto (no secrets)
//!     ├── CATALOG.DB         SQLite catalog (serialized; sealed when encrypted)
//!     ├── README.TXT
//!     ├── packs/p000001.pak  packed layout: chunks, deduplicated by content
//!     └── projects/<name>/…  plain layout: files as they are
//! ```
//!
//! - **Packed layout**: files are cut with FastCDC (16/64/256 KiB), each
//!   chunk is identified by BLAKE3 (keyed when encrypted), compressed (LZ4
//!   or zstd 1–19, kept raw if that is smaller), optionally sealed with
//!   ChaCha20-Poly1305 or AES-256-GCM, and appended to 64 MiB pack files.
//! - **Plain layout**: no compression, dedup or encryption; the VHDX attaches
//!   in Windows or `qemu-nbd` and shows ordinary folders.
//!
//! The catalog is the commit point: chunks are written first, then a new
//! catalog replaces the old one (write `CATALOG.NEW`, remove, rename). An
//! interrupted archive leaves unreferenced chunks that `gc` drops.

pub mod crypto;
pub mod mirror;

use crypto::{AeadKind, KdfParams, KeyService, LocalKeys, NoKeys};
use fatfs::{FileSystem, FsOptions};
use mn_vhdx::{CreateOptions, Vhdx};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Vhdx(#[from] mn_vhdx::Error),
    #[error("catalog: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("damaged vault: {0}")]
    Corrupt(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("wrong passphrase")]
    WrongPassphrase,
    #[error("the vault is locked")]
    Locked,
    #[error("{0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Packed,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "algo", rename_all = "lowercase")]
pub enum Compression {
    None,
    Lz4,
    Zstd { level: i32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Crypto {
    pub aead: AeadKind,
    /// "passphrase" (key wrapped here) or "enclave" (key held by the micro-VM key daemon).
    pub key: String,
    #[serde(default)]
    pub kdf: Option<KdfParams>,
    pub wrapped: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub format: u32,
    pub vault_id: String,
    pub created: u64,
    pub layout: Layout,
    pub compression: Compression,
    pub dedup: bool,
    #[serde(default)]
    pub crypto: Option<Crypto>,
}

/// Options for a new vault.
#[derive(Debug, Clone)]
pub struct VaultOptions {
    pub virtual_size: u64,
    pub layout: Layout,
    pub compression: Compression,
    pub dedup: bool,
    pub encryption: Option<AeadKind>,
    /// Argon2id memory in KiB for passphrase vaults.
    pub kdf_memory_kib: u32,
    pub kdf_iterations: u32,
}

impl Default for VaultOptions {
    fn default() -> Self {
        VaultOptions {
            virtual_size: 512 << 30,
            layout: Layout::Packed,
            compression: Compression::Zstd { level: 3 },
            dedup: true,
            encryption: None,
            kdf_memory_kib: 64 * 1024,
            kdf_iterations: 3,
        }
    }
}

/// How a new vault gets its key.
pub enum NewKey {
    None,
    Passphrase(String),
    /// A key service that already holds a fresh master key (the micro-VM
    /// daemon); `wrapped` is its opaque wrapped-key blob to store.
    Service { service: Box<dyn KeyService>, wrapped: String },
}

/// Files never worth archiving: build output and caches that can be
/// regenerated (`drop_rebuildable`).
pub const REBUILDABLE: &[&str] = &[
    "**/node_modules/**",
    "**/target/**",
    "**/.pio/**",
    "**/build/**",
    "**/__pycache__/**",
    "**/.venv/**",
    "**/.maker/cache/**",
    "**/.gradle/**",
    "**/*.o",
    "**/*.obj",
];

#[derive(Debug, Clone, Default)]
pub struct ArchiveOptions {
    pub drop_rebuildable: bool,
    pub exclude: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
    pub current: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ArchiveReport {
    pub project: String,
    pub files: u64,
    pub bytes: u64,
    /// Bytes added to the vault (after dedup and compression).
    pub stored: u64,
    pub new_chunks: u64,
    pub reused_chunks: u64,
    pub skipped: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectInfo {
    pub name: String,
    pub source: String,
    pub archived_at: u64,
    pub files: u64,
    pub bytes: u64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub project: String,
    pub path: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VerifyReport {
    pub chunks: u64,
    pub files: u64,
    pub bad: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub projects: u64,
    pub files: u64,
    pub logical_bytes: u64,
    pub stored_bytes: u64,
    pub chunks: u64,
    pub vhdx_bytes: u64,
    pub virtual_size: u64,
    pub unclean: bool,
}

const HEADER_FILE: &str = "MNVAULT.JSN";
const CATALOG: &str = "CATALOG.DB";
const CATALOG_NEW: &str = "CATALOG.NEW";
const PACK_MAX: u64 = 64 << 20;
const CDC: (u32, u32, u32) = (16 << 10, 64 << 10, 256 << 10);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS projects(name TEXT PRIMARY KEY, source TEXT NOT NULL, archived_at INTEGER NOT NULL, files INTEGER NOT NULL, bytes INTEGER NOT NULL, note TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS files(project TEXT NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL, size INTEGER NOT NULL, mode INTEGER NOT NULL, mtime INTEGER NOT NULL, hash BLOB, chunks BLOB, target TEXT, PRIMARY KEY(project, path));
CREATE TABLE IF NOT EXISTS chunks(id BLOB PRIMARY KEY, pack INTEGER NOT NULL, off INTEGER NOT NULL, len INTEGER NOT NULL, size INTEGER NOT NULL, refs INTEGER NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(project UNINDEXED, path, symbols, body, tokenize='trigram');
";

/// Encode a path component for FAT (plain layout): `%XX` for characters
/// FAT can't hold (including anything outside the BMP), `%` itself, and
/// trailing dots/spaces.
pub fn fat_component(c: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = c.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        let trailing = i == chars.len() - 1 && (*ch == '.' || *ch == ' ');
        // Outside the BMP (emoji...) needs UTF-16 surrogates, which the FAT
        // driver refuses (found by the round-trip property test).
        if "\"*/:<>?\\|%".contains(*ch) || (*ch as u32) < 0x20 || (*ch as u32) > 0xFFFF || trailing {
            for b in ch.to_string().bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(*ch);
        }
    }
    out
}

/// Words worth searching for in source files (a light symbol index: C
/// defines and functions, OpenSCAD modules, Python/Rust/JS definitions).
pub fn symbols(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.lines().take(20_000) {
        let t = line.trim_start();
        for pre in ["#define ", "module ", "function ", "def ", "fn ", "pub fn ", "class ", "struct ", "void ", "int ", "bool ", "float "] {
            if let Some(rest) = t.strip_prefix(pre) {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let is_fn_decl = !matches!(pre, "void " | "int " | "bool " | "float ") || rest[name.len()..].trim_start().starts_with('(');
                if name.len() > 1 && is_fn_decl {
                    out.push(name);
                }
                break;
            }
        }
    }
    out.join(" ")
}

pub struct Vault {
    path: PathBuf,
    header: Header,
    fs: Option<FileSystem<Vhdx>>,
    writable: bool,
    keys: Option<Box<dyn KeyService>>,
    cat: Option<Connection>,
    unclean: bool,
    virtual_size: u64,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault").field("path", &self.path).field("header", &self.header).finish()
    }
}

impl Vault {
    /// Create a new vault file (fails if it exists).
    pub fn create(path: &Path, opt: &VaultOptions, key: NewKey) -> Result<Vault> {
        if opt.layout == Layout::Plain && (opt.encryption.is_some() || opt.compression != Compression::None) {
            return Err(Error::Invalid("the plain layout stores files as they are: no compression or encryption".into()));
        }
        if let Compression::Zstd { level } = opt.compression {
            if !(1..=19).contains(&level) {
                return Err(Error::Invalid("zstd level must be 1–19".into()));
            }
        }
        let (crypto, keys): (Option<Crypto>, Box<dyn KeyService>) = match (opt.encryption, key) {
            (None, NewKey::None) => (None, Box::new(NoKeys)),
            (Some(kind), NewKey::Passphrase(p)) => {
                if p.chars().count() < 8 {
                    return Err(Error::Invalid("use a passphrase of at least 8 characters".into()));
                }
                let (kdf, wrapped, keys) = crypto::new_master(kind, &p, KdfParams::new(opt.kdf_memory_kib, opt.kdf_iterations))?;
                (Some(Crypto { aead: kind, key: "passphrase".into(), kdf: Some(kdf), wrapped }), Box::new(keys))
            }
            (Some(kind), NewKey::Service { service, wrapped }) => (Some(Crypto { aead: kind, key: "enclave".into(), kdf: None, wrapped }), service),
            (None, _) => return Err(Error::Invalid("a key was given but encryption is off".into())),
            (Some(_), NewKey::None) => return Err(Error::Invalid("encryption needs a passphrase or a key service".into())),
        };
        if opt.virtual_size < 512 << 20 {
            return Err(Error::Invalid("a vault needs at least 512 MiB of virtual size".into()));
        }
        // FAT32 needs at least 65,525 clusters: the largest cluster (≤ 32 KiB)
        // that keeps a comfortable margin above that.
        let mut cluster: u32 = 32 * 1024;
        while cluster > 4096 && opt.virtual_size / (cluster as u64) < 70_000 {
            cluster /= 2;
        }
        let mut disk = Vhdx::create(path, CreateOptions::new(opt.virtual_size))?;
        fatfs::format_volume(
            &mut disk,
            fatfs::FormatVolumeOptions::new().fat_type(fatfs::FatType::Fat32).volume_label(*b"MNVAULT    ").bytes_per_cluster(cluster).volume_id(rand::random()),
        )?;
        disk.seek(SeekFrom::Start(0))?;
        let fs = FileSystem::new(disk, FsOptions::new())?;
        let header = Header {
            format: 1,
            vault_id: uuid::Uuid::new_v4().to_string(),
            created: now(),
            layout: opt.layout,
            compression: opt.compression,
            dedup: opt.dedup,
            crypto,
        };
        {
            let root = fs.root_dir();
            root.create_file(HEADER_FILE)?.write_all(&serde_json::to_vec_pretty(&header).expect("header"))?;
            root.create_file("README.TXT")?.write_all(README.as_bytes())?;
            root.create_dir(if opt.layout == Layout::Packed { "packs" } else { "projects" })?;
        }
        let cat = Connection::open_in_memory()?;
        cat.execute_batch(SCHEMA)?;
        let mut v = Vault { path: path.to_path_buf(), header, fs: Some(fs), writable: true, keys: Some(keys), cat: Some(cat), unclean: false, virtual_size: opt.virtual_size };
        v.commit()?;
        Ok(v)
    }

    /// Open a vault. Unencrypted vaults are ready; encrypted ones need
    /// [`unlock_passphrase`](Self::unlock_passphrase) or [`unlock_service`](Self::unlock_service).
    pub fn open(path: &Path, writable: bool) -> Result<Vault> {
        let disk = Vhdx::open(path, writable)?;
        let virtual_size = disk.virtual_size();
        let fs = FileSystem::new(disk, FsOptions::new())?;
        let unclean = fs.read_status_flags()?.dirty();
        let mut raw = Vec::new();
        fs.root_dir().open_file(HEADER_FILE).map_err(|_| Error::Corrupt("not a Project Vault (no MNVAULT.JSN)".into()))?.read_to_end(&mut raw)?;
        let header: Header = serde_json::from_slice(&raw).map_err(|e| Error::Corrupt(format!("header: {e}")))?;
        if header.format != 1 {
            return Err(Error::Unsupported(format!("vault format {}", header.format)));
        }
        let mut v = Vault { path: path.to_path_buf(), header, fs: Some(fs), writable, keys: None, cat: None, unclean, virtual_size };
        if v.header.crypto.is_none() {
            v.keys = Some(Box::new(NoKeys));
            v.load_catalog()?;
        }
        Ok(v)
    }

    pub fn header(&self) -> &Header {
        &self.header
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn is_locked(&self) -> bool {
        self.cat.is_none()
    }
    /// The volume was not closed cleanly last time (run `verify`).
    pub fn unclean(&self) -> bool {
        self.unclean
    }

    pub fn unlock_passphrase(&mut self, passphrase: &str) -> Result<()> {
        let c = self.header.crypto.clone().ok_or(Error::Invalid("this vault is not encrypted".into()))?;
        if c.key != "passphrase" {
            return Err(Error::Invalid("this vault's key is held by the micro-VM key daemon".into()));
        }
        let kdf = c.kdf.ok_or(Error::Corrupt("missing key derivation parameters".into()))?;
        let keys: LocalKeys = crypto::unwrap_master(c.aead, passphrase, &kdf, &c.wrapped)?;
        self.keys = Some(Box::new(keys));
        self.load_catalog().inspect_err(|_| self.keys = None)
    }

    /// Unlock with an external key service (micro-VM daemon) that has
    /// already unwrapped this vault's `crypto.wrapped` blob.
    pub fn unlock_service(&mut self, service: Box<dyn KeyService>) -> Result<()> {
        self.keys = Some(service);
        self.load_catalog().inspect_err(|_| self.keys = None)
    }

    /// Forget keys and the decrypted catalog.
    pub fn lock(&mut self) {
        self.keys = None;
        if self.header.crypto.is_some() {
            self.cat = None;
        }
    }

    fn fs(&self) -> &FileSystem<Vhdx> {
        self.fs.as_ref().expect("filesystem open")
    }

    fn cat(&self) -> Result<&Connection> {
        self.cat.as_ref().ok_or(Error::Locked)
    }

    fn keys(&mut self) -> Result<&mut Box<dyn KeyService>> {
        self.keys.as_mut().ok_or(Error::Locked)
    }

    fn load_catalog(&mut self) -> Result<()> {
        let mut raw = Vec::new();
        {
            let root = self.fs().root_dir();
            match root.open_file(CATALOG) {
                Ok(mut f) => {
                    f.read_to_end(&mut raw)?;
                }
                Err(_) => {
                    // Interrupted commit: the new catalog is complete, the old one gone.
                    root.open_file(CATALOG_NEW).map_err(|_| Error::Corrupt("no catalog".into()))?.read_to_end(&mut raw)?;
                }
            }
        }
        let plain = self.keys()?.open(b"catalog", &raw)?;
        let mut cat = Connection::open_in_memory()?;
        cat.deserialize_read_exact(rusqlite::MAIN_DB, &plain[..], plain.len(), false)?;
        cat.execute_batch(SCHEMA)?;
        self.cat = Some(cat);
        Ok(())
    }

    /// Write the catalog: the atomic commit point for every change.
    fn commit(&mut self) -> Result<()> {
        let data = self.cat.as_mut().ok_or(Error::Locked)?.serialize(rusqlite::MAIN_DB)?.to_vec();
        let sealed = self.keys()?.seal(b"catalog", &data)?;
        let root = self.fs().root_dir();
        {
            let mut f = root.create_file(CATALOG_NEW)?;
            f.truncate()?;
            f.write_all(&sealed)?;
            f.flush()?;
        }
        let _ = root.remove(CATALOG);
        root.rename(CATALOG_NEW, &root, CATALOG)?;
        Ok(())
    }

    // ------------------------------------------------------------- archive

    /// Pack the folder `src` into the vault as project `name`.
    pub fn archive(&mut self, src: &Path, name: &str, opt: &ArchiveOptions, progress: &mut dyn FnMut(&Progress)) -> Result<ArchiveReport> {
        if !self.writable {
            return Err(Error::Invalid("opened read-only".into()));
        }
        let name = name.trim();
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.len() > 120 {
            return Err(Error::Invalid("project names can't be empty or contain slashes".into()));
        }
        if self.cat()?.query_row("SELECT 1 FROM projects WHERE name=?1", [name], |_| Ok(())).optional()?.is_some() {
            return Err(Error::Invalid(format!("{name} is already in the vault")));
        }
        let mut globs = globset::GlobSetBuilder::new();
        let pats: Vec<String> = opt.exclude.iter().cloned().chain(if opt.drop_rebuildable { REBUILDABLE.iter().map(|s| s.to_string()).collect() } else { vec![] }).collect();
        for p in &pats {
            globs.add(globset::Glob::new(p).map_err(|e| Error::Invalid(format!("{p}: {e}")))?);
            // Also match the directory itself so whole trees are skipped.
            if let Some(d) = p.strip_suffix("/**") {
                globs.add(globset::Glob::new(d).map_err(|e| Error::Invalid(e.to_string()))?);
            }
        }
        let globs = globs.build().map_err(|e| Error::Invalid(e.to_string()))?;

        // Walk first so progress has totals.
        let mut items: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
        let mut rep = ArchiveReport { project: name.to_string(), ..Default::default() };
        let mut stack = vec![(src.to_path_buf(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            for e in fs::read_dir(&dir)? {
                let e = e?;
                let Ok(fname) = e.file_name().into_string() else {
                    rep.skipped.push((e.path().display().to_string(), "name is not valid UTF-8".into()));
                    continue;
                };
                let r = if rel.is_empty() { fname } else { format!("{rel}/{fname}") };
                if globs.is_match(&r) {
                    continue;
                }
                let m = fs::symlink_metadata(e.path())?;
                if m.is_dir() {
                    stack.push((e.path(), r.clone()));
                }
                items.push((r, e.path(), m));
            }
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        let mut pg = Progress { total_files: items.iter().filter(|i| i.2.is_file()).count() as u64, total_bytes: items.iter().filter(|i| i.2.is_file()).map(|i| i.2.len()).sum(), ..Default::default() };

        let layout = self.header.layout;
        if layout == Layout::Plain {
            // FAT is case-insensitive: `Readme.md` and `README.md` are one
            // entry, and the second write used to overwrite the first
            // (found by the round-trip property test). Refuse before
            // writing anything.
            let mut seen: std::collections::HashMap<String, &str> = std::collections::HashMap::new();
            for (rel, _, _) in &items {
                let key = rel.split('/').map(|c| fat_component(c).to_lowercase()).collect::<Vec<_>>().join("/");
                if let Some(other) = seen.insert(key, rel) {
                    return Err(Error::Invalid(format!(
                        "'{other}' and '{rel}' differ only in letter case, which the plain (FAT) layout can't hold: use the packed layout"
                    )));
                }
            }
        }
        if layout == Layout::Plain {
            self.fs().root_dir().open_dir("projects")?.create_dir(&fat_component(name))?;
        }
        let mut pack = PackWriter::resume(self)?;
        let tx_rows: Vec<FileRow> = {
            let mut rows = Vec::new();
            for (rel, abs, m) in &items {
                #[cfg(unix)]
                let mode = std::os::unix::fs::PermissionsExt::mode(&m.permissions());
                #[cfg(not(unix))]
                let mode = if m.permissions().readonly() { 0o444 } else { 0o644 };
                let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
                let ft = m.file_type();
                if ft.is_symlink() {
                    let target = fs::read_link(abs)?.to_string_lossy().into_owned();
                    rows.push(FileRow { path: rel.clone(), kind: "symlink", size: 0, mode, mtime, hash: None, chunks: None, target: Some(target), text: None });
                } else if ft.is_dir() {
                    if layout == Layout::Plain {
                        self.plain_dir(name, rel)?.create_dir(&fat_component(rel.rsplit('/').next().unwrap_or(rel)))?;
                    }
                    rows.push(FileRow { path: rel.clone(), kind: "dir", size: 0, mode, mtime, hash: None, chunks: None, target: None, text: None });
                } else if ft.is_file() {
                    pg.current = rel.clone();
                    progress(&pg);
                    let mut text_sample = Vec::new();
                    let (hash, chunks) = if layout == Layout::Plain {
                        if m.len() >= 4 << 30 {
                            rep.skipped.push((rel.clone(), "larger than 4 GiB, which FAT32 can't hold: use the packed layout".into()));
                            continue;
                        }
                        let dir = self.plain_dir(name, rel)?;
                        let mut out = dir.create_file(&fat_component(rel.rsplit('/').next().unwrap_or(rel)))?;
                        let mut inp = fs::File::open(abs)?;
                        let mut h = blake3::Hasher::new();
                        let mut buf = vec![0u8; 1 << 20];
                        loop {
                            let n = inp.read(&mut buf)?;
                            if n == 0 {
                                break;
                            }
                            if text_sample.len() < 256 << 10 {
                                text_sample.extend_from_slice(&buf[..n.min((256 << 10) - text_sample.len())]);
                            }
                            h.update(&buf[..n]);
                            out.write_all(&buf[..n])?;
                        }
                        rep.stored += m.len();
                        (h.finalize().as_bytes().to_vec(), None)
                    } else {
                        let mut ids: Vec<u8> = Vec::new();
                        for c in fastcdc::v2020::StreamCDC::new(fs::File::open(abs)?, CDC.0, CDC.1, CDC.2) {
                            let c = c.map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
                            if text_sample.len() < 256 << 10 {
                                text_sample.extend_from_slice(&c.data[..c.data.len().min((256 << 10) - text_sample.len())]);
                            }
                            let id = self.put_chunk(&mut pack, &c.data, &mut rep)?;
                            ids.extend_from_slice(&id);
                        }
                        let fh = self.keys()?.chunk_id(&ids)?;
                        (fh.to_vec(), Some(ids))
                    };
                    let text = std::str::from_utf8(&text_sample).ok().filter(|t| !t.contains('\0') && !t.is_empty()).map(str::to_string);
                    rows.push(FileRow { path: rel.clone(), kind: "file", size: m.len(), mode, mtime, hash: Some(hash), chunks, target: None, text });
                    pg.files += 1;
                    pg.bytes += m.len();
                    rep.files += 1;
                    rep.bytes += m.len();
                }
            }
            rows
        };
        pack.finish(self)?;
        let cat = self.cat.as_mut().ok_or(Error::Locked)?;
        let tx = cat.transaction()?;
        tx.execute("INSERT INTO projects(name, source, archived_at, files, bytes, note) VALUES (?1,?2,?3,?4,?5,?6)", params![name, src.display().to_string(), now() as i64, rep.files as i64, rep.bytes as i64, opt.note])?;
        for r in &tx_rows {
            tx.execute(
                "INSERT INTO files(project, path, kind, size, mode, mtime, hash, chunks, target) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![name, r.path, r.kind, r.size as i64, r.mode as i64, r.mtime as i64, r.hash, r.chunks, r.target],
            )?;
            if let Some(ids) = &r.chunks {
                for id in ids.as_chunks::<32>().0.iter().map(|c| &c[..]) {
                    tx.execute("UPDATE chunks SET refs = refs + 1 WHERE id = ?1", [id])?;
                }
            }
            let syms = r.text.as_deref().map(symbols).unwrap_or_default();
            tx.execute("INSERT INTO fts(project, path, symbols, body) VALUES (?1,?2,?3,?4)", params![name, r.path, syms, r.text.as_deref().unwrap_or("")])?;
        }
        tx.commit()?;
        self.commit()?;
        pg.current.clear();
        progress(&pg);
        Ok(rep)
    }

    fn plain_dir(&self, project: &str, rel: &str) -> Result<fatfs::Dir<'_, Vhdx>> {
        let mut d = self.fs().root_dir().open_dir("projects")?.open_dir(&fat_component(project))?;
        let parts: Vec<&str> = rel.split('/').collect();
        for p in &parts[..parts.len() - 1] {
            d = d.open_dir(&fat_component(p))?;
        }
        Ok(d)
    }

    fn put_chunk(&mut self, pack: &mut PackWriter, data: &[u8], rep: &mut ArchiveReport) -> Result<[u8; 32]> {
        let id = self.keys()?.chunk_id(data)?;
        if self.header.dedup {
            let known = self.cat()?.query_row("SELECT 1 FROM chunks WHERE id = ?1", [&id[..]], |_| Ok(())).optional()?.is_some() || pack.ids.contains(&id);
            if known {
                rep.reused_chunks += 1;
                return Ok(id);
            }
        }
        let body = compress(self.header.compression, data);
        let sealed = self.keys()?.seal(&id, &body)?;
        let (packno, off) = pack.append(self, &sealed)?;
        pack.pending.push((id, packno, off, sealed.len() as u64, data.len() as u64));
        pack.ids.insert(id);
        rep.new_chunks += 1;
        rep.stored += sealed.len() as u64;
        Ok(id)
    }

    fn read_chunk(&mut self, id: &[u8]) -> Result<Vec<u8>> {
        let (pack, off, len): (i64, i64, i64) = self.cat()?.query_row("SELECT pack, off, len FROM chunks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?.ok_or_else(|| Error::Corrupt("chunk missing from the catalog".into()))?;
        let mut sealed = vec![0u8; len as usize];
        {
            let mut f = self.fs().root_dir().open_dir("packs")?.open_file(&pack_name(pack as u64))?;
            f.seek(SeekFrom::Start(off as u64))?;
            f.read_exact(&mut sealed)?;
        }
        let body = self.keys()?.open(id, &sealed)?;
        let data = decompress(&body)?;
        if self.keys()?.chunk_id(&data)? != id {
            return Err(Error::Corrupt("chunk content doesn't match its ID".into()));
        }
        Ok(data)
    }

    // ------------------------------------------------------------- browse

    pub fn projects(&self) -> Result<Vec<ProjectInfo>> {
        let mut st = self.cat()?.prepare("SELECT name, source, archived_at, files, bytes, note FROM projects ORDER BY archived_at DESC")?;
        let rows = st.query_map([], |r| Ok(ProjectInfo { name: r.get(0)?, source: r.get(1)?, archived_at: r.get::<_, i64>(2)? as u64, files: r.get::<_, i64>(3)? as u64, bytes: r.get::<_, i64>(4)? as u64, note: r.get(5)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Children of `dir` ("" for the project root).
    pub fn list(&self, project: &str, dir: &str) -> Result<Vec<Entry>> {
        let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        let mut st = self.cat()?.prepare("SELECT path, kind, size, mtime FROM files WHERE project = ?1 AND path LIKE ?2 ESCAPE '\\' ORDER BY kind != 'dir', path")?;
        let like = format!("{}%", prefix.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let rows = st.query_map(params![project, like], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
        let mut out = Vec::new();
        for r in rows {
            let (path, kind, size, mtime) = r?;
            let rest = &path[prefix.len()..];
            if rest.is_empty() || rest.contains('/') {
                continue;
            }
            out.push(Entry { name: rest.to_string(), path: path.clone(), kind, size: size as u64, mtime: mtime as u64 });
        }
        Ok(out)
    }

    /// One file's bytes, checked against its stored hash.
    pub fn read_file(&mut self, project: &str, path: &str) -> Result<Vec<u8>> {
        let (kind, hash, chunks): (String, Option<Vec<u8>>, Option<Vec<u8>>) = self
            .cat()?
            .query_row("SELECT kind, hash, chunks FROM files WHERE project=?1 AND path=?2", params![project, path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or_else(|| Error::Invalid(format!("{path} is not in {project}")))?;
        if kind != "file" {
            return Err(Error::Invalid(format!("{path} is a {kind}")));
        }
        let data = if self.header.layout == Layout::Plain {
            let mut f = self.plain_dir(project, path)?.open_file(&fat_component(path.rsplit('/').next().unwrap_or(path)))?;
            let mut b = Vec::new();
            f.read_to_end(&mut b)?;
            if hash.as_deref() != Some(blake3::hash(&b).as_bytes()) {
                return Err(Error::Corrupt(format!("{path} doesn't match its stored hash")));
            }
            b
        } else {
            let ids = chunks.unwrap_or_default();
            let mut b = Vec::new();
            for id in ids.as_chunks::<32>().0.iter().map(|c| &c[..]) {
                b.extend_from_slice(&self.read_chunk(id)?);
            }
            if hash.as_deref() != Some(&self.keys()?.chunk_id(&ids)?[..]) {
                return Err(Error::Corrupt(format!("{path}'s chunk list doesn't match its hash")));
            }
            b
        };
        Ok(data)
    }

    /// Full-text search over paths, symbols and text (trigram; 3+ characters).
    pub fn search(&self, q: &str, limit: usize) -> Result<Vec<Hit>> {
        let q = q.trim();
        if q.chars().count() < 3 {
            return Ok(vec![]);
        }
        let phrase = format!("\"{}\"", q.replace('"', "\"\""));
        let mut st = self.cat()?.prepare("SELECT project, path, snippet(fts, 3, '\u{1}', '\u{2}', '…', 10) FROM fts WHERE fts MATCH ?1 ORDER BY bm25(fts) LIMIT ?2")?;
        let rows = st.query_map(params![phrase, limit as i64], |r| Ok(Hit { project: r.get(0)?, path: r.get(1)?, snippet: r.get(2)? }))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ------------------------------------------------------------- revive

    /// Unpack `project` into `dest` (must not exist), verifying every file.
    pub fn extract(&mut self, project: &str, dest: &Path, progress: &mut dyn FnMut(&Progress)) -> Result<u64> {
        if dest.exists() {
            return Err(Error::Invalid(format!("{} already exists", dest.display())));
        }
        type Row = (String, String, i64, i64, i64, Option<String>);
        let rows: Vec<Row> = {
            let mut st = self.cat()?.prepare("SELECT path, kind, size, mode, mtime, target FROM files WHERE project=?1 ORDER BY path")?;
            let r = st.query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
            r.collect::<std::result::Result<_, _>>()?
        };
        if rows.is_empty() && self.cat()?.query_row("SELECT 1 FROM projects WHERE name=?1", [project], |_| Ok(())).optional()?.is_none() {
            return Err(Error::Invalid(format!("{project} is not in the vault")));
        }
        let mut pg = Progress { total_files: rows.iter().filter(|r| r.1 == "file").count() as u64, total_bytes: rows.iter().map(|r| r.2 as u64).sum(), ..Default::default() };
        let tmp = dest.with_extension("mn-revive-tmp");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp)?;
        for (path, kind, size, mode, mtime, target) in &rows {
            let out = tmp.join(path);
            match kind.as_str() {
                "dir" => fs::create_dir_all(&out)?,
                "symlink" => {
                    if let Some(p) = out.parent() {
                        fs::create_dir_all(p)?;
                    }
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(target.as_deref().unwrap_or(""), &out)?;
                }
                _ => {
                    pg.current = path.clone();
                    progress(&pg);
                    let data = self.read_file(project, path)?;
                    if let Some(p) = out.parent() {
                        fs::create_dir_all(p)?;
                    }
                    fs::write(&out, &data)?;
                    #[cfg(unix)]
                    fs::set_permissions(&out, std::os::unix::fs::PermissionsExt::from_mode(*mode as u32 & 0o7777))?;
                    let _ = fs::File::options().write(true).open(&out).and_then(|f| f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(*mtime as u64)));
                    pg.files += 1;
                    pg.bytes += *size as u64;
                }
            }
        }
        fs::rename(&tmp, dest)?;
        pg.current.clear();
        progress(&pg);
        Ok(pg.files)
    }

    /// Remove a project from the catalog (space is reclaimed by `gc` / `compact`).
    pub fn remove_project(&mut self, project: &str) -> Result<()> {
        let cat = self.cat.as_mut().ok_or(Error::Locked)?;
        let tx = cat.transaction()?;
        {
            let mut st = tx.prepare("SELECT chunks FROM files WHERE project=?1 AND chunks IS NOT NULL")?;
            let lists: Vec<Vec<u8>> = st.query_map([project], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
            for ids in lists {
                for id in ids.as_chunks::<32>().0.iter().map(|c| &c[..]) {
                    tx.execute("UPDATE chunks SET refs = refs - 1 WHERE id = ?1", [id])?;
                }
            }
        }
        tx.execute("DELETE FROM files WHERE project=?1", [project])?;
        tx.execute("DELETE FROM fts WHERE project=?1", [project])?;
        if tx.execute("DELETE FROM projects WHERE name=?1", [project])? == 0 {
            return Err(Error::Invalid(format!("{project} is not in the vault")));
        }
        tx.commit()?;
        if self.header.layout == Layout::Plain {
            fn rm(d: &fatfs::Dir<'_, Vhdx>) -> std::io::Result<()> {
                for e in d.iter() {
                    let e = e?;
                    let n = e.file_name();
                    if n == "." || n == ".." {
                        continue;
                    }
                    if e.is_dir() {
                        rm(&e.to_dir())?;
                    }
                    d.remove(&n)?;
                }
                Ok(())
            }
            let projects = self.fs().root_dir().open_dir("projects")?;
            if let Ok(d) = projects.open_dir(&fat_component(project)) {
                rm(&d)?;
            }
            let _ = projects.remove(&fat_component(project));
        }
        self.commit()
    }

    /// Drop chunks no project references (the pack space stays allocated
    /// until `compact`).
    pub fn gc(&mut self) -> Result<u64> {
        let n = self.cat()?.execute("DELETE FROM chunks WHERE refs <= 0", [])?;
        self.commit()?;
        Ok(n as u64)
    }

    /// Re-read every chunk (packed) or file (plain) and check it.
    pub fn verify(&mut self) -> Result<VerifyReport> {
        let mut rep = VerifyReport::default();
        if self.header.layout == Layout::Packed {
            let ids: Vec<Vec<u8>> = {
                let mut st = self.cat()?.prepare("SELECT id FROM chunks")?;
                let r = st.query_map([], |r| r.get(0))?;
                r.collect::<std::result::Result<_, _>>()?
            };
            for id in ids {
                rep.chunks += 1;
                if let Err(e) = self.read_chunk(&id) {
                    rep.bad.push(format!("chunk {}: {e}", hex(&id[..6])));
                }
            }
        }
        let files: Vec<(String, String)> = {
            let mut st = self.cat()?.prepare("SELECT project, path FROM files WHERE kind='file'")?;
            let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            r.collect::<std::result::Result<_, _>>()?
        };
        for (p, f) in files {
            rep.files += 1;
            if let Err(e) = self.read_file(&p, &f) {
                rep.bad.push(format!("{p}/{f}: {e}"));
            }
        }
        if rep.bad.is_empty() {
            self.unclean = false;
        }
        Ok(rep)
    }

    pub fn stats(&self) -> Result<Stats> {
        let c = self.cat()?;
        let (projects, files, logical): (i64, i64, i64) = c.query_row("SELECT (SELECT count(*) FROM projects), (SELECT count(*) FROM files WHERE kind='file'), (SELECT coalesce(sum(size),0) FROM files)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let (chunks, stored): (i64, i64) = c.query_row("SELECT count(*), coalesce(sum(len),0) FROM chunks", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Stats {
            projects: projects as u64,
            files: files as u64,
            logical_bytes: logical as u64,
            stored_bytes: if self.header.layout == Layout::Plain { logical as u64 } else { stored as u64 },
            chunks: chunks as u64,
            vhdx_bytes: fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0),
            virtual_size: self.virtual_size,
            unclean: self.unclean,
        })
    }

    /// Copy live projects into a fresh vault at `dest` with the same
    /// settings, dropping space held by removed projects. The caller swaps
    /// files afterwards. `new_key` must match the encryption setting.
    pub fn compact_into(&mut self, dest: &Path, new_key: NewKey, kdf_memory_kib: u32) -> Result<Vault> {
        let opt = VaultOptions {
            virtual_size: self.virtual_size,
            layout: self.header.layout,
            compression: self.header.compression,
            dedup: self.header.dedup,
            encryption: self.header.crypto.as_ref().map(|c| c.aead),
            kdf_memory_kib,
            kdf_iterations: 3,
        };
        let mut out = Vault::create(dest, &opt, new_key)?;
        let staging = dest.with_extension("mn-compact");
        for p in self.projects()? {
            let _ = fs::remove_dir_all(&staging);
            self.extract(&p.name, &staging, &mut |_| {})?;
            out.archive(&staging, &p.name, &ArchiveOptions { note: p.note.clone(), ..Default::default() }, &mut |_| {})?;
            out.cat()?.execute("UPDATE projects SET source=?2, archived_at=?3 WHERE name=?1", params![p.name, p.source, p.archived_at as i64])?;
            let _ = fs::remove_dir_all(&staging);
        }
        out.commit()?;
        Ok(out)
    }

    /// Flush everything and mark the volume clean.
    pub fn close(mut self) -> Result<()> {
        if let Some(fs) = self.fs.take() {
            if self.writable {
                fs.unmount()?;
            }
        }
        Ok(())
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        if let Some(fs) = self.fs.take() {
            if self.writable {
                let _ = fs.unmount();
            }
        }
    }
}

struct FileRow {
    path: String,
    kind: &'static str,
    size: u64,
    mode: u32,
    mtime: u64,
    hash: Option<Vec<u8>>,
    chunks: Option<Vec<u8>>,
    target: Option<String>,
    text: Option<String>,
}

fn pack_name(n: u64) -> String {
    format!("p{n:06}.pak")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Appends to the current pack; starts a new one past 64 MiB.
struct PackWriter {
    no: u64,
    size: u64,
    pending: Vec<([u8; 32], u64, u64, u64, u64)>,
    ids: std::collections::HashSet<[u8; 32]>,
}

impl PackWriter {
    fn resume(v: &Vault) -> Result<PackWriter> {
        if v.header.layout == Layout::Plain {
            return Ok(PackWriter { no: 0, size: 0, pending: vec![], ids: Default::default() });
        }
        let no: Option<String> = v.cat()?.query_row("SELECT v FROM meta WHERE k='pack'", [], |r| r.get(0)).optional()?;
        let no = no.and_then(|s| s.parse().ok()).unwrap_or(1u64);
        let size = v.fs().root_dir().open_dir("packs")?.open_file(&pack_name(no)).ok().map(|mut f| f.seek(SeekFrom::End(0)).unwrap_or(0)).unwrap_or(0);
        Ok(PackWriter { no, size, pending: vec![], ids: Default::default() })
    }

    fn append(&mut self, v: &Vault, data: &[u8]) -> Result<(u64, u64)> {
        if self.size > 0 && self.size + data.len() as u64 > PACK_MAX {
            self.no += 1;
            self.size = 0;
        }
        let packs = v.fs().root_dir().open_dir("packs")?;
        let mut f = match packs.open_file(&pack_name(self.no)) {
            Ok(f) => f,
            Err(_) => packs.create_file(&pack_name(self.no))?,
        };
        f.seek(SeekFrom::Start(self.size))?;
        f.write_all(data)?;
        let off = self.size;
        self.size += data.len() as u64;
        Ok((self.no, off))
    }

    fn finish(self, v: &mut Vault) -> Result<()> {
        let cat = v.cat.as_mut().ok_or(Error::Locked)?;
        let tx = cat.transaction()?;
        for (id, pack, off, len, size) in &self.pending {
            tx.execute("INSERT OR IGNORE INTO chunks(id, pack, off, len, size, refs) VALUES (?1,?2,?3,?4,?5,0)", params![&id[..], *pack as i64, *off as i64, *len as i64, *size as i64])?;
        }
        tx.execute("INSERT OR REPLACE INTO meta(k, v) VALUES ('pack', ?1)", [self.no.max(1).to_string()])?;
        tx.commit()?;
        Ok(())
    }
}

fn compress(c: Compression, data: &[u8]) -> Vec<u8> {
    let packed = match c {
        Compression::None => None,
        Compression::Lz4 => Some([vec![1u8], lz4_flex::compress_prepend_size(data)].concat()),
        Compression::Zstd { level } => zstd::bulk::compress(data, level).ok().map(|z| [vec![2u8], z].concat()),
    };
    match packed {
        Some(p) if p.len() < data.len() + 1 => p,
        _ => [vec![0u8], data.to_vec()].concat(),
    }
}

fn decompress(body: &[u8]) -> Result<Vec<u8>> {
    let (&algo, rest) = body.split_first().ok_or_else(|| Error::Corrupt("empty chunk".into()))?;
    match algo {
        0 => Ok(rest.to_vec()),
        1 => lz4_flex::decompress_size_prepended(rest).map_err(|e| Error::Corrupt(e.to_string())),
        2 => zstd::bulk::decompress(rest, (CDC.2 as usize) + 1024).map_err(|e| Error::Corrupt(e.to_string())),
        _ => Err(Error::Corrupt(format!("unknown compression {algo}"))),
    }
}

const README: &str = "This is a Maker's Notebook Project Vault.\r\n\r\nOpen it in Maker's Notebook (Project Vault column) to browse, search and revive projects.\r\nIn the packed layout the projects are stored as deduplicated, compressed (and possibly encrypted)\r\nchunks in packs/; the catalog in CATALOG.DB lists them. In the plain layout they are ordinary\r\nfolders under projects/.\r\n";

#[cfg(test)]
mod tests;
