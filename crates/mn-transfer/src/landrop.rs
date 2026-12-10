//! Lan-Drop (§3.8.7): send files to another Maker's Notebook on the same
//! network, end-to-end encrypted, with no server or account.
//!
//! - **Discovery:** mDNS/DNS-SD `_makers-notebook._tcp`, advertised only
//!   while receiving is switched on.
//! - **Identity:** an Ed25519 key per user, created on first use. Its
//!   fingerprint is shown to both sides.
//! - **Handshake:** each side sends a fresh X25519 key signed by its
//!   identity. Both derive two ChaCha20-Poly1305 keys (one per direction)
//!   and a 6-digit code with HKDF-SHA256 over the shared secret and the
//!   transcript of both hellos.
//! - **Consent:** the receiver sees the sender's name, fingerprint, the code
//!   and the file list, and must accept. Files land in a chosen folder,
//!   never overwrite, and are kept only when their SHA-256 matches the offer.
//!
//! Scope: this protects against eavesdroppers. It stops an active attacker
//! on the network only if the two people compare the 6-digit code (or the
//! fingerprints) and they match. There is no PKI and no peer pinning.

use crate::{hex, Progress, Result, TransferError};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

pub const SERVICE: &str = "_makers-notebook._tcp.local.";
const MAGIC: &[u8; 5] = b"MNLD1";
const MAX_FRAME: usize = 1 << 20;
const CHUNK: usize = 64 * 1024;
const MAX_NAME: usize = 64;

pub struct Identity {
    key: SigningKey,
}

impl Identity {
    /// Load the identity seed from `path`, creating it (mode 0600) if missing.
    pub fn load_or_create(path: &Path) -> Result<Identity> {
        if let Ok(b) = std::fs::read(path) {
            if let Ok(seed) = <[u8; 32]>::try_from(b.as_slice()) {
                return Ok(Identity { key: SigningKey::from_bytes(&seed) });
            }
        }
        let key = SigningKey::generate(&mut rand::rngs::OsRng);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, key.to_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Identity { key })
    }

    pub fn generate() -> Identity {
        Identity { key: SigningKey::generate(&mut rand::rngs::OsRng) }
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.key.verifying_key())
    }
}

