//! CAN frames over slcan (serial "Lawicel" adapters) or Linux SocketCAN.

use crate::{BusError, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub id: u32,
    pub extended: bool,
    pub rtr: bool,
    pub data: Vec<u8>,
}

impl Frame {
    pub fn new(id: u32, extended: bool, data: &[u8]) -> Result<Frame> {
        if data.len() > 8 {
            return Err(BusError::Protocol("classic CAN carries at most 8 bytes".into()));
        }
        if (!extended && id > 0x7ff) || id > 0x1fff_ffff {
            return Err(BusError::Protocol(format!("id 0x{id:X} does not fit a {} frame", if extended { "29-bit" } else { "11-bit" })));
        }
        Ok(Frame { id, extended, rtr: false, data: data.to_vec() })
    }
}

/// Bit rates slcan knows (`S0`–`S8`).
pub const SLCAN_RATES: [u32; 9] = [10_000, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000];

/// Encode a frame as an slcan line (without the trailing CR).
pub fn slcan_encode(f: &Frame) -> String {
    let kind = match (f.extended, f.rtr) {
        (false, false) => 't',
        (true, false) => 'T',
        (false, true) => 'r',
        (true, true) => 'R',
    };
    let id = if f.extended { format!("{:08X}", f.id) } else { format!("{:03X}", f.id) };
    let data: String = if f.rtr { String::new() } else { f.data.iter().map(|b| format!("{b:02X}")).collect() };
    format!("{kind}{id}{}{data}", f.data.len())
}

/// Decode one slcan line (`t1238DEADBEEF…`, optional 4-digit timestamp ignored).
pub fn slcan_decode(line: &str) -> Option<Frame> {
    // SLCAN is ASCII; anything else would split a character when sliced
    // by position below (found by fuzzing).
    if !line.is_ascii() {
        return None;
    }
    let mut c = line.chars();
    let kind = c.next()?;
    let (ext, rtr) = match kind {
        't' => (false, false),
        'T' => (true, false),
        'r' => (false, true),
        'R' => (true, true),
        _ => return None,
    };
    let rest = &line[1..];
    let idl = if ext { 8 } else { 3 };
    let id = u32::from_str_radix(rest.get(..idl)?, 16).ok()?;
    let dlc = rest.get(idl..idl + 1)?.parse::<usize>().ok()?;
    if dlc > 8 {
        return None;
    }
    let mut data = Vec::new();
    if !rtr {
        let hex = rest.get(idl + 1..idl + 1 + dlc * 2)?;
        for i in 0..dlc {
            data.push(u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?);
        }
    } else {
        data = vec![0; dlc];
    }
    Some(Frame { id, extended: ext, rtr, data })
}

pub trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

/// A CAN interface: an slcan serial adapter or a SocketCAN socket.
pub enum Bus {
    Slcan { io: Box<dyn Io>, pending: Vec<u8> },
    #[cfg(target_os = "linux")]
    Socket(socketcan::Socket),
}

impl Bus {
    /// Open an slcan adapter on `port` at `bitrate`. `listen_only` uses `L` instead of `O`
    /// (the adapter never acknowledges or sends).
    pub fn slcan(port: &str, bitrate: u32, listen_only: bool) -> Result<Bus> {
        let p = serialport::new(port, 115_200).timeout(Duration::from_millis(20)).open()?;
        Self::slcan_on(Box::new(p), bitrate, listen_only)
    }

