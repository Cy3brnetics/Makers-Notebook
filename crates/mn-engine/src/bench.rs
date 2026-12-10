//! Quick drive read benchmark for model libraries.
//!
//! Reads an existing model file: sequential 4 MiB blocks, then random 256 KiB
//! blocks (about what mmap page faults with readahead pull in), then random
//! 4 KiB reads for IOPS. Uses `O_DIRECT` when the filesystem allows it, else
//! buffered reads after `posix_fadvise(DONTNEED)` so the page cache does not
//! inflate the numbers. Capped at ~1 GiB read and ~10 s. Never writes; the
//! optional write test ([`bench_write`]) creates one temp file in the library
//! folder and always deletes it.

use crate::now_ms;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Sequential read block size (4 MiB).
pub const SEQ_BLOCK: usize = 4 * 1024 * 1024;
/// Random read block size (256 KiB).
pub const RAND_BLOCK: usize = 256 * 1024;
/// Small random read size (4 KiB).
pub const SMALL_BLOCK: usize = 4096;
/// Alignment required for `O_DIRECT` buffers and offsets.
pub const DIO_ALIGN: usize = 4096;

/// Limits for one benchmark run.
#[derive(Debug, Clone, Copy)]
pub struct BenchLimits {
    pub seq_max_bytes: u64,
    pub seq_max_time: Duration,
    pub rand_max_bytes: u64,
    pub rand_max_time: Duration,
    pub small_max_time: Duration,
}

impl Default for BenchLimits {
    fn default() -> Self {
        Self {
            seq_max_bytes: 1024 * 1024 * 1024,
            seq_max_time: Duration::from_secs(6),
            rand_max_bytes: 256 * 1024 * 1024,
            rand_max_time: Duration::from_secs(3),
            small_max_time: Duration::from_secs(1),
        }
    }
}

/// Stored benchmark result for a library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchResult {
    /// Sequential read throughput (MB/s, 10^6 bytes).
    pub seq_read_mbps: f64,
    /// Random 256 KiB read throughput (MB/s).
    pub rand_read_mbps: f64,
    /// Random 4 KiB reads per second.
    pub rand_4k_iops: f64,
    /// `"o_direct"`, `"fadvise"` or `"buffered"` (cache could not be bypassed).
    pub method: String,
    pub bytes_read: u64,
    pub elapsed_ms: u64,
    /// File that was read (relative to the library root when possible).
    pub file: String,
    pub at_ms: u64,
    /// Sequential write throughput from the explicit write test (MB/s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_mbps: Option<f64>,
}

/// Throughput in MB/s (10^6 bytes per second); 0 for an empty interval.
pub fn mbps(bytes: u64, elapsed: Duration) -> f64 {
    let s = elapsed.as_secs_f64();
    if s <= 0.0 || bytes == 0 {
        return 0.0;
    }
    bytes as f64 / 1_000_000.0 / s
}

/// Operations per second; 0 for an empty interval.
pub fn iops(ops: u64, elapsed: Duration) -> f64 {
    let s = elapsed.as_secs_f64();
    if s <= 0.0 {
        return 0.0;
    }
    ops as f64 / s
}

/// Deterministic block-aligned random offsets in `[0, len - block]` (xorshift64*).
pub fn random_offsets(len: u64, block: u64, count: usize, seed: u64) -> Vec<u64> {
    if len < block || block == 0 {
        return Vec::new();
    }
    let slots = (len - block) / block + 1;
    let mut x = seed | 1;
    (0..count)
        .map(|_| {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
            (r % slots) * block
        })
        .collect()
}

/// A heap buffer whose usable slice starts on a [`DIO_ALIGN`] boundary.
struct AlignedBuf {
    raw: Vec<u8>,
    off: usize,
    len: usize,
}

impl AlignedBuf {
    fn new(len: usize) -> Self {
        let raw = vec![0u8; len + DIO_ALIGN];
        let addr = raw.as_ptr() as usize;
        let off = (DIO_ALIGN - addr % DIO_ALIGN) % DIO_ALIGN;
        Self { raw, off, len }
    }
    fn slice(&mut self, n: usize) -> &mut [u8] {
        &mut self.raw[self.off..self.off + n.min(self.len)]
    }
}

#[cfg(unix)]
fn pread(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.read_at(buf, off)
}

#[cfg(windows)]
fn pread(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_read(buf, off)
}

/// Drop `path`'s pages from the page cache (best effort, Linux).
pub fn drop_cache(f: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: valid fd; advisory call with no memory effects.
        unsafe {
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = f;
}

fn advise_random(f: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: valid fd; advisory call.
        unsafe {
            libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = f;
}

/// Open `path` for an uncached read: `O_DIRECT` if the first aligned read works.
fn open_uncached(path: &Path) -> Result<(File, &'static str), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(f) = OpenOptions::new().read(true).custom_flags(libc::O_DIRECT).open(path) {
            let mut b = AlignedBuf::new(DIO_ALIGN);
            if pread(&f, b.slice(DIO_ALIGN), 0).is_ok() {
                return Ok((f, "o_direct"));
            }
        }
    }
    let f = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    drop_cache(&f);
    let method = if cfg!(target_os = "linux") { "fadvise" } else { "buffered" };
    Ok((f, method))
}

