//! Code-protected sharing (ADR 0028 §7): send files to someone who types a
//! short code such as `417-amber-falcon`.
//!
//! - **Pairing:** SPAKE2 (Ed25519 group) with the whole code as the password.
//!   HKDF-SHA256 over its key and the transcript gives one ChaCha20-Poly1305
//!   key per direction. Each side's first encrypted message confirms the key:
//!   with a wrong code it fails to decrypt, and the share ends. An attacker in
//!   the middle gets one guess (1 in 65,536) and cannot read or change anything.
//! - **Finding each other:** on the LAN the sender advertises
//!   `_mn-share._tcp` with only the code's number; or both sides meet at
//!   `/api/relay/<number>` on the user's own Maker's Notebook server, which
//!   only ever sees ciphertext.
//! - **Consent and integrity:** as Lan-Drop. The receiver sees the offer (and
//!   who signed it, when the sender signed it with a vault key) and must
//!   accept. Files never overwrite, and are kept only when their SHA-256 matches.

use crate::landrop::{clean_name, free_path, OfferFile};
use crate::{hex, Progress, Result, TransferError};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

pub const SERVICE: &str = "_mn-share._tcp.local.";
const MAGIC: &[u8; 5] = b"MNSH1";
const MAX_FRAME: usize = 1 << 20;
const CHUNK: usize = 64 * 1024;
/// How long a share code stays open for the receiver.
pub const OPEN_FOR: Duration = Duration::from_secs(30 * 60);

fn proto(m: &str) -> TransferError {
    TransferError::Protocol(format!("share: {m}"))
}

pub fn wrong_code() -> TransferError {
    TransferError::Protocol("share: the code did not match. The share is closed; the sender has to start a new one".into())
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

/// A message pipe: length-prefixed frames over TCP, or WebSocket binary messages through the relay.
pub enum Transport {
    Tcp(TcpStream),
    Ws(Box<Ws>),
}

impl Transport {
    async fn send(&mut self, data: &[u8]) -> Result<()> {
        match self {
            Transport::Tcp(s) => {
                s.write_all(&(data.len() as u32).to_be_bytes()).await?;
                s.write_all(data).await?;
            }
            Transport::Ws(w) => w.send(Message::Binary(data.to_vec().into())).await.map_err(|e| proto(&format!("relay: {e}")))?,
        }
        Ok(())
    }

    async fn recv(&mut self) -> Result<Vec<u8>> {
        match self {
            Transport::Tcp(s) => {
                let mut len = [0u8; 4];
                s.read_exact(&mut len).await?;
                let len = u32::from_be_bytes(len) as usize;
                if len > MAX_FRAME + 64 {
                    return Err(proto("frame too large"));
                }
                let mut b = vec![0u8; len];
                s.read_exact(&mut b).await?;
                Ok(b)
            }
            Transport::Ws(w) => loop {
                match w.next().await {
                    Some(Ok(Message::Binary(b))) if b.len() <= MAX_FRAME + 64 => return Ok(b.to_vec()),
                    Some(Ok(Message::Binary(_))) => return Err(proto("frame too large")),
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_))) => continue,
                    Some(Ok(_)) | None => return Err(proto("the other side left")),
                    Some(Err(e)) => return Err(proto(&format!("relay: {e}"))),
                }
            },
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Ctl {
    Hello { v: u32 },
    Offer { from: String, files: Vec<OfferFile>, signed_by: Option<OfferSig> },
    Answer { accept: bool },
    Done { saved: Vec<String> },
    Failed { error: String },
}

/// The sender's vault key and its SSHSIG (namespace `mn-share`) over the offer's file list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfferSig {
    pub key: String,
    pub sig: String,
}

struct Channel {
    t: Transport,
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

impl Channel {
    async fn write(&mut self, kind: u8, payload: &[u8]) -> Result<()> {
        let mut plain = Vec::with_capacity(payload.len() + 1);
        plain.push(kind);
        plain.extend_from_slice(payload);
        let ct = self.send.encrypt(&nonce(self.send_n), plain.as_slice()).map_err(|_| proto("encryption failed"))?;
        self.send_n += 1;
        self.t.send(&ct).await
    }

    async fn read_raw(&mut self) -> Result<std::result::Result<(u8, Vec<u8>), ()>> {
        let ct = self.t.recv().await?;
        let Ok(plain) = self.recv.decrypt(&nonce(self.recv_n), ct.as_slice()) else { return Ok(Err(())) };
        self.recv_n += 1;
        let (k, rest) = plain.split_first().ok_or_else(|| proto("empty frame"))?;
        Ok(Ok((*k, rest.to_vec())))
    }