    pub fn slcan_on<S: Read + Write + Send + 'static>(s: S, bitrate: u32, listen_only: bool) -> Result<Bus> {
        Self::slcan_on_boxed(Box::new(s), bitrate, listen_only)
    }

    fn slcan_on_boxed(mut io: Box<dyn Io>, bitrate: u32, listen_only: bool) -> Result<Bus> {
        let n = SLCAN_RATES.iter().position(|&r| r == bitrate).ok_or_else(|| BusError::Protocol(format!("slcan has no {bitrate} bit/s setting")))?;
        io.write_all(format!("C\rS{n}\r{}\r", if listen_only { "L" } else { "O" }).as_bytes())?;
        io.flush()?;
        Ok(Bus::Slcan { io, pending: Vec::new() })
    }

    #[cfg(target_os = "linux")]
    pub fn socketcan(iface: &str) -> Result<Bus> {
        Ok(Bus::Socket(socketcan::Socket::open(iface)?))
    }

    /// Next frame, or `None` after a short wait with nothing received.
    pub fn recv(&mut self) -> Result<Option<Frame>> {
        match self {
            Bus::Slcan { io, pending } => {
                let mut buf = [0u8; 256];
                for _ in 0..3 {
                    if let Some(i) = pending.iter().position(|&b| b == b'\r') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        let l = String::from_utf8_lossy(&line[..line.len() - 1]).trim().to_string();
                        if let Some(f) = slcan_decode(&l) {
                            return Ok(Some(f));
                        }
                        continue;
                    }
                    match io.read(&mut buf) {
                        Ok(0) => return Err(BusError::Protocol("the adapter closed the connection".into())),
                        Ok(n) => pending.extend(buf[..n].iter().filter(|&&b| b != 7 && b != b'\n')),
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => return Ok(None),
                        Err(e) => return Err(e.into()),
                    }
                }
                Ok(None)
            }
            #[cfg(target_os = "linux")]
            Bus::Socket(s) => s.recv(),
        }
    }

    pub fn send(&mut self, f: &Frame) -> Result<()> {
        match self {
            Bus::Slcan { io, .. } => {
                io.write_all(format!("{}\r", slcan_encode(f)).as_bytes())?;
                io.flush()?;
                Ok(())
            }
            #[cfg(target_os = "linux")]
            Bus::Socket(s) => s.send(f),
        }
    }

    pub fn close(&mut self) {
        if let Bus::Slcan { io, .. } = self {
            let _ = io.write_all(b"C\r");
        }
    }
}

#[cfg(target_os = "linux")]
pub mod socketcan {
    //! Raw SocketCAN (`can0`, `vcan0`, `slcan0`) through libc.
    use super::Frame;
    use crate::{BusError, Result};

    const CAN_EFF_FLAG: u32 = 0x8000_0000;
    const CAN_RTR_FLAG: u32 = 0x4000_0000;

    #[repr(C)]
    #[derive(Default)]
    struct CanFrame {
        can_id: u32,
        len: u8,
        pad: u8,
        res0: u8,
        res1: u8,
        data: [u8; 8],
    }

    pub struct Socket(i32);

