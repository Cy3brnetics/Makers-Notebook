//! A pure-Rust reader for Kiwix ZIM archives.
//!
//! Layout (all integers little-endian): an 80-byte header, the MIME type
//! list (NUL-terminated strings ending with an empty one), the URL pointer
//! list (`u64` per entry, sorted by namespace+URL), an optional title
//! pointer list (`u32` entry indices sorted by namespace+title; newer
//! files set its position to `u64::MAX` and ship `X/listing/titleOrdered/v0`
//! and `v1` instead), directory entries, the cluster pointer list (`u64`)
//! and clusters. A cluster is one info byte (low nibble: 1 none, 4 xz,
//! 5 zstd; bit 4: 64-bit offsets) followed by (compressed) data that starts
//! with a blob offset table.
//!
//! Everything is read lazily through positional reads; decompressed
//! clusters sit in a small LRU. Every offset and length is bounds-checked
//! and capped, decompressors run under `catch_unwind`, and no input makes
//! the reader panic or allocate without limit.

pub mod html;
pub mod writer;
mod xz;

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;

pub const MAGIC: u32 = 0x044D_495A;
pub const HEADER_LEN: usize = 80;
/// Largest decompressed cluster accepted.
pub const MAX_CLUSTER: usize = 64 * 1024 * 1024;
/// Largest blob returned.
pub const MAX_BLOB: usize = 48 * 1024 * 1024;
const MAX_MIME_BYTES: usize = 64 * 1024;
const MAX_MIMES: usize = 4096;
const MAX_STRING: usize = 16 * 1024;
const MAX_REDIRECTS: usize = 16;
const CACHE_CLUSTERS: usize = 8;
const CACHE_BYTES: usize = 160 * 1024 * 1024;
/// Archives with at most this many entries get an in-memory lowercase title table.
const TITLE_TABLE_MAX: usize = 300_000;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ZimError {
    #[error("not a ZIM file")]
    NotZim,
    #[error("corrupt ZIM: {0}")]
    Corrupt(String),
    #[error("unsupported ZIM feature: {0}")]
    Unsupported(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, ZimError>;

fn corrupt<T>(m: impl Into<String>) -> Result<T> {
    Err(ZimError::Corrupt(m.into()))
}

/// Positional reads over a file or a byte buffer.
pub trait ReadAt: Send + Sync {
    fn len(&self) -> u64;
    fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<()>;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl ReadAt for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
        let s = usize::try_from(off).ok().filter(|&s| s <= self.as_slice().len()).ok_or(std::io::ErrorKind::UnexpectedEof)?;
        let e = s.checked_add(buf.len()).filter(|&e| e <= self.as_slice().len()).ok_or(std::io::ErrorKind::UnexpectedEof)?;
        buf.copy_from_slice(&self[s..e]);
        Ok(())
    }
}

struct FileSrc {
    file: File,
    len: u64,
}

impl ReadAt for FileSrc {
    fn len(&self) -> u64 {
        self.len
    }
    #[cfg(unix)]
    fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.file.read_exact_at(buf, off)
    }
    #[cfg(windows)]
    fn read_at(&self, off: u64, buf: &mut [u8]) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            let n = self.file.seek_read(&mut buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    fn read_at(&self, _off: u64, _buf: &mut [u8]) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Header {
    pub major: u16,
    pub minor: u16,
    pub uuid: String,
    pub entry_count: u32,
    pub cluster_count: u32,
    pub url_ptr_pos: u64,
    pub title_ptr_pos: u64,
    pub cluster_ptr_pos: u64,
    pub mime_list_pos: u64,
    pub main_page: u32,
    pub layout_page: u32,
    pub checksum_pos: u64,
}

impl Header {
    fn parse(b: &[u8; HEADER_LEN]) -> Result<Header> {
        let u16_ = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let u32_ = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap_or([0; 4]));
        let u64_ = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap_or([0; 8]));
        if u32_(0) != MAGIC {
            return Err(ZimError::NotZim);
        }
        Ok(Header {
            major: u16_(4),
            minor: u16_(6),
            uuid: b[8..24].iter().map(|x| format!("{x:02x}")).collect(),
            entry_count: u32_(24),
            cluster_count: u32_(28),
            url_ptr_pos: u64_(32),
            title_ptr_pos: u64_(40),
            cluster_ptr_pos: u64_(48),
            mime_list_pos: u64_(56),
            main_page: u32_(64),
            layout_page: u32_(68),
            checksum_pos: u64_(72),
        })
    }
    /// New namespace scheme (`C` for all content) from minor version 1 of major 6.
    pub fn new_namespaces(&self) -> bool {
        self.major >= 6 && self.minor >= 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Content { cluster: u32, blob: u32 },
    Redirect { target: u32 },
    /// Old link targets and deleted entries (no content).
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dirent {
    pub index: u32,
    pub mime: u16,
    pub namespace: char,
    pub url: String,
    /// The title as stored (empty means "same as URL").
    pub stored_title: String,
    pub kind: Kind,
}

impl Dirent {
    pub fn title(&self) -> &str {
        if self.stored_title.is_empty() {
            &self.url
        } else {
            &self.stored_title
        }
    }
    /// `C/Foo` style path.
    pub fn path(&self) -> String {
        format!("{}/{}", self.namespace, self.url)
    }
    pub fn is_redirect(&self) -> bool {
        matches!(self.kind, Kind::Redirect { .. })
    }
}

/// A resolved entry with its content.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub path: String,
    pub title: String,
    pub mime: String,
    #[serde(skip)]
    pub data: Vec<u8>,
    /// The path asked for, when it was a redirect.
    pub redirected_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TitleHit {
    pub path: String,
    pub title: String,
    pub redirect: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub path: String,
    pub header: Header,
    pub title: String,
    pub description: String,
    pub language: String,
    pub creator: String,
    pub publisher: String,
    pub date: String,
    pub main_page: Option<String>,
    pub article_count: usize,
    pub has_fulltext_index: bool,
    pub has_title_index: bool,
    /// How titles are searched (always by title; Xapian full-text indexes are not read).
    pub search: String,
    pub compression: Vec<String>,
}

enum TitleOrder {
    /// Entry indices sorted by title (header list or `listing/titleOrdered`).
    List(Arc<Vec<u32>>),
    /// The header title pointer list, read lazily.
    Header,
    None,
}

struct Cache {
    items: VecDeque<(u32, Arc<Vec<u8>>)>,
    bytes: usize,
}

pub struct Archive {
    path: PathBuf,
    src: Box<dyn ReadAt>,
    pub header: Header,
    mimes: Vec<String>,
    cache: Mutex<Cache>,
    order: OnceLock<TitleOrder>,
    /// Lowercased (title, entry) for small archives, built on first search.
    table: OnceLock<Vec<(String, u32)>>,
    clusters_end: u64,
}

impl std::fmt::Debug for Archive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archive").field("path", &self.path).field("header", &self.header).finish()
    }
}

