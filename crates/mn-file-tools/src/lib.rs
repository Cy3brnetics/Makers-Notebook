//! File Engine tools (roadmap §3.19, Phase 2): virtual archive inspector,
//! hex grid with a type inspector, entropy graph, binary diff, and a paged
//! structured-data grid.
//!
//! Archives are read in place. Nothing is extracted to disk; a single entry
//! can be read into memory up to a size cap.
//!
//! Not supported here: `.rar` (needs the non-free unrar library) and
//! `.parquet` (needs Arrow; deferred until a consumer needs it).

use serde::Serialize;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported archive format")]
    Unsupported,
    #[error("archive error: {0}")]
    Archive(String),
    #[error("entry {0} not found")]
    NotFound(String),
    #[error("entry is {0} bytes, over the {1}-byte preview limit")]
    TooLarge(u64, u64),
    #[error("parse error: {0}")]
    Parse(String),
}

type Result<T> = std::result::Result<T, ToolError>;

// ---------------------------------------------------------------- archives

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
    TarZst,
    TarXz,
    SevenZ,
    /// Read-only, through an installed `bsdtar` (libarchive) or `7z`.
    Rar,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ArchiveEntry {
    pub path: String,
    pub size: u64,
    pub compressed: Option<u64>,
    pub is_dir: bool,
}

/// Detect from magic bytes, falling back to the file name for plain tar.
pub fn archive_kind(path: &Path) -> Result<ArchiveKind> {
    let mut head = [0u8; 512];
    let n = File::open(path)?.read(&mut head)?;
    let h = &head[..n];
    if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
        return Ok(ArchiveKind::Zip);
    }
    if h.starts_with(&[0x1f, 0x8b]) {
        return Ok(ArchiveKind::TarGz);
    }
    if h.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Ok(ArchiveKind::TarZst);
    }
    if h.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]) {
        return Ok(ArchiveKind::TarXz);
    }
    if h.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return Ok(ArchiveKind::SevenZ);
    }
    if h.starts_with(b"Rar!\x1a\x07") {
        return Ok(ArchiveKind::Rar);
    }
    if n >= 262 && &h[257..262] == b"ustar" {
        return Ok(ArchiveKind::Tar);
    }
    if path.extension().is_some_and(|e| e == "tar") {
        return Ok(ArchiveKind::Tar);
    }
    Err(ToolError::Unsupported)
}

fn tar_reader(path: &Path, kind: ArchiveKind) -> Result<tar::Archive<Box<dyn Read>>> {
    let f = BufReader::new(File::open(path)?);
    let r: Box<dyn Read> = match kind {
        ArchiveKind::Tar => Box::new(f),
        ArchiveKind::TarGz => Box::new(flate2::read::GzDecoder::new(f)),
        ArchiveKind::TarZst => Box::new(zstd::stream::read::Decoder::new(f)?),
        ArchiveKind::TarXz => Box::new(xz2::read::XzDecoder::new_multi_decoder(f)),
        _ => unreachable!(),
    };
    Ok(tar::Archive::new(r))
}

fn arch<E: std::fmt::Display>(e: E) -> ToolError {
    ToolError::Archive(e.to_string())
}

pub fn list_archive(path: &Path) -> Result<(ArchiveKind, Vec<ArchiveEntry>)> {
    let kind = archive_kind(path)?;
    let mut out = Vec::new();
    match kind {
        ArchiveKind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(File::open(path)?)).map_err(arch)?;
            for i in 0..z.len() {
                let e = z.by_index_raw(i).map_err(arch)?;
                out.push(ArchiveEntry {
                    path: e.name().to_string(),
                    size: e.size(),
                    compressed: Some(e.compressed_size()),
                    is_dir: e.is_dir(),
                });
            }
        }
        ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarZst | ArchiveKind::TarXz => {
            let mut a = tar_reader(path, kind)?;
            for e in a.entries()? {
                let e = e?;
                out.push(ArchiveEntry {
                    path: e.path()?.to_string_lossy().into_owned(),
                    size: e.size(),
                    compressed: None,
                    is_dir: e.header().entry_type().is_dir(),
                });
            }
        }
        ArchiveKind::Rar => out = rar::list(path)?,
        ArchiveKind::SevenZ => {
            let r = sevenz_rust::SevenZReader::open(path, sevenz_rust::Password::empty()).map_err(arch)?;
            for e in &r.archive().files {
                out.push(ArchiveEntry {
                    path: e.name().to_string(),
                    size: e.size(),
                    compressed: None,
                    is_dir: e.is_directory(),
                });
            }
        }
    }
    Ok((kind, out))
}

