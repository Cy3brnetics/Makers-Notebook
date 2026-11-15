//! Talking to BLE devices: scan, connect, list GATT characteristics, read,
//! and stream notifications. Real radios go through `btleplug` (BlueZ on
//! Linux, WinRT on Windows, CoreBluetooth on macOS). A replay backend plays
//! recorded packets as a fake device, for tests and for working without the
//! hardware.
//!
//! Read and notify only: nothing here writes to a device, so a BLE relay or
//! smart plug cannot be switched from this module.

use btleplug::api::{Central, CharPropFlags, Manager as _, Peripheral as _, ScanFilter};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::StreamExt;
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum BleError {
    #[error("Bluetooth: {0}")]
    Ble(String),
    #[error("{0}")]
    Invalid(String),
}

impl From<btleplug::Error> for BleError {
    fn from(e: btleplug::Error) -> Self {
        let m = e.to_string();
        BleError::Ble(if m.contains("org.bluez") && m.contains("NotReady") { "the Bluetooth adapter is off (power it on)".into() } else { m })
    }
}

pub type Result<T> = std::result::Result<T, BleError>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Device {
    /// Address (Linux/Windows) or platform id: pass it back to `connect`.
    pub id: String,
    pub name: Option<String>,
    pub rssi: Option<i16>,
    pub services: Vec<String>,
    /// Id of a driver whose match rules fit this device.
    pub driver: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CharInfo {
    pub service: String,
    pub uuid: String,
    /// read, write, notify, indicate…
    pub properties: Vec<String>,
}

/// Packets for the replay backend: one hex packet per line (`#` comments allowed).
pub fn parse_replay(text: &str) -> Vec<Vec<u8>> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| crate::driver::hex(l.rsplit(' ').next().unwrap_or(l)).ok().or_else(|| crate::driver::hex(l).ok()))
        .filter(|p| !p.is_empty())
        .collect()
}

#[derive(Debug)]
pub struct Replay {
    pub name: String,
    pub service: String,
    pub notify: String,
    pub packets: Vec<Vec<u8>>,
    pub interval: Duration,
}

pub const REPLAY_ID: &str = "RE:PL:AY:00:00:01";

#[derive(Clone)]
enum Backend {
    Real(Adapter),
    Replay(Arc<Replay>),
}

#[derive(Clone)]
pub struct Ble {
    backend: Backend,
}

fn props(p: CharPropFlags) -> Vec<String> {
    [
        (CharPropFlags::READ, "read"),
        (CharPropFlags::WRITE, "write"),
        (CharPropFlags::WRITE_WITHOUT_RESPONSE, "write_without_response"),
        (CharPropFlags::NOTIFY, "notify"),
        (CharPropFlags::INDICATE, "indicate"),
        (CharPropFlags::BROADCAST, "broadcast"),
    ]
    .iter()
    .filter(|(f, _)| p.contains(*f))
    .map(|(_, n)| n.to_string())
    .collect()
}

impl Ble {
    /// The first Bluetooth adapter on this computer.
    pub async fn open() -> Result<Ble> {
        let m = Manager::new().await?;
        let a = m.adapters().await?.into_iter().next().ok_or_else(|| BleError::Ble("no Bluetooth adapter found (plug in a USB dongle?)".into()))?;
        Ok(Ble { backend: Backend::Real(a) })
    }

    /// A fake device that plays `replay.packets` in a loop.
    pub fn replay(replay: Replay) -> Ble {
        Ble { backend: Backend::Replay(Arc::new(replay)) }
    }

    /// Scan for `wait`, then list what was seen (strongest first).
    pub async fn scan(&self, wait: Duration, drivers: &[crate::driver::Driver]) -> Result<Vec<Device>> {
        let mut out = match &self.backend {
            Backend::Replay(r) => {
                tokio::time::sleep(wait.min(Duration::from_millis(300))).await;
                vec![Device { id: REPLAY_ID.into(), name: Some(r.name.clone()), rssi: Some(-40), services: vec![r.service.clone()], driver: None }]
            }
            Backend::Real(a) => {
                a.start_scan(ScanFilter::default()).await?;
                tokio::time::sleep(wait).await;
                let _ = a.stop_scan().await;
                let mut v = Vec::new();
                for p in a.peripherals().await? {
                    let Ok(Some(pp)) = p.properties().await else { continue };
                    v.push(Device {
                        id: pp.address.to_string(),
                        name: pp.local_name.or(pp.advertisement_name),
                        rssi: pp.rssi,
                        services: pp.services.iter().map(|u| u.to_string()).collect(),
                        driver: None,
                    });
                }
                v
            }
        };
        for d in &mut out {
            d.driver = drivers.iter().find(|x| x.matches(d.name.as_deref(), &d.services)).map(|x| x.id.clone());
        }
        out.sort_by_key(|d| std::cmp::Reverse(d.rssi.unwrap_or(-200)));
        Ok(out)
    }

