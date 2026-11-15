//! Dynamic VHDX virtual disks, written from Microsoft's MS-VHDX v1.0
//! specification. Pure Rust, no privileges: the file is read and written
//! directly, never mounted.
//!
//! What is implemented:
//! - creating a dynamic (sparse) VHDX: file identifier, both headers,
//!   both region tables, metadata (file parameters, virtual disk size, disk
//!   ID, logical and physical sector size), an empty log region and the BAT;
//! - opening an existing VHDX (any block size, 512 or 4096-byte sectors),
//!   checking CRC-32C on headers and region tables and picking the current
//!   header by sequence number;
//! - reading and writing the virtual disk; blocks are allocated on first
//!   non-zero write (all-zero writes to unallocated blocks stay sparse);
//! - `Read + Write + Seek`, so filesystems (FAT through `fatfs`) can sit on it.
//!
//! What is not:
//! - differencing disks (parent locators) are refused;
//! - a VHDX whose log is not empty (`LogGuid` set) is refused instead of
//!   replayed, and this writer does not journal its own metadata writes. Data
//!   is written before the BAT entry that points at it, and both are synced
//!   on `flush`, so a crash can leave unreferenced space but not a BAT entry
//!   pointing at unwritten data. An interrupted in-place write inside an
//!   allocated block is not protected.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("not a VHDX file: {0}")]
    Format(String),
    #[error("unsupported VHDX: {0}")]
    Unsupported(String),
}
pub type Result<T> = std::result::Result<T, Error>;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;

const HEADER1: u64 = 64 * KIB;
const HEADER2: u64 = 128 * KIB;
const REGION1: u64 = 192 * KIB;
const REGION2: u64 = 256 * KIB;

const SIG_FILE: &[u8; 8] = b"vhdxfile";
const SIG_HEAD: &[u8; 4] = b"head";
const SIG_REGI: &[u8; 4] = b"regi";
const SIG_META: &[u8; 8] = b"metadata";

/// Windows GUID text → on-disk bytes (first three fields little-endian).
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

const BAT_GUID: [u8; 16] = guid(0x2DC27766, 0xF623, 0x4200, [0x9D, 0x64, 0x11, 0x5E, 0x9B, 0xFD, 0x4A, 0x08]);
const META_GUID: [u8; 16] = guid(0x8B7CA206, 0x4790, 0x4B9A, [0xB8, 0xFE, 0x57, 0x5F, 0x05, 0x0F, 0x88, 0x6E]);
const FILE_PARAMS: [u8; 16] = guid(0xCAA16737, 0xFA36, 0x4D43, [0xB3, 0xB6, 0x33, 0xF0, 0xAA, 0x44, 0xE7, 0x6B]);
const DISK_SIZE: [u8; 16] = guid(0x2FA54224, 0xCD1B, 0x4876, [0xB2, 0x11, 0x5D, 0xBE, 0xD8, 0x3B, 0xF4, 0xB8]);
const DISK_ID: [u8; 16] = guid(0xBECA12AB, 0xB2E6, 0x4523, [0x93, 0xEF, 0xC3, 0x09, 0xE0, 0x00, 0xC7, 0x46]);
const LOGICAL_SECTOR: [u8; 16] = guid(0x8141BF1D, 0xA96F, 0x4709, [0xBA, 0x47, 0xF2, 0x33, 0xA8, 0xFA, 0xAB, 0x5F]);
const PHYSICAL_SECTOR: [u8; 16] = guid(0xCDA348C7, 0x445D, 0x4471, [0x9C, 0xC9, 0xE9, 0x88, 0x52, 0x51, 0xC5, 0x56]);
const PARENT_LOCATOR: [u8; 16] = guid(0xA8D35F2D, 0xB30B, 0x454D, [0xAB, 0xF7, 0xD3, 0xD8, 0x48, 0x34, 0xAB, 0x0C]);

const PAYLOAD_NOT_PRESENT: u64 = 0;
const PAYLOAD_UNDEFINED: u64 = 1;
const PAYLOAD_ZERO: u64 = 2;
const PAYLOAD_UNMAPPED: u64 = 3;
const PAYLOAD_FULLY_PRESENT: u64 = 6;
const PAYLOAD_PARTIALLY_PRESENT: u64 = 7;

