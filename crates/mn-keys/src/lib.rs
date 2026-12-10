//! Project keys (ADR 0028): sign commits, tags, release files and project
//! snapshots with OpenSSH SSHSIG; trust through `.maker/allowed_signers` and
//! contacts; encrypt files for people with age; find plain-text secrets; and
//! make share codes for code-protected peer-to-peer sharing.

pub mod contacts;
pub mod crypt;
pub mod manifest;
pub mod scan;
pub mod sign;
pub mod words;

pub use ssh_key::{self, LineEnding, PrivateKey, PublicKey};
pub use zeroize::Zeroizing;

/// Project-relative location of the trust file.
pub const ALLOWED_SIGNERS: &str = ".maker/allowed_signers";

fn civil(secs: u64) -> (i64, u32, u32, u64) {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d, secs % 86_400)
}

/// `2026-11-18T23:05:01Z`
pub fn utc(secs: u64) -> String {
    let (y, m, d, s) = civil(secs);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// `20261118-230501Z`, for file names.
pub fn stamp(secs: u64) -> String {
    let (y, m, d, s) = civil(secs);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn utc_dates() {
        assert_eq!(super::utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::utc(1_795_050_301), "2026-11-19T01:05:01Z");
        assert_eq!(super::stamp(951_782_400), "20000229-000000Z");
    }
}