/// Progress callback: `(phase, done_bytes, total_bytes)`.
pub type BenchProgress<'a> = &'a dyn Fn(&str, u64, u64);

/// Benchmark reads of `file` within `limits`.
pub fn bench_read_file(
    file: &Path,
    display_name: &str,
    limits: BenchLimits,
    cancel: &AtomicBool,
    progress: BenchProgress<'_>,
) -> Result<BenchResult, String> {
    let len = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?.len();
    let usable = len / DIO_ALIGN as u64 * DIO_ALIGN as u64;
    if usable < SEQ_BLOCK as u64 {
        return Err(format!("{} is too small to benchmark ({} bytes)", file.display(), len));
    }
    let started = Instant::now();
    let (f, method) = open_uncached(file)?;
    let mut buf = AlignedBuf::new(SEQ_BLOCK);
    let io_err = |e: std::io::Error| -> String {
        if e.raw_os_error() == Some(libc::EIO) || e.raw_os_error() == Some(libc::ENODEV) {
            format!("drive read error on {} ({e}): is the drive disconnected?", file.display())
        } else {
            format!("{}: {e}", file.display())
        }
    };

    // 1. Sequential.
    let seq_total = limits.seq_max_bytes.min(usable);
    let t0 = Instant::now();
    let mut seq_done = 0u64;
    while seq_done + SEQ_BLOCK as u64 <= seq_total && t0.elapsed() < limits.seq_max_time {
        if cancel.load(Ordering::SeqCst) {
            return Err("benchmark cancelled".into());
        }
        let n = pread(&f, buf.slice(SEQ_BLOCK), seq_done).map_err(io_err)?;
        if n == 0 {
            break;
        }
        seq_done += n as u64;
        progress("sequential", seq_done, seq_total);
    }
    let seq_elapsed = t0.elapsed();
    if method != "o_direct" {
        drop_cache(&f);
    }

    // 2. Random 256 KiB.
    advise_random(&f);
    let offsets = random_offsets(usable, RAND_BLOCK as u64, 4096, 0x5eed_0001 ^ len);
    let t1 = Instant::now();
    let mut rand_done = 0u64;
    for off in offsets {
        if rand_done >= limits.rand_max_bytes || t1.elapsed() >= limits.rand_max_time {
            break;
        }
        if cancel.load(Ordering::SeqCst) {
            return Err("benchmark cancelled".into());
        }
        let n = pread(&f, buf.slice(RAND_BLOCK), off).map_err(io_err)?;
        rand_done += n as u64;
        progress("random", rand_done, limits.rand_max_bytes);
    }
    let rand_elapsed = t1.elapsed();
    if method != "o_direct" {
        drop_cache(&f);
    }

    // 3. Random 4 KiB.
    let offsets = random_offsets(usable, SMALL_BLOCK as u64, 100_000, 0x5eed_0002 ^ len);
    let t2 = Instant::now();
    let mut small_ops = 0u64;
    for off in offsets {
        if t2.elapsed() >= limits.small_max_time {
            break;
        }
        pread(&f, buf.slice(SMALL_BLOCK), off).map_err(io_err)?;
        small_ops += 1;
    }
    let small_elapsed = t2.elapsed();
    if method != "o_direct" {
        drop_cache(&f);
    }

    Ok(BenchResult {
        seq_read_mbps: mbps(seq_done, seq_elapsed),
        rand_read_mbps: mbps(rand_done, rand_elapsed),
        rand_4k_iops: iops(small_ops, small_elapsed),
        method: method.to_string(),
        bytes_read: seq_done + rand_done + small_ops * SMALL_BLOCK as u64,
        elapsed_ms: started.elapsed().as_millis() as u64,
        file: display_name.to_string(),
        at_ms: now_ms(),
        write_mbps: None,
    })
}

/// Removes the temp file on drop, whatever happens in between.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Explicit write test: write `bytes` (fsync'd) to a temp file in `dir`, then delete it.
/// Returns MB/s. Only call for a writable library the user chose to test.
pub fn bench_write(dir: &Path, bytes: u64, cancel: &AtomicBool) -> Result<f64, String> {
    bench_write_inner(dir, bytes, cancel, None).map(|(w, _)| w)
}