fn u16le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}
fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}

/// CRC-32C of `buf` with the 4-byte checksum field at `at` taken as zero.
fn checksum(buf: &[u8], at: usize) -> u32 {
    let mut b = buf.to_vec();
    b[at..at + 4].fill(0);
    crc32c::crc32c(&b)
}

fn round_up(v: u64, to: u64) -> u64 {
    v.div_ceil(to) * to
}

/// Options for [`Vhdx::create`].
#[derive(Debug, Clone, Copy)]
pub struct CreateOptions {
    pub virtual_size: u64,
    /// 1 MiB – 256 MiB, a power of two. Smaller blocks grow the file in
    /// smaller steps; Hyper-V's default is 32 MiB.
    pub block_size: u32,
    /// 512 or 4096.
    pub logical_sector: u32,
}

impl CreateOptions {
    pub fn new(virtual_size: u64) -> Self {
        CreateOptions { virtual_size, block_size: MIB as u32, logical_sector: 512 }
    }
}

/// An open VHDX virtual disk.
pub struct Vhdx {
    file: File,
    writable: bool,
    block_size: u64,
    logical_sector: u32,
    physical_sector: u32,
    virtual_size: u64,
    chunk_ratio: u64,
    bat_offset: u64,
    bat: Vec<u64>,
    /// Next free 1 MiB-aligned offset at the end of the file.
    end: u64,
    disk_id: [u8; 16],
    pos: u64,
    dirty_bat: bool,
    /// Header update owed before the first write: (slot, seq, log offset, log length).
    pending_header: Option<(u64, u64, u64, u32)>,
}

impl std::fmt::Debug for Vhdx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vhdx").field("virtual_size", &self.virtual_size).field("block_size", &self.block_size).field("allocated", &self.allocated_blocks()).finish()
    }
}

fn write_header(file: &mut File, at: u64, seq: u64, file_guid: [u8; 16], data_guid: [u8; 16], log_offset: u64, log_len: u32) -> io::Result<()> {
    let mut h = vec![0u8; 4096];
    h[0..4].copy_from_slice(SIG_HEAD);
    h[8..16].copy_from_slice(&seq.to_le_bytes());
    h[16..32].copy_from_slice(&file_guid);
    h[32..48].copy_from_slice(&data_guid);
    // LogGuid (48..64) stays zero: no log entries to replay.
    h[64..66].copy_from_slice(&0u16.to_le_bytes()); // LogVersion
    h[66..68].copy_from_slice(&1u16.to_le_bytes()); // Version
    h[68..72].copy_from_slice(&log_len.to_le_bytes());
    h[72..80].copy_from_slice(&log_offset.to_le_bytes());
    let c = checksum(&h, 4);
    h[4..8].copy_from_slice(&c.to_le_bytes());
    file.seek(SeekFrom::Start(at))?;
    file.write_all(&h)
}

fn new_guid() -> [u8; 16] {
    Uuid::new_v4().to_bytes_le()
}

