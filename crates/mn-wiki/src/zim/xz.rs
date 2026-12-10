//! A minimal XZ container reader (stream header, blocks with a single
//! LZMA2 filter, block padding and checks) on top of `lzma-rust`'s LZMA2
//! decoder. This is what ZIM writers produce for xz clusters.

use std::io::{Cursor, Read};

use super::{corrupt, Result, ZimError};
use crate::util::crc32;

const MAGIC: [u8; 6] = [0xFD, b'7', b'z', b'X', b'Z', 0x00];

fn varint(b: &[u8], pos: &mut usize) -> Result<u64> {
    let mut v = 0u64;
    for i in 0..9 {
        let x = *b.get(*pos).ok_or_else(|| ZimError::Corrupt("xz: truncated number".into()))?;
        *pos += 1;
        v |= ((x & 0x7F) as u64) << (7 * i);
        if x & 0x80 == 0 {
            return Ok(v);
        }
    }
    corrupt("xz: number too long")
}

fn check_size(check: u8) -> usize {
    match check {
        0 => 0,
        1..=3 => 4,
        4..=6 => 8,
        7..=9 => 16,
        10..=12 => 32,
        _ => 64,
    }
}

/// Decode an XZ stream, producing at most `cap` bytes.
pub fn decode(data: &[u8], cap: usize) -> Result<Vec<u8>> {
    if data.len() < 12 || data[..6] != MAGIC {
        return corrupt("xz: bad stream header");
    }
    if crc32(&data[6..8]) != u32::from_le_bytes([data[8], data[9], data[10], data[11]]) {
        return corrupt("xz: stream header checksum");
    }
    let check = data[7] & 0x0F;
    let mut pos = 12usize;
    let mut out = Vec::new();
    loop {
        let size_byte = *data.get(pos).ok_or_else(|| ZimError::Corrupt("xz: truncated".into()))?;
        if size_byte == 0 {
            break; // index: no more blocks
        }
        let hlen = (size_byte as usize + 1) * 4;
        let header = data.get(pos..pos + hlen).ok_or_else(|| ZimError::Corrupt("xz: truncated block header".into()))?;
        if crc32(&header[..hlen - 4]) != u32::from_le_bytes(header[hlen - 4..].try_into().unwrap_or([0; 4])) {
            return corrupt("xz: block header checksum");
        }
        let flags = header[1];
        let filters = (flags & 0x03) as usize + 1;
        let mut hp = 2usize;
        if flags & 0x40 != 0 {
            varint(header, &mut hp)?;
        }
        if flags & 0x80 != 0 {
            varint(header, &mut hp)?;
        }
        if filters != 1 {
            return Err(ZimError::Unsupported("xz: filter chains other than plain LZMA2".into()));
        }
        let id = varint(header, &mut hp)?;
        let psize = varint(header, &mut hp)?;
        if id != 0x21 || psize != 1 {
            return Err(ZimError::Unsupported(format!("xz: filter {id:#x}")));
        }
        let props = *header.get(hp).ok_or_else(|| ZimError::Corrupt("xz: truncated filter".into()))?;
        if props > 40 {
            return corrupt("xz: bad dictionary size");
        }
        let dict = if props == 40 { u32::MAX } else { (2 | (props as u32 & 1)) << (props / 2 + 11) };
        // The dictionary never needs to exceed what we are willing to output.
        let dict = dict.min(cap.max(4096) as u32);
        let body_start = pos + hlen;
        let body = data.get(body_start..).ok_or_else(|| ZimError::Corrupt("xz: truncated".into()))?;
        let mut cur = Cursor::new(body);
        {
            let mut r = lzma_rust::LZMA2Reader::new(&mut cur, dict, None);
            let room = (cap - out.len()) as u64 + 1;
            (&mut r).take(room).read_to_end(&mut out).map_err(|e| ZimError::Corrupt(format!("xz: {e}")))?;
        }
        if out.len() > cap {
            return Err(ZimError::Unsupported(format!("cluster larger than {} MB", cap >> 20)));
        }
        let mut end = body_start + cur.position() as usize;
        // Block padding to a multiple of four, then the check.
        while !(end - pos).is_multiple_of(4) {
            end += 1;
        }
        pos = end + check_size(check);
        if pos > data.len() {
            return corrupt("xz: truncated block");
        }
    }
    Ok(out)
}

/// Encode `data` as a single-block XZ stream (CRC32 check). Used by the test
/// ZIM writer; real archives come from libzim.
pub fn encode(data: &[u8]) -> Vec<u8> {
    use lzma_rust::{CountingWriter, LZMA2Options, LZMA2Writer};
    use std::io::Write;
    let opts = LZMA2Options::with_preset(1);
    let mut body = Vec::new();
    {
        let mut w = LZMA2Writer::new(CountingWriter::new(&mut body), &opts);
        let _ = w.write_all(data);
        let _ = w.finish();
    }
    let mut out = MAGIC.to_vec();
    let sflags = [0u8, 1u8];
    out.extend_from_slice(&sflags);
    out.extend_from_slice(&crc32(&sflags).to_le_bytes());
    // Block header: size byte, flags (1 filter), LZMA2 id, props size, props, padding, CRC.
    let dict_props = {
        let d = opts.dict_size;
        (0u8..40).find(|&p| ((2 | (p as u32 & 1)) << (p / 2 + 11)) >= d).unwrap_or(40)
    };
    let mut h = vec![0u8, 0x00, 0x21, 0x01, dict_props];
    while (h.len() + 4) % 4 != 0 {
        h.push(0);
    }
    h[0] = ((h.len() + 4) / 4 - 1) as u8;
    let crc = crc32(&h);
    h.extend_from_slice(&crc.to_le_bytes());
    let block_start = out.len();
    out.extend_from_slice(&h);
    out.extend_from_slice(&body);
    while !(out.len() - block_start).is_multiple_of(4) {
        out.push(0);
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    let unpadded = (h.len() + body.len() + 4) as u64;
    // Index: indicator, record count, (unpadded size, uncompressed size), padding, CRC.
    let mut idx = vec![0u8];
    let push_var = |v: &mut Vec<u8>, mut n: u64| loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            v.push(b);
            break;
        }
        v.push(b | 0x80);
    };
    push_var(&mut idx, 1);
    push_var(&mut idx, unpadded);
    push_var(&mut idx, data.len() as u64);
    while idx.len() % 4 != 0 {
        idx.push(0);
    }
    let icrc = crc32(&idx);
    idx.extend_from_slice(&icrc.to_le_bytes());
    let backward = (idx.len() / 4 - 1) as u32;
    out.extend_from_slice(&idx);
    // Footer: CRC32(backward size + flags), backward size, flags, "YZ".
    let mut f = backward.to_le_bytes().to_vec();
    f.extend_from_slice(&sflags);
    let fcrc = crc32(&f);
    out.extend_from_slice(&fcrc.to_le_bytes());
    out.extend_from_slice(&f);
    out.extend_from_slice(b"YZ");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_caps() {
        let data: Vec<u8> = (0..200_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect();
        let enc = encode(&data);
        assert_eq!(decode(&enc, 10 << 20).unwrap(), data);
        assert!(decode(&enc, 1000).is_err(), "output cap");
        assert!(decode(&enc[..enc.len() / 2], 10 << 20).is_err());
        let mut bad = enc.clone();
        bad[8] ^= 1;
        assert!(decode(&bad, 10 << 20).is_err(), "header crc");
        assert_eq!(decode(&encode(b""), 1024).unwrap(), b"");
    }
}