    async fn read(&mut self) -> Result<(u8, Vec<u8>)> {
        self.read_raw().await?.map_err(|_| proto("a message failed authentication (tampered)"))
    }

    async fn ctl(&mut self, c: &Ctl) -> Result<()> {
        self.write(1, &serde_json::to_vec(c).expect("serialisable")).await
    }

    async fn read_ctl(&mut self) -> Result<Ctl> {
        match self.read().await? {
            (1, b) => serde_json::from_slice(&b).map_err(|e| proto(&format!("bad message: {e}"))),
            _ => Err(proto("unexpected data")),
        }
    }
}

/// SPAKE2 with the code, then key confirmation. `Err(wrong_code())` when the codes differ.
async fn pair(mut t: Transport, code: &str, sender: bool) -> Result<Channel> {
    use spake2::{Ed25519Group, Identity, Password, Spake2};
    let pw = Password::new(code.as_bytes());
    let (ida, idb) = (Identity::new(b"mn-share sender"), Identity::new(b"mn-share receiver"));
    let (state, msg) = if sender { Spake2::<Ed25519Group>::start_a(&pw, &ida, &idb) } else { Spake2::<Ed25519Group>::start_b(&pw, &ida, &idb) };
    let (mine_role, their_role) = if sender { (b'S', b'R') } else { (b'R', b'S') };
    let mut mine = MAGIC.to_vec();
    mine.push(mine_role);
    mine.extend(&msg);
    t.send(&mine).await?;
    let theirs = tokio::time::timeout(Duration::from_secs(60), t.recv()).await.map_err(|_| proto("no answer from the other side"))??;
    if theirs.len() < 6 || &theirs[..5] != MAGIC || theirs[5] != their_role {
        return Err(proto("not a Maker's Notebook share (or an incompatible version)"));
    }
    let key = state.finish(&theirs[6..]).map_err(|_| proto("bad pairing message"))?;
    let (hs, hr) = if sender { (&mine, &theirs) } else { (&theirs, &mine) };
    let transcript = Sha256::new().chain_update(hs).chain_update(hr).finalize();
    let hk = hkdf::Hkdf::<Sha256>::new(Some(&transcript), &key);
    let (mut s2r, mut r2s) = ([0u8; 32], [0u8; 32]);
    hk.expand(b"mn-share s2r", &mut s2r).expect("32 bytes");
    hk.expand(b"mn-share r2s", &mut r2s).expect("32 bytes");
    let (send, recv) = if sender { (s2r, r2s) } else { (r2s, s2r) };
    let mut ch = Channel { t, send: ChaCha20Poly1305::new(Key::from_slice(&send)), recv: ChaCha20Poly1305::new(Key::from_slice(&recv)), send_n: 0, recv_n: 0 };
    ch.ctl(&Ctl::Hello { v: 1 }).await?;
    match tokio::time::timeout(Duration::from_secs(30), ch.read_raw()).await.map_err(|_| proto("no confirmation from the other side"))?? {
        Ok((1, b)) if matches!(serde_json::from_slice::<Ctl>(&b), Ok(Ctl::Hello { .. })) => Ok(ch),
        Ok(_) => Err(proto("unexpected confirmation")),
        Err(()) => Err(wrong_code()),
    }
}

/// The bytes the sender signs: the file list as JSON.
pub fn offer_bytes(files: &[OfferFile]) -> Vec<u8> {
    serde_json::to_vec(files).expect("serialisable")
}

// ------------------------------------------------------------------ relay

/// The user's own server, for shares that cross networks.
#[derive(Debug, Clone)]
pub struct Relay {
    /// `https://notebook.example.org`
    pub base: String,
    /// A server API token; required to open a share, not to join one.
    pub token: Option<String>,
}

fn relay_url(base: &str, nameplate: u16, role: &str) -> Result<String> {
    let b = base.trim().trim_end_matches('/');
    let ws = if let Some(r) = b.strip_prefix("https://") {
        format!("wss://{r}")
    } else if let Some(r) = b.strip_prefix("http://") {
        format!("ws://{r}")
    } else {
        return Err(proto("the server address must start with http:// or https://"));
    };
    Ok(format!("{ws}/api/relay/{nameplate}?role={role}"))
}

fn tls() -> tokio_tungstenite::Connector {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS 1.2/1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    tokio_tungstenite::Connector::Rustls(std::sync::Arc::new(cfg))
}

/// Connect to the relay and wait until the other side is there.
async fn relay_connect(r: &Relay, nameplate: u16, open: bool, wait: Duration) -> Result<Transport> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let url = relay_url(&r.base, nameplate, if open { "open" } else { "join" })?;
    let mut req = url.into_client_request().map_err(|e| proto(&format!("relay address: {e}")))?;
    if let Some(t) = &r.token {
        req.headers_mut().insert("Authorization", format!("Bearer {t}").parse().map_err(|_| proto("bad token"))?);
    }
    let (mut ws, _) = tokio_tungstenite::connect_async_tls_with_config(req, None, false, Some(tls())).await.map_err(|e| match e {
        tokio_tungstenite::tungstenite::Error::Http(r) if r.status().as_u16() == 404 => proto("no share with that number is waiting on the server"),
        tokio_tungstenite::tungstenite::Error::Http(r) if r.status().as_u16() == 401 => proto("the server needs you signed in (an API token) to open a share"),
        tokio_tungstenite::tungstenite::Error::Http(r) if r.status().as_u16() == 409 => proto("that share number is busy on the server; start a new share"),
        e => proto(&format!("relay: {e}")),
    })?;
    let paired = async {
        while let Some(m) = ws.next().await {
            match m {
                Ok(Message::Text(t)) if t.as_str() == "paired" => return Ok(()),
                Ok(Message::Ping(_) | Message::Pong(_)) => continue,
                Ok(Message::Close(_)) | Err(_) => break,
                _ => return Err(proto("unexpected message from the relay")),
            }
        }
        Err(proto("the relay closed the connection"))
    };
    tokio::time::timeout(wait, paired).await.map_err(|_| proto("nobody joined in time"))??;
    Ok(Transport::Ws(Box::new(ws)))
}