impl Vhdx {
    /// Create a new, empty dynamic VHDX. Fails if `path` exists.
    pub fn create(path: &Path, opt: CreateOptions) -> Result<Vhdx> {
        let bs = opt.block_size as u64;
        if !(MIB..=256 * MIB).contains(&bs) || !bs.is_power_of_two() {
            return Err(Error::Unsupported("block size must be a power of two from 1 MiB to 256 MiB".into()));
        }
        if opt.logical_sector != 512 && opt.logical_sector != 4096 {
            return Err(Error::Unsupported("logical sector size must be 512 or 4096".into()));
        }
        if opt.virtual_size == 0 || !opt.virtual_size.is_multiple_of(opt.logical_sector as u64) || opt.virtual_size > 64 * 1024 * 1024 * MIB {
            return Err(Error::Unsupported("virtual size must be a non-zero multiple of the sector size, at most 64 TiB".into()));
        }
        let mut file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;

        // File type identifier.
        let mut ident = vec![0u8; 64 * KIB as usize];
        ident[0..8].copy_from_slice(SIG_FILE);
        for (i, u) in "Maker's Notebook mn-vhdx".encode_utf16().enumerate() {
            ident[8 + i * 2..10 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        file.write_all(&ident)?;

        let chunk_ratio = (1u64 << 23) * opt.logical_sector as u64 / bs;
        let payload_blocks = opt.virtual_size.div_ceil(bs);
        let bat_entries = payload_blocks + (payload_blocks - 1) / chunk_ratio;
        let log_offset = MIB;
        let log_len = MIB as u32;
        let meta_offset = 2 * MIB;
        let meta_len = MIB;
        let bat_offset = 3 * MIB;
        let bat_len = round_up(bat_entries * 8, MIB);
        let end = bat_offset + bat_len;

        let fguid = new_guid();
        let dguid = new_guid();
        write_header(&mut file, HEADER1, 1, fguid, dguid, log_offset, log_len)?;
        write_header(&mut file, HEADER2, 2, fguid, dguid, log_offset, log_len)?;

        // Region tables.
        let mut rt = vec![0u8; 64 * KIB as usize];
        rt[0..4].copy_from_slice(SIG_REGI);
        rt[8..12].copy_from_slice(&2u32.to_le_bytes());
        let mut put = |i: usize, g: &[u8; 16], off: u64, len: u64| {
            let o = 16 + i * 32;
            rt[o..o + 16].copy_from_slice(g);
            rt[o + 16..o + 24].copy_from_slice(&off.to_le_bytes());
            rt[o + 24..o + 28].copy_from_slice(&(len as u32).to_le_bytes());
            rt[o + 28..o + 32].copy_from_slice(&1u32.to_le_bytes()); // required
        };
        put(0, &BAT_GUID, bat_offset, bat_len);
        put(1, &META_GUID, meta_offset, meta_len);
        let c = checksum(&rt, 4);
        rt[4..8].copy_from_slice(&c.to_le_bytes());
        file.seek(SeekFrom::Start(REGION1))?;
        file.write_all(&rt)?;
        file.seek(SeekFrom::Start(REGION2))?;
        file.write_all(&rt)?;

        // Metadata: table at the start of the region, items from 64 KiB.
        let disk_id = new_guid();
        let mut meta = vec![0u8; meta_len as usize];
        meta[0..8].copy_from_slice(SIG_META);
        let items: [([u8; 16], Vec<u8>, u32); 5] = [
            (FILE_PARAMS, [opt.block_size.to_le_bytes(), 0u32.to_le_bytes()].concat(), 0b100),
            (DISK_SIZE, opt.virtual_size.to_le_bytes().to_vec(), 0b110),
            (DISK_ID, disk_id.to_vec(), 0b110),
            (LOGICAL_SECTOR, opt.logical_sector.to_le_bytes().to_vec(), 0b110),
            (PHYSICAL_SECTOR, 4096u32.to_le_bytes().to_vec(), 0b110),
        ];
        meta[10..12].copy_from_slice(&(items.len() as u16).to_le_bytes());
        let mut data_at = 64 * KIB as usize;
        for (i, (id, data, flags)) in items.iter().enumerate() {
            let e = 32 + i * 32;
            meta[e..e + 16].copy_from_slice(id);
            meta[e + 16..e + 20].copy_from_slice(&(data_at as u32).to_le_bytes());
            meta[e + 20..e + 24].copy_from_slice(&(data.len() as u32).to_le_bytes());
            meta[e + 24..e + 28].copy_from_slice(&flags.to_le_bytes());
            meta[data_at..data_at + data.len()].copy_from_slice(data);
            data_at += round_up(data.len() as u64, 8) as usize;
        }
        file.seek(SeekFrom::Start(meta_offset))?;
        file.write_all(&meta)?;

        // Empty log and BAT (all zero = blocks not present).
        file.set_len(end)?;
        file.sync_all()?;
        Ok(Vhdx {
            file,
            writable: true,
            block_size: bs,
            logical_sector: opt.logical_sector,
            physical_sector: 4096,
            virtual_size: opt.virtual_size,
            chunk_ratio,
            bat_offset,
            bat: vec![0; bat_entries as usize],
            end,
            disk_id,
            pos: 0,
            dirty_bat: false,
            pending_header: None,
        })
    }

    /// Open an existing VHDX. With `writable`, the header is updated with
    /// new write GUIDs before the first change, as the specification asks.
    pub fn open(path: &Path, writable: bool) -> Result<Vhdx> {
        let mut file = OpenOptions::new().read(true).write(writable).open(path)?;
        let mut ident = [0u8; 8];
        file.read_exact(&mut ident)?;
        if &ident != SIG_FILE {
            return Err(Error::Format("missing \"vhdxfile\" signature".into()));
        }
        // Current header: valid and highest sequence number.
        let mut best: Option<(u64, Vec<u8>)> = None;
        for at in [HEADER1, HEADER2] {
            let mut h = vec![0u8; 4096];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut h)?;
            if &h[0..4] != SIG_HEAD || u32le(&h, 4) != checksum(&h, 4) {
                continue;
            }
            let seq = u64le(&h, 8);
            if best.as_ref().is_none_or(|(s, _)| seq > *s) {
                best = Some((seq, h));
            }
        }
        let (seq, header) = best.ok_or_else(|| Error::Format("no valid header".into()))?;
        if header[48..64].iter().any(|&b| b != 0) {
            return Err(Error::Unsupported("the log is not empty (the disk was not closed cleanly by another program); open it once in Hyper-V or `qemu-img check -r all` to replay it".into()));
        }
        if u16le(&header, 66) != 1 {
            return Err(Error::Unsupported(format!("header version {}", u16le(&header, 66))));
        }
        let log_offset = u64le(&header, 72);
        let log_len = u32le(&header, 68);

        // Region table: first valid copy.
        let mut regions = None;
        for at in [REGION1, REGION2] {
            let mut rt = vec![0u8; 64 * KIB as usize];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut rt)?;
            if &rt[0..4] == SIG_REGI && u32le(&rt, 4) == checksum(&rt, 4) {
                regions = Some(rt);
                break;
            }
        }
        let rt = regions.ok_or_else(|| Error::Format("no valid region table".into()))?;
        let count = u32le(&rt, 8) as usize;
        if count > 2047 {
            return Err(Error::Format("region table too large".into()));
        }
        let (mut bat, mut meta) = (None, None);
        for i in 0..count {
            let o = 16 + i * 32;
            let g: [u8; 16] = rt[o..o + 16].try_into().expect("16");
            let off = u64le(&rt, o + 16);
            let len = u32le(&rt, o + 24) as u64;
            let required = u32le(&rt, o + 28) & 1 == 1;
            if g == BAT_GUID {
                bat = Some((off, len));
            } else if g == META_GUID {
                meta = Some((off, len));
            } else if required {
                return Err(Error::Unsupported("unknown required region".into()));
            }
        }
        let (bat_offset, bat_len) = bat.ok_or_else(|| Error::Format("no BAT region".into()))?;
        let (meta_offset, meta_len) = meta.ok_or_else(|| Error::Format("no metadata region".into()))?;
        if meta_len > 64 * MIB || bat_len > 2048 * MIB {
            return Err(Error::Format("region sizes out of range".into()));
        }
        let mut m = vec![0u8; meta_len as usize];
        file.seek(SeekFrom::Start(meta_offset))?;
        file.read_exact(&mut m)?;
        if &m[0..8] != SIG_META {
            return Err(Error::Format("bad metadata signature".into()));
        }
        let n = u16le(&m, 10) as usize;
        let item = |id: &[u8; 16]| -> Option<&[u8]> {
            (0..n.min(2047)).find_map(|i| {
                let e = 32 + i * 32;
                (m.get(e..e + 16)? == id).then(|| {
                    let off = u32le(&m, e + 16) as usize;
                    let len = u32le(&m, e + 20) as usize;
                    m.get(off..off + len)
                })?
            })
        };
        let fp = item(&FILE_PARAMS).ok_or_else(|| Error::Format("no file parameters".into()))?;
        if fp.len() < 8 {
            return Err(Error::Format("short file parameters".into()));
        }
        let block_size = u32le(fp, 0) as u64;
        if u32le(fp, 4) & 0b10 != 0 || item(&PARENT_LOCATOR).is_some() {
            return Err(Error::Unsupported("differencing disks (with a parent) are not supported".into()));
        }
        let virtual_size = item(&DISK_SIZE).filter(|b| b.len() >= 8).map(|b| u64le(b, 0)).ok_or_else(|| Error::Format("no disk size".into()))?;
        let logical_sector = item(&LOGICAL_SECTOR).filter(|b| b.len() >= 4).map(|b| u32le(b, 0)).ok_or_else(|| Error::Format("no logical sector size".into()))?;
        let physical_sector = item(&PHYSICAL_SECTOR).filter(|b| b.len() >= 4).map(|b| u32le(b, 0)).unwrap_or(4096);
        let disk_id: [u8; 16] = item(&DISK_ID).and_then(|b| b.get(..16)).and_then(|b| b.try_into().ok()).unwrap_or([0; 16]);
        if !(MIB..=256 * MIB).contains(&block_size) || !block_size.is_power_of_two() || !(logical_sector == 512 || logical_sector == 4096) {
            return Err(Error::Format("bad block or sector size".into()));
        }
        let chunk_ratio = (1u64 << 23) * logical_sector as u64 / block_size;
        let payload_blocks = virtual_size.div_ceil(block_size);
        let entries = payload_blocks + (payload_blocks - 1) / chunk_ratio;
        if entries * 8 > bat_len {
            return Err(Error::Format("BAT region too small for the disk size".into()));
        }
        let mut raw = vec![0u8; (entries * 8) as usize];
        file.seek(SeekFrom::Start(bat_offset))?;
        file.read_exact(&mut raw)?;
        let bat: Vec<u64> = raw.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
        let file_len = file.metadata()?.len();
        let mut end = round_up(file_len.max(bat_offset + bat_len).max(meta_offset + meta_len).max(log_offset + log_len as u64), MIB);
        for (i, e) in bat.iter().enumerate() {
            if (i as u64 + 1).is_multiple_of(chunk_ratio + 1) {
                continue; // sector bitmap entry
            }
            let off = (e >> 20) * MIB;
            if matches!(e & 7, PAYLOAD_FULLY_PRESENT | PAYLOAD_PARTIALLY_PRESENT) {
                end = end.max(off + block_size);
            }
        }
        let mut v = Vhdx { file, writable, block_size, logical_sector, physical_sector, virtual_size, chunk_ratio, bat_offset, bat, end, disk_id, pos: 0, dirty_bat: false, pending_header: None };
        if writable {
            // New FileWriteGuid and DataWriteGuid go into the other header
            // slot before the first write (not at open, so opening for
            // writing and only reading leaves the file byte-identical).
            let target = if v.header_slot_of(&header)? == HEADER1 { HEADER2 } else { HEADER1 };
            v.pending_header = Some((target, seq + 1, log_offset, log_len));
        }
        Ok(v)
    }

