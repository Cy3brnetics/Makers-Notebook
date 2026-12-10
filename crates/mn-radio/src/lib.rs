//! Radio programmer (Phase 10, §3.14.8): a vendor-neutral codeplug
//! (`.maker-radio-codeplug.json`), CHIRP CSV in and out, radio capability
//! profiles for migration checks, and a read-only Quansheng UV-K5 cable
//! reader. Writing to radios is not implemented (see ADR 0016).

pub mod chirp;
pub mod codeplug;
pub mod bf17pro;
pub mod uvk5;