    pub async fn connect(&self, id: &str) -> Result<Conn> {
        match &self.backend {
            Backend::Replay(r) => {
                if id != REPLAY_ID {
                    return Err(BleError::Invalid(format!("no device {id}")));
                }
                Ok(Conn { inner: ConnInner::Replay(r.clone()) })
            }
            Backend::Real(a) => {
                let p = find(a, id).await?;
                if !p.is_connected().await.unwrap_or(false) {
                    tokio::time::timeout(Duration::from_secs(20), p.connect()).await.map_err(|_| BleError::Ble("the device did not accept the connection (out of range, asleep, or connected to a phone?)".into()))??;
                }
                p.discover_services().await?;
                Ok(Conn { inner: ConnInner::Real(p) })
            }
        }
    }
}

async fn find(a: &Adapter, id: &str) -> Result<Peripheral> {
    for attempt in 0..2 {
        for p in a.peripherals().await? {
            if p.address().to_string().eq_ignore_ascii_case(id) || p.id().to_string() == id {
                return Ok(p);
            }
        }
        if attempt == 0 {
            // Not in the adapter's cache (it forgets devices after a while): scan briefly.
            a.start_scan(ScanFilter::default()).await?;
            tokio::time::sleep(Duration::from_secs(4)).await;
            let _ = a.stop_scan().await;
        }
    }
    Err(BleError::Invalid(format!("device {id} is not in range (scan again, and check it is switched on)")))
}

enum ConnInner {
    Real(Peripheral),
    Replay(Arc<Replay>),
}

pub struct Conn {
    inner: ConnInner,
}

impl Conn {
    pub async fn characteristics(&self) -> Vec<CharInfo> {
        match &self.inner {
            ConnInner::Replay(r) => vec![CharInfo { service: r.service.clone(), uuid: r.notify.clone(), properties: vec!["notify".into()] }],
            ConnInner::Real(p) => p.characteristics().into_iter().map(|c| CharInfo { service: c.service_uuid.to_string(), uuid: c.uuid.to_string(), properties: props(c.properties) }).collect(),
        }
    }

    pub async fn read(&self, uuid: &str) -> Result<Vec<u8>> {
        match &self.inner {
            ConnInner::Replay(r) => Ok(r.packets.first().cloned().unwrap_or_default()),
            ConnInner::Real(p) => {
                let c = p.characteristics().into_iter().find(|c| c.uuid.to_string().eq_ignore_ascii_case(uuid)).ok_or_else(|| BleError::Invalid(format!("no characteristic {uuid}")))?;
                if !c.properties.contains(CharPropFlags::READ) {
                    return Err(BleError::Invalid("that characteristic cannot be read".into()));
                }
                Ok(p.read(&c).await?)
            }
        }
    }