/// Write test that also reads the fresh temp file back uncached (for a library
/// with no model file yet), then deletes it.
pub fn bench_write_and_read(
    dir: &Path,
    bytes: u64,
    limits: BenchLimits,
    cancel: &AtomicBool,
    progress: BenchProgress<'_>,
) -> Result<(f64, BenchResult), String> {
    let (w, r) = bench_write_inner(dir, bytes, cancel, Some((limits, progress)))?;
    Ok((w, r.ok_or("read-back failed")?))
}

fn bench_write_inner(
    dir: &Path,
    bytes: u64,
    cancel: &AtomicBool,
    read_back: Option<(BenchLimits, BenchProgress<'_>)>,
) -> Result<(f64, Option<BenchResult>), String> {
    let name = format!(".mn-bench-{}-{}.tmp", std::process::id(), now_ms());
    let path = dir.join(name);
    let guard = TempFileGuard(path.clone());
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    // Incompressible data so filesystem compression does not inflate the result.
    let mut block = vec![0u8; SEQ_BLOCK];
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for chunk in block.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk.copy_from_slice(&x.to_le_bytes()[..chunk.len()]);
    }
    let t = Instant::now();
    let mut done = 0u64;
    while done < bytes {
        if cancel.load(Ordering::SeqCst) {
            return Err("benchmark cancelled".into());
        }
        let n = (bytes - done).min(SEQ_BLOCK as u64) as usize;
        f.write_all(&block[..n]).map_err(|e| format!("{}: {e}", path.display()))?;
        done += n as u64;
    }
    f.sync_all().map_err(|e| format!("{}: {e}", path.display()))?;
    let elapsed = t.elapsed();
    drop_cache(&f);
    drop(f);
    let read = match read_back {
        Some((limits, progress)) => Some(bench_read_file(&path, "(write-test file)", limits, cancel, progress)?),
        None => None,
    };
    drop(guard);
    Ok((mbps(done, elapsed), read))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benchmark_math_and_offsets() {
        assert_eq!(mbps(2_000_000_000, Duration::from_secs(1)), 2000.0);
        assert_eq!(mbps(500_000_000, Duration::from_millis(250)), 2000.0);
        assert_eq!(mbps(0, Duration::from_secs(1)), 0.0);
        assert_eq!(mbps(10, Duration::ZERO), 0.0);
        assert_eq!(iops(5000, Duration::from_millis(500)), 10_000.0);

        let offs = random_offsets(10 * 1024 * 1024, 256 * 1024, 1000, 42);
        assert_eq!(offs.len(), 1000);
        assert!(offs.iter().all(|o| o % (256 * 1024) == 0 && o + 256 * 1024 <= 10 * 1024 * 1024));
        assert_eq!(offs, random_offsets(10 * 1024 * 1024, 256 * 1024, 1000, 42), "deterministic");
        let distinct: std::collections::BTreeSet<_> = offs.iter().collect();
        assert!(distinct.len() > 30, "spread over the file");
        assert!(random_offsets(100, 4096, 10, 1).is_empty());

        let mut b = AlignedBuf::new(8192);
        assert_eq!(b.slice(4096).as_ptr() as usize % DIO_ALIGN, 0);
    }

    #[test]
    fn bench_reads_a_file_and_write_test_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("m.gguf");
        let data: Vec<u8> = (0..(12 * 1024 * 1024u32)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let cancel = AtomicBool::new(false);
        let limits = BenchLimits {
            seq_max_time: Duration::from_secs(2),
            rand_max_time: Duration::from_millis(200),
            small_max_time: Duration::from_millis(100),
            ..Default::default()
        };
        let r = bench_read_file(&p, "m.gguf", limits, &cancel, &|_, _, _| {}).unwrap();
        assert!(r.seq_read_mbps > 0.0);
        assert!(r.rand_read_mbps > 0.0);
        assert!(r.rand_4k_iops > 0.0);
        assert!(r.bytes_read >= 12 * 1024 * 1024 - SEQ_BLOCK as u64);
        assert_eq!(r.file, "m.gguf");

        let small = tmp.path().join("small.gguf");
        std::fs::write(&small, b"tiny").unwrap();
        assert!(bench_read_file(&small, "s", limits, &cancel, &|_, _, _| {}).is_err());

        let w = bench_write(tmp.path(), 8 * 1024 * 1024, &cancel).unwrap();
        assert!(w > 0.0);
        let (w2, r2) = bench_write_and_read(tmp.path(), 8 * 1024 * 1024, limits, &cancel, &|_, _, _| {}).unwrap();
        assert!(w2 > 0.0 && r2.seq_read_mbps > 0.0);
        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".mn-bench-"))
            .collect();
        assert!(leftovers.is_empty(), "write test temp file must be deleted");

        cancel.store(true, Ordering::SeqCst);
        assert!(bench_read_file(&p, "m", limits, &cancel, &|_, _, _| {}).is_err());
        assert!(bench_write(tmp.path(), 1024, &cancel).is_err());
        assert!(std::fs::read_dir(tmp.path()).unwrap().count() == 2);
    }
}
