//! Key daemon for the micro VM (`mn-enclave`). Runs as `/init`: mounts
//! devtmpfs and sysfs, finds the virtio-serial port named `mn.key`, and
//! serves key operations to the host over it. The master key exists only in
//! this VM's memory; locking, a protocol violation or the host closing the
//! port wipes it and powers the VM off.
//!
//! Crypto matches `mn-projvault`'s passphrase mode: a random 32-byte master
//! key wrapped with Argon2id → AEAD, HKDF-SHA256 subkeys for sealing and for
//! keyed BLAKE3 chunk IDs.

use aes_gcm::Aes256Gcm;
use chacha20poly1305::aead::{Aead as _, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use mn_enclave_proto::{read_frame, write_frame, Aead, Reply, Request, VERSION};
use rand::RngCore;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::time::Instant;
use zeroize::Zeroizing;

const WRAP_AAD: &[u8] = b"mn-projvault master key v1";

struct Keys {
    aead: Aead,
    enc: Zeroizing<[u8; 32]>,
    id: Zeroizing<[u8; 32]>,
}

fn hkdf(master: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(None, master).expand(info, out.as_mut()).expect("hkdf");
    out
}

fn seal(kind: Aead, key: &[u8; 32], aad: &[u8], pt: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let p = Payload { msg: pt, aad };
    let ct = match kind {
        Aead::ChaCha20Poly1305 => ChaCha20Poly1305::new(key.into()).encrypt((&nonce).into(), p),
        Aead::Aes256Gcm => Aes256Gcm::new(key.into()).encrypt((&nonce).into(), p),
    }
    .expect("aead");
    [nonce.to_vec(), ct].concat()
}

fn open(kind: Aead, key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() < 28 {
        return Err("sealed record too short".into());
    }
    let (n, ct) = sealed.split_at(12);
    let p = Payload { msg: ct, aad };
    match kind {
        Aead::ChaCha20Poly1305 => ChaCha20Poly1305::new(key.into()).decrypt(n.into(), p),
        Aead::Aes256Gcm => Aes256Gcm::new(key.into()).decrypt(n.into(), p),
    }
    .map_err(|_| "authentication failed (wrong key or damaged data)".to_string())
}

fn kek(passphrase: &str, salt: &[u8], m: u32, t: u32) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = argon2::Params::new(m, t, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new([0u8; 32]);
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).hash_password_into(passphrase.as_bytes(), salt, out.as_mut()).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Wrapped blob: aead(1) | m(4) | t(4) | salt(16) | sealed master.
fn wrap(kind: Aead, master: &[u8; 32], passphrase: &str, m: u32, t: u32) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    let k = kek(passphrase, &salt, m, t)?;
    let mut out = vec![kind as u8];
    out.extend_from_slice(&m.to_le_bytes());
    out.extend_from_slice(&t.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&seal(kind, &k, WRAP_AAD, master));
    Ok(out)
}

fn unwrap(blob: &[u8], passphrase: &str) -> Result<Keys, String> {
    if blob.len() < 25 + 28 {
        return Err("wrapped key too short".into());
    }
    let kind = match blob[0] {
        0 => Aead::ChaCha20Poly1305,
        1 => Aead::Aes256Gcm,
        _ => return Err("unknown cipher".into()),
    };
    let m = u32::from_le_bytes(blob[1..5].try_into().unwrap());
    let t = u32::from_le_bytes(blob[5..9].try_into().unwrap());
    if !(8..=1 << 22).contains(&m) || !(1..=64).contains(&t) {
        return Err("key derivation parameters out of range".into());
    }
    let k = kek(passphrase, &blob[9..25], m, t)?;
    let master = Zeroizing::new(open(kind, &k, WRAP_AAD, &blob[25..]).map_err(|_| "wrong passphrase".to_string())?);
    Ok(Keys { aead: kind, enc: hkdf(&master, b"mn-projvault enc v1"), id: hkdf(&master, b"mn-projvault chunk-id v1") })
}

fn handle(req: Request, keys: &mut Option<Keys>, served: u64, start: Instant) -> (Reply, bool) {
    let need = |k: &Option<Keys>| k.is_none().then(|| Reply::Error { message: "locked".into() });
    match req {
        Request::Bind { .. } => (Reply::Error { message: "already bound".into() }, true),
        Request::Create { aead, passphrase, kdf_kib, kdf_t } => {
            let passphrase = Zeroizing::new(passphrase);
            let mut master = Zeroizing::new([0u8; 32]);
            rand::rngs::OsRng.fill_bytes(master.as_mut());
            match wrap(aead, &master, &passphrase, kdf_kib, kdf_t) {
                Ok(w) => {
                    *keys = Some(Keys { aead, enc: hkdf(master.as_ref(), b"mn-projvault enc v1"), id: hkdf(master.as_ref(), b"mn-projvault chunk-id v1") });
                    (Reply::Wrapped { wrapped: w }, false)
                }
                Err(e) => (Reply::Error { message: e }, false),
            }
        }
        Request::Unlock { wrapped, passphrase } => {
            let passphrase = Zeroizing::new(passphrase);
            match unwrap(&wrapped, &passphrase) {
                Ok(k) => {
                    *keys = Some(k);
                    (Reply::Ok, false)
                }
                Err(e) => (Reply::Error { message: e }, false),
            }
        }
        Request::Lock => {
            *keys = None;
            (Reply::Ok, false)
        }
        Request::Seal { aad, data } => match need(keys) {
            Some(e) => (e, false),
            None => {
                let k = keys.as_ref().unwrap();
                (Reply::Data { data: seal(k.aead, &k.enc, &aad, &data) }, false)
            }
        },
        Request::Open { aad, data } => match need(keys) {
            Some(e) => (e, false),
            None => {
                let k = keys.as_ref().unwrap();
                match open(k.aead, &k.enc, &aad, &data) {
                    Ok(d) => (Reply::Data { data: d }, false),
                    Err(e) => (Reply::Error { message: e }, false),
                }
            }
        },
        Request::ChunkId { data } => match need(keys) {
            Some(e) => (e, false),
            None => (Reply::Data { data: blake3::keyed_hash(&keys.as_ref().unwrap().id, &data).as_bytes().to_vec() }, false),
        },
        Request::Status => (Reply::Status { unlocked: keys.is_some(), requests: served, uptime_ms: start.elapsed().as_millis() as u64 }, false),
        Request::Shutdown => {
            *keys = None;
            (Reply::Ok, true)
        }
    }
}