/// Read one entry into memory. Refuses entries larger than `max`.
pub fn read_entry(path: &Path, entry: &str, max: u64) -> Result<Vec<u8>> {
    let kind = archive_kind(path)?;
    let check = |size: u64| if size > max { Err(ToolError::TooLarge(size, max)) } else { Ok(()) };
    match kind {
        ArchiveKind::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(File::open(path)?)).map_err(arch)?;
            let mut f = z.by_name(entry).map_err(|_| ToolError::NotFound(entry.into()))?;
            check(f.size())?;
            let mut buf = Vec::with_capacity(f.size() as usize);
            // The header size can lie; cap the actual read too.
            (&mut f).take(max + 1).read_to_end(&mut buf)?;
            check(buf.len() as u64)?;
            Ok(buf)
        }
        ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarZst | ArchiveKind::TarXz => {
            let mut a = tar_reader(path, kind)?;
            for e in a.entries()? {
                let mut e = e?;
                if e.path()?.to_string_lossy() == entry {
                    check(e.size())?;
                    let mut buf = Vec::new();
                    (&mut e).take(max + 1).read_to_end(&mut buf)?;
                    check(buf.len() as u64)?;
                    return Ok(buf);
                }
            }
            Err(ToolError::NotFound(entry.into()))
        }
        ArchiveKind::Rar => {
            let buf = rar::read(path, entry, max)?;
            check(buf.len() as u64)?;
            Ok(buf)
        }
        ArchiveKind::SevenZ => {
            let mut r = sevenz_rust::SevenZReader::open(path, sevenz_rust::Password::empty()).map_err(arch)?;
            let mut found: Option<Result<Vec<u8>>> = None;
            r.for_each_entries(|e, rd| {
                if e.name() == entry {
                    found = Some(check(e.size()).and_then(|_| {
                        let mut buf = Vec::new();
                        rd.take(max + 1).read_to_end(&mut buf)?;
                        Ok(buf)
                    }));
                    return Ok(false);
                }
                // Must drain to advance within a solid block.
                std::io::copy(rd, &mut std::io::sink())?;
                Ok(true)
            })
            .map_err(arch)?;
            found.unwrap_or_else(|| Err(ToolError::NotFound(entry.into())))
        }
    }
}

/// RAR is proprietary: there is no maintained pure-Rust reader with a free
/// licence, so listing and preview go through `bsdtar` (libarchive) or `7z`
/// when one is installed. Read-only; nothing is ever written to a RAR.
mod rar {
    use super::{ArchiveEntry, Result, ToolError};
    use std::io::Read;
    use std::path::Path;
    use std::process::{Command, Stdio};

    fn have(tool: &str) -> bool {
        Command::new(tool).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
    }

    fn no_tool() -> ToolError {
        ToolError::Archive("RAR needs bsdtar (libarchive) or 7z installed to read it".into())
    }

    /// `bsdtar -tvf` lines: `-rw-r--r--  0 user group  1234 Nov 12 10:00 dir/name`.
    pub fn parse_bsdtar(text: &str) -> Vec<ArchiveEntry> {
        text.lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 9 {
                    return None;
                }
                // The name is everything after the 8th field (it may contain spaces).
                let mut rest = l;
                for _ in 0..8 {
                    rest = rest.trim_start();
                    rest = &rest[rest.find(char::is_whitespace)?..];
                }
                Some(ArchiveEntry { path: rest.trim_start().to_string(), size: f[4].parse().unwrap_or(0), compressed: None, is_dir: f[0].starts_with('d') })
            })
            .collect()
    }

    /// `7z l -slt` blocks of `Key = Value` lines.
    pub fn parse_7z(text: &str) -> Vec<ArchiveEntry> {
        let mut out = Vec::new();
        let mut cur: Option<ArchiveEntry> = None;
        let mut started = false;
        for l in text.lines() {
            if l.starts_with("----------") {
                started = true;
                continue;
            }
            if !started {
                continue;
            }
            let Some((k, v)) = l.split_once(" = ") else {
                if l.trim().is_empty() {
                    out.extend(cur.take());
                }
                continue;
            };
            match k {
                "Path" => {
                    out.extend(cur.take());
                    cur = Some(ArchiveEntry { path: v.to_string(), size: 0, compressed: None, is_dir: false });
                }
                "Size" => cur.iter_mut().for_each(|c| c.size = v.parse().unwrap_or(0)),
                "Packed Size" => cur.iter_mut().for_each(|c| c.compressed = v.parse().ok()),
                "Folder" => cur.iter_mut().for_each(|c| c.is_dir = v == "+"),
                _ => {}
            }
        }
        out.extend(cur);
        out
    }

    pub fn list(path: &Path) -> Result<Vec<ArchiveEntry>> {
        if have("bsdtar") {
            let o = Command::new("bsdtar").arg("-tvf").arg(path).output()?;
            if o.status.success() {
                return Ok(parse_bsdtar(&String::from_utf8_lossy(&o.stdout)));
            }
        }
        if have("7z") {
            let o = Command::new("7z").args(["l", "-slt", "-ba"]).arg(path).output()?;
            if o.status.success() {
                let t = String::from_utf8_lossy(&o.stdout);
                // `-ba` drops the header line; feed the parser a separator.
                return Ok(parse_7z(&format!("----------\n{t}")));
            }
        }
        Err(no_tool())
    }

    pub fn read(path: &Path, entry: &str, max: u64) -> Result<Vec<u8>> {
        if entry.starts_with('-') {
            return Err(ToolError::NotFound(entry.into()));
        }
        let mut cmd = if have("bsdtar") {
            let mut c = Command::new("bsdtar");
            c.arg("-xOf").arg(path).arg(entry);
            c
        } else if have("7z") {
            let mut c = Command::new("7z");
            c.args(["e", "-so"]).arg(path).arg(entry);
            c
        } else {
            return Err(no_tool());
        };
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut buf = Vec::new();
        child.stdout.take().expect("piped").take(max + 1).read_to_end(&mut buf)?;
        let _ = child.kill();
        let _ = child.wait();
        if buf.is_empty() {
            return Err(ToolError::NotFound(entry.into()));
        }
        Ok(buf)
    }
}