// ------------------------------------------------------------------ LAN discovery

fn advertise(nameplate: u16, port: u16) -> std::result::Result<mdns_sd::ServiceDaemon, String> {
    let d = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    let tag: u32 = rand::random();
    let host = format!("mn-share-{tag:08x}.local.");
    let instance = format!("share-{nameplate}-{tag:08x}");
    let np = nameplate.to_string();
    let props = [("v", "1"), ("np", np.as_str())];
    let info = mdns_sd::ServiceInfo::new(SERVICE, &instance, &host, "", port, &props[..]).map_err(|e| format!("mDNS: {e}"))?.enable_addr_auto();
    d.register(info).map_err(|e| format!("mDNS: {e}"))?;
    Ok(d)
}

/// Addresses of a sender advertising `nameplate` on the LAN (blocking, up to `wait`).
pub fn find_on_lan(nameplate: u16, wait: Duration) -> Vec<std::net::SocketAddr> {
    let Ok(d) = mdns_sd::ServiceDaemon::new() else { return vec![] };
    let Ok(rx) = d.browse(SERVICE) else { return vec![] };
    let end = std::time::Instant::now() + wait;
    let want = nameplate.to_string();
    let mut out = Vec::new();
    while std::time::Instant::now() < end && out.is_empty() {
        while let Ok(ev) = rx.try_recv() {
            if let mdns_sd::ServiceEvent::ServiceResolved(s) = ev {
                if s.get_property_val_str("np") == Some(want.as_str()) {
                    out.extend(s.get_addresses_v4().into_iter().map(|a| std::net::SocketAddr::from((a, s.get_port()))));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = d.stop_browse(SERVICE);
    let _ = d.shutdown();
    out
}

// ------------------------------------------------------------------ send / receive

#[derive(Debug, Clone, Serialize)]
pub struct SendResult {
    pub accepted: bool,
    pub saved: Vec<String>,
    /// "lan" or "relay".
    pub via: String,
}

/// Signs `offer_bytes(files)`; returns the signer's public key and SSHSIG.
pub type SignOffer<'a> = &'a (dyn Fn(&[u8]) -> Option<OfferSig> + Send + Sync);

pub struct SendOptions<'a> {
    pub code: &'a str,
    pub nameplate: u16,
    pub my_name: &'a str,
    pub lan: bool,
    pub relay: Option<Relay>,
    pub sign_offer: Option<SignOffer<'a>>,
    /// Status lines for the UI ("waiting", "paired over the LAN", …).
    pub status: &'a (dyn Fn(&str) + Send + Sync),
    /// Only for tests: listen here instead of advertising over mDNS.
    pub listen: Option<tokio::net::TcpListener>,
}

/// Wait for the receiver, pair with the code, offer the files and send them.
pub async fn send(opts: SendOptions<'_>, files: &[PathBuf], cancel: &CancellationToken, progress: Progress<'_>) -> Result<SendResult> {
    let mut offer = Vec::new();
    for f in files {
        let (size, sha256) = crate::landrop::sha256_of(f).await?;
        offer.push(OfferFile { name: clean_name(&f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), size, sha256 });
    }
    if offer.is_empty() {
        return Err(proto("choose at least one file"));
    }
    let total: u64 = offer.iter().map(|o| o.size).sum();
    let signed_by = opts.sign_offer.and_then(|f| f(&offer_bytes(&offer)));

    // Wait on the LAN and the relay at once; the first to connect wins.
    let listener = match opts.listen {
        Some(l) => Some(l),
        None if opts.lan => Some(tokio::net::TcpListener::bind("0.0.0.0:0").await?),
        None => None,
    };
    let _mdns = match &listener {
        Some(l) if opts.lan => Some(advertise(opts.nameplate, l.local_addr()?.port()).map_err(|e| proto(&e))?),
        _ => None,
    };
    if listener.is_none() && opts.relay.is_none() {
        return Err(proto("nothing to share over: turn on the LAN or set up your server"));
    }
    (opts.status)("waiting");
    let lan = async {
        match &listener {
            Some(l) => l.accept().await.map(|(s, _)| Transport::Tcp(s)).map_err(TransferError::from),
            None => std::future::pending().await,
        }
    };
    let relay = async {
        match &opts.relay {
            Some(r) => relay_connect(r, opts.nameplate, true, OPEN_FOR).await,
            None => std::future::pending().await,
        }
    };
    let (t, via) = tokio::select! {
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        _ = tokio::time::sleep(OPEN_FOR) => return Err(proto("nobody used the code within 30 minutes")),
        r = lan => (r?, "lan"),
        r = relay => (r?, "relay"),
    };
    drop(_mdns);
    (opts.status)(if via == "lan" { "pairing over the LAN" } else { "pairing through your server" });
    let mut ch = pair(t, opts.code, true).await?;
    (opts.status)("paired");
    ch.ctl(&Ctl::Offer { from: opts.my_name.chars().take(64).collect(), files: offer.clone(), signed_by }).await?;
    let answer = tokio::select! {
        _ = cancel.cancelled() => return Err(TransferError::Cancelled),
        a = tokio::time::timeout(Duration::from_secs(300), ch.read_ctl()) => a.map_err(|_| proto("the receiver did not answer"))??,
    };
    match answer {
        Ctl::Answer { accept: true } => {}
        Ctl::Answer { accept: false } => return Ok(SendResult { accepted: false, saved: vec![], via: via.into() }),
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
    match tokio::time::timeout(Duration::from_secs(120), ch.read_ctl()).await.map_err(|_| proto("no confirmation from the receiver"))?? {
        Ctl::Done { saved } => Ok(SendResult { accepted: true, saved, via: via.into() }),
        Ctl::Failed { error } => Err(proto(&format!("the receiver reported: {error}"))),
        _ => Err(proto("unexpected reply")),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct IncomingShare {
    pub from: String,
    pub files: Vec<OfferFile>,
    pub total: u64,
    pub via: String,
    /// The sender's signature over `offer_bytes(files)`, for the app to check against contacts.
    pub signed_by: Option<OfferSig>,
}

pub struct ReceiveOptions<'a> {
    pub code: &'a str,
    pub nameplate: u16,
    pub relay: Option<Relay>,
    pub status: &'a (dyn Fn(&str) + Send + Sync),
    /// Only for tests: connect here instead of looking on the LAN.
    pub connect: Option<std::net::SocketAddr>,
}

/// Find the sender, pair with the code, ask `decide`, receive into `dir`.
pub async fn receive<F, Fut>(opts: ReceiveOptions<'_>, dir: &Path, decide: F, cancel: &CancellationToken, progress: Progress<'_>) -> Result<Vec<PathBuf>>
where
    F: FnOnce(IncomingShare) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    (opts.status)("looking for the sender");
    let mut t = None;
    let mut via = "lan";
    let addrs = match opts.connect {
        Some(a) => vec![a],
        None => {
            let np = opts.nameplate;
            tokio::task::spawn_blocking(move || find_on_lan(np, Duration::from_secs(4))).await.unwrap_or_default()
        }
    };
    for a in addrs {
        if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(a)).await {
            t = Some(Transport::Tcp(s));
            break;
        }
    }
    if t.is_none() {
        if let Some(r) = &opts.relay {
            (opts.status)("trying your server");
            t = Some(relay_connect(r, opts.nameplate, false, Duration::from_secs(20)).await?);
            via = "relay";
        }
    }
    let t = t.ok_or_else(|| proto("no sender with that code on this network (and no server set up to look further)"))?;
    (opts.status)("pairing");
    let mut ch = pair(t, opts.code, false).await?;
    let Ctl::Offer { from, files, signed_by } = tokio::time::timeout(Duration::from_secs(30), ch.read_ctl()).await.map_err(|_| proto("no offer"))?? else {
        return Err(proto("expected an offer"));
    };
    if files.is_empty() || files.len() > 10_000 || files.iter().any(|f| f.sha256.len() != 64) {
        return Err(proto("malformed offer"));
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    let accept = decide(IncomingShare { from, files: files.clone(), total, via: via.into(), signed_by }).await;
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
                        r = tokio::time::timeout(Duration::from_secs(120), ch.read()) => r.map_err(|_| proto("the sender stalled"))??,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    async fn run(send_code: &str, recv_code: &str, accept: bool) -> (Result<SendResult>, Result<Vec<PathBuf>>, Option<IncomingShare>, tempfile::TempDir) {
        let d = tempfile::tempdir().unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 249) as u8).collect();
        std::fs::write(d.path().join("fw.bin"), &body).unwrap();
        std::fs::write(d.path().join("notes.md"), b"# hi").unwrap();
        let files = vec![d.path().join("fw.bin"), d.path().join("notes.md")];
        let inbox = d.path().join("shared");
        let seen = Arc::new(Mutex::new(None));
        let seen2 = seen.clone();
        let (rc, inbox2) = (recv_code.to_string(), inbox.clone());
        let rx = tokio::spawn(async move {
            let opts = ReceiveOptions { code: &rc, nameplate: 417, relay: None, status: &|_| {}, connect: Some(addr) };
            receive(opts, &inbox2, |o| { *seen2.lock().unwrap() = Some(o); async move { accept } }, &CancellationToken::new(), &|_, _| {}).await
        });
        let sign = |b: &[u8]| Some(OfferSig { key: "ssh-ed25519 AAAA test".into(), sig: format!("sig over {} bytes", b.len()) });
        let opts = SendOptions { code: send_code, nameplate: 417, my_name: "laptop", lan: false, relay: None, sign_offer: Some(&sign), status: &|_| {}, listen: Some(l) };
        let sent = send(opts, &files, &CancellationToken::new(), &|_, _| {}).await;
        let got = rx.await.unwrap();
        let offer = seen.lock().unwrap().clone();
        (sent, got, offer, d)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shares_with_the_right_code() {
        let (sent, got, offer, d) = run("417-amber-falcon", "417-amber-falcon", true).await;
        let sent = sent.unwrap();
        assert!(sent.accepted);
        assert_eq!(sent.via, "lan");
        assert_eq!(got.unwrap().len(), 2);
        let offer = offer.unwrap();
        assert_eq!(offer.from, "laptop");
        assert_eq!(offer.total, 200_004);
        assert_eq!(offer.signed_by.unwrap().sig, format!("sig over {} bytes", offer_bytes(&offer.files).len()));
        assert_eq!(std::fs::read(d.path().join("shared/fw.bin")).unwrap(), std::fs::read(d.path().join("fw.bin")).unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wrong_code_reveals_nothing_and_ends_the_share() {
        let (sent, got, offer, d) = run("417-amber-falcon", "417-amber-falcox", true).await;
        assert!(sent.unwrap_err().to_string().contains("did not match"));
        assert!(got.unwrap_err().to_string().contains("did not match"));
        assert!(offer.is_none(), "the receiver never sees the offer");
        assert!(!d.path().join("shared").exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn declined_shares_write_nothing() {
        let (sent, got, _, d) = run("9-zinc-tiger", "9-zinc-tiger", false).await;
        assert!(!sent.unwrap().accepted);
        assert!(got.unwrap().is_empty());
        assert!(!d.path().join("shared").exists());
    }

    #[test]
    fn relay_urls() {
        assert_eq!(relay_url("https://nb.example.org/", 417, "open").unwrap(), "wss://nb.example.org/api/relay/417?role=open");
        assert_eq!(relay_url("http://10.0.0.2:8080", 5, "join").unwrap(), "ws://10.0.0.2:8080/api/relay/5?role=join");
        assert!(relay_url("nb.example.org", 5, "join").is_err());
    }
}