    fn header_slot_of(&mut self, h: &[u8]) -> Result<u64> {
        let mut b = vec![0u8; 4096];
        self.file.seek(SeekFrom::Start(HEADER1))?;
        self.file.read_exact(&mut b)?;
        Ok(if b == h { HEADER1 } else { HEADER2 })
    }

    pub fn virtual_size(&self) -> u64 {
        self.virtual_size
    }
    pub fn block_size(&self) -> u64 {
        self.block_size
    }
    pub fn logical_sector(&self) -> u32 {
        self.logical_sector
    }
    pub fn physical_sector(&self) -> u32 {
        self.physical_sector
    }
    pub fn disk_id(&self) -> Uuid {
        Uuid::from_bytes_le(self.disk_id)
    }

    /// BAT index of payload block `n` (sector bitmap entries are interleaved).
    fn bat_index(&self, n: u64) -> usize {
        (n + n / self.chunk_ratio) as usize
    }

    pub fn allocated_blocks(&self) -> u64 {
        let total = self.virtual_size.div_ceil(self.block_size);
        (0..total).filter(|&n| matches!(self.bat[self.bat_index(n)] & 7, PAYLOAD_FULLY_PRESENT | PAYLOAD_PARTIALLY_PRESENT)).count() as u64
    }

    /// Read `buf.len()` bytes at virtual offset `off` (reads past the end fail).
    pub fn read_at(&mut self, mut off: u64, mut buf: &mut [u8]) -> Result<()> {
        if off + buf.len() as u64 > self.virtual_size {
            return Err(Error::Io(io::Error::new(io::ErrorKind::UnexpectedEof, "read past the end of the virtual disk")));
        }
        while !buf.is_empty() {
            let n = off / self.block_size;
            let within = off % self.block_size;
            let take = ((self.block_size - within) as usize).min(buf.len());
            let e = self.bat[self.bat_index(n)];
            match e & 7 {
                PAYLOAD_FULLY_PRESENT => {
                    self.file.seek(SeekFrom::Start((e >> 20) * MIB + within))?;
                    self.file.read_exact(&mut buf[..take])?;
                }
                PAYLOAD_NOT_PRESENT | PAYLOAD_UNDEFINED | PAYLOAD_ZERO | PAYLOAD_UNMAPPED => buf[..take].fill(0),
                PAYLOAD_PARTIALLY_PRESENT => return Err(Error::Unsupported("partially present blocks (differencing disks)".into())),
                s => return Err(Error::Format(format!("invalid BAT state {s}"))),
            }
            off += take as u64;
            buf = &mut buf[take..];
        }
        Ok(())
    }