fn log(msg: &str) {
    if let Ok(mut c) = OpenOptions::new().write(true).open("/dev/console") {
        let _ = writeln!(c, "mn-enclaved: {msg}");
    }
}

fn poweroff() -> ! {
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_POWER_OFF);
    }
    std::process::exit(0)
}

fn mount(src: &str, dst: &str, fstype: &str) {
    let c = |s: &str| std::ffi::CString::new(s).unwrap();
    let _ = std::fs::create_dir_all(dst);
    unsafe {
        libc::mount(c(src).as_ptr(), c(dst).as_ptr(), c(fstype).as_ptr(), 0, std::ptr::null());
    }
}

/// The `/dev/vportNpM` whose sysfs name is `mn.key`.
fn find_port() -> Option<String> {
    for _ in 0..200 {
        if let Ok(rd) = std::fs::read_dir("/sys/class/virtio-ports") {
            for e in rd.flatten() {
                if std::fs::read_to_string(e.path().join("name")).map(|n| n.trim() == "mn.key").unwrap_or(false) {
                    return Some(format!("/dev/{}", e.file_name().to_string_lossy()));
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}

fn main() {
    let start = Instant::now();
    if std::process::id() == 1 {
        mount("devtmpfs", "/dev", "devtmpfs");
        mount("sysfs", "/sys", "sysfs");
        mount("proc", "/proc", "proc");
    }
    let path = std::env::args().nth(1).or_else(find_port);
    let Some(path) = path else {
        log("no virtio port named mn.key");
        poweroff();
    };
    let port = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(f) => f,
        Err(e) => {
            log(&format!("{path}: {e}"));
            poweroff();
        }
    };
    serve(port, start);
    poweroff();
}

fn serve(port: File, start: Instant) {
    let mut rd = port.try_clone().expect("clone port");
    let mut wr = port;
    // The host may connect after the guest is up: Hello is resent until Bind arrives.
    if write_frame(&mut wr, None, 0, &Reply::Hello { version: VERSION }).is_err() {
        return;
    }
    let session = match read_frame::<_, Request>(&mut rd, None, 0) {
        Ok(Request::Bind { session }) if session.len() == 32 => Zeroizing::new(session),
        _ => {
            log("first frame was not a valid bind");
            return;
        }
    };
    let _ = write_frame(&mut wr, Some(&session), 0, &Reply::Ok);
    let mut keys: Option<Keys> = None;
    let mut seq = 1u64;
    let mut served = 0u64;
    loop {
        let req = match read_frame::<_, Request>(&mut rd, Some(&session), seq) {
            Ok(r) => r,
            Err(e) => {
                log(&format!("closing: {e}"));
                return;
            }
        };
        served += 1;
        let (reply, stop) = handle(req, &mut keys, served, start);
        if write_frame(&mut wr, Some(&session), seq, &reply).is_err() || stop {
            return;
        }
        seq += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_unlock_seal_open() {
        let mut k = None;
        let s = Instant::now();
        let (r, _) = handle(Request::Create { aead: Aead::ChaCha20Poly1305, passphrase: "pass phrase".into(), kdf_kib: 1024, kdf_t: 1 }, &mut k, 1, s);
        let Reply::Wrapped { wrapped } = r else { panic!("{r:?}") };
        let (r, _) = handle(Request::Seal { aad: b"a".to_vec(), data: b"secret".to_vec() }, &mut k, 2, s);
        let Reply::Data { data: sealed } = r else { panic!() };
        handle(Request::Lock, &mut k, 3, s);
        assert!(matches!(handle(Request::Open { aad: b"a".to_vec(), data: sealed.clone() }, &mut k, 4, s).0, Reply::Error { .. }));
        assert!(matches!(handle(Request::Unlock { wrapped: wrapped.clone(), passphrase: "nope".into() }, &mut k, 5, s).0, Reply::Error { ref message } if message == "wrong passphrase"));
        assert!(matches!(handle(Request::Unlock { wrapped, passphrase: "pass phrase".into() }, &mut k, 6, s).0, Reply::Ok));
        let (r, _) = handle(Request::Open { aad: b"a".to_vec(), data: sealed }, &mut k, 7, s);
        assert!(matches!(r, Reply::Data { ref data } if data == b"secret"));
    }
}