    /// Subscribe to `uuid` and call `on` for every notification until cancelled
    /// or the device disconnects (then returns an error saying so).
    pub async fn stream(&self, uuid: &str, cancel: &CancellationToken, mut on: impl FnMut(Vec<u8>) + Send) -> Result<()> {
        match &self.inner {
            ConnInner::Replay(r) => {
                if !uuid.eq_ignore_ascii_case(&r.notify) {
                    return Err(BleError::Invalid(format!("no characteristic {uuid}")));
                }
                if r.packets.is_empty() {
                    return Err(BleError::Invalid("the replay has no packets".into()));
                }
                let mut i = 0;
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => return Ok(()),
                        _ = tokio::time::sleep(r.interval) => {}
                    }
                    on(r.packets[i % r.packets.len()].clone());
                    i += 1;
                }
            }
            ConnInner::Real(p) => {
                let c = p.characteristics().into_iter().find(|c| c.uuid.to_string().eq_ignore_ascii_case(uuid)).ok_or_else(|| BleError::Invalid(format!("no characteristic {uuid}")))?;
                if !c.properties.intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE) {
                    return Err(BleError::Invalid("that characteristic does not send notifications".into()));
                }
                let mut s = p.notifications().await?;
                p.subscribe(&c).await?;
                let want = c.uuid;
                let mut alive = tokio::time::interval(Duration::from_secs(2));
                loop {
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            let _ = p.unsubscribe(&c).await;
                            return Ok(());
                        }
                        n = s.next() => match n {
                            Some(n) if n.uuid == want => on(n.value),
                            Some(_) => {}
                            None => return Err(BleError::Ble("the device disconnected".into())),
                        },
                        _ = alive.tick() => {
                            if !p.is_connected().await.unwrap_or(false) {
                                return Err(BleError::Ble("the device disconnected (switched off or out of range)".into()));
                            }
                        }
                    }
                }
            }
        }
    }

    pub async fn disconnect(&self) {
        if let ConnInner::Real(p) = &self.inner {
            let _ = p.disconnect().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn replay_device_streams_decodable_packets() {
        let drivers = crate::driver::builtin();
        let d = drivers[0].clone();
        let ble = Ble::replay(Replay {
            name: "Bluetooth DMM".into(),
            service: d.matcher.service.clone().unwrap(),
            notify: d.notify.clone(),
            packets: parse_replay(include_str!("../tests/an9002-captures.txt")),
            interval: Duration::from_millis(5),
        });
        let found = ble.scan(Duration::from_millis(10), &drivers).await.unwrap();
        assert_eq!(found[0].driver.as_deref(), Some("aneng-an9002"));
        let conn = ble.connect(&found[0].id).await.unwrap();
        assert!(conn.characteristics().await[0].properties.contains(&"notify".to_string()));
        let cancel = CancellationToken::new();
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (g2, c2) = (got.clone(), cancel.clone());
        let mut asm = crate::driver::Assembler::default();
        let notify = d.notify.clone();
        let t = tokio::spawn(async move {
            let conn = conn;
            conn.stream(&notify, &c2, move |pkt| {
                for f in asm.push(d.frame.as_ref(), &pkt) {
                    g2.lock().unwrap().extend(d.decode(&f));
                }
            })
            .await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
        t.await.unwrap().unwrap();
        {
            let got = got.lock().unwrap();
            assert!(got.len() > 10, "{}", got.len());
            assert!(got.iter().any(|r| r.function == "VAC" && r.value == Some(122.6)));
        }
        assert!(ble.connect("AA:BB").await.is_err());
    }

    #[test]
    fn replay_files() {
        assert_eq!(parse_replay("# c\n1b84\n10:00 +1.0s 1b8470\n\n"), vec![vec![0x1b, 0x84], vec![0x1b, 0x84, 0x70]]);
    }

    /// Talks to a real meter: `MN_BLE_TEST_DEVICE=9C:0C:35:FE:F7:16 cargo test -p mn-ble -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a Bluetooth adapter and a device in range"]
    async fn real_device() {
        let id = std::env::var("MN_BLE_TEST_DEVICE").expect("set MN_BLE_TEST_DEVICE to the device address");
        let drivers = crate::driver::builtin();
        let ble = Ble::open().await.unwrap();
        let found = ble.scan(Duration::from_secs(5), &drivers).await.unwrap();
        println!("seen: {:?}", found.iter().map(|d| (&d.id, &d.name, d.rssi, &d.driver)).collect::<Vec<_>>());
        let conn = ble.connect(&id).await.unwrap();
        let d = drivers[0].clone();
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            c2.cancel();
        });
        let mut asm = crate::driver::Assembler::default();
        let mut n = 0;
        conn.stream(&d.notify, &cancel, |pkt| {
            for f in asm.push(d.frame.as_ref(), &pkt) {
                for r in d.decode(&f) {
                    n += 1;
                    println!("{} {} {} {:?}", r.text, r.unit, r.acdc, r.flags);
                }
            }
        })
        .await
        .unwrap();
        conn.disconnect().await;
        assert!(n > 3, "only {n} readings in 4 s");
    }
}