    /// Write at virtual offset `off`, allocating blocks as needed.
    pub fn write_at(&mut self, mut off: u64, mut buf: &[u8]) -> Result<()> {
        if !self.writable {
            return Err(Error::Io(io::Error::new(io::ErrorKind::PermissionDenied, "opened read-only")));
        }
        if off + buf.len() as u64 > self.virtual_size {
            return Err(Error::Io(io::Error::new(io::ErrorKind::WriteZero, "write past the end of the virtual disk")));
        }
        if let Some((slot, seq, lo, ll)) = self.pending_header.take() {
            write_header(&mut self.file, slot, seq, new_guid(), new_guid(), lo, ll)?;
            self.file.sync_all()?;
        }
        while !buf.is_empty() {
            let n = off / self.block_size;
            let within = off % self.block_size;
            let take = ((self.block_size - within) as usize).min(buf.len());
            let idx = self.bat_index(n);
            let e = self.bat[idx];
            let data = &buf[..take];
            if e & 7 == PAYLOAD_FULLY_PRESENT {
                self.file.seek(SeekFrom::Start((e >> 20) * MIB + within))?;
                self.file.write_all(data)?;
            } else if data.iter().any(|&b| b != 0) {
                // Allocate a new block at the end: zero-filled, then the data,
                // then the BAT entry that points at it.
                let at = self.end;
                self.file.set_len(at + self.block_size)?;
                self.file.seek(SeekFrom::Start(at + within))?;
                self.file.write_all(data)?;
                self.end = at + self.block_size;
                self.bat[idx] = PAYLOAD_FULLY_PRESENT | ((at / MIB) << 20);
                self.file.sync_data()?;
                self.file.seek(SeekFrom::Start(self.bat_offset + idx as u64 * 8))?;
                self.file.write_all(&self.bat[idx].to_le_bytes())?;
                self.dirty_bat = true;
            }
            // else: zeros into an unallocated block — it already reads as zero.
            off += take as u64;
            buf = &buf[take..];
        }
        Ok(())
    }

