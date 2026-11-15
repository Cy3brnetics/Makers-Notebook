//! MQTT 3.1.1 client (§3.8.6): publish one message and subscribe to topics,
//! both started by the user from the Transfers column. Also the transport
//! for Bambu Lab printer telemetry ([`crate::printer`]).
//!
//! Publishing can switch things on smart plugs and relays, so it is a
//! user action only: flows, schedules and the AI have no way to publish.

use crate::{Result, TransferError};
use rumqttc::{AsyncClient, Event, EventLoop, MqttOptions, Outgoing, Packet, QoS, TlsConfiguration, Transport};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Broker {
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub topic: String,
    pub payload: String,
    pub retained: bool,
    pub bytes: usize,
}

fn client_id() -> String {
    format!("makers-notebook-{:08x}", rand::random::<u32>())
}

pub(crate) fn options(b: &Broker, tls: Option<Arc<rustls::ClientConfig>>) -> MqttOptions {
    let port = b.port.unwrap_or(if b.tls { 8883 } else { 1883 });
    let mut o = MqttOptions::new(client_id(), b.host.trim(), port);
    o.set_keep_alive(Duration::from_secs(30));
    o.set_max_packet_size(4 * 1024 * 1024, 256 * 1024);
    if let Some(u) = b.user.as_deref().filter(|u| !u.is_empty()) {
        o.set_credentials(u, b.password.clone().unwrap_or_default());
    }
    if b.tls {
        o.set_transport(Transport::Tls(TlsConfiguration::Rustls(tls.unwrap_or_else(crate::endpoint::tls_config))));
    }
    o
}

fn qos(n: u8) -> QoS {
    match n {
        0 => QoS::AtMostOnce,
        _ => QoS::AtLeastOnce,
    }
}

fn conn_err(e: impl std::fmt::Display) -> TransferError {
    TransferError::Protocol(format!("MQTT: {e}"))
}

/// Wait for the CONNACK (or fail within 10 s).
async fn connected(ev: &mut EventLoop) -> Result<()> {
    let wait = async {
        loop {
            match ev.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => return Ok(()),
                Ok(_) => {}
                Err(e) => return Err(conn_err(e)),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait).await.map_err(|_| conn_err("no answer from the broker"))?
}

/// Publish one message (QoS 0 or 1) and disconnect.
pub async fn publish(b: &Broker, topic: &str, payload: &[u8], qos_level: u8, retain: bool) -> Result<()> {
    if topic.is_empty() || topic.contains(['#', '+']) {
        return Err(TransferError::Invalid("publish needs a topic without wildcards".into()));
    }
    let (c, mut ev) = AsyncClient::new(options(b, None), 10);
    connected(&mut ev).await?;
    c.publish(topic, qos(qos_level), retain, payload.to_vec()).await.map_err(conn_err)?;
    let wait = async {
        loop {
            match ev.poll().await.map_err(conn_err)? {
                Event::Outgoing(Outgoing::Publish(_)) if qos_level == 0 => return Ok(()),
                Event::Incoming(Packet::PubAck(_)) => return Ok(()),
                _ => {}
            }
        }
    };
    let r: Result<()> = tokio::time::timeout(Duration::from_secs(10), wait).await.map_err(|_| conn_err("the broker did not acknowledge"))?;
    let _ = c.disconnect().await;
    let _ = tokio::time::timeout(Duration::from_millis(500), ev.poll()).await;
    r
}

/// Subscribe to `filters` until cancelled, calling `on_message` for each message.
pub async fn subscribe(b: &Broker, filters: &[String], cancel: &CancellationToken, on_message: impl Fn(Message) + Send) -> Result<()> {
    if filters.is_empty() {
        return Err(TransferError::Invalid("give at least one topic".into()));
    }
    let (c, mut ev) = AsyncClient::new(options(b, None), 32);
    connected(&mut ev).await?;
    for f in filters {
        c.subscribe(f.as_str(), QoS::AtMostOnce).await.map_err(conn_err)?;
    }
    loop {
        let e = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = c.disconnect().await;
                return Ok(());
            }
            e = ev.poll() => e,
        };
        match e {
            Ok(Event::Incoming(Packet::Publish(p))) => on_message(Message { topic: p.topic.clone(), bytes: p.payload.len(), payload: String::from_utf8_lossy(&p.payload[..p.payload.len().min(64 * 1024)]).into_owned(), retained: p.retain }),
            Ok(_) => {}
            Err(e) => return Err(conn_err(e)),
        }
    }
}

// --------------------------------------------- pinned self-signed certificates