// ---------------------------------------------------------------- parquet

/// First rows of a Parquet file as strings, for the data grid.
pub fn parquet_page(path: &Path, offset: usize, limit: usize) -> Result<GridPage> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    let r = SerializedFileReader::new(File::open(path)?).map_err(|e| ToolError::Archive(format!("parquet: {e}")))?;
    let meta = r.metadata();
    let total = meta.file_metadata().num_rows().max(0) as usize;
    let columns: Vec<String> = meta.file_metadata().schema_descr().columns().iter().map(|c| c.path().string()).collect();
    let mut rows = Vec::new();
    let iter = r.get_row_iter(None).map_err(|e| ToolError::Archive(format!("parquet: {e}")))?;
    for row in iter.skip(offset).take(limit) {
        let row = row.map_err(|e| ToolError::Archive(format!("parquet: {e}")))?;
        rows.push(row.get_column_iter().map(|(_, f)| {
            let s = f.to_string();
            // Strings are quoted by `Field::to_string`; show them bare.
            s.strip_prefix('"').and_then(|x| x.strip_suffix('"')).map(str::to_string).unwrap_or(s)
        }).collect());
    }
    Ok(GridPage { columns, rows, offset, total_rows: total })
}

// ---------------------------------------------------------------- hex

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HexRow {
    pub offset: u64,
    pub hex: String,
    pub ascii: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HexPage {
    pub file_size: u64,
    pub offset: u64,
    pub rows: Vec<HexRow>,
}

/// Read a window of a file without loading the rest. `offset` is rounded
/// down to the row width.
pub fn hex_page(path: &Path, offset: u64, rows: usize, width: usize) -> Result<HexPage> {
    let width = width.clamp(4, 64);
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let offset = (offset.min(size) / width as u64) * width as u64;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; rows * width];
    let mut n = 0;
    while n < buf.len() {
        let k = f.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    buf.truncate(n);
    Ok(HexPage { file_size: size, offset, rows: hex_rows(&buf, offset, width) })
}

pub fn hex_rows(bytes: &[u8], base: u64, width: usize) -> Vec<HexRow> {
    let width = width.max(1);
    bytes
        .chunks(width)
        .enumerate()
        .map(|(i, c)| HexRow {
            offset: base.saturating_add((i * width) as u64),
            hex: c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
            ascii: c.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect(),
        })
        .collect()
}

/// Values at an offset, read both little- and big-endian.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TypeView {
    pub u8: Option<u8>,
    pub i8: Option<i8>,
    pub u16_le: Option<u16>,
    pub u16_be: Option<u16>,
    pub i16_le: Option<i16>,
    pub i16_be: Option<i16>,
    pub u32_le: Option<u32>,
    pub u32_be: Option<u32>,
    pub i32_le: Option<i32>,
    pub i32_be: Option<i32>,
    pub u64_le: Option<u64>,
    pub u64_be: Option<u64>,
    pub f32_le: Option<f32>,
    pub f32_be: Option<f32>,
    pub f64_le: Option<f64>,
    pub f64_be: Option<f64>,
    pub utf8_char: Option<String>,
}

