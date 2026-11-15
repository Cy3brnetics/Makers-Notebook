//! Asynchronous vault mirroring (§3.4.6.4): copy the vault file to a second
//! drive by comparing 1 MiB blocks and rewriting only those that changed.
//! The mirror is updated in a temporary copy that replaces the old mirror in
//! one rename, so a failure part-way leaves the previous mirror intact.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const BLOCK: usize = 1 << 20;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct MirrorReport {
    pub blocks: u64,
    pub changed: u64,
    pub bytes_written: u64,
    pub total_bytes: u64,
}

fn read_block(f: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let r = f.read(&mut buf[n..])?;
        if r == 0 {
            break;
        }
        n += r;
    }
    Ok(n)
}

/// Bring `dest` up to date with `src`. `progress(done, total)` in bytes.
pub fn mirror(src: &Path, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> std::io::Result<MirrorReport> {
    let total = fs::metadata(src)?.len();
    let tmp = dest.with_extension("mn-mirror-tmp");
    let _ = fs::remove_file(&tmp);
    if dest.exists() {
        // Start from the old mirror (reflinked or copied by the OS), then patch.
        fs::copy(dest, &tmp)?;
    }
    let mut s = File::open(src)?;
    let mut t = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&tmp)?;
    let mut rep = MirrorReport { total_bytes: total, ..Default::default() };
    let (mut a, mut b) = (vec![0u8; BLOCK], vec![0u8; BLOCK]);
    let mut off = 0u64;
    loop {
        let n = read_block(&mut s, &mut a)?;
        if n == 0 {
            break;
        }
        t.seek(SeekFrom::Start(off))?;
        let m = read_block(&mut t, &mut b[..n])?;
        rep.blocks += 1;
        if m != n || a[..n] != b[..n] {
            t.seek(SeekFrom::Start(off))?;
            t.write_all(&a[..n])?;
            rep.changed += 1;
            rep.bytes_written += n as u64;
        }
        off += n as u64;
        progress(off, total);
    }
    t.set_len(total)?;
    t.sync_all()?;
    drop(t);
    fs::rename(&tmp, dest)?;
    Ok(rep)
}
