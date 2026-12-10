//! Phase 9 stockroom engine (spec `roadmap-detailed.md` §3.15, §4.2.5).
//!
//! L1 hard logic: no AI, no network. One SQLite database holds parts,
//! storage locations, stock lots, an append-only ledger, reservations,
//! builds, scrap, audits and spools. Every quantity change goes through the
//! ledger in the same transaction, so `sum(ledger) == sum(lots)` per part.
//!
//! Location (ADR 0008): one stockroom per user in the app data dir by
//! default, because a maker's drawers are shared by all projects. A project
//! can opt into its own `.maker/inventory.db`.

// `!(x > 0.0)` is deliberate throughout: it also rejects NaN from the UI.
#![allow(clippy::neg_cmp_op_on_partial_ord)]

pub mod alt;
pub mod audit;
pub mod bom;
pub mod build;
pub mod calc;
pub mod db;
pub mod ingest;
pub mod label;
pub mod msl;
pub mod spool;
pub mod value;
pub mod webhook;

pub use db::{Event, EventKind, Grid, Inventory, InvError, Location, LocationInput, Lot, LotInput, Part, PartFilter, PartInput, StockRow};

pub type Result<T> = std::result::Result<T, InvError>;
pub mod purchase;
