//! Web search, hidden services and private downloads (ADR 0027).
//!
//! - [`route`]: per-purpose routes (direct, Tor, SOCKS, VPN interface), opt-in
//!   `.onion`/`.i2p`, fail-closed checks and the HTTP client for a route.
//! - [`leak`]: is a route really not exiting from the user's own address?
//! - [`searx`]: SearXNG over its JSON API, and the local instance's settings.
//! - [`reader`]: web pages reduced to their useful content (min, outline,
//!   section, data, query, links, full), with a numbered link list.
//! - [`download`]: reader fetches and resumable downloads, re-routing every redirect hop.
//! - [`magnet`]: magnet links, and their proxy-safe form.
//! - [`bencode`]: `.torrent` files: info-hash, trackers, and UDP trackers removed.
//! - [`tor`]: the app's own Tor (official Expert Bundle, checksum-verified).
//! - [`torrent`]: leech-only torrents through a checksum-verified rqbit.

pub mod bencode;
pub mod download;
pub mod leak;
pub mod magnet;
pub mod reader;
pub mod route;
pub mod searx;
pub mod tor;
pub mod torrent;

pub use route::{Purpose, Resolved, RouteChoice, WebSettings};
