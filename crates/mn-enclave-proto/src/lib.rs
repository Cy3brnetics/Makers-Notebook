//! Frames between the host app and the key daemon in the micro VM.
//!
//! A frame is `u32 length (LE) | 32-byte HMAC-SHA256 | JSON`. The guest
//! greets with `Hello`; the host's first frame, `Bind`, carries a fresh
//! random session key and is the only unauthenticated frame the guest
//! accepts, once per boot. Every later frame in either direction is MACed
//! with that key and carries a sequence number that must increase by one,
//! so frames can't be forged, replayed or reordered by anything else that
//! reaches the socket.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const VERSION: u32 = 1;
/// Largest frame accepted (a chunk is at most 256 KiB; base64 adds a third).
pub const MAX_FRAME: usize = 1 << 20;

pub mod b64 {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(v))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Aead {
    #[serde(rename = "chacha20poly1305")]
    ChaCha20Poly1305,
    #[serde(rename = "aes256gcm")]
    Aes256Gcm,
}

/// Host → guest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Bind {
        #[serde(with = "b64")]
        session: Vec<u8>,
    },
    /// Generate a master key inside the VM; reply with it wrapped by the passphrase.
    Create { aead: Aead, passphrase: String, kdf_kib: u32, kdf_t: u32 },
    /// Unwrap a master key; it stays in the VM.
    Unlock {
        #[serde(with = "b64")]
        wrapped: Vec<u8>,
        passphrase: String,
    },
    Lock,
    Seal {
        #[serde(with = "b64")]
        aad: Vec<u8>,
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    Open {
        #[serde(with = "b64")]
        aad: Vec<u8>,
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    ChunkId {
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    Status,
    Shutdown,
}

/// Guest → host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Reply {
    Hello { version: u32 },
    Ok,
    Wrapped {
        #[serde(with = "b64")]
        wrapped: Vec<u8>,
    },
    Data {
        #[serde(with = "b64")]
        data: Vec<u8>,
    },
    Status { unlocked: bool, requests: u64, uptime_ms: u64 },
    Error { message: String },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub seq: u64,
    #[serde(flatten)]
    pub body: T,
}

fn mac(key: &[u8], json: &[u8]) -> [u8; 32] {
    let mut m = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(json);
    m.finalize().into_bytes().into()
}

/// Write one frame. `key` is `None` only for `Hello` and `Bind`.
pub fn write_frame<W: Write, T: Serialize>(w: &mut W, key: Option<&[u8]>, seq: u64, body: &T) -> io::Result<()> {
    let json = serde_json::to_vec(&Envelope { seq, body }).map_err(io::Error::other)?;
    let tag = key.map(|k| mac(k, &json)).unwrap_or([0u8; 32]);
    let len = (32 + json.len()) as u32;
    let mut buf = Vec::with_capacity(4 + len as usize);
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&tag);
    buf.extend_from_slice(&json);
    w.write_all(&buf)?;
    w.flush()
}

/// Read one frame and check its MAC (when `key` is set) and sequence number.
pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(r: &mut R, key: Option<&[u8]>, want_seq: u64) -> io::Result<T> {
    let mut lb = [0u8; 4];
    r.read_exact(&mut lb)?;
    let len = u32::from_le_bytes(lb) as usize;
    if !(32..=MAX_FRAME).contains(&len) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame length"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    let (tag, json) = buf.split_at(32);
    if let Some(k) = key {
        // Constant-time comparison.
        let want = mac(k, json);
        if want.iter().zip(tag).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "frame authentication failed"));
        }
    }
    let env: Envelope<T> = serde_json::from_slice(json).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if env.seq != want_seq {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("frame out of sequence ({} != {want_seq})", env.seq)));
    }
    Ok(env.body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper() {
        let key = [9u8; 32];
        let mut buf = Vec::new();
        write_frame(&mut buf, Some(&key), 5, &Request::Seal { aad: b"a".to_vec(), data: b"hello".to_vec() }).unwrap();
        let r: Request = read_frame(&mut &buf[..], Some(&key), 5).unwrap();
        assert!(matches!(r, Request::Seal { ref data, .. } if data == b"hello"));
        assert!(read_frame::<_, Request>(&mut &buf[..], Some(&key), 6).is_err(), "replay/out of order");
        assert!(read_frame::<_, Request>(&mut &buf[..], Some(&[1u8; 32]), 5).is_err(), "wrong key");
        let mut bad = buf.clone();
        let n = bad.len();
        bad[n - 3] ^= 1;
        assert!(read_frame::<_, Request>(&mut &bad[..], Some(&key), 5).is_err(), "tampered");
    }
}