/// Trust on first use for devices with self-signed certificates (Bambu Lab
/// printers): with `expected = None` any certificate is accepted and its
/// SHA-256 recorded in `seen`; afterwards only that certificate is accepted.
/// The TLS handshake signature is still verified against the certificate.
#[derive(Debug)]
pub(crate) struct Pinned {
    pub expected: Option<String>,
    pub seen: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl Pinned {
    pub fn config(expected: Option<String>, seen: Arc<Mutex<Option<String>>>) -> Arc<rustls::ClientConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let v = Arc::new(Pinned { expected, seen, provider: provider.clone() });
        Arc::new(rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().expect("TLS versions").dangerous().with_custom_certificate_verifier(v).with_no_client_auth())
    }
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end_entity: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let fp = crate::hex(&Sha256::digest(end_entity.as_ref()));
        *self.seen.lock().unwrap() = Some(fp.clone());
        match &self.expected {
            Some(e) if !e.eq_ignore_ascii_case(&fp) => Err(rustls::Error::General(format!("the device certificate changed (sha256 {fp}); remove and re-add the printer if this is expected"))),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &rustls::pki_types::CertificateDer<'_>, dss: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
pub(crate) mod fakebroker {
    //! A tiny MQTT 3.1.1 broker for tests: CONNECT, SUBSCRIBE (exact topics
    //! and `#`), PUBLISH QoS 0/1 relayed to subscribers, PINGREQ.
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    type Subs = Arc<Mutex<Vec<(String, mpsc::UnboundedSender<Vec<u8>>)>>>;

    fn matches(filter: &str, topic: &str) -> bool {
        filter == "#" || filter == topic || filter.strip_suffix("/#").is_some_and(|p| topic.starts_with(&format!("{p}/")))
    }

    fn remaining(n: usize) -> Vec<u8> {
        let mut v = Vec::new();
        let mut x = n;
        loop {
            let mut b = (x % 128) as u8;
            x /= 128;
            if x > 0 {
                b |= 0x80;
            }
            v.push(b);
            if x == 0 {
                return v;
            }
        }
    }

    pub fn publish_packet(topic: &str, payload: &[u8]) -> Vec<u8> {
        let mut body = (topic.len() as u16).to_be_bytes().to_vec();
        body.extend(topic.as_bytes());
        body.extend(payload);
        let mut p = vec![0x30];
        p.extend(remaining(body.len()));
        p.extend(body);
        p
    }

    /// Returns the port and a log of every published (topic, payload).
    pub async fn start() -> (u16, Arc<Mutex<Vec<(String, Vec<u8>)>>>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let subs: Subs = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let subs = subs.clone();
                let log = log2.clone();
                tokio::spawn(async move {
                    let (mut rd, mut wr) = s.into_split();
                    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
                    tokio::spawn(async move {
                        while let Some(p) = rx.recv().await {
                            if wr.write_all(&p).await.is_err() {
                                break;
                            }
                        }
                    });
                    loop {
                        let mut h = [0u8; 1];
                        if rd.read_exact(&mut h).await.is_err() {
                            break;
                        }
                        let (mut len, mut mul) = (0usize, 1usize);
                        loop {
                            let mut b = [0u8; 1];
                            if rd.read_exact(&mut b).await.is_err() {
                                return;
                            }
                            len += (b[0] & 0x7f) as usize * mul;
                            mul *= 128;
                            if b[0] & 0x80 == 0 {
                                break;
                            }
                        }
                        let mut body = vec![0u8; len];
                        if rd.read_exact(&mut body).await.is_err() {
                            break;
                        }
                        match h[0] >> 4 {
                            1 => {
                                let _ = tx.send(vec![0x20, 0x02, 0x00, 0x00]);
                            }
                            3 => {
                                let qos = (h[0] >> 1) & 3;
                                let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
                                let topic = String::from_utf8_lossy(&body[2..2 + tl]).into_owned();
                                let mut off = 2 + tl;
                                if qos > 0 {
                                    let _ = tx.send(vec![0x40, 0x02, body[off], body[off + 1]]);
                                    off += 2;
                                }
                                let payload = body[off..].to_vec();
                                log.lock().unwrap().push((topic.clone(), payload.clone()));
                                let pkt = publish_packet(&topic, &payload);
                                for (f, s) in subs.lock().unwrap().iter() {
                                    if matches(f, &topic) {
                                        let _ = s.send(pkt.clone());
                                    }
                                }
                            }
                            8 => {
                                let pid = [body[0], body[1]];
                                let mut off = 2;
                                let mut n = 0;
                                while off + 2 <= body.len() {
                                    let tl = u16::from_be_bytes([body[off], body[off + 1]]) as usize;
                                    let f = String::from_utf8_lossy(&body[off + 2..off + 2 + tl]).into_owned();
                                    subs.lock().unwrap().push((f, tx.clone()));
                                    off += 3 + tl;
                                    n += 1;
                                }
                                let mut ack = vec![0x90, 2 + n as u8, pid[0], pid[1]];
                                ack.extend(std::iter::repeat_n(0u8, n));
                                let _ = tx.send(ack);
                            }
                            12 => {
                                let _ = tx.send(vec![0xd0, 0x00]);
                            }
                            14 => break,
                            _ => {}
                        }
                    }
                });
            }
        });
        (port, log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn publish_and_subscribe_through_a_broker() {
        let (port, log) = fakebroker::start().await;
        let b = Broker { host: "127.0.0.1".into(), port: Some(port), tls: false, user: Some("u".into()), password: Some("p".into()) };
        let got = Arc::new(Mutex::new(Vec::new()));
        let g2 = got.clone();
        let cancel = CancellationToken::new();
        let (b2, c2) = (b.clone(), cancel.clone());
        let sub = tokio::spawn(async move { subscribe(&b2, &["bench/#".to_string()], &c2, move |m| g2.lock().unwrap().push(m)).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        publish(&b, "bench/psu/voltage", b"5.02", 1, false).await.unwrap();
        publish(&b, "other/topic", b"x", 0, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
        sub.await.unwrap().unwrap();
        {
            let got = got.lock().unwrap();
            assert_eq!(got.len(), 1, "{got:?}");
            assert_eq!((got[0].topic.as_str(), got[0].payload.as_str()), ("bench/psu/voltage", "5.02"));
            assert_eq!(log.lock().unwrap().len(), 2);
        }
        assert!(publish(&b, "bench/#", b"", 0, false).await.is_err());
    }
}