pub fn inspect_types(bytes: &[u8]) -> TypeView {
    fn arr<const N: usize>(b: &[u8]) -> Option<[u8; N]> {
        b.get(..N)?.try_into().ok()
    }
    TypeView {
        u8: bytes.first().copied(),
        i8: bytes.first().map(|&b| b as i8),
        u16_le: arr(bytes).map(u16::from_le_bytes),
        u16_be: arr(bytes).map(u16::from_be_bytes),
        i16_le: arr(bytes).map(i16::from_le_bytes),
        i16_be: arr(bytes).map(i16::from_be_bytes),
        u32_le: arr(bytes).map(u32::from_le_bytes),
        u32_be: arr(bytes).map(u32::from_be_bytes),
        i32_le: arr(bytes).map(i32::from_le_bytes),
        i32_be: arr(bytes).map(i32::from_be_bytes),
        u64_le: arr(bytes).map(u64::from_le_bytes),
        u64_be: arr(bytes).map(u64::from_be_bytes),
        f32_le: arr(bytes).map(f32::from_le_bytes),
        f32_be: arr(bytes).map(f32::from_be_bytes),
        f64_le: arr(bytes).map(f64::from_le_bytes),
        f64_be: arr(bytes).map(f64::from_be_bytes),
        utf8_char: (1..=4.min(bytes.len()))
            .find_map(|n| std::str::from_utf8(&bytes[..n]).ok().and_then(|s| s.chars().next()))
            .map(String::from),
    }
}

pub fn inspect_at(path: &Path, offset: u64) -> Result<TypeView> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::with_capacity(8);
    f.take(8).read_to_end(&mut buf)?;
    Ok(inspect_types(&buf))
}

// ---------------------------------------------------------------- entropy