    impl Socket {
        pub fn open(iface: &str) -> Result<Socket> {
            if iface.is_empty() || iface.len() >= libc::IFNAMSIZ || !iface.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.') {
                return Err(BusError::Protocol(format!("bad interface name \"{iface}\"")));
            }
            // SAFETY: plain libc calls; every return value is checked and the fd is closed on error.
            unsafe {
                let fd = libc::socket(libc::PF_CAN, libc::SOCK_RAW, libc::CAN_RAW);
                if fd < 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                let name = std::ffi::CString::new(iface).unwrap();
                let idx = libc::if_nametoindex(name.as_ptr());
                if idx == 0 {
                    libc::close(fd);
                    return Err(BusError::Protocol(format!("no CAN interface \"{iface}\" (bring it up with: ip link set {iface} up type can bitrate 500000)")));
                }
                let mut addr: libc::sockaddr_can = std::mem::zeroed();
                addr.can_family = libc::AF_CAN as u16;
                addr.can_ifindex = idx as i32;
                if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_can>() as u32) < 0 {
                    let e = std::io::Error::last_os_error();
                    libc::close(fd);
                    return Err(e.into());
                }
                let tv = libc::timeval { tv_sec: 0, tv_usec: 50_000 };
                libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as *const libc::c_void, std::mem::size_of::<libc::timeval>() as u32);
                Ok(Socket(fd))
            }
        }

        pub fn recv(&mut self) -> Result<Option<Frame>> {
            let mut f = CanFrame::default();
            // SAFETY: reading at most size_of::<CanFrame>() bytes into a repr(C) struct.
            let n = unsafe { libc::read(self.0, &mut f as *mut _ as *mut libc::c_void, std::mem::size_of::<CanFrame>()) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                return if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) { Ok(None) } else { Err(e.into()) };
            }
            Ok(Some(unpack(&f)))
        }

        pub fn send(&mut self, fr: &Frame) -> Result<()> {
            let f = pack(fr);
            // SAFETY: writing a repr(C) struct of the size the kernel expects.
            let n = unsafe { libc::write(self.0, &f as *const _ as *const libc::c_void, std::mem::size_of::<CanFrame>()) };
            if n < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }
    }

    fn pack(fr: &Frame) -> CanFrame {
        let mut f = CanFrame { can_id: fr.id | if fr.extended { CAN_EFF_FLAG } else { 0 } | if fr.rtr { CAN_RTR_FLAG } else { 0 }, len: fr.data.len() as u8, ..Default::default() };
        f.data[..fr.data.len()].copy_from_slice(&fr.data);
        f
    }

    fn unpack(f: &CanFrame) -> Frame {
        let ext = f.can_id & CAN_EFF_FLAG != 0;
        Frame { id: f.can_id & if ext { 0x1fff_ffff } else { 0x7ff }, extended: ext, rtr: f.can_id & CAN_RTR_FLAG != 0, data: f.data[..(f.len as usize).min(8)].to_vec() }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            // SAFETY: closing the fd this struct owns.
            unsafe {
                libc::close(self.0);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn pack_roundtrip_and_missing_interface() {
            let fr = Frame { id: 0x18daf110, extended: true, rtr: false, data: vec![2, 1, 0x0c] };
            assert_eq!(unpack(&pack(&fr)), fr);
            assert_eq!(std::mem::size_of::<CanFrame>(), 16);
            assert!(Socket::open("nosuchcan9").is_err());
            assert!(Socket::open("bad name").is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slcan_lines() {
        let f = Frame::new(0x123, false, &[0xde, 0xad, 0xbe, 0xef]).unwrap();
        assert_eq!(slcan_encode(&f), "t1234DEADBEEF");
        assert_eq!(slcan_decode("t1234DEADBEEF"), Some(f));
        assert_eq!(slcan_decode("T18DAF1103021C00ABCD").unwrap().data, [0x02, 0x1c, 0x00], "timestamp ignored");
        assert!(slcan_decode("r7DF0").unwrap().rtr);
        assert!(slcan_decode("t12").is_none());
        assert!(slcan_decode("x").is_none());
        assert!(Frame::new(0x800, false, &[]).is_err());
        assert!(Frame::new(1, false, &[0; 9]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn slcan_over_a_pty() {
        use serialport::{SerialPort, TTYPort};
        let (mut host, dev) = TTYPort::pair().unwrap();
        host.set_timeout(Duration::from_millis(500)).unwrap();
        let mut bus = Bus::slcan_on(dev, 500_000, false).unwrap();
        let mut b = [0u8; 32];
        let n = host.read(&mut b).unwrap();
        assert_eq!(&b[..n], b"C\rS6\rO\r");
        host.write_all(b"\x07t1232AABB\rT0000ABCD1FF\r").unwrap();
        let mut got = Vec::new();
        for _ in 0..20 {
            if let Some(f) = bus.recv().unwrap() {
                got.push(f);
            }
            if got.len() == 2 {
                break;
            }
        }
        assert_eq!(got[0], Frame::new(0x123, false, &[0xaa, 0xbb]).unwrap());
        assert_eq!(got[1], Frame::new(0xabcd, true, &[0xff]).unwrap());
        bus.send(&Frame::new(0x7df, false, &[2, 1, 0x0c]).unwrap()).unwrap();
        let n = host.read(&mut b).unwrap();
        assert_eq!(&b[..n], b"t7DF302010C\r");
        let _ = host.bytes_to_read();
    }
}