/// First 8 bytes of SHA-256 of the public key, in groups: `ab12 cd34 ef56 7890`.
pub fn fingerprint(pk: &VerifyingKey) -> String {
    let h = hex(&Sha256::digest(pk.as_bytes())[..8]);
    h.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OfferFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Peer {
    pub name: String,
    pub fingerprint: String,
}

/// What the receiver is asked to accept.
#[derive(Debug, Clone, Serialize)]
pub struct IncomingOffer {
    pub from: Peer,
    pub address: String,
    /// 6-digit code; the sender sees the same one.
    pub code: String,
    pub files: Vec<OfferFile>,
    pub total: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Ctl {
    Offer { files: Vec<OfferFile> },
    Answer { accept: bool },
    Done { saved: Vec<String> },
    Failed { error: String },
}

struct Channel {
    stream: TcpStream,
    send: ChaCha20Poly1305,
    recv: ChaCha20Poly1305,
    send_n: u64,
    recv_n: u64,
}

fn nonce(n: u64) -> Nonce {
    let mut b = [0u8; 12];
    b[4..].copy_from_slice(&n.to_be_bytes());
    Nonce::from(b)
}

fn proto(m: &str) -> TransferError {
    TransferError::Protocol(format!("Lan-Drop: {m}"))
}

impl Channel {
    async fn write(&mut self, kind: u8, payload: &[u8]) -> Result<()> {
        let mut plain = Vec::with_capacity(payload.len() + 1);
        plain.push(kind);
        plain.extend_from_slice(payload);
        let ct = self.send.encrypt(&nonce(self.send_n), plain.as_slice()).map_err(|_| proto("encryption failed"))?;
        self.send_n += 1;
        self.stream.write_all(&(ct.len() as u32).to_be_bytes()).await?;
        self.stream.write_all(&ct).await?;
        Ok(())
    }

    async fn read(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len).await?;
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_FRAME + 64 {
            return Err(proto("frame too large"));
        }
        let mut ct = vec![0u8; len];
        self.stream.read_exact(&mut ct).await?;
        let plain = self.recv.decrypt(&nonce(self.recv_n), ct.as_slice()).map_err(|_| proto("a message failed authentication (tampered or wrong key)"))?;
        self.recv_n += 1;
        let (k, rest) = plain.split_first().ok_or_else(|| proto("empty frame"))?;
        Ok((*k, rest.to_vec()))
    }

    async fn ctl(&mut self, c: &Ctl) -> Result<()> {
        self.write(1, &serde_json::to_vec(c).unwrap()).await
    }

    async fn read_ctl(&mut self) -> Result<Ctl> {
        match self.read().await? {
            (1, b) => serde_json::from_slice(&b).map_err(|e| proto(&format!("bad message: {e}"))),
            _ => Err(proto("unexpected data")),
        }
    }
}

fn hello(id: &Identity, role: u8, eph: &x25519_dalek::PublicKey, name: &str) -> Vec<u8> {
    let name: String = name.chars().take(MAX_NAME).collect();
    let pk = id.key.verifying_key();
    let mut signed = MAGIC.to_vec();
    signed.push(role);
    signed.extend(eph.as_bytes());
    signed.extend(pk.as_bytes());
    let sig = id.key.sign(&signed);
    let mut m = signed;
    m.extend(sig.to_bytes());
    m.extend((name.len() as u16).to_be_bytes());
    m.extend(name.as_bytes());
    m
}

async fn read_hello(s: &mut TcpStream, role: u8) -> Result<(Vec<u8>, VerifyingKey, x25519_dalek::PublicKey, String)> {
    let mut head = vec![0u8; 5 + 1 + 32 + 32 + 64 + 2];
    tokio::time::timeout(Duration::from_secs(15), s.read_exact(&mut head)).await.map_err(|_| proto("no hello from the peer"))??;
    if &head[..5] != MAGIC || head[5] != role {
        return Err(proto("not a Maker's Notebook peer (or an incompatible version)"));
    }
    let eph = x25519_dalek::PublicKey::from(<[u8; 32]>::try_from(&head[6..38]).unwrap());
    let pk = VerifyingKey::from_bytes(&<[u8; 32]>::try_from(&head[38..70]).unwrap()).map_err(|_| proto("bad identity key"))?;
    let sig = Signature::from_bytes(&<[u8; 64]>::try_from(&head[70..134]).unwrap());
    pk.verify(&head[..70], &sig).map_err(|_| proto("the peer's hello signature is invalid"))?;
    let n = u16::from_be_bytes([head[134], head[135]]) as usize;
    if n > MAX_NAME * 4 {
        return Err(proto("name too long"));
    }
    let mut name = vec![0u8; n];
    s.read_exact(&mut name).await?;
    let mut raw = head;
    raw.extend(&name);
    Ok((raw, pk, eph, String::from_utf8_lossy(&name).into_owned()))
}

/// Derive (initiator→responder key, responder→initiator key, 6-digit code).
fn derive(shared: &[u8; 32], hello_i: &[u8], hello_r: &[u8]) -> ([u8; 32], [u8; 32], String) {
    let mut t = Sha256::new();
    t.update(hello_i);
    t.update(hello_r);
    let transcript = t.finalize();
    let hk = hkdf::Hkdf::<Sha256>::new(Some(&transcript), shared);
    let (mut a, mut b, mut c) = ([0u8; 32], [0u8; 32], [0u8; 4]);
    hk.expand(b"mn-landrop i2r", &mut a).unwrap();
    hk.expand(b"mn-landrop r2i", &mut b).unwrap();
    hk.expand(b"mn-landrop code", &mut c).unwrap();
    let n = u32::from_be_bytes(c) % 1_000_000;
    (a, b, format!("{:03} {:03}", n / 1000, n % 1000))
}

async fn handshake(mut stream: TcpStream, id: &Identity, name: &str, initiator: bool) -> Result<(Channel, Peer, String)> {
    let secret = x25519_dalek::EphemeralSecret::random_from_rng(rand::rngs::OsRng);
    let eph = x25519_dalek::PublicKey::from(&secret);
    let (mine_role, their_role) = if initiator { (b'I', b'R') } else { (b'R', b'I') };
    let mine = hello(id, mine_role, &eph, name);
    stream.write_all(&mine).await?;
    let (theirs, pk, their_eph, their_name) = read_hello(&mut stream, their_role).await?;
    if pk == id.key.verifying_key() {
        return Err(proto("refusing to talk to ourselves"));
    }
    let shared = secret.diffie_hellman(&their_eph);
    if !shared.was_contributory() {
        return Err(proto("weak key from the peer"));
    }
    let (hi, hr) = if initiator { (&mine, &theirs) } else { (&theirs, &mine) };
    let (i2r, r2i, code) = derive(shared.as_bytes(), hi, hr);
    let (send, recv) = if initiator { (i2r, r2i) } else { (r2i, i2r) };
    let ch = Channel { stream, send: ChaCha20Poly1305::new(Key::from_slice(&send)), recv: ChaCha20Poly1305::new(Key::from_slice(&recv)), send_n: 0, recv_n: 0 };
    Ok((ch, Peer { name: their_name, fingerprint: fingerprint(&pk) }, code))
}

pub(crate) async fn sha256_of(p: &Path) -> Result<(u64, String)> {
    let mut f = tokio::fs::File::open(p).await?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf).await?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((n, hex(&h.finalize())))
}

