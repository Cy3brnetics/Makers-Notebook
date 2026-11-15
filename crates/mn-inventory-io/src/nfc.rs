//! NFC/RFID tag UIDs (§3.15.8) through any PC/SC reader (ACR122U and
//! similar). The PC/SC library is loaded at run time (`libpcsclite`,
//! `winscard.dll` or the macOS PCSC framework), so the app builds and runs
//! without it; reading then reports that PC/SC is missing.

use std::ffi::{c_char, c_void};

#[cfg(target_os = "linux")]
mod t {
    pub type Long = std::ffi::c_long;
    pub type Dword = std::ffi::c_ulong;
    pub type Ctx = std::ffi::c_long;
    pub const LIB: &[&str] = &["libpcsclite.so.1", "libpcsclite.so"];
    pub const LIST: &[u8] = b"SCardListReaders\0";
    pub const CONNECT: &[u8] = b"SCardConnect\0";
}
#[cfg(windows)]
mod t {
    pub type Long = i32;
    pub type Dword = u32;
    pub type Ctx = usize;
    pub const LIB: &[&str] = &["winscard.dll"];
    pub const LIST: &[u8] = b"SCardListReadersA\0";
    pub const CONNECT: &[u8] = b"SCardConnectA\0";
}
#[cfg(target_os = "macos")]
mod t {
    pub type Long = i32;
    pub type Dword = u32;
    pub type Ctx = i32;
    pub const LIB: &[&str] = &["/System/Library/Frameworks/PCSC.framework/PCSC"];
    pub const LIST: &[u8] = b"SCardListReaders\0";
    pub const CONNECT: &[u8] = b"SCardConnect\0";
}
use t::*;

#[repr(C)]
struct IoRequest {
    protocol: Dword,
    len: Dword,
}

const SCOPE_USER: Dword = 0;
const SHARE_SHARED: Dword = 2;
const PROTO_T0_T1: Dword = 3;
const LEAVE_CARD: Dword = 0;
const NO_READERS: u32 = 0x8010_002E;
const NO_CARD: u32 = 0x8010_000C;
const REMOVED: u32 = 0x8010_0069;
const NO_SERVICE: u32 = 0x8010_001D;

type Establish = unsafe extern "system" fn(Dword, *const c_void, *const c_void, *mut Ctx) -> Long;
type Release = unsafe extern "system" fn(Ctx) -> Long;
type List = unsafe extern "system" fn(Ctx, *const c_char, *mut c_char, *mut Dword) -> Long;
type Connect = unsafe extern "system" fn(Ctx, *const c_char, Dword, Dword, *mut Ctx, *mut Dword) -> Long;
type Transmit = unsafe extern "system" fn(Ctx, *const IoRequest, *const u8, Dword, *mut IoRequest, *mut u8, *mut Dword) -> Long;
type Disconnect = unsafe extern "system" fn(Ctx, Dword) -> Long;

/// Explain a PC/SC status code.
pub fn explain(code: u32) -> String {
    match code {
        NO_READERS => "no NFC reader connected".into(),
        NO_CARD | REMOVED => "no tag on the reader".into(),
        NO_SERVICE => "the PC/SC service is not running (start pcscd)".into(),
        c => format!("PC/SC error 0x{c:08X}"),
    }
}

/// UID bytes from a GET DATA response (`UID… 90 00`).
pub fn uid_from_response(r: &[u8]) -> Result<String, String> {
    if r.len() < 3 || r[r.len() - 2..] != [0x90, 0x00] {
        return Err(format!("the reader refused GET UID ({:02X?})", r));
    }
    Ok(r[..r.len() - 2].iter().map(|b| format!("{b:02X}")).collect())
}

/// Readers from a PC/SC multi-string (NUL-separated, double NUL at the end).
pub fn split_readers(buf: &[u8]) -> Vec<String> {
    buf.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
}

/// Read the UID of the tag on the first reader that has one.
pub fn read_uid() -> Result<(String, String), String> {
    let lib = LIB.iter().find_map(|p| unsafe { libloading::Library::new(p).ok() }).ok_or("PC/SC is not installed (Linux: install pcsc-lite and start pcscd)")?;
    unsafe {
        let est: libloading::Symbol<Establish> = lib.get(b"SCardEstablishContext\0").map_err(|e| e.to_string())?;
        let rel: libloading::Symbol<Release> = lib.get(b"SCardReleaseContext\0").map_err(|e| e.to_string())?;
        let list: libloading::Symbol<List> = lib.get(LIST).map_err(|e| e.to_string())?;
        let connect: libloading::Symbol<Connect> = lib.get(CONNECT).map_err(|e| e.to_string())?;
        let transmit: libloading::Symbol<Transmit> = lib.get(b"SCardTransmit\0").map_err(|e| e.to_string())?;
        let disc: libloading::Symbol<Disconnect> = lib.get(b"SCardDisconnect\0").map_err(|e| e.to_string())?;
        let code = |r: Long| r as u32;
        let mut ctx: Ctx = 0;
        let r = est(SCOPE_USER, std::ptr::null(), std::ptr::null(), &mut ctx);
        if r != 0 {
            return Err(explain(code(r)));
        }
        let result = (|| {
            let mut n: Dword = 0;
            let r = list(ctx, std::ptr::null(), std::ptr::null_mut(), &mut n);
            if r != 0 {
                return Err(explain(code(r)));
            }
            let mut buf = vec![0u8; n as usize];
            let r = list(ctx, std::ptr::null(), buf.as_mut_ptr() as *mut c_char, &mut n);
            if r != 0 {
                return Err(explain(code(r)));
            }
            let readers = split_readers(&buf);
            let mut last = explain(NO_READERS);
            for name in readers {
                let c = std::ffi::CString::new(name.clone()).map_err(|e| e.to_string())?;
                let (mut card, mut proto): (Ctx, Dword) = (0, 0);
                let r = connect(ctx, c.as_ptr(), SHARE_SHARED, PROTO_T0_T1, &mut card, &mut proto);
                if r != 0 {
                    last = explain(code(r));
                    continue;
                }
                let send = IoRequest { protocol: proto, len: std::mem::size_of::<IoRequest>() as Dword };
                let apdu = [0xFFu8, 0xCA, 0x00, 0x00, 0x00];
                let mut out = [0u8; 64];
                let mut olen: Dword = out.len() as Dword;
                let r = transmit(card, &send, apdu.as_ptr(), apdu.len() as Dword, std::ptr::null_mut(), out.as_mut_ptr(), &mut olen);
                disc(card, LEAVE_CARD);
                if r != 0 {
                    last = explain(code(r));
                    continue;
                }
                return uid_from_response(&out[..olen as usize]).map(|u| (u, name));
            }
            Err(last)
        })();
        rel(ctx);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_and_errors() {
        assert_eq!(uid_from_response(&[0x04, 0xA2, 0xB3, 0xC4, 0x90, 0x00]).unwrap(), "04A2B3C4");
        assert!(uid_from_response(&[0x63, 0x00]).is_err());
        assert_eq!(split_readers(b"ACS ACR122U 00 00\0Other\0\0"), vec!["ACS ACR122U 00 00", "Other"]);
        assert_eq!(explain(0x8010_002E), "no NFC reader connected");
    }

    /// Talks to the real PC/SC stack: with no reader it must fail cleanly, not crash.
    #[test]
    #[ignore = "needs PC/SC (and a reader with a tag to succeed)"]
    fn real_reader() {
        match read_uid() {
            Ok((uid, reader)) => println!("{reader}: {uid}"),
            Err(e) => println!("no tag: {e}"),
        }
    }
}