    /// Sync data and metadata to disk.
    pub fn sync(&mut self) -> Result<()> {
        self.file.sync_all()?;
        self.dirty_bat = false;
        Ok(())
    }
}

impl Read for Vhdx {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (buf.len() as u64).min(self.virtual_size.saturating_sub(self.pos)) as usize;
        self.read_at(self.pos, &mut buf[..n]).map_err(to_io)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Write for Vhdx {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = (buf.len() as u64).min(self.virtual_size.saturating_sub(self.pos)) as usize;
        if n == 0 && !buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "end of the virtual disk"));
        }
        self.write_at(self.pos, &buf[..n]).map_err(to_io)?;
        self.pos += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sync().map_err(to_io)
    }
}

impl Seek for Vhdx {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::End(d) => self.virtual_size as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if p < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = p as u64;
        Ok(self.pos)
    }
}

impl Drop for Vhdx {
    fn drop(&mut self) {
        if self.writable && self.dirty_bat {
            let _ = self.file.sync_all();
        }
    }
}

fn to_io(e: Error) -> io::Error {
    match e {
        Error::Io(e) => e,
        other => io::Error::other(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_write_reopen_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.vhdx");
        let mut v = Vhdx::create(&p, CreateOptions::new(64 * MIB)).unwrap();
        assert_eq!(v.allocated_blocks(), 0);
        v.write_at(5 * MIB - 3, b"across a block boundary").unwrap();
        v.write_at(10 * MIB, &vec![0u8; 4096]).unwrap(); // zeros stay sparse
        v.sync().unwrap();
        assert_eq!(v.allocated_blocks(), 2);
        drop(v);
        let len = std::fs::metadata(&p).unwrap().len();
        assert_eq!(len, 4 * MIB + 2 * MIB, "header/log/meta/BAT + two 1 MiB blocks");
        let mut r = Vhdx::open(&p, false).unwrap();
        let mut b = vec![0u8; 23];
        r.read_at(5 * MIB - 3, &mut b).unwrap();
        assert_eq!(&b, b"across a block boundary");
        let mut z = vec![1u8; 100];
        r.read_at(30 * MIB, &mut z).unwrap();
        assert!(z.iter().all(|&x| x == 0));
        assert!(r.read_at(64 * MIB - 1, &mut [0u8; 2]).is_err());
        assert!(r.write_at(0, b"x").is_err(), "read-only");
    }

    #[test]
    fn reopen_writable_updates_header_and_keeps_data() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("b.vhdx");
        Vhdx::create(&p, CreateOptions::new(8 * MIB)).unwrap().write_at(0, b"one").unwrap();
        for i in 0..3u8 {
            let mut v = Vhdx::open(&p, true).unwrap();
            v.write_at(MIB * (i as u64 + 1), &[i + 1; 10]).unwrap();
            v.sync().unwrap();
        }
        let mut v = Vhdx::open(&p, false).unwrap();
        let mut b = [0u8; 3];
        v.read_at(0, &mut b).unwrap();
        assert_eq!(&b, b"one");
        let mut c = [0u8; 10];
        v.read_at(3 * MIB, &mut c).unwrap();
        assert_eq!(c, [3; 10]);
    }

    #[test]
    fn opening_writable_without_writing_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("ro.vhdx");
        Vhdx::create(&p, CreateOptions::new(8 * MIB)).unwrap().write_at(0, b"x").unwrap();
        let before = std::fs::read(&p).unwrap();
        let mut v = Vhdx::open(&p, true).unwrap();
        v.read_at(0, &mut [0u8; 1]).unwrap();
        drop(v);
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    #[test]
    fn corrupt_header_falls_back_and_bad_files_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("c.vhdx");
        Vhdx::create(&p, CreateOptions::new(4 * MIB)).unwrap();
        // Damage header 2 (the current one): header 1 is used.
        let mut f = OpenOptions::new().write(true).open(&p).unwrap();
        f.seek(SeekFrom::Start(HEADER2 + 100)).unwrap();
        f.write_all(b"garbage").unwrap();
        drop(f);
        assert!(Vhdx::open(&p, false).is_ok());
        std::fs::write(d.path().join("x.vhdx"), b"not a disk at all, just text").unwrap();
        assert!(matches!(Vhdx::open(&d.path().join("x.vhdx"), false), Err(Error::Format(_))));
        assert!(Vhdx::create(&d.path().join("y.vhdx"), CreateOptions { virtual_size: MIB, block_size: 3 * MIB as u32, logical_sector: 512 }).is_err());
    }

    #[test]
    fn bat_layout_matches_the_chunk_ratio() {
        // 512-byte sectors, 1 MiB blocks: a sector bitmap entry after every 4096 payload entries.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("big.vhdx");
        let mut v = Vhdx::create(&p, CreateOptions::new(5000 * MIB)).unwrap();
        assert_eq!(v.chunk_ratio, 4096);
        assert_eq!(v.bat.len(), 5000 + 1);
        v.write_at(4097 * MIB, b"past the first bitmap entry").unwrap();
        assert_eq!(v.bat_index(4097), 4098);
        drop(v);
        let mut r = Vhdx::open(&p, false).unwrap();
        let mut b = vec![0u8; 27];
        r.read_at(4097 * MIB, &mut b).unwrap();
        assert_eq!(&b, b"past the first bitmap entry");
    }
}