/// Shannon entropy (bits per byte) of each block, for at most `max_points`
/// evenly sized blocks across the whole file.
pub fn entropy_graph(path: &Path, max_points: usize) -> Result<Vec<f64>> {
    let mut f = BufReader::new(File::open(path)?);
    let size = f.get_ref().metadata()?.len();
    if size == 0 {
        return Ok(vec![]);
    }
    let block = size.div_ceil(max_points.max(1) as u64).max(256) as usize;
    let mut out = Vec::new();
    let mut buf = vec![0u8; block];
    loop {
        let mut n = 0;
        while n < block {
            let k = f.read(&mut buf[n..])?;
            if k == 0 {
                break;
            }
            n += k;
        }
        if n == 0 {
            break;
        }
        out.push(mn_file_engine::shannon_entropy(&buf[..n]));
        if n < block {
            break;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- diff

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiffRange {
    pub offset: u64,
    pub len: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BinaryDiff {
    pub size_a: u64,
    pub size_b: u64,
    pub ranges: Vec<DiffRange>,
    pub differing_bytes: u64,
    /// True when `max_ranges` was hit and later ranges were dropped.
    pub truncated: bool,
    /// Insert/delete-aware edits, computed when both files are at most
    /// [`ALIGNED_MAX`] bytes; `None` for larger files (byte-aligned only).
    pub edits: Option<Vec<DiffEdit>>,
}

/// One edit turning file A into file B. Offsets are in each file.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DiffEdit {
    /// `insert`, `delete` or `replace`.
    pub kind: &'static str,
    pub a_offset: u64,
    pub a_len: u64,
    pub b_offset: u64,
    pub b_len: u64,
}

/// Largest file size for which the insert/delete-aware diff runs.
pub const ALIGNED_MAX: u64 = 2 * 1024 * 1024;

/// Myers diff over bytes with a time limit; on timeout `similar` falls back
/// to a coarser (still correct) edit script.
pub fn aligned_edits(a: &[u8], b: &[u8], max: usize) -> (Vec<DiffEdit>, bool) {
    use similar::{DiffOp, Algorithm};
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let ops = similar::capture_diff_slices_deadline(Algorithm::Myers, a, b, Some(deadline));
    let mut out = Vec::new();
    let mut truncated = false;
    for op in ops {
        let e = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete { old_index, old_len, new_index } => DiffEdit { kind: "delete", a_offset: old_index as u64, a_len: old_len as u64, b_offset: new_index as u64, b_len: 0 },
            DiffOp::Insert { old_index, new_index, new_len } => DiffEdit { kind: "insert", a_offset: old_index as u64, a_len: 0, b_offset: new_index as u64, b_len: new_len as u64 },
            DiffOp::Replace { old_index, old_len, new_index, new_len } => DiffEdit { kind: "replace", a_offset: old_index as u64, a_len: old_len as u64, b_offset: new_index as u64, b_len: new_len as u64 },
        };
        if out.len() >= max {
            truncated = true;
            break;
        }
        out.push(e);
    }
    (out, truncated)
}

/// Byte-aligned comparison (no insert/delete detection). Ranges of
/// differing bytes are merged; bytes past the shorter file count as a
/// difference.
pub fn binary_diff(a: &Path, b: &Path, max_ranges: usize) -> Result<BinaryDiff> {
    let mut fa = BufReader::new(File::open(a)?);
    let mut fb = BufReader::new(File::open(b)?);
    let size_a = fa.get_ref().metadata()?.len();
    let size_b = fb.get_ref().metadata()?.len();
    let common = size_a.min(size_b);
    let mut ranges: Vec<DiffRange> = Vec::new();
    let mut differing = 0u64;
    let mut truncated = false;
    let (mut ba, mut bb) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    let mut pos = 0u64;
    while pos < common {
        let want = ((common - pos) as usize).min(ba.len());
        fa.read_exact(&mut ba[..want])?;
        fb.read_exact(&mut bb[..want])?;
        for i in 0..want {
            if ba[i] != bb[i] {
                differing += 1;
                push_range(&mut ranges, &mut truncated, max_ranges, pos + i as u64, 1);
            }
        }
        pos += want as u64;
    }
    if size_a != size_b {
        let extra = size_a.max(size_b) - common;
        differing += extra;
        push_range(&mut ranges, &mut truncated, max_ranges, common, extra);
    }
    let edits = if size_a <= ALIGNED_MAX && size_b <= ALIGNED_MAX && differing > 0 {
        let (ea, eb) = (std::fs::read(a)?, std::fs::read(b)?);
        let (e, t) = aligned_edits(&ea, &eb, max_ranges);
        truncated |= t;
        Some(e)
    } else if differing == 0 {
        Some(Vec::new())
    } else {
        None
    };
    Ok(BinaryDiff { size_a, size_b, ranges, differing_bytes: differing, truncated, edits })
}

fn push_range(ranges: &mut Vec<DiffRange>, truncated: &mut bool, max: usize, off: u64, len: u64) {
    if let Some(r) = ranges.last_mut() {
        if r.offset + r.len == off {
            r.len += len;
            return;
        }
    }
    if ranges.len() >= max {
        *truncated = true;
    } else {
        ranges.push(DiffRange { offset: off, len });
    }
}

// ---------------------------------------------------------------- data grid

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GridPage {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub offset: usize,
    /// Total data rows (excluding the header).
    pub total_rows: usize,
}

/// Page through a CSV/TSV file. The delimiter is sniffed from the first
/// line when `delimiter` is `None`. Rows are streamed; only the requested
/// page is kept.
pub fn csv_page(path: &Path, delimiter: Option<u8>, offset: usize, limit: usize) -> Result<GridPage> {
    let delim = match delimiter {
        Some(d) => d,
        None => sniff_delimiter(path)?,
    };
    let mut rd = csv::ReaderBuilder::new()
        .delimiter(delim)
        .flexible(true)
        .has_headers(true)
        .from_reader(BufReader::new(File::open(path)?));
    let columns = rd.headers().map_err(|e| ToolError::Parse(e.to_string()))?.iter().map(String::from).collect();
    let mut rows = Vec::new();
    let mut total = 0;
    for rec in rd.records() {
        let rec = rec.map_err(|e| ToolError::Parse(e.to_string()))?;
        if total >= offset && rows.len() < limit {
            rows.push(rec.iter().map(String::from).collect());
        }
        total += 1;
    }
    Ok(GridPage { columns, rows, offset, total_rows: total })
}

fn sniff_delimiter(path: &Path) -> Result<u8> {
    let mut line = String::new();
    use std::io::BufRead;
    BufReader::new(File::open(path)?).read_line(&mut line)?;
    let best = b",\t;|"
        .iter()
        .copied()
        .max_by_key(|&d| line.bytes().filter(|&b| b == d).count())
        .unwrap_or(b',');
    Ok(best)
}

/// Flatten JSON into a grid: an array of objects (columns are the union of
/// keys in first-seen order), an array of arrays, or newline-delimited JSON.
pub fn json_grid(text: &str, offset: usize, limit: usize) -> Result<GridPage> {
    let items: Vec<serde_json::Value> = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(v) => vec![v],
        Err(e) => {
            // Try NDJSON.
            let parsed: std::result::Result<Vec<_>, _> =
                text.lines().filter(|l| !l.trim().is_empty()).map(serde_json::from_str).collect();
            parsed.map_err(|_| ToolError::Parse(e.to_string()))?
        }
    };
    let cell = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    };
    let mut columns: Vec<String> = Vec::new();
    for it in &items {
        match it {
            serde_json::Value::Object(m) => {
                for k in m.keys() {
                    if !columns.contains(k) {
                        columns.push(k.clone());
                    }
                }
            }
            serde_json::Value::Array(a) => {
                while columns.len() < a.len() {
                    columns.push(format!("{}", columns.len()));
                }
            }
            _ => {
                if columns.is_empty() {
                    columns.push("value".into());
                }
            }
        }
    }
    let rows = items
        .iter()
        .skip(offset)
        .take(limit)
        .map(|it| match it {
            serde_json::Value::Object(m) => columns.iter().map(|c| m.get(c).map(cell).unwrap_or_default()).collect(),
            serde_json::Value::Array(a) => (0..columns.len()).map(|i| a.get(i).map(cell).unwrap_or_default()).collect(),
            v => vec![cell(v)],
        })
        .collect();
    Ok(GridPage { columns, rows, offset, total_rows: items.len() })
}