/// A file name safe to create in the inbox: base name only, no control characters.
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let c: String = base.chars().filter(|c| !c.is_control()).collect();
    let c = c.trim().trim_start_matches('.').to_string();
    if c.is_empty() {
        "file".into()
    } else {
        c.chars().take(200).collect()
    }
}

/// `dir/name`, or `dir/name (2).ext` … when that exists.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

#[derive(Debug, Clone, Serialize)]
pub struct SendResult {
    pub peer: Peer,
    pub code: String,
    pub accepted: bool,
    pub saved: Vec<String>,
}

/// Send `files` to the receiver at `addr`. `on_code` is called with the peer
/// and the 6-digit code as soon as the handshake completes (show it).
pub async fn send(id: &Identity, my_name: &str, addr: std::net::SocketAddr, files: &[PathBuf], on_code: impl FnOnce(&Peer, &str), cancel: &CancellationToken, progress: Progress<'_>) -> Result<SendResult> {
    let mut offer = Vec::new();
    for f in files {
        let (size, sha256) = sha256_of(f).await?;
        offer.push(OfferFile { name: clean_name(&f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), size, sha256 });
    }
    let total: u64 = offer.iter().map(|o| o.size).sum();
    let stream = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr)).await.map_err(|_| proto("could not reach the receiver"))??;
    let (mut ch, peer, code) = handshake(stream, id, my_name, true).await?;
    on_code(&peer, &code);
    ch.ctl(&Ctl::Offer { files: offer.clone() }).await?;
    let answer = tokio::select! {
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        a = tokio::time::timeout(Duration::from_secs(180), ch.read_ctl()) => a.map_err(|_| proto("the receiver did not answer"))??,
    };
    match answer {
        Ctl::Answer { accept: true } => {}
        Ctl::Answer { accept: false } => return Ok(SendResult { peer, code, accepted: false, saved: vec![] }),
        _ => return Err(proto("unexpected answer")),
    }
    let mut done = 0u64;
    let mut buf = vec![0u8; CHUNK];
    progress(0, Some(total));
    for f in files {
        let mut file = tokio::fs::File::open(f).await?;
        loop {
            if cancel.is_cancelled() {
                let _ = ch.ctl(&Ctl::Failed { error: "the sender cancelled".into() }).await;
                return Err(TransferError::Cancelled);
            }
            let k = file.read(&mut buf).await?;
            if k == 0 {
                break;
            }
            ch.write(2, &buf[..k]).await?;
            done += k as u64;
            progress(done, Some(total));
        }
    }
    match tokio::time::timeout(Duration::from_secs(60), ch.read_ctl()).await.map_err(|_| proto("no confirmation from the receiver"))?? {
        Ctl::Done { saved } => Ok(SendResult { peer, code, accepted: true, saved }),
        Ctl::Failed { error } => Err(proto(&format!("the receiver reported: {error}"))),
        _ => Err(proto("unexpected reply")),
    }
}

