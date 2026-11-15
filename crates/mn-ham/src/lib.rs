//! Ham radio station tools (Phase 10, §3.14.12): Hamlib `rigctld`/`rotctld`
//! network client with a transmit (PTT) watchdog, SGP4 satellite pass
//! prediction with Doppler, Maidenhead locators and great-circle bearings,
//! an ADIF 3 logbook, and NOAA SWPC space-weather parsing.
//!
//! Transmitting needs a licence and is never automated: PTT is held only
//! while the operator keeps pressing, and a watchdog drops it after a
//! maximum time or when the UI stops sending keep-alives.

pub mod adif;
pub mod grid;
pub mod rig;
pub mod sat;
pub mod wx;