#[cfg(test)]
mod rar_parquet_tests {
    use super::*;

    fn crc32(b: &[u8]) -> u32 {
        let mut c = !0u32;
        for &x in b {
            c ^= x as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    /// A RAR 4 archive with stored (uncompressed) files, built by hand.
    fn rar4(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = b"Rar!\x1a\x07\x00".to_vec();
        let main = [0x73u8, 0x00, 0x00, 13, 0, 0, 0, 0, 0, 0, 0];
        let c = (crc32(&main) & 0xffff) as u16;
        out.extend(c.to_le_bytes());
        out.extend(main);
        for (name, data) in files {
            let mut h = vec![0x74u8];
            h.extend(0x8000u16.to_le_bytes());
            h.extend(((32 + name.len()) as u16).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.push(3);
            h.extend(crc32(data).to_le_bytes());
            h.extend(0x5a6b_2000u32.to_le_bytes());
            h.push(29);
            h.push(0x30);
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0x81a4u32.to_le_bytes());
            h.extend(name.as_bytes());
            out.extend(((crc32(&h) & 0xffff) as u16).to_le_bytes());
            out.extend(h);
            out.extend(*data);
        }
        out.extend([0xc4, 0x3d, 0x7b, 0x00, 0x40, 0x07, 0x00]);
        out
    }

    #[test]
    fn parsers() {
        let b = parse_bsdtar("-rw-r--r--  0 0      0          12 Nov 12  2026 docs/read me.txt\ndrwxr-xr-x  0 0      0           0 Nov 12  2026 docs\n");
        assert_eq!((b[0].path.as_str(), b[0].size, b[0].is_dir), ("docs/read me.txt", 12, false));
        assert!(b[1].is_dir);
        let z = rar::parse_7z("----------\nPath = a.txt\nFolder = -\nSize = 5\nPacked Size = 5\n\nPath = d\nFolder = +\nSize = 0\n");
        assert_eq!(z.len(), 2);
        assert_eq!((z[0].size, z[0].compressed, z[1].is_dir), (5, Some(5), true));
    }
    use rar::parse_bsdtar;

    #[test]
    fn reads_a_rar_with_installed_tools() {
        let ok = ["bsdtar", "7z"].iter().any(|t| std::process::Command::new(t).arg("--help").output().is_ok());
        if !ok {
            eprintln!("no bsdtar or 7z; skipped");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("parts.rar");
        std::fs::write(&p, rar4(&[("notes/readme.md", b"# inside a rar\n"), ("bom.csv", b"ref,qty\nR1,2\n")])).unwrap();
        let (k, list) = list_archive(&p).unwrap();
        assert_eq!(k, ArchiveKind::Rar);
        let names: Vec<&str> = list.iter().map(|e| e.path.as_str()).collect();
        assert!(names.contains(&"notes/readme.md") && names.contains(&"bom.csv"), "{names:?}");
        assert_eq!(read_entry(&p, "bom.csv", 1024).unwrap(), b"ref,qty\nR1,2\n");
        assert!(read_entry(&p, "bom.csv", 4).is_err(), "size cap");
    }

    #[test]
    fn parquet_grid() {
        use parquet::data_type::{ByteArray, ByteArrayType, Int32Type};
        use parquet::file::properties::WriterProperties;
        use parquet::file::writer::SerializedFileWriter;
        use parquet::schema::parser::parse_message_type;
        use std::sync::Arc;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("log.parquet");
        let schema = Arc::new(parse_message_type("message log { REQUIRED INT32 sample; REQUIRED BYTE_ARRAY sensor (UTF8); }").unwrap());
        let mut w = SerializedFileWriter::new(File::create(&p).unwrap(), schema, Arc::new(WriterProperties::builder().build())).unwrap();
        let mut rg = w.next_row_group().unwrap();
        let mut c = rg.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&[1, 2, 3], None, None).unwrap();
        c.close().unwrap();
        let mut c = rg.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>().write_batch(&[ByteArray::from("a0"), ByteArray::from("a1"), ByteArray::from("t0")], None, None).unwrap();
        c.close().unwrap();
        rg.close().unwrap();
        w.close().unwrap();
        let g = parquet_page(&p, 1, 10).unwrap();
        assert_eq!(g.columns, vec!["sample", "sensor"]);
        assert_eq!(g.total_rows, 3);
        assert_eq!(g.rows, vec![vec!["2".to_string(), "a1".into()], vec!["3".into(), "t0".into()]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        File::create(&p).unwrap().write_all(bytes).unwrap();
        p
    }

    fn tar_bytes() -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(5);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "src/main.ino", &b"hello"[..]).unwrap();
        b.into_inner().unwrap()
    }

    #[test]
    fn zip_list_and_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.zip");
        let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
        z.add_directory("docs/", zip::write::SimpleFileOptions::default()).unwrap();
        z.start_file("docs/readme.md", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"# hi").unwrap();
        z.finish().unwrap();
        let (k, e) = list_archive(&p).unwrap();
        assert_eq!(k, ArchiveKind::Zip);
        assert_eq!(e.len(), 2);
        assert!(e[0].is_dir);
        assert_eq!(read_entry(&p, "docs/readme.md", 100).unwrap(), b"# hi");
        assert!(matches!(read_entry(&p, "docs/readme.md", 2), Err(ToolError::TooLarge(4, 2))));
        assert!(matches!(read_entry(&p, "nope", 100), Err(ToolError::NotFound(_))));
    }

    #[test]
    fn tar_family() {
        let d = tempfile::tempdir().unwrap();
        let raw = tar_bytes();
        let plain = write(d.path(), "a.tar", &raw);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&raw).unwrap();
        let gz = write(d.path(), "a.tar.gz", &gz.finish().unwrap());
        let zst = write(d.path(), "a.tar.zst", &zstd::encode_all(&raw[..], 3).unwrap());
        for (p, k) in [(plain, ArchiveKind::Tar), (gz, ArchiveKind::TarGz), (zst, ArchiveKind::TarZst)] {
            let (kind, e) = list_archive(&p).unwrap();
            assert_eq!(kind, k);
            assert_eq!(e[0].path, "src/main.ino");
            assert_eq!(e[0].size, 5);
            assert_eq!(read_entry(&p, "src/main.ino", 10).unwrap(), b"hello");
        }
    }