/// Handle one incoming connection: handshake, ask `decide`, receive into `dir`.
/// Returns the saved paths (empty when declined).
pub async fn receive<F, Fut>(id: &Identity, my_name: &str, stream: TcpStream, dir: &Path, decide: F, cancel: &CancellationToken, progress: Progress<'_>) -> Result<Vec<PathBuf>>
where
    F: FnOnce(IncomingOffer) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let address = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let (mut ch, peer, code) = handshake(stream, id, my_name, false).await?;
    let Ctl::Offer { files } = tokio::time::timeout(Duration::from_secs(30), ch.read_ctl()).await.map_err(|_| proto("no offer"))?? else {
        return Err(proto("expected an offer"));
    };
    if files.is_empty() || files.len() > 10_000 || files.iter().any(|f| f.sha256.len() != 64) {
        return Err(proto("malformed offer"));
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    let accept = decide(IncomingOffer { from: peer, address, code, files: files.clone(), total }).await;
    ch.ctl(&Ctl::Answer { accept }).await?;
    if !accept {
        return Ok(vec![]);
    }
    tokio::fs::create_dir_all(dir).await?;
    let mut saved = Vec::new();
    let mut done = 0u64;
    let mut pending: Vec<u8> = Vec::new();
    progress(0, Some(total));
    let result: Result<()> = async {
        for f in &files {
            let target = free_path(dir, &clean_name(&f.name));
            let part = crate::download::part_path(&target);
            let mut out = tokio::fs::File::create(&part).await?;
            let mut h = Sha256::new();
            let mut left = f.size;
            while left > 0 {
                if pending.is_empty() {
                    let (k, data) = tokio::select! {
                        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
                        r = tokio::time::timeout(Duration::from_secs(60), ch.read()) => r.map_err(|_| proto("the sender stalled"))??,
                    };
                    match k {
                        2 => pending = data,
                        1 => return Err(proto("the sender stopped")),
                        _ => return Err(proto("unexpected frame")),
                    }
                }
                let take = (left as usize).min(pending.len());
                out.write_all(&pending[..take]).await?;
                h.update(&pending[..take]);
                pending.drain(..take);
                left -= take as u64;
                done += take as u64;
                progress(done, Some(total));
            }
            out.flush().await?;
            drop(out);
            if hex(&h.finalize()) != f.sha256 {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(proto(&format!("{} did not match its checksum; discarded", f.name)));
            }
            tokio::fs::rename(&part, &target).await?;
            saved.push(target);
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            ch.ctl(&Ctl::Done { saved: saved.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect() }).await?;
            Ok(saved)
        }
        Err(e) => {
            let _ = ch.ctl(&Ctl::Failed { error: e.to_string() }).await;
            Err(e)
        }
    }
}

// ------------------------------------------------------------- discovery

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Found {
    pub name: String,
    pub fingerprint: String,
    pub addresses: Vec<String>,
    pub port: u16,
}

/// Advertise this receiver. Keep the returned daemon alive while receiving; drop or shut it down to stop.
pub fn advertise(name: &str, fingerprint: &str, port: u16) -> std::result::Result<mdns_sd::ServiceDaemon, String> {
    let d = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    let host = format!("mn-{}.local.", fingerprint.replace(' ', ""));
    let instance: String = format!("{name} ({})", &fingerprint[..4]).chars().filter(|c| *c != '.').collect();
    let props = [("v", "1"), ("name", name), ("fp", fingerprint)];
    let info = mdns_sd::ServiceInfo::new(SERVICE, &instance, &host, "", port, &props[..]).map_err(|e| format!("mDNS: {e}"))?.enable_addr_auto();
    d.register(info).map_err(|e| format!("mDNS: {e}"))?;
    Ok(d)
}

/// Browse for receivers for `wait`; leaves out `own_fingerprint`. Blocking.
pub fn browse(wait: Duration, own_fingerprint: &str) -> std::result::Result<Vec<Found>, String> {
    let d = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    let rx = d.browse(SERVICE).map_err(|e| format!("mDNS: {e}"))?;
    let end = std::time::Instant::now() + wait;
    let mut out: Vec<Found> = Vec::new();
    while std::time::Instant::now() < end {
        while let Ok(ev) = rx.try_recv() {
            if let mdns_sd::ServiceEvent::ServiceResolved(s) = ev {
                let fp = s.get_property_val_str("fp").unwrap_or("").to_string();
                if fp.is_empty() || fp == own_fingerprint || out.iter().any(|o| o.fingerprint == fp) {
                    continue;
                }
                let mut addresses: Vec<String> = s.get_addresses_v4().into_iter().map(|a| a.to_string()).collect();
                addresses.sort();
                out.push(Found { name: s.get_property_val_str("name").unwrap_or("?").to_string(), fingerprint: fp, addresses, port: s.get_port() });
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = d.stop_browse(SERVICE);
    let _ = d.shutdown();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    async fn pair(accept: bool, files: Vec<(&str, Vec<u8>)>) -> (Result<SendResult>, Result<Vec<PathBuf>>, Option<IncomingOffer>, String, tempfile::TempDir) {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (Identity::generate(), Identity::generate());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let inbox = d.path().join("inbox");
        let seen = Arc::new(Mutex::new(None));
        let seen2 = seen.clone();
        let inbox2 = inbox.clone();
        let rx = tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            receive(&b, "bench-pc", s, &inbox2, |o| { *seen2.lock().unwrap() = Some(o); async move { accept } }, &CancellationToken::new(), &|_, _| {}).await
        });
        let mut paths = Vec::new();
        for (n, body) in &files {
            let p = d.path().join(n);
            std::fs::write(&p, body).unwrap();
            paths.push(p);
        }
        let code = Arc::new(Mutex::new(String::new()));
        let c2 = code.clone();
        let sent = send(&a, "laptop", addr, &paths, move |_, c| *c2.lock().unwrap() = c.to_string(), &CancellationToken::new(), &|_, _| {}).await;
        let got = rx.await.unwrap();
        let offer = seen.lock().unwrap().clone();
        let code = code.lock().unwrap().clone();
        (sent, got, offer, code, d)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sends_files_encrypted_with_matching_codes() {
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let (sent, got, offer, code, d) = pair(true, vec![("board.kicad_pcb", b"(kicad_pcb)".to_vec()), ("fw.bin", big.clone())]).await;
        let sent = sent.unwrap();
        let got = got.unwrap();
        let offer = offer.unwrap();
        assert!(sent.accepted);
        assert_eq!(code.len(), 7);
        assert_eq!(offer.code, code, "both sides must show the same code");
        assert_eq!(sent.code, code);
        assert_eq!(offer.from.name, "laptop");
        assert_eq!(sent.peer.name, "bench-pc");
        assert_eq!(offer.total, 11 + 300_000);
        assert_eq!(got.len(), 2);
        assert_eq!(std::fs::read(d.path().join("inbox/fw.bin")).unwrap(), big);
        assert_eq!(sent.saved, vec!["board.kicad_pcb".to_string(), "fw.bin".to_string()]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn declined_offers_write_nothing() {
        let (sent, got, _, _, d) = pair(false, vec![("a.txt", b"x".to_vec())]).await;
        assert!(!sent.unwrap().accepted);
        assert!(got.unwrap().is_empty());
        assert!(!d.path().join("inbox").exists());
    }

    #[test]
    fn names_and_codes() {
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("..\\x\\.bashrc"), "bashrc");
        assert_eq!(clean_name(""), "file");
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        assert_eq!(free_path(d.path(), "a.txt"), d.path().join("a (2).txt"));
        let (i, r, c) = derive(&[7; 32], b"hello-i", b"hello-r");
        assert_ne!(i, r);
        assert_eq!(c.len(), 7);
        assert_ne!(derive(&[7; 32], b"hello-i", b"hello-X").2, c);
        let id = Identity::generate();
        assert_eq!(id.fingerprint().len(), 19);
        let p = d.path().join("id");
        let a = Identity::load_or_create(&p).unwrap().fingerprint();
        assert_eq!(Identity::load_or_create(&p).unwrap().fingerprint(), a);
    }
}