fn io(e: std::io::Error) -> ZimError {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        ZimError::Corrupt("read past the end of the file".into())
    } else {
        ZimError::Io(e.to_string())
    }
}

impl Archive {
    pub fn open(path: &Path) -> Result<Archive> {
        let file = File::open(path).map_err(|e| ZimError::Io(format!("{}: {e}", path.display())))?;
        let len = file.metadata().map_err(|e| ZimError::Io(e.to_string()))?.len();
        Self::from_source(path, Box::new(FileSrc { file, len }))
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Archive> {
        Self::from_source(Path::new("<memory>"), Box::new(data))
    }

    pub fn from_source(path: &Path, src: Box<dyn ReadAt>) -> Result<Archive> {
        let len = src.len();
        if len < HEADER_LEN as u64 {
            return Err(ZimError::NotZim);
        }
        let mut hb = [0u8; HEADER_LEN];
        src.read_at(0, &mut hb).map_err(io)?;
        let h = Header::parse(&hb)?;
        if h.major != 5 && h.major != 6 {
            return Err(ZimError::Unsupported(format!("major version {}", h.major)));
        }
        let n = h.entry_count as u64;
        let c = h.cluster_count as u64;
        let fits = |pos: u64, size: u64| pos.checked_add(size).is_some_and(|e| e <= len);
        if !fits(h.url_ptr_pos, n * 8) {
            return corrupt("URL pointer list out of bounds");
        }
        if h.title_ptr_pos != u64::MAX && !fits(h.title_ptr_pos, n * 4) {
            return corrupt("title pointer list out of bounds");
        }
        if !fits(h.cluster_ptr_pos, c * 8) {
            return corrupt("cluster pointer list out of bounds");
        }
        if h.mime_list_pos < HEADER_LEN as u64 || h.mime_list_pos >= len {
            return corrupt("MIME list out of bounds");
        }
        // The last cluster ends at the checksum (or the end of the file).
        let clusters_end = if h.checksum_pos >= HEADER_LEN as u64 && h.checksum_pos <= len { h.checksum_pos } else { len };
        let mime_len = (len - h.mime_list_pos).min(MAX_MIME_BYTES as u64) as usize;
        let mut mb = vec![0u8; mime_len];
        src.read_at(h.mime_list_pos, &mut mb).map_err(io)?;
        let mut mimes = Vec::new();
        let mut terminated = false;
        for s in mb.split(|&b| b == 0) {
            if s.is_empty() {
                terminated = true;
                break;
            }
            if mimes.len() >= MAX_MIMES {
                return corrupt("too many MIME types");
            }
            mimes.push(String::from_utf8_lossy(s).into_owned());
        }
        if !terminated {
            return corrupt("MIME list is not terminated");
        }
        Ok(Archive {
            path: path.to_path_buf(),
            src,
            header: h,
            mimes,
            cache: Mutex::new(Cache { items: VecDeque::new(), bytes: 0 }),
            order: OnceLock::new(),
            table: OnceLock::new(),
            clusters_end,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn len(&self) -> u32 {
        self.header.entry_count
    }
    pub fn is_empty(&self) -> bool {
        self.header.entry_count == 0
    }
    pub fn mime_types(&self) -> &[String] {
        &self.mimes
    }

    fn u64_at(&self, off: u64) -> Result<u64> {
        let mut b = [0u8; 8];
        self.src.read_at(off, &mut b).map_err(io)?;
        Ok(u64::from_le_bytes(b))
    }
    fn u32_at(&self, off: u64) -> Result<u32> {
        let mut b = [0u8; 4];
        self.src.read_at(off, &mut b).map_err(io)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn mime_name(&self, m: u16) -> &str {
        self.mimes.get(m as usize).map(String::as_str).unwrap_or("application/octet-stream")
    }

    /// Directory entry by URL-list index.
    pub fn dirent(&self, index: u32) -> Result<Dirent> {
        if index >= self.header.entry_count {
            return corrupt(format!("entry {index} out of range"));
        }
        let pos = self.u64_at(self.header.url_ptr_pos + index as u64 * 8)?;
        let len = self.src.len();
        if pos >= len {
            return corrupt("directory entry out of bounds");
        }
        let mut want = 512usize;
        loop {
            let n = (len - pos).min(want as u64) as usize;
            let mut b = vec![0u8; n];
            self.src.read_at(pos, &mut b).map_err(io)?;
            match parse_dirent(&b, index) {
                Some(d) => return Ok(d),
                None if n == want && want < MAX_STRING * 2 + 32 => want = MAX_STRING * 2 + 32,
                None => return corrupt(format!("directory entry {index} is truncated")),
            }
        }
    }

    /// Binary search the URL list for `ns` + `url`.
    pub fn find(&self, ns: char, url: &str) -> Result<Option<Dirent>> {
        let (mut lo, mut hi) = (0u32, self.header.entry_count);
        let key = (ns as u32, url.as_bytes());
        let mut steps = 0;
        while lo < hi {
            steps += 1;
            if steps > 64 {
                return corrupt("URL list is not sorted");
            }
            let mid = lo + (hi - lo) / 2;
            let d = self.dirent(mid)?;
            match (d.namespace as u32, d.url.as_bytes()).cmp(&key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(Some(d)),
            }
        }
        Ok(None)
    }

    /// Find by `C/Foo` path; a path without a namespace looks in the content namespaces.
    pub fn find_path(&self, path: &str) -> Result<Option<Dirent>> {
        let p = path.trim_start_matches('/');
        let mut cs = p.chars();
        if let (Some(ns), Some('/')) = (cs.next(), cs.next()) {
            if let Some(d) = self.find(ns, &p[2..])? {
                return Ok(Some(d));
            }
            // An old-style `A/Foo` link in a new archive, or the reverse.
            if ns == 'A' || ns == 'C' {
                let other = if ns == 'A' { 'C' } else { 'A' };
                return self.find(other, &p[2..]);
            }
            return Ok(None);
        }
        for &ns in self.content_namespaces() {
            if let Some(d) = self.find(ns, p)? {
                return Ok(Some(d));
            }
        }
        Ok(None)
    }

    pub fn content_namespaces(&self) -> &'static [char] {
        if self.header.new_namespaces() {
            &['C']
        } else {
            &['A', 'I', '-']
        }
    }
    fn article_namespace(&self) -> char {
        if self.header.new_namespaces() {
            'C'
        } else {
            'A'
        }
    }

    /// Follow redirects to a content entry.
    pub fn resolve(&self, mut d: Dirent) -> Result<Dirent> {
        for _ in 0..MAX_REDIRECTS {
            match d.kind {
                Kind::Redirect { target } => d = self.dirent(target)?,
                _ => return Ok(d),
            }
        }
        corrupt("redirect loop")
    }

    // ------------------------------------------------------------ clusters

    fn cluster_bounds(&self, c: u32) -> Result<(u64, u64)> {
        if c >= self.header.cluster_count {
            return corrupt(format!("cluster {c} out of range"));
        }
        let start = self.u64_at(self.header.cluster_ptr_pos + c as u64 * 8)?;
        let end = if c + 1 < self.header.cluster_count { self.u64_at(self.header.cluster_ptr_pos + (c as u64 + 1) * 8)? } else { self.clusters_end };
        if start >= end || end > self.src.len() {
            return corrupt(format!("cluster {c} has bad bounds"));
        }
        Ok((start, end))
    }

    fn cluster_info(&self, c: u32) -> Result<(u8, bool, u64, u64)> {
        let (start, end) = self.cluster_bounds(c)?;
        let mut b = [0u8; 1];
        self.src.read_at(start, &mut b).map_err(io)?;
        Ok((b[0] & 0x0F, b[0] & 0x10 != 0, start + 1, end))
    }

    fn decompressed(&self, c: u32, comp: u8, start: u64, end: u64) -> Result<Arc<Vec<u8>>> {
        if let Ok(cache) = self.cache.lock() {
            if let Some((_, d)) = cache.items.iter().find(|(i, _)| *i == c) {
                return Ok(d.clone());
            }
        }
        let size = end - start;
        if size > MAX_CLUSTER as u64 {
            return Err(ZimError::Unsupported(format!("cluster {c} is larger than {} MB compressed", MAX_CLUSTER >> 20)));
        }
        let mut raw = vec![0u8; size as usize];
        self.src.read_at(start, &mut raw).map_err(io)?;
        let data = Arc::new(decompress(comp, &raw)?);
        if let Ok(mut cache) = self.cache.lock() {
            cache.bytes += data.len();
            cache.items.push_front((c, data.clone()));
            while cache.items.len() > CACHE_CLUSTERS || (cache.bytes > CACHE_BYTES && cache.items.len() > 1) {
                if let Some((_, d)) = cache.items.pop_back() {
                    cache.bytes -= d.len();
                }
            }
        }
        Ok(data)
    }

    /// The bytes of blob `b` in cluster `c`.
    pub fn blob(&self, c: u32, b: u32) -> Result<Vec<u8>> {
        let (comp, ext, start, end) = self.cluster_info(c)?;
        let w: u64 = if ext { 8 } else { 4 };
        let off = |buf: &[u8], i: u64| -> Option<u64> {
            let s = usize::try_from(i * w).ok()?;
            let e = s.checked_add(w as usize)?;
            let x = buf.get(s..e)?;
            Some(if ext { u64::from_le_bytes(x.try_into().ok()?) } else { u32::from_le_bytes(x.try_into().ok()?) as u64 })
        };
        match comp {
            0 | 1 => {
                // Uncompressed: read the offsets and the blob straight from the file.
                let avail = end - start;
                let mut ob = vec![0u8; (w * 2).min(avail) as usize];
                self.src.read_at(start, &mut ob).map_err(io)?;
                let first = off(&ob, 0).ok_or_else(|| ZimError::Corrupt("cluster offset table truncated".into()))?;
                if first < w || first % w != 0 || first > avail {
                    return corrupt("bad cluster offset table");
                }
                let count = first / w - 1;
                if b as u64 >= count {
                    return corrupt(format!("blob {b} out of range in cluster {c}"));
                }
                let mut pair = [0u8; 16];
                self.src.read_at(start + b as u64 * w, &mut pair[..2 * w as usize]).map_err(io)?;
                let (s, e) = (off(&pair, 0).unwrap_or(0), off(&pair, 1).unwrap_or(0));
                if s > e || e > avail || s < first {
                    return corrupt("blob outside its cluster");
                }
                if e - s > MAX_BLOB as u64 {
                    return Err(ZimError::Unsupported("blob too large".into()));
                }
                let mut out = vec![0u8; (e - s) as usize];
                self.src.read_at(start + s, &mut out).map_err(io)?;
                Ok(out)
            }
            _ => {
                let data = self.decompressed(c, comp, start, end)?;
                let len = data.len() as u64;
                let first = off(&data, 0).ok_or_else(|| ZimError::Corrupt("cluster offset table truncated".into()))?;
                if first < w || first % w != 0 || first > len {
                    return corrupt("bad cluster offset table");
                }
                if b as u64 >= first / w - 1 {
                    return corrupt(format!("blob {b} out of range in cluster {c}"));
                }
                let (s, e) = (off(&data, b as u64).unwrap_or(0), off(&data, b as u64 + 1).unwrap_or(0));
                if s > e || e > len || s < first {
                    return corrupt("blob outside its cluster");
                }
                if e - s > MAX_BLOB as u64 {
                    return Err(ZimError::Unsupported("blob too large".into()));
                }
                Ok(data[s as usize..e as usize].to_vec())
            }
        }
    }

    /// Content of an entry (following redirects).
    pub fn item(&self, d: Dirent) -> Result<Item> {
        let asked = d.path();
        let was_redirect = d.is_redirect();
        let d = self.resolve(d)?;
        let Kind::Content { cluster, blob } = d.kind else { return Err(ZimError::NotFound(format!("{asked} has no content"))) };
        let data = self.blob(cluster, blob)?;
        Ok(Item { path: d.path(), title: d.title().to_string(), mime: self.mime_name(d.mime).to_string(), data, redirected_from: was_redirect.then_some(asked) })
    }

    pub fn get(&self, path: &str) -> Result<Item> {
        let d = self.find_path(path)?.ok_or_else(|| ZimError::NotFound(path.to_string()))?;
        self.item(d)
    }

    /// `M/<name>` metadata as text.
    pub fn metadata(&self, name: &str) -> Option<String> {
        let d = self.find('M', name).ok()??;
        let it = self.item(d).ok()?;
        Some(String::from_utf8_lossy(&it.data).trim().to_string())
    }

    pub fn main_page(&self) -> Option<Dirent> {
        if self.header.main_page != u32::MAX {
            if let Ok(d) = self.dirent(self.header.main_page) {
                return self.resolve(d).ok();
            }
        }
        let d = self.find('W', "mainPage").ok()??;
        self.resolve(d).ok()
    }

    // ------------------------------------------------------------ titles

    fn order(&self) -> &TitleOrder {
        self.order.get_or_init(|| {
            for v in ["v1", "v0"] {
                if let Ok(Some(d)) = self.find('X', &format!("listing/titleOrdered/{v}")) {
                    if let Ok(it) = self.item(d) {
                        let n = self.header.entry_count;
                        let list: Vec<u32> = it.data.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).filter(|&i| i < n).collect();
                        if !list.is_empty() {
                            return TitleOrder::List(Arc::new(list));
                        }
                    }
                }
            }
            if self.header.title_ptr_pos != u64::MAX {
                TitleOrder::Header
            } else {
                TitleOrder::None
            }
        })
    }

    fn title_count(&self) -> u32 {
        match self.order() {
            TitleOrder::List(l) => l.len() as u32,
            TitleOrder::Header => self.header.entry_count,
            TitleOrder::None => 0,
        }
    }

    fn title_entry(&self, i: u32) -> Result<u32> {
        match self.order() {
            TitleOrder::List(l) => l.get(i as usize).copied().ok_or_else(|| ZimError::Corrupt("title index".into())),
            TitleOrder::Header => self.u32_at(self.header.title_ptr_pos + i as u64 * 4),
            TitleOrder::None => corrupt("no title index"),
        }
    }

    fn is_article(&self, d: &Dirent) -> bool {
        if d.namespace != self.article_namespace() {
            return false;
        }
        match d.kind {
            Kind::Redirect { .. } => true,
            Kind::Content { .. } => self.mime_name(d.mime).starts_with("text/html"),
            Kind::Other => false,
        }
    }

    /// First title-list position whose (namespace, title) is >= the key.
    fn lower_bound(&self, ns: char, title: &str) -> Result<u32> {
        let (mut lo, mut hi) = (0u32, self.title_count());
        let key = (ns as u32, title.as_bytes());
        let mut steps = 0;
        while lo < hi {
            steps += 1;
            if steps > 64 {
                return corrupt("title list is not sorted");
            }
            let mid = lo + (hi - lo) / 2;
            let d = self.dirent(self.title_entry(mid)?)?;
            if (d.namespace as u32, d.title().as_bytes()) < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }

    fn table(&self) -> Option<&Vec<(String, u32)>> {
        if self.title_count() as usize > TITLE_TABLE_MAX {
            return None;
        }
        Some(self.table.get_or_init(|| {
            let mut t = Vec::new();
            for i in 0..self.title_count() {
                let Ok(e) = self.title_entry(i) else { continue };
                let Ok(d) = self.dirent(e) else { continue };
                if self.is_article(&d) {
                    t.push((d.title().to_lowercase(), e));
                }
            }
            t
        }))
    }

    fn hit(&self, d: &Dirent) -> TitleHit {
        TitleHit { path: d.path(), title: d.title().to_string(), redirect: d.is_redirect() }
    }

    /// Case-insensitive title search: exact, then prefix, then substring
    /// (substring only for archives small enough for an in-memory table).
    pub fn search_titles(&self, query: &str, limit: usize) -> Vec<TitleHit> {
        let q = query.trim();
        if q.is_empty() || limit == 0 {
            return vec![];
        }
        let ql = q.to_lowercase();
        let mut out: Vec<(u8, usize, u32)> = Vec::new();
        if let Some(t) = self.table() {
            for (title, e) in t.iter() {
                let rank = if *title == ql {
                    0
                } else if title.starts_with(&ql) {
                    1
                } else if title.contains(&ql) {
                    2
                } else {
                    continue;
                };
                out.push((rank, title.len(), *e));
            }
            out.sort();
        } else {
            // Large archive: binary search a few capitalisations.
            let ns = self.article_namespace();
            let mut variants = vec![q.to_string(), ql.clone(), q.to_uppercase()];
            let mut cs = ql.chars();
            if let Some(f) = cs.next() {
                variants.push(f.to_uppercase().chain(cs).collect());
            }
            variants.push(ql.split(' ').map(|w| { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default() }).collect::<Vec<_>>().join(" "));
            variants.sort();
            variants.dedup();
            for v in variants {
                let Ok(mut i) = self.lower_bound(ns, &v) else { continue };
                let mut taken = 0;
                while i < self.title_count() && taken < limit * 2 {
                    let Ok(d) = self.title_entry(i).and_then(|e| self.dirent(e)) else { break };
                    if d.namespace != ns || !d.title().starts_with(v.as_str()) {
                        break;
                    }
                    if self.is_article(&d) {
                        let rank = if d.title().to_lowercase() == ql { 0 } else { 1 };
                        out.push((rank, d.title().len(), d.index));
                        taken += 1;
                    }
                    i += 1;
                }
            }
            out.sort();
            out.dedup_by_key(|x| x.2);
        }
        out.into_iter().take(limit).filter_map(|(_, _, e)| self.dirent(e).ok()).map(|d| self.hit(&d)).collect()
    }

    /// An article by exact title (case-insensitive fallback), or by path.
    pub fn find_title(&self, title: &str) -> Option<Dirent> {
        let t = title.trim();
        if t.is_empty() {
            return None;
        }
        let ns = self.article_namespace();
        if let Ok(Some(d)) = self.find(ns, &t.replace(' ', "_")) {
            return Some(d);
        }
        if let Ok(Some(d)) = self.find(ns, t) {
            return Some(d);
        }
        if let Ok(Some(d)) = self.find_path(t) {
            return Some(d);
        }
        let hits = self.search_titles(t, 1);
        hits.into_iter().find(|h| h.title.eq_ignore_ascii_case(t)).and_then(|h| self.find_path(&h.path).ok().flatten())
    }

    /// Number of articles (front articles when the archive lists them).
    pub fn article_count(&self) -> usize {
        if let Some(c) = self.metadata("Counter") {
            // "text/html=1234;image/png=..."
            if let Some(n) = c.split(';').find_map(|kv| kv.strip_prefix("text/html=")).and_then(|n| n.trim().parse().ok()) {
                return n;
            }
        }
        match self.order() {
            TitleOrder::List(l) => l.len(),
            _ => self.header.entry_count as usize,
        }
    }

    fn compression_used(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in 0..self.header.cluster_count.min(64) {
            if let Ok((comp, ext, _, _)) = self.cluster_info(c) {
                let n = match comp {
                    0 | 1 => "none",
                    2 => "zlib (unsupported)",
                    3 => "bzip2 (unsupported)",
                    4 => "xz",
                    5 => "zstd",
                    _ => "unknown",
                };
                let n = if ext { format!("{n} (extended)") } else { n.to_string() };
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        out
    }

    pub fn info(&self) -> Info {
        let m = |k: &str| self.metadata(k).unwrap_or_default();
        let fulltext = self.find('X', "fulltext/xapian").ok().flatten().is_some() || self.find('Z', "/fulltextIndex/xapian").ok().flatten().is_some();
        Info {
            path: self.path.display().to_string(),
            header: self.header.clone(),
            title: m("Title"),
            description: m("Description"),
            language: m("Language"),
            creator: m("Creator"),
            publisher: m("Publisher"),
            date: m("Date"),
            main_page: self.main_page().map(|d| d.path()),
            article_count: self.article_count(),
            has_fulltext_index: fulltext,
            has_title_index: !matches!(self.order(), TitleOrder::None),
            search: if fulltext { "title search only (the archive's Xapian full-text index is not read)".into() } else { "title search".into() },
            compression: self.compression_used(),
        }
    }

    /// Resolve an `href` found in the article at `base` (e.g. `C/Knot`) to an entry path.
    pub fn resolve_href(&self, base: &str, href: &str) -> Option<String> {
        let h = href.trim();
        if h.is_empty() || h.starts_with('#') || crate::links::is_external(h) {
            return None;
        }
        let path = h.split(['#', '?']).next().unwrap_or(h);
        let path = crate::util::percent_decode(path);
        let dir = crate::util::dir_of(base);
        let joined = crate::util::join_norm(dir, &path)?;
        let d = self.find_path(&joined).ok().flatten()?;
        Some(d.path())
    }
}

/// Parse a directory entry from `b`; `None` when the strings run past `b`.
fn parse_dirent(b: &[u8], index: u32) -> Option<Dirent> {
    if b.len() < 12 {
        return None;
    }
    let mime = u16::from_le_bytes([b[0], b[1]]);
    let param_len = b[2] as usize;
    let ns = b[3];
    let (kind, rest) = match mime {
        0xFFFF => (Kind::Redirect { target: u32::from_le_bytes(b[8..12].try_into().ok()?) }, 12),
        0xFFFE | 0xFFFD => (Kind::Other, 8),
        _ => {
            if b.len() < 16 {
                return None;
            }
            (Kind::Content { cluster: u32::from_le_bytes(b[8..12].try_into().ok()?), blob: u32::from_le_bytes(b[12..16].try_into().ok()?) }, 16)
        }
    };
    let s = &b[rest..];
    let u_end = s.iter().take(MAX_STRING).position(|&x| x == 0)?;
    let t = &s[u_end + 1..];
    let t_end = t.iter().take(MAX_STRING).position(|&x| x == 0)?;
    let _ = param_len;
    if !ns.is_ascii_graphic() {
        return None;
    }
    Some(Dirent { index, mime, namespace: ns as char, url: String::from_utf8_lossy(&s[..u_end]).into_owned(), stored_title: String::from_utf8_lossy(&t[..t_end]).into_owned(), kind })
}

/// Decompress a cluster body, capped at [`MAX_CLUSTER`]. Decoders run under
/// `catch_unwind` so a hostile stream cannot crash the app.
pub fn decompress(comp: u8, raw: &[u8]) -> Result<Vec<u8>> {
    let run = |f: &dyn Fn() -> Result<Vec<u8>>| -> Result<Vec<u8>> { std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| corrupt("decompressor failed")) };
    match comp {
        0 | 1 => Ok(raw.to_vec()),
        4 => run(&|| xz::decode(raw, MAX_CLUSTER)),
        5 => run(&|| zstd_decode(raw, MAX_CLUSTER)),
        2 => Err(ZimError::Unsupported("zlib clusters (very old ZIM files)".into())),
        3 => Err(ZimError::Unsupported("bzip2 clusters (very old ZIM files)".into())),
        x => Err(ZimError::Unsupported(format!("compression type {x}"))),
    }
}

fn zstd_decode(raw: &[u8], cap: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut input = raw;
    while !input.is_empty() {
        if input.len() >= 4 && input[..4] != [0x28, 0xB5, 0x2F, 0xFD] {
            if out.is_empty() {
                return corrupt("not a zstd stream");
            }
            break; // trailing padding
        }
        let mut dec = ruzstd::decoding::StreamingDecoder::new(&mut input).map_err(|e| ZimError::Corrupt(format!("zstd: {e}")))?;
        let before = out.len();
        (&mut dec).take((cap - out.len()) as u64 + 1).read_to_end(&mut out).map_err(|e| ZimError::Corrupt(format!("zstd: {e}")))?;
        if out.len() > cap {
            return Err(ZimError::Unsupported(format!("cluster larger than {} MB", cap >> 20)));
        }
        if out.len() == before && input.len() < 4 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