    #[test]
    fn sevenz_list_and_read() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src, "a.txt", b"seven");
        write(&src, "b.txt", b"zip!");
        let p = d.path().join("a.7z");
        sevenz_rust::compress_to_path(&src, &p).unwrap();
        let (k, e) = list_archive(&p).unwrap();
        assert_eq!(k, ArchiveKind::SevenZ);
        let names: Vec<_> = e.iter().map(|e| e.path.as_str()).collect();
        assert!(names.contains(&"a.txt") && names.contains(&"b.txt"));
        assert_eq!(read_entry(&p, "b.txt", 100).unwrap(), b"zip!");
    }

    #[test]
    fn unknown_archive() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(archive_kind(&write(d.path(), "x.bin", b"nope")), Err(ToolError::Unsupported)));
    }

    #[test]
    fn hex_window() {
        let d = tempfile::tempdir().unwrap();
        let bytes: Vec<u8> = (0..40).collect();
        let p = write(d.path(), "b.bin", &bytes);
        let page = hex_page(&p, 17, 2, 16).unwrap();
        assert_eq!(page.offset, 16);
        assert_eq!(page.file_size, 40);
        assert_eq!(page.rows[0].hex.split(' ').next(), Some("10"));
        assert_eq!(page.rows[1].offset, 32);
        assert_eq!(page.rows[1].hex.split(' ').count(), 8);
        assert_eq!(hex_rows(b"A\x00", 0, 16)[0].ascii, "A.");
    }

    #[test]
    fn type_inspector() {
        let v = inspect_types(&[0x01, 0x02, 0x00, 0x00, 0, 0, 0x80, 0x3f]);
        assert_eq!(v.u16_le, Some(0x0201));
        assert_eq!(v.u16_be, Some(0x0102));
        assert_eq!(v.u32_le, Some(0x0201));
        let f = inspect_types(&1.5f32.to_le_bytes());
        assert_eq!(f.f32_le, Some(1.5));
        assert_eq!(f.f64_le, None);
        assert_eq!(inspect_types("é".as_bytes()).utf8_char.as_deref(), Some("é"));
    }

    #[test]
    fn entropy_blocks() {
        let d = tempfile::tempdir().unwrap();
        let mut bytes = vec![0u8; 4096];
        let mut x: u32 = 1;
        bytes.extend((0..4096).map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        }));
        let p = write(d.path(), "e.bin", &bytes);
        let g = entropy_graph(&p, 2).unwrap();
        assert_eq!(g.len(), 2);
        assert!(g[0] < 0.01 && g[1] > 7.5, "{g:?}");
    }

    #[test]
    fn diffs() {
        let d = tempfile::tempdir().unwrap();
        let a = write(d.path(), "a", b"abcdefgh");
        let b = write(d.path(), "b", b"abXYefgZ!!");
        let r = binary_diff(&a, &b, 10).unwrap();
        assert_eq!(r.ranges, vec![DiffRange { offset: 2, len: 2 }, DiffRange { offset: 7, len: 3 }]);
        assert_eq!(r.differing_bytes, 5);
        assert!(!binary_diff(&a, &b, 1).unwrap().ranges.is_empty());
        assert!(binary_diff(&a, &b, 1).unwrap().truncated);
        assert!(binary_diff(&a, &a, 10).unwrap().ranges.is_empty());
        // One inserted byte shifts everything after it: byte-aligned sees
        // a long run, the aligned diff sees one insert.
        let c = write(d.path(), "c", b"0123456789abcdef");
        let e = write(d.path(), "e", b"01234X56789abcdef");
        let r = binary_diff(&c, &e, 10).unwrap();
        assert!(r.differing_bytes > 10);
        assert_eq!(r.edits.unwrap(), vec![DiffEdit { kind: "insert", a_offset: 5, a_len: 0, b_offset: 5, b_len: 1 }]);
    }

    #[test]
    fn tar_xz() {
        let d = tempfile::tempdir().unwrap();
        let mut raw = Vec::new();
        {
            let mut t = tar::Builder::new(&mut raw);
            let body = b"xz inside";
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, "n/x.txt", &body[..]).unwrap();
            t.finish().unwrap();
        }
        let mut enc = xz2::write::XzEncoder::new(Vec::new(), 6);
        std::io::Write::write_all(&mut enc, &raw).unwrap();
        let p = write(d.path(), "a.tar.xz", &enc.finish().unwrap());
        assert_eq!(archive_kind(&p).unwrap(), ArchiveKind::TarXz);
        assert!(list_archive(&p).unwrap().1.iter().any(|e| e.path == "n/x.txt"));
        assert_eq!(read_entry(&p, "n/x.txt", 100).unwrap(), b"xz inside");
    }

    #[test]
    fn csv_paging() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), "t.tsv", b"ref\tqty\nR1\t10\nR2\t5\nC1\t\"3\"\n");
        let g = csv_page(&p, None, 1, 1).unwrap();
        assert_eq!(g.columns, vec!["ref", "qty"]);
        assert_eq!(g.total_rows, 3);
        assert_eq!(g.rows, vec![vec!["R2".to_string(), "5".into()]]);
    }

    #[test]
    fn json_grids() {
        let g = json_grid(r#"[{"a":1,"b":"x"},{"b":null,"c":[1]}]"#, 0, 10).unwrap();
        assert_eq!(g.columns, vec!["a", "b", "c"]);
        assert_eq!(g.rows[1], vec!["", "", "[1]"]);
        let nd = json_grid("{\"t\":1}\n{\"t\":2}\n", 1, 10).unwrap();
        assert_eq!((nd.total_rows, nd.rows.len()), (2, 1));
        assert!(json_grid("{nope", 0, 1).is_err());
    }
}

/// Mutation fuzzing of the private archive-listing parsers (crates/mn-fuzz).
#[cfg(test)]
mod fuzz_listings {
    #[test]
    fn fuzz_archive_listings() {
        // The listing parsers read output of bsdtar/7z run on untrusted archives.
        let tar = "-rw-r--r--  0 me     me        12 Nov 15 12:00 a.txt\ndrwxr-xr-x  0 me     me         0 Nov 15 12:00 dir/\nlrwxrwxrwx  0 me  me  0 Nov 15 12:00 link -> /etc/passwd\n";
        let sz = "Path = x.7z\nType = 7z\n----------\nPath = a.txt\nSize = 12\nModified = 2026-11-15 12:00:00\nAttributes = A\n\nPath = dir\nSize = 0\nAttributes = D\n";
        mn_fuzz::Fuzz::new("archive_list").seeds([tar, sz]).dict(["Path = ", "Size = ", "\n\n", " -> ", "../", "/"]).run_str(|t| {
            let _ = super::rar::parse_bsdtar(t);
            let _ = super::rar::parse_7z(t);
        });
    }
}
