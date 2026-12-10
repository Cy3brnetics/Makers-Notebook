//! Schema, parts, locations, lots, the ledger, search and events.

use crate::value::{self, Quantity};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum InvError {
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("not enough stock: {0}")]
    Insufficient(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub(crate) fn invalid<T>(m: impl Into<String>) -> crate::Result<T> {
    Err(InvError::Invalid(m.into()))
}

const SCHEMA_VERSION: i32 = 5;

/// v2: spools can be linked to an external system (Spoolman).
const SCHEMA_V2: &str = "ALTER TABLE spools ADD COLUMN external_id TEXT; CREATE UNIQUE INDEX spools_external ON spools(external_id);";

const SCHEMA_V1: &str = "
CREATE TABLE parts (
    id INTEGER PRIMARY KEY,
    sku TEXT NOT NULL UNIQUE COLLATE NOCASE,
    mpn TEXT,
    manufacturer TEXT,
    name TEXT NOT NULL,
    category TEXT NOT NULL,
    package TEXT,
    description TEXT,
    datasheet_url TEXT,
    lifecycle TEXT NOT NULL DEFAULT 'active',
    unit_cost REAL,
    min_stock REAL NOT NULL DEFAULT 0,
    msl TEXT,
    value_text TEXT,
    value_num REAL,
    value_unit TEXT,
    tolerance_pct REAL,
    voltage_v REAL,
    power_w REAL,
    dielectric TEXT,
    thread TEXT,
    length_mm REAL,
    pin_group TEXT,
    params TEXT NOT NULL DEFAULT '{}',
    created_ms INTEGER NOT NULL
);
CREATE INDEX parts_mpn ON parts(mpn COLLATE NOCASE);
CREATE INDEX parts_param ON parts(category, package, value_unit, value_num);
CREATE VIRTUAL TABLE parts_fts USING fts5(sku, mpn, name, description, value_text, tokenize='trigram');

CREATE TABLE locations (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL DEFAULT 'bin',
    grid_x INTEGER, grid_y INTEGER, grid_w INTEGER, grid_h INTEGER, height_u INTEGER,
    plate_w INTEGER, plate_h INTEGER,
    led_index INTEGER,
    label TEXT
);

CREATE TABLE lots (
    id INTEGER PRIMARY KEY,
    part_id INTEGER NOT NULL REFERENCES parts(id) ON DELETE CASCADE,
    location_id INTEGER REFERENCES locations(id) ON DELETE SET NULL,
    quantity REAL NOT NULL,
    unit_cost REAL,
    lot_code TEXT,
    date_code TEXT,
    distributor TEXT,
    order_id TEXT,
    received_ms INTEGER NOT NULL,
    opened_ms INTEGER,
    exposure_ms INTEGER NOT NULL DEFAULT 0,
    expires_ms INTEGER
);
CREATE INDEX lots_part ON lots(part_id, received_ms);

CREATE TABLE ledger (
    id INTEGER PRIMARY KEY,
    part_id INTEGER NOT NULL REFERENCES parts(id) ON DELETE CASCADE,
    lot_id INTEGER,
    delta REAL NOT NULL,
    balance REAL NOT NULL,
    reason TEXT NOT NULL,
    project TEXT,
    ts_ms INTEGER NOT NULL
);
CREATE INDEX ledger_part ON ledger(part_id, ts_ms);

CREATE TABLE reservations (
    project TEXT NOT NULL,
    part_id INTEGER NOT NULL REFERENCES parts(id) ON DELETE CASCADE,
    quantity REAL NOT NULL,
    ts_ms INTEGER NOT NULL,
    PRIMARY KEY (project, part_id)
);

CREATE TABLE builds (
    id INTEGER PRIMARY KEY,
    project TEXT NOT NULL,
    bom TEXT NOT NULL,
    variant TEXT,
    units INTEGER NOT NULL,
    status TEXT NOT NULL,
    lines TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
);

CREATE TABLE scrap (
    id INTEGER PRIMARY KEY,
    part_id INTEGER NOT NULL REFERENCES parts(id) ON DELETE CASCADE,
    quantity REAL NOT NULL,
    cause TEXT NOT NULL,
    note TEXT,
    project TEXT,
    cost REAL NOT NULL DEFAULT 0,
    ts_ms INTEGER NOT NULL
);

CREATE TABLE bakes (
    id INTEGER PRIMARY KEY,
    lot_id INTEGER NOT NULL REFERENCES lots(id) ON DELETE CASCADE,
    temp_c REAL NOT NULL,
    hours REAL NOT NULL,
    ts_ms INTEGER NOT NULL
);

CREATE TABLE audits (
    id INTEGER PRIMARY KEY,
    scope TEXT NOT NULL,
    status TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    finished_ms INTEGER
);
CREATE TABLE audit_lines (
    audit_id INTEGER NOT NULL REFERENCES audits(id) ON DELETE CASCADE,
    lot_id INTEGER NOT NULL,
    expected REAL NOT NULL,
    counted REAL,
    PRIMARY KEY (audit_id, lot_id)
);

CREATE TABLE spools (
    id INTEGER PRIMARY KEY,
    material TEXT NOT NULL,
    brand TEXT,
    color_name TEXT,
    color_hex TEXT,
    diameter_mm REAL NOT NULL DEFAULT 1.75,
    initial_g REAL NOT NULL,
    remaining_g REAL NOT NULL,
    tare_g REAL,
    nfc_uid TEXT UNIQUE,
    location_id INTEGER REFERENCES locations(id) ON DELETE SET NULL,
    slot TEXT,
    created_ms INTEGER NOT NULL
);

CREATE TABLE webhooks (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL,
    secret TEXT NOT NULL,
    events TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1
);
";

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

fn system_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Inventory {
    pub(crate) conn: Connection,
    pub(crate) clock: Clock,
    pub(crate) events: Vec<Event>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    StockChanged,
    LowStockAlert,
    BomReserved,
    PartScanned,
    SpoolDepleted,
    CycleCountMismatch,
}

impl EventKind {
    /// Wire name (§4.2.6).
    pub fn wire(self) -> &'static str {
        match self {
            EventKind::StockChanged => "inventory.stock_changed",
            EventKind::LowStockAlert => "inventory.low_stock_alert",
            EventKind::BomReserved => "inventory.bom_reserved",
            EventKind::PartScanned => "inventory.part_scanned",
            EventKind::SpoolDepleted => "inventory.spool_depleted",
            EventKind::CycleCountMismatch => "inventory.cycle_count_mismatch",
        }
    }
}

/// Emitted by mutations; the app drains them with [`Inventory::take_events`]
/// and forwards them to the event bus and webhooks.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    pub kind: EventKind,
    pub ts_ms: i64,
    pub sku: String,
    pub mpn: Option<String>,
    pub previous_quantity: Option<f64>,
    pub new_quantity: f64,
    pub delta: Option<f64>,
    pub trigger_source: String,
    pub location_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PartInput {
    pub sku: String,
    #[serde(default)]
    pub mpn: Option<String>,
    #[serde(default)]
    pub manufacturer: Option<String>,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub datasheet_url: Option<String>,
    /// active | nrnd | eol | obsolete
    #[serde(default)]
    pub lifecycle: Option<String>,
    #[serde(default)]
    pub unit_cost: Option<f64>,
    #[serde(default)]
    pub min_stock: Option<f64>,
    /// JEDEC level: `1`, `2`, `2a`, `3`, `4`, `5`, `5a`, `6`.
    #[serde(default)]
    pub msl: Option<String>,
    /// Engineering value text (`4k7`, `100nF`); parsed with the category's default unit.
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub tolerance_pct: Option<f64>,
    #[serde(default)]
    pub voltage_v: Option<f64>,
    #[serde(default)]
    pub power_w: Option<f64>,
    #[serde(default)]
    pub dielectric: Option<String>,
    /// Fastener designation (`M3x8`); fills thread and length.
    #[serde(default)]
    pub fastener: Option<String>,
    /// Parts with the same group are declared pin-compatible by the user.
    #[serde(default)]
    pub pin_group: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub id: i64,
    pub sku: String,
    pub mpn: Option<String>,
    pub manufacturer: Option<String>,
    pub name: String,
    pub category: String,
    pub package: Option<String>,
    pub description: Option<String>,
    pub datasheet_url: Option<String>,
    pub lifecycle: String,
    pub unit_cost: Option<f64>,
    pub min_stock: f64,
    pub msl: Option<String>,
    pub value_text: Option<String>,
    pub value: Option<f64>,
    pub unit: Option<String>,
    pub tolerance_pct: Option<f64>,
    pub voltage_v: Option<f64>,
    pub power_w: Option<f64>,
    pub dielectric: Option<String>,
    pub thread: Option<String>,
    pub length_mm: Option<f64>,
    pub pin_group: Option<String>,
    pub params: Value,
}

const PART_COLS: &str = "id, sku, mpn, manufacturer, name, category, package, description, datasheet_url, lifecycle, unit_cost, min_stock, msl, value_text, value_num, value_unit, tolerance_pct, voltage_v, power_w, dielectric, thread, length_mm, pin_group, params";

fn part_row(r: &Row) -> rusqlite::Result<Part> {
    Ok(Part {
        id: r.get(0)?,
        sku: r.get(1)?,
        mpn: r.get(2)?,
        manufacturer: r.get(3)?,
        name: r.get(4)?,
        category: r.get(5)?,
        package: r.get(6)?,
        description: r.get(7)?,
        datasheet_url: r.get(8)?,
        lifecycle: r.get(9)?,
        unit_cost: r.get(10)?,
        min_stock: r.get(11)?,
        msl: r.get(12)?,
        value_text: r.get(13)?,
        value: r.get(14)?,
        unit: r.get(15)?,
        tolerance_pct: r.get(16)?,
        voltage_v: r.get(17)?,
        power_w: r.get(18)?,
        dielectric: r.get(19)?,
        thread: r.get(20)?,
        length_mm: r.get(21)?,
        pin_group: r.get(22)?,
        params: serde_json::from_str(&r.get::<_, String>(23)?).unwrap_or(Value::Object(Default::default())),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    /// Position on the parent baseplate, in 42 mm units, from 0.
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    /// Bin height in 7 mm units.
    #[serde(default)]
    pub height_u: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LocationInput {
    /// `Lab/Rack A/Drawer 03/Plate/C2`: parents are created as needed.
    pub path: String,
    /// room | rack | cabinet | drawer | baseplate | bin | reel | box
    #[serde(default)]
    pub kind: Option<String>,
    /// Bin placement on its parent baseplate.
    #[serde(default)]
    pub grid: Option<Grid>,
    /// Baseplate size in 42 mm units (`kind = baseplate`).
    #[serde(default)]
    pub plate: Option<(i64, i64)>,
    #[serde(default)]
    pub led_index: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Location {
    pub id: i64,
    pub path: String,
    pub kind: String,
    pub grid: Option<Grid>,
    pub plate: Option<(i64, i64)>,
    pub led_index: Option<i64>,
    pub label: Option<String>,
}

const LOC_COLS: &str = "id, path, kind, grid_x, grid_y, grid_w, grid_h, height_u, plate_w, plate_h, led_index, label";

fn loc_row(r: &Row) -> rusqlite::Result<Location> {
    let grid = match (r.get::<_, Option<i64>>(3)?, r.get::<_, Option<i64>>(4)?, r.get::<_, Option<i64>>(5)?, r.get::<_, Option<i64>>(6)?) {
        (Some(x), Some(y), Some(w), Some(h)) => Some(Grid { x, y, w, h, height_u: r.get(7)? }),
        _ => None,
    };
    let plate = match (r.get::<_, Option<i64>>(8)?, r.get::<_, Option<i64>>(9)?) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    };
    Ok(Location { id: r.get(0)?, path: r.get(1)?, kind: r.get(2)?, grid, plate, led_index: r.get(10)?, label: r.get(11)? })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LotInput {
    pub sku: String,
    pub quantity: f64,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub unit_cost: Option<f64>,
    #[serde(default)]
    pub lot_code: Option<String>,
    #[serde(default)]
    pub date_code: Option<String>,
    #[serde(default)]
    pub distributor: Option<String>,
    #[serde(default)]
    pub order_id: Option<String>,
    #[serde(default)]
    pub expires_ms: Option<i64>,
    /// Moisture barrier bag already open (MSL clock running from receipt).
    #[serde(default)]
    pub opened: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Lot {
    pub id: i64,
    pub part_id: i64,
    pub sku: String,
    pub location: Option<String>,
    pub quantity: f64,
    pub unit_cost: Option<f64>,
    pub lot_code: Option<String>,
    pub date_code: Option<String>,
    pub distributor: Option<String>,
    pub order_id: Option<String>,
    pub received_ms: i64,
    pub opened_ms: Option<i64>,
    pub exposure_ms: i64,
    pub expires_ms: Option<i64>,
}

const LOT_SELECT: &str = "SELECT l.id, l.part_id, p.sku, loc.path, l.quantity, l.unit_cost, l.lot_code, l.date_code, l.distributor, l.order_id, l.received_ms, l.opened_ms, l.exposure_ms, l.expires_ms FROM lots l JOIN parts p ON p.id = l.part_id LEFT JOIN locations loc ON loc.id = l.location_id";

pub(crate) fn lot_row(r: &Row) -> rusqlite::Result<Lot> {
    Ok(Lot {
        id: r.get(0)?,
        part_id: r.get(1)?,
        sku: r.get(2)?,
        location: r.get(3)?,
        quantity: r.get(4)?,
        unit_cost: r.get(5)?,
        lot_code: r.get(6)?,
        date_code: r.get(7)?,
        distributor: r.get(8)?,
        order_id: r.get(9)?,
        received_ms: r.get(10)?,
        opened_ms: r.get(11)?,
        exposure_ms: r.get(12)?,
        expires_ms: r.get(13)?,
    })
}

/// One row of the stock view.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StockRow {
    pub part: Part,
    pub on_hand: f64,
    pub reserved: f64,
    pub available: f64,
    pub locations: Vec<String>,
    pub low: bool,
}

/// Parametric search. Every set field must match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PartFilter {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub package: Option<String>,
    #[serde(default)]
    pub min_voltage: Option<f64>,
    #[serde(default)]
    pub max_tolerance: Option<f64>,
    #[serde(default)]
    pub min_power: Option<f64>,
    #[serde(default)]
    pub dielectric: Option<String>,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default)]
    pub length_mm: Option<f64>,
    #[serde(default)]
    pub in_stock: bool,
}

const PACKAGES: &str = r"(?i)^(01005|0201|0402|0603|0805|1206|1210|1812|2010|2512|sot-?23(-\d)?|sot-?223|sot-?89|sod-?\d+|soic-?\d+|ssop-?\d+|tssop-?\d+|msop-?\d+|qfn-?\d+|dfn-?\d+|lqfp-?\d+|tqfp-?\d+|qfp-?\d+|bga-?\d+|dip-?\d+|to-?\d+|sma|smb|smc)$";

/// Parse `10uF 0805 X7R >=25V 10%` into a filter. Unrecognised words become free text.
pub fn parse_filter(q: &str) -> PartFilter {
    let pkg = regex::Regex::new(PACKAGES).expect("static");
    let mut f = PartFilter::default();
    let mut text = Vec::new();
    for tok in q.split_whitespace() {
        let t = tok.trim_matches(',');
        if let Some(rest) = t.strip_prefix(">=").or_else(|| t.strip_prefix('≥')) {
            if let Some(qv) = value::parse(rest) {
                match qv.unit {
                    Some("V") => f.min_voltage = Some(qv.value),
                    Some("W") => f.min_power = Some(qv.value),
                    _ => text.push(t),
                }
                continue;
            }
        }
        if let Some(p) = t.strip_suffix('%') {
            if let Ok(v) = p.trim_start_matches(['±', '+']).parse::<f64>() {
                f.max_tolerance = Some(v);
                continue;
            }
        }
        if pkg.is_match(t) {
            f.package = Some(t.to_uppercase());
            continue;
        }
        if value::dielectric_rank(t).is_some() {
            f.dielectric = Some(t.to_uppercase());
            continue;
        }
        if let Some(fa) = value::parse_fastener(t) {
            f.thread = Some(fa.thread);
            f.length_mm = fa.length_mm;
            continue;
        }
        if let Some(qv) = value::parse(t) {
            if let Some(u) = qv.unit {
                if u == "V" {
                    f.min_voltage = Some(qv.value);
                } else if u == "W" {
                    f.min_power = Some(qv.value);
                } else {
                    f.value = Some(qv.value);
                    f.unit = Some(u.to_string());
                }
                continue;
            }
            // A bare `100n` or `4k7` (but not a plain number, which is likely text).
            if t.chars().any(|c| c.is_alphabetic()) {
                f.value = Some(qv.value);
                continue;
            }
        }
        text.push(t);
    }
    if !text.is_empty() {
        f.text = Some(text.join(" "));
    }
    f
}

fn norm(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

impl Inventory {
    pub fn open(path: &Path) -> crate::Result<Self> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn in_memory() -> crate::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> crate::Result<Self> {
        mn_sqlite::tune(&conn)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        let v: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return invalid(format!("inventory database schema {v} is newer than this app ({SCHEMA_VERSION})"));
        }
        if v < 1 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V1} PRAGMA user_version = 1; COMMIT;"))?;
        }
        let v: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v < 2 {
            conn.execute_batch(&format!("BEGIN; {SCHEMA_V2} PRAGMA user_version = 2; COMMIT;"))?;
        }
        if v < 3 {
            conn.execute_batch("BEGIN;
                CREATE TABLE inventree_links (
                    part_id INTEGER PRIMARY KEY REFERENCES parts(id) ON DELETE CASCADE,
                    site TEXT, pk INTEGER NOT NULL, UNIQUE(site, pk)
                );
                INSERT INTO inventree_links(part_id, pk)
                    SELECT id, json_extract(params, '$.inventree_pk') FROM parts
                    WHERE json_type(params, '$.inventree_pk') = 'integer';
                PRAGMA user_version = 3; COMMIT;")?;
        }
        if v < 4 {
            conn.execute_batch("BEGIN;
                CREATE TABLE purchase_drafts (
                    id TEXT PRIMARY KEY, site TEXT NOT NULL, supplier INTEGER NOT NULL,
                    lines TEXT NOT NULL, status TEXT NOT NULL, detail TEXT NOT NULL DEFAULT ''
                );
                CREATE UNIQUE INDEX open_supplier_draft ON purchase_drafts(site, supplier) WHERE status='draft';
                PRAGMA user_version = 4; COMMIT;")?;
        }
        if v < 5 {
            conn.execute_batch("BEGIN;
                CREATE TABLE erp_links (
                    site TEXT NOT NULL, external_id TEXT NOT NULL,
                    part_id INTEGER UNIQUE NOT NULL REFERENCES parts(id) ON DELETE CASCADE,
                    PRIMARY KEY(site, external_id)
                );
                PRAGMA user_version = 5; COMMIT;")?;
        }
        Ok(Self { conn, clock: Arc::new(system_ms), events: Vec::new() })
    }

    /// Replace the clock (tests).
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn schema_version(&self) -> crate::Result<i32> {
        Ok(self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    // ------------------------------------------------------------- parts

    fn part_values(&self, p: &PartInput) -> crate::Result<(Option<Quantity>, Option<value::Fastener>)> {
        let q = match norm(p.value.clone()) {
            Some(v) => Some(value::parse_for(&p.category, &v).ok_or_else(|| InvError::Invalid(format!("cannot read the value '{v}'")))?),
            None => None,
        };
        let f = match norm(p.fastener.clone()) {
            Some(v) => Some(value::parse_fastener(&v).ok_or_else(|| InvError::Invalid(format!("cannot read the fastener '{v}'")))?),
            None => None,
        };
        Ok((q, f))
    }

    /// Insert or update by SKU. Returns the part.
    pub fn upsert_part(&mut self, p: &PartInput) -> crate::Result<Part> {
        let sku = p.sku.trim();
        if sku.is_empty() || sku.len() > 80 || sku.contains(['(', ')', '\n']) {
            return invalid(format!("'{sku}' is not a valid SKU (1-80 characters, no parentheses)"));
        }
        if p.name.trim().is_empty() || p.category.trim().is_empty() {
            return invalid("name and category are required");
        }
        let lifecycle = norm(p.lifecycle.clone()).unwrap_or_else(|| "active".into()).to_lowercase();
        if !["active", "nrnd", "eol", "obsolete"].contains(&lifecycle.as_str()) {
            return invalid(format!("unknown lifecycle '{lifecycle}' (active, nrnd, eol, obsolete)"));
        }
        if let Some(m) = &p.msl {
            if crate::msl::floor_life_hours(m).is_none() {
                return invalid(format!("unknown MSL level '{m}'"));
            }
        }
        let (q, f) = self.part_values(p)?;
        let params = p.params.clone().unwrap_or(Value::Object(Default::default()));
        let now = self.now();
        let tx = self.conn.savepoint()?;
        tx.execute(
            "INSERT INTO parts (sku, mpn, manufacturer, name, category, package, description, datasheet_url, lifecycle, unit_cost, min_stock, msl,
                value_text, value_num, value_unit, tolerance_pct, voltage_v, power_w, dielectric, thread, length_mm, pin_group, params, created_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)
             ON CONFLICT(sku) DO UPDATE SET mpn=?2, manufacturer=?3, name=?4, category=?5, package=?6, description=?7, datasheet_url=?8,
                lifecycle=?9, unit_cost=?10, min_stock=?11, msl=?12, value_text=?13, value_num=?14, value_unit=?15, tolerance_pct=?16,
                voltage_v=?17, power_w=?18, dielectric=?19, thread=?20, length_mm=?21, pin_group=?22, params=?23",
            params![
                sku,
                norm(p.mpn.clone()),
                norm(p.manufacturer.clone()),
                p.name.trim(),
                p.category.trim(),
                norm(p.package.clone()).map(|s| s.to_uppercase()),
                norm(p.description.clone()),
                norm(p.datasheet_url.clone()),
                lifecycle,
                p.unit_cost,
                p.min_stock.unwrap_or(0.0),
                norm(p.msl.clone()).map(|s| s.to_lowercase()),
                norm(p.value.clone()),
                q.map(|q| q.value),
                q.and_then(|q| q.unit),
                p.tolerance_pct,
                p.voltage_v,
                p.power_w,
                norm(p.dielectric.clone()).map(|s| s.to_uppercase()),
                f.as_ref().map(|f| f.thread.clone()),
                f.as_ref().and_then(|f| f.length_mm),
                norm(p.pin_group.clone()),
                params.to_string(),
                now,
            ],
        )?;
        let id: i64 = tx.query_row("SELECT id FROM parts WHERE sku = ?1", [sku], |r| r.get(0))?;
        tx.execute("DELETE FROM parts_fts WHERE rowid = ?1", [id])?;
        tx.execute(
            "INSERT INTO parts_fts (rowid, sku, mpn, name, description, value_text) VALUES (?1,?2,?3,?4,?5,?6)",
            params![id, sku, norm(p.mpn.clone()).unwrap_or_default(), p.name.trim(), norm(p.description.clone()).unwrap_or_default(), norm(p.value.clone()).unwrap_or_default()],
        )?;
        tx.commit()?;
        self.part_by_id(id)
    }

    pub fn part_by_id(&self, id: i64) -> crate::Result<Part> {
        self.conn
            .query_row(&format!("SELECT {PART_COLS} FROM parts WHERE id = ?1"), [id], part_row)
            .optional()?
            .ok_or_else(|| InvError::NotFound(format!("no part #{id}")))
    }

    pub fn part(&self, sku: &str) -> crate::Result<Part> {
        self.find_part(sku)?.ok_or_else(|| InvError::NotFound(format!("unknown SKU '{sku}'")))
    }

    pub fn find_part(&self, sku: &str) -> crate::Result<Option<Part>> {
        Ok(self.conn.query_row(&format!("SELECT {PART_COLS} FROM parts WHERE sku = ?1"), [sku.trim()], part_row).optional()?)
    }

    pub fn find_by_mpn(&self, mpn: &str) -> crate::Result<Option<Part>> {
        Ok(self.conn.query_row(&format!("SELECT {PART_COLS} FROM parts WHERE mpn = ?1 COLLATE NOCASE LIMIT 1"), [mpn.trim()], part_row).optional()?)
    }

    /// Delete a part with no stock and no history.
    pub fn delete_part(&mut self, sku: &str) -> crate::Result<()> {
        let p = self.part(sku)?;
        let refs: i64 = self.conn.query_row("SELECT (SELECT count(*) FROM lots WHERE part_id=?1) + (SELECT count(*) FROM ledger WHERE part_id=?1)", [p.id], |r| r.get(0))?;
        if refs > 0 {
            return invalid(format!("{sku} has stock or history; set its lifecycle to obsolete instead"));
        }
        self.conn.execute("DELETE FROM parts_fts WHERE rowid = ?1", [p.id])?;
        self.conn.execute("DELETE FROM parts WHERE id = ?1", [p.id])?;
        Ok(())
    }

    /// Parametric search (§3.15.2).
    pub fn search(&self, f: &PartFilter, limit: usize) -> crate::Result<Vec<StockRow>> {
        let mut sql = format!("SELECT {PART_COLS} FROM parts WHERE 1=1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        let mut push = |clause: &str, v: rusqlite::types::Value, sql: &mut String| {
            args.push(v);
            sql.push_str(&clause.replace('?', &format!("?{}", args.len())));
        };
        if let Some(t) = f.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            if t.chars().count() >= 3 {
                let q = format!("\"{}\"", t.replace('"', "\"\""));
                push(" AND id IN (SELECT rowid FROM parts_fts WHERE parts_fts MATCH ?)", q.into(), &mut sql);
            } else {
                // Too short for trigrams: every `?` in the clause becomes the same parameter.
                let like = format!("%{}%", t.replace('%', ""));
                push(" AND (sku LIKE ? OR name LIKE ? OR mpn LIKE ?)", like.into(), &mut sql);
            }
        }
        if let Some(c) = &f.category {
            push(" AND category LIKE ?", format!("%{c}%").into(), &mut sql);
        }
        if let Some(p) = &f.package {
            push(" AND package = ? COLLATE NOCASE", p.clone().into(), &mut sql);
        }
        if let Some(v) = f.value {
            push(" AND value_num BETWEEN ? ", (v * 0.995).into(), &mut sql);
            push(" AND ?", (v * 1.005).into(), &mut sql);
        }
        if let Some(u) = &f.unit {
            push(" AND value_unit = ?", u.clone().into(), &mut sql);
        }
        if let Some(v) = f.min_voltage {
            push(" AND voltage_v >= ?", v.into(), &mut sql);
        }
        if let Some(t) = f.max_tolerance {
            push(" AND tolerance_pct <= ?", t.into(), &mut sql);
        }
        if let Some(w) = f.min_power {
            push(" AND power_w >= ?", w.into(), &mut sql);
        }
        if let Some(d) = &f.dielectric {
            push(" AND dielectric = ? COLLATE NOCASE", d.clone().into(), &mut sql);
        }
        if let Some(t) = &f.thread {
            push(" AND thread = ? COLLATE NOCASE", t.clone().into(), &mut sql);
        }
        if let Some(l) = f.length_mm {
            push(" AND abs(length_mm - ?) < 0.01", l.into(), &mut sql);
        }
        sql.push_str(" ORDER BY sku");
        let parts: Vec<Part> = {
            let mut st = self.conn.prepare(&sql)?;
            let rows = st.query_map(rusqlite::params_from_iter(args.iter()), part_row)?;
            rows.collect::<Result<_, _>>()?
        };
        let mut out = Vec::new();
        for p in parts {
            let row = self.stock_row(p)?;
            if f.in_stock && row.available <= 0.0 {
                continue;
            }
            out.push(row);
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn on_hand(&self, part_id: i64) -> crate::Result<f64> {
        Ok(self.conn.query_row("SELECT coalesce(sum(quantity), 0) FROM lots WHERE part_id = ?1", [part_id], |r| r.get(0))?)
    }

    pub fn reserved(&self, part_id: i64, except_project: Option<&str>) -> crate::Result<f64> {
        Ok(self.conn.query_row(
            "SELECT coalesce(sum(quantity), 0) FROM reservations WHERE part_id = ?1 AND (?2 IS NULL OR project <> ?2)",
            params![part_id, except_project],
            |r| r.get(0),
        )?)
    }

    pub fn stock_row(&self, part: Part) -> crate::Result<StockRow> {
        let on_hand = self.on_hand(part.id)?;
        let reserved = self.reserved(part.id, None)?;
        let mut st = self.conn.prepare("SELECT DISTINCT loc.path FROM lots l JOIN locations loc ON loc.id = l.location_id WHERE l.part_id = ?1 AND l.quantity > 0 ORDER BY loc.path")?;
        let locations = st.query_map([part.id], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        let low = part.min_stock > 0.0 && on_hand < part.min_stock;
        Ok(StockRow { available: on_hand - reserved, on_hand, reserved, locations, low, part })
    }

    pub fn stock(&self, sku: &str) -> crate::Result<StockRow> {
        let p = self.part(sku)?;
        self.stock_row(p)
    }

    // --------------------------------------------------------- locations

    /// Create a location and any missing parents. Updates an existing one.
    pub fn upsert_location(&mut self, l: &LocationInput) -> crate::Result<Location> {
        let path = normalize_path(&l.path)?;
        let segments: Vec<&str> = path.split('/').collect();
        let kind = norm(l.kind.clone()).unwrap_or_else(|| if l.plate.is_some() { "baseplate".into() } else { "bin".into() });
        if let Some(g) = &l.grid {
            if g.x < 0 || g.y < 0 || g.w < 1 || g.h < 1 || g.height_u.is_some_and(|u| !(1..=20).contains(&u)) {
                return invalid("grid position must be >= 0, size >= 1 unit, height 1-20 U");
            }
            let parent = segments[..segments.len() - 1].join("/");
            let plate = self.location(&parent).ok().and_then(|p| p.plate);
            let Some((pw, ph)) = plate else {
                return invalid(format!("'{parent}' is not a baseplate: give it a size before placing bins on it"));
            };
            if g.x + g.w > pw || g.y + g.h > ph {
                return invalid(format!("the bin ({}x{} at {},{}) does not fit the {pw}x{ph} baseplate", g.w, g.h, g.x, g.y));
            }
            for sib in self.children(&parent)? {
                if sib.path == path {
                    continue;
                }
                if let Some(o) = sib.grid {
                    if g.x < o.x + o.w && o.x < g.x + g.w && g.y < o.y + o.h && o.y < g.y + g.h {
                        return invalid(format!("the bin overlaps {}", sib.path));
                    }
                }
            }
        }
        if let Some((w, h)) = l.plate {
            if !(1..=30).contains(&w) || !(1..=30).contains(&h) {
                return invalid("baseplate size must be 1-30 units per side");
            }
        }
        let tx = self.conn.savepoint()?;
        for i in 1..segments.len() {
            let parent = segments[..i].join("/");
            tx.execute("INSERT OR IGNORE INTO locations (path, kind) VALUES (?1, 'area')", [parent])?;
        }
        tx.execute(
            "INSERT INTO locations (path, kind, grid_x, grid_y, grid_w, grid_h, height_u, plate_w, plate_h, led_index, label)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(path) DO UPDATE SET kind=?2, grid_x=?3, grid_y=?4, grid_w=?5, grid_h=?6, height_u=?7, plate_w=?8, plate_h=?9, led_index=?10, label=?11",
            params![
                path,
                kind,
                l.grid.map(|g| g.x),
                l.grid.map(|g| g.y),
                l.grid.map(|g| g.w),
                l.grid.map(|g| g.h),
                l.grid.and_then(|g| g.height_u),
                l.plate.map(|p| p.0),
                l.plate.map(|p| p.1),
                l.led_index,
                norm(l.label.clone()),
            ],
        )?;
        tx.commit()?;
        self.location(&path)
    }

    pub fn location(&self, path: &str) -> crate::Result<Location> {
        let path = normalize_path(path)?;
        self.conn
            .query_row(&format!("SELECT {LOC_COLS} FROM locations WHERE path = ?1"), [&path], loc_row)
            .optional()?
            .ok_or_else(|| InvError::NotFound(format!("unknown location '{path}'")))
    }

    pub fn locations(&self) -> crate::Result<Vec<Location>> {
        let mut st = self.conn.prepare(&format!("SELECT {LOC_COLS} FROM locations ORDER BY path"))?;
        let v = st.query_map([], loc_row)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn children(&self, path: &str) -> crate::Result<Vec<Location>> {
        let prefix = format!("{path}/");
        Ok(self.locations()?.into_iter().filter(|l| l.path.starts_with(&prefix) && !l.path[prefix.len()..].contains('/')).collect())
    }

    /// Delete an empty location (no stock in it or below it).
    pub fn delete_location(&mut self, path: &str) -> crate::Result<()> {
        let path = normalize_path(path)?;
        let n: i64 = self.conn.query_row(
            "SELECT count(*) FROM lots l JOIN locations loc ON loc.id = l.location_id WHERE (loc.path = ?1 OR loc.path LIKE ?2) AND l.quantity <> 0",
            params![path, format!("{path}/%")],
            |r| r.get(0),
        )?;
        if n > 0 {
            return invalid(format!("{path} still holds stock"));
        }
        self.conn.execute("DELETE FROM locations WHERE path = ?1 OR path LIKE ?2", params![path, format!("{path}/%")])?;
        Ok(())
    }

    fn location_id(&mut self, path: Option<&str>) -> crate::Result<Option<i64>> {
        match path.map(str::trim).filter(|p| !p.is_empty()) {
            None => Ok(None),
            Some(p) => {
                let id = match self.location(p) {
                    Ok(l) => l.id,
                    Err(InvError::NotFound(_)) => self.upsert_location(&LocationInput { path: p.into(), ..Default::default() })?.id,
                    Err(e) => return Err(e),
                };
                Ok(Some(id))
            }
        }
    }

    // ------------------------------------------------------ lots, ledger

    /// Receive stock: a new lot plus a ledger entry.
    pub fn receive(&mut self, l: &LotInput, reason: &str) -> crate::Result<Lot> {
        if !(l.quantity > 0.0) || !l.quantity.is_finite() {
            return invalid("received quantity must be positive");
        }
        let part = self.part(&l.sku)?;
        let loc = self.location_id(l.location.as_deref())?;
        let now = self.now();
        let before = self.on_hand(part.id)?;
        let tx = self.conn.savepoint()?;
        tx.execute(
            "INSERT INTO lots (part_id, location_id, quantity, unit_cost, lot_code, date_code, distributor, order_id, received_ms, opened_ms, expires_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![part.id, loc, l.quantity, l.unit_cost.or(part.unit_cost), norm(l.lot_code.clone()), norm(l.date_code.clone()), norm(l.distributor.clone()), norm(l.order_id.clone()), now, l.opened.then_some(now), l.expires_ms],
        )?;
        let lot_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO ledger (part_id, lot_id, delta, balance, reason, project, ts_ms) VALUES (?1,?2,?3,?4,?5,NULL,?6)",
            params![part.id, lot_id, l.quantity, before + l.quantity, reason, now],
        )?;
        tx.commit()?;
        self.note_change(&part, before, before + l.quantity, reason, l.location.clone());
        self.lot(lot_id)
    }

    pub fn lot(&self, id: i64) -> crate::Result<Lot> {
        self.conn.query_row(&format!("{LOT_SELECT} WHERE l.id = ?1"), [id], lot_row).optional()?.ok_or_else(|| InvError::NotFound(format!("no lot #{id}")))
    }

    pub fn lots(&self, sku: &str) -> crate::Result<Vec<Lot>> {
        let p = self.part(sku)?;
        let mut st = self.conn.prepare(&format!("{LOT_SELECT} WHERE l.part_id = ?1 ORDER BY l.received_ms, l.id"))?;
        let v = st.query_map([p.id], lot_row)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn all_lots(&self) -> crate::Result<Vec<Lot>> {
        let mut st = self.conn.prepare(&format!("{LOT_SELECT} ORDER BY p.sku, l.received_ms, l.id"))?;
        let v = st.query_map([], lot_row)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// Set a lot to a counted quantity (manual correction). Records the difference.
    pub fn set_lot_quantity(&mut self, lot_id: i64, quantity: f64, reason: &str) -> crate::Result<Lot> {
        if quantity < 0.0 || !quantity.is_finite() {
            return invalid("quantity cannot be negative");
        }
        let lot = self.lot(lot_id)?;
        self.adjust_lot(&lot, quantity - lot.quantity, reason, None)?;
        self.lot(lot_id)
    }

    /// Move part of a lot to another location (no ledger change: stock is unchanged).
    pub fn move_lot(&mut self, lot_id: i64, quantity: f64, to: &str) -> crate::Result<Lot> {
        let lot = self.lot(lot_id)?;
        if !(quantity > 0.0) || quantity > lot.quantity + 1e-9 {
            return invalid(format!("can move between 0 and {} from lot #{lot_id}", lot.quantity));
        }
        let to_id = self.location_id(Some(to))?;
        let tx = self.conn.transaction()?;
        if (quantity - lot.quantity).abs() < 1e-9 {
            tx.execute("UPDATE lots SET location_id = ?1 WHERE id = ?2", params![to_id, lot_id])?;
            tx.commit()?;
            return self.lot(lot_id);
        }
        tx.execute("UPDATE lots SET quantity = quantity - ?1 WHERE id = ?2", params![quantity, lot_id])?;
        tx.execute(
            "INSERT INTO lots (part_id, location_id, quantity, unit_cost, lot_code, date_code, distributor, order_id, received_ms, opened_ms, exposure_ms, expires_ms)
             SELECT part_id, ?1, ?2, unit_cost, lot_code, date_code, distributor, order_id, received_ms, opened_ms, exposure_ms, expires_ms FROM lots WHERE id = ?3",
            params![to_id, quantity, lot_id],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.lot(id)
    }

    /// Change one lot by `delta` with a ledger entry, in one transaction.
    pub(crate) fn adjust_lot(&mut self, lot: &Lot, delta: f64, reason: &str, project: Option<&str>) -> crate::Result<()> {
        if delta == 0.0 {
            return Ok(());
        }
        let part = self.part_by_id(lot.part_id)?;
        let before = self.on_hand(part.id)?;
        let now = self.now();
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE lots SET quantity = quantity + ?1 WHERE id = ?2", params![delta, lot.id])?;
        tx.execute(
            "INSERT INTO ledger (part_id, lot_id, delta, balance, reason, project, ts_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![part.id, lot.id, delta, before + delta, reason, project, now],
        )?;
        tx.commit()?;
        self.note_change(&part, before, before + delta, reason, lot.location.clone());
        Ok(())
    }

    /// Take `qty` of a part, oldest lots first (FIFO). Returns `(lot id, taken, unit cost)`.
    /// Refuses when stock is short unless `force`, which lets the newest lot go negative.
    pub fn consume(&mut self, sku: &str, qty: f64, reason: &str, project: Option<&str>, force: bool) -> crate::Result<Vec<(i64, f64, Option<f64>)>> {
        if !(qty > 0.0) || !qty.is_finite() {
            return invalid("quantity must be positive");
        }
        let part = self.part(sku)?;
        let on_hand = self.on_hand(part.id)?;
        if on_hand + 1e-9 < qty && !force {
            return Err(InvError::Insufficient(format!("{sku}: need {qty}, have {on_hand}")));
        }
        let lots: Vec<Lot> = self.lots(sku)?.into_iter().filter(|l| l.quantity > 0.0).collect();
        let before = on_hand;
        let now = self.now();
        let mut left = qty;
        let mut taken = Vec::new();
        let tx = self.conn.transaction()?;
        let mut balance = before;
        let mut take = |lot_id: i64, n: f64, cost: Option<f64>, tx: &rusqlite::Transaction| -> rusqlite::Result<()> {
            balance -= n;
            tx.execute("UPDATE lots SET quantity = quantity - ?1 WHERE id = ?2", params![n, lot_id])?;
            tx.execute(
                "INSERT INTO ledger (part_id, lot_id, delta, balance, reason, project, ts_ms) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![part.id, lot_id, -n, balance, reason, project, now],
            )?;
            taken.push((lot_id, n, cost));
            Ok(())
        };
        for l in &lots {
            if left <= 1e-12 {
                break;
            }
            let n = left.min(l.quantity);
            take(l.id, n, l.unit_cost, &tx)?;
            left -= n;
        }
        if left > 1e-12 {
            // force: the remainder comes out of the newest lot (or a new empty lot).
            let lot_id = match self_newest_lot(&tx, part.id)? {
                Some(id) => id,
                None => {
                    tx.execute("INSERT INTO lots (part_id, quantity, received_ms) VALUES (?1, 0, ?2)", params![part.id, now])?;
                    tx.last_insert_rowid()
                }
            };
            take(lot_id, left, part.unit_cost, &tx)?;
        }
        tx.commit()?;
        self.note_change(&part, before, before - qty, reason, None);
        Ok(taken)
    }

    pub fn ledger(&self, sku: &str, limit: usize) -> crate::Result<Vec<Value>> {
        let p = self.part(sku)?;
        let mut st = self.conn.prepare("SELECT id, lot_id, delta, balance, reason, project, ts_ms FROM ledger WHERE part_id = ?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = st.query_map(params![p.id, limit as i64], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, i64>(0)?, "lot_id": r.get::<_, Option<i64>>(1)?, "delta": r.get::<_, f64>(2)?,
                "balance": r.get::<_, f64>(3)?, "reason": r.get::<_, String>(4)?, "project": r.get::<_, Option<String>>(5)?, "ts_ms": r.get::<_, i64>(6)?,
            }))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Check `sum(ledger) == sum(lots)` for every part; returns the SKUs that disagree.
    pub fn verify_ledger(&self) -> crate::Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT p.sku FROM parts p WHERE abs((SELECT coalesce(sum(delta),0) FROM ledger WHERE part_id=p.id) - (SELECT coalesce(sum(quantity),0) FROM lots WHERE part_id=p.id)) > 1e-6",
        )?;
        let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub(crate) fn note_change(&mut self, part: &Part, before: f64, after: f64, source: &str, location: Option<String>) {
        let now = self.now();
        self.events.push(Event {
            kind: EventKind::StockChanged,
            ts_ms: now,
            sku: part.sku.clone(),
            mpn: part.mpn.clone(),
            previous_quantity: Some(before),
            new_quantity: after,
            delta: Some(after - before),
            trigger_source: source.to_string(),
            location_path: location.clone(),
        });
        if part.min_stock > 0.0 && after < part.min_stock && before >= part.min_stock {
            self.events.push(Event {
                kind: EventKind::LowStockAlert,
                ts_ms: now,
                sku: part.sku.clone(),
                mpn: part.mpn.clone(),
                previous_quantity: Some(before),
                new_quantity: after,
                delta: Some(after - before),
                trigger_source: source.to_string(),
                location_path: location,
            });
        }
    }

    /// Parts below their minimum.
    pub fn low_stock(&self) -> crate::Result<Vec<StockRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {PART_COLS} FROM parts WHERE min_stock > 0 ORDER BY sku"))?;
        let parts: Vec<Part> = st.query_map([], part_row)?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for p in parts {
            let r = self.stock_row(p)?;
            if r.low {
                out.push(r);
            }
        }
        Ok(out)
    }

    /// Record a physical scan (barcode, QR, NFC) for the event stream.
    pub fn note_scan(&mut self, sku: &str, source: &str) -> crate::Result<StockRow> {
        let row = self.stock(sku)?;
        let now = self.now();
        self.events.push(Event {
            kind: EventKind::PartScanned,
            ts_ms: now,
            sku: row.part.sku.clone(),
            mpn: row.part.mpn.clone(),
            previous_quantity: None,
            new_quantity: row.on_hand,
            delta: None,
            trigger_source: source.into(),
            location_path: row.locations.first().cloned(),
        });
        Ok(row)
    }

    /// Plain JSON snapshot of the whole stockroom (for git-versioned backups, §3.15.10).
    pub fn export_json(&self) -> crate::Result<Value> {
        let mut st = self.conn.prepare(&format!("SELECT {PART_COLS} FROM parts ORDER BY sku"))?;
        let parts: Vec<Part> = st.query_map([], part_row)?.collect::<Result<_, _>>()?;
        Ok(serde_json::json!({
            "format": "makers-notebook-inventory",
            "version": 1,
            "parts": parts,
            "locations": self.locations()?,
            "lots": self.all_lots()?,
        }))
    }
}

fn self_newest_lot(tx: &rusqlite::Transaction, part_id: i64) -> rusqlite::Result<Option<i64>> {
    tx.query_row("SELECT id FROM lots WHERE part_id = ?1 ORDER BY received_ms DESC, id DESC LIMIT 1", [part_id], |r| r.get(0)).optional()
}

/// `Lab / Rack A//Drawer 3/` -> `Lab/Rack A/Drawer 3`.
pub fn normalize_path(p: &str) -> crate::Result<String> {
    let segs: Vec<&str> = p.split('/').map(str::trim).filter(|s| !s.is_empty()).collect();
    if segs.is_empty() || segs.iter().any(|s| s.len() > 64) || p.contains('\n') {
        return invalid(format!("'{p}' is not a valid location path"));
    }
    Ok(segs.join("/"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    pub struct TestClock(pub Arc<AtomicI64>);
    impl TestClock {
        pub fn advance_h(&self, h: f64) {
            self.0.fetch_add((h * 3_600_000.0) as i64, Ordering::SeqCst);
        }
    }

    pub fn inv() -> (Inventory, TestClock) {
        let t = Arc::new(AtomicI64::new(1_700_000_000_000));
        let t2 = t.clone();
        let inv = Inventory::in_memory().unwrap().with_clock(Arc::new(move || t2.load(Ordering::SeqCst)));
        (inv, TestClock(t))
    }

    pub fn part(sku: &str, cat: &str, value: Option<&str>, pkg: Option<&str>) -> PartInput {
        PartInput { sku: sku.into(), name: sku.into(), category: cat.into(), value: value.map(Into::into), package: pkg.map(Into::into), ..Default::default() }
    }

    pub fn stock(inv: &mut Inventory, sku: &str, qty: f64, cost: Option<f64>) -> Lot {
        inv.receive(&LotInput { sku: sku.into(), quantity: qty, unit_cost: cost, location: Some("Lab/Drawer 1".into()), ..Default::default() }, "receive").unwrap()
    }

    #[test]
    fn legacy_inventree_links_wait_for_the_original_site() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!("{SCHEMA_V1} {SCHEMA_V2} PRAGMA user_version=2;")).unwrap();
        conn.execute("INSERT INTO parts(sku,name,category,params,created_ms) VALUES ('A','A','misc',?1,0)",
            [r#"{"inventree_pk":5}"#]).unwrap();
        let mut db = Inventory::init(conn).unwrap();
        assert!(db.inventree_counts("site-a").unwrap().is_empty());
        let remote = part(" A ", "misc", None, None);
        let (other_sku, new, _) = db.import_inventree("site-b", 5, remote.clone(), 8.0, false).unwrap();
        assert!(new);
        assert_ne!(other_sku, "A");
        let old = db.import_inventree("site-a", 5, remote, 8.0, true).unwrap();
        assert_eq!(old, ("A".into(), false, 0.0));
        assert_eq!(db.inventree_counts("site-a").unwrap(), vec![("A".into(), 5, 0.0)]);
        assert_eq!(db.inventree_counts("site-b").unwrap(), vec![(other_sku, 5, 8.0)]);
    }

    #[test]
    fn parts_upsert_search_and_parametrics() {
        let (mut inv, _) = inv();
        assert_eq!(inv.schema_version().unwrap(), SCHEMA_VERSION);
        let mut c = part("C-100N-0402", "Capacitor", Some("100n"), Some("0402"));
        c.voltage_v = Some(16.0);
        c.tolerance_pct = Some(10.0);
        c.dielectric = Some("x7r".into());
        c.description = Some("MLCC decoupling".into());
        let p = inv.upsert_part(&c).unwrap();
        assert_eq!((p.unit.as_deref(), p.package.as_deref(), p.dielectric.as_deref()), (Some("F"), Some("0402"), Some("X7R")));
        assert!((p.value.unwrap() - 1e-7).abs() < 1e-15);
        inv.upsert_part(&part("R-4K7-0603", "Resistor", Some("4k7"), Some("0603"))).unwrap();
        let mut screw = part("M3X8-SHCS", "Fastener", None, None);
        screw.fastener = Some("M3x8".into());
        inv.upsert_part(&screw).unwrap();

        let f = parse_filter("100nF 0402 X7R >=10V 10% decoupling");
        assert_eq!(f.package.as_deref(), Some("0402"));
        assert_eq!(f.dielectric.as_deref(), Some("X7R"));
        assert_eq!(f.min_voltage, Some(10.0));
        assert_eq!(f.max_tolerance, Some(10.0));
        assert_eq!(f.text.as_deref(), Some("decoupling"));
        assert_eq!(inv.search(&f, 10).unwrap().len(), 1);
        assert!(inv.search(&parse_filter("100nF >=25V"), 10).unwrap().is_empty());
        assert_eq!(inv.search(&parse_filter("4.7k"), 10).unwrap()[0].part.sku, "R-4K7-0603");
        assert_eq!(inv.search(&parse_filter("M3x8"), 10).unwrap()[0].part.sku, "M3X8-SHCS");
        assert_eq!(inv.search(&parse_filter("shcs"), 10).unwrap().len(), 1, "trigram text search");
        assert_eq!(inv.search(&parse_filter("R-"), 10).unwrap().len(), 1, "short text uses LIKE");

        // Upsert by SKU updates in place and refreshes the text index.
        c.description = Some("bulk cap".into());
        inv.upsert_part(&c).unwrap();
        assert!(inv.search(&parse_filter("decoupling"), 10).unwrap().is_empty());
        assert_eq!(inv.search(&parse_filter("bulk"), 10).unwrap().len(), 1);

        assert!(inv.upsert_part(&part("bad(sku)", "X", None, None)).is_err());
        assert!(inv.upsert_part(&part("R-X", "Resistor", Some("banana"), None)).is_err());
        let mut lc = part("R-Y", "Resistor", None, None);
        lc.lifecycle = Some("discontinued".into());
        assert!(inv.upsert_part(&lc).is_err());
    }

    #[test]
    fn ledger_matches_lots_through_every_mutation() {
        let (mut inv, _) = inv();
        inv.upsert_part(&part("R1", "Resistor", Some("10k"), None)).unwrap();
        let a = stock(&mut inv, "R1", 100.0, Some(0.01));
        let _b = stock(&mut inv, "R1", 50.0, Some(0.02));
        assert_eq!(inv.stock("R1").unwrap().on_hand, 150.0);
        // FIFO: the first 120 come 100 from lot a, 20 from lot b.
        let taken = inv.consume("R1", 120.0, "build", Some("rover"), false).unwrap();
        assert_eq!(taken.iter().map(|t| t.1).collect::<Vec<_>>(), vec![100.0, 20.0]);
        assert!(matches!(inv.consume("R1", 31.0, "build", None, false), Err(InvError::Insufficient(_))));
        inv.set_lot_quantity(a.id, 5.0, "count").unwrap();
        let moved = inv.move_lot(a.id, 2.0, "Lab/Drawer 2").unwrap();
        assert_eq!(moved.location.as_deref(), Some("Lab/Drawer 2"));
        assert_eq!(inv.stock("R1").unwrap().on_hand, 35.0);
        inv.consume("R1", 40.0, "forced", None, true).unwrap();
        assert_eq!(inv.stock("R1").unwrap().on_hand, -5.0);
        assert!(inv.verify_ledger().unwrap().is_empty());
        let l = inv.ledger("R1", 100).unwrap();
        assert_eq!(l.first().unwrap()["balance"], -5.0);
        assert!(inv.delete_part("R1").is_err(), "parts with history are not deleted");
        assert!(inv.receive(&LotInput { sku: "R1".into(), quantity: -1.0, ..Default::default() }, "x").is_err());
    }

    #[test]
    fn low_stock_event_fires_once_on_crossing() {
        let (mut inv, _) = inv();
        let mut p = part("U1", "MCU", None, None);
        p.min_stock = Some(5.0);
        inv.upsert_part(&p).unwrap();
        stock(&mut inv, "U1", 10.0, None);
        inv.take_events();
        inv.consume("U1", 3.0, "use", None, false).unwrap();
        inv.consume("U1", 3.0, "use", None, false).unwrap();
        inv.consume("U1", 1.0, "use", None, false).unwrap();
        let ev = inv.take_events();
        assert_eq!(ev.iter().filter(|e| e.kind == EventKind::LowStockAlert).count(), 1);
        assert_eq!(ev.iter().filter(|e| e.kind == EventKind::StockChanged).count(), 3);
        assert_eq!(inv.low_stock().unwrap().len(), 1);
    }

    #[test]
    fn locations_and_gridfinity_placement() {
        let (mut inv, _) = inv();
        inv.upsert_location(&LocationInput { path: " Lab / Rack A / Drawer 3 / Plate ".into(), plate: Some((5, 4)), ..Default::default() }).unwrap();
        assert_eq!(inv.location("Lab/Rack A").unwrap().kind, "area", "parents are created");
        let ok = LocationInput { path: "Lab/Rack A/Drawer 3/Plate/C2".into(), grid: Some(Grid { x: 2, y: 1, w: 1, h: 2, height_u: Some(3) }), led_index: Some(7), ..Default::default() };
        inv.upsert_location(&ok).unwrap();
        let clash = LocationInput { path: "Lab/Rack A/Drawer 3/Plate/C3".into(), grid: Some(Grid { x: 2, y: 2, w: 2, h: 1, height_u: None }), ..Default::default() };
        assert!(inv.upsert_location(&clash).unwrap_err().to_string().contains("overlaps"));
        let out = LocationInput { path: "Lab/Rack A/Drawer 3/Plate/Z".into(), grid: Some(Grid { x: 4, y: 0, w: 2, h: 1, height_u: None }), ..Default::default() };
        assert!(inv.upsert_location(&out).unwrap_err().to_string().contains("does not fit"));
        let no_plate = LocationInput { path: "Lab/Bin".into(), grid: Some(Grid { x: 0, y: 0, w: 1, h: 1, height_u: None }), ..Default::default() };
        assert!(inv.upsert_location(&no_plate).is_err());
        // Re-saving a bin in place does not collide with itself.
        inv.upsert_location(&ok).unwrap();
        assert_eq!(inv.children("Lab/Rack A/Drawer 3/Plate").unwrap().len(), 1);
        inv.upsert_part(&part("X", "Misc", None, None)).unwrap();
        inv.receive(&LotInput { sku: "X".into(), quantity: 1.0, location: Some("Lab/Rack A/Drawer 3/Plate/C2".into()), ..Default::default() }, "r").unwrap();
        assert!(inv.delete_location("Lab/Rack A").is_err());
    }

    #[test]
    fn file_database_survives_reopen() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("inv/inventory.db");
        {
            let mut inv = Inventory::open(&path).unwrap();
            inv.upsert_part(&part("A", "Misc", None, None)).unwrap();
        }
        let inv = Inventory::open(&path).unwrap();
        assert_eq!(inv.part("A").unwrap().sku, "A");
        assert_eq!(inv.schema_version().unwrap(), SCHEMA_VERSION);
        // A newer schema is refused rather than damaged.
        inv.conn.execute_batch("PRAGMA user_version = 99").unwrap();
        drop(inv);
        assert!(Inventory::open(&path).is_err());
    }
}

impl Inventory {
    pub fn inventree_counts(&self, site: &str) -> crate::Result<Vec<(String, i64, f64)>> {
        let mut stmt = self.conn.prepare("SELECT p.sku, i.pk, COALESCE((SELECT sum(quantity) FROM lots WHERE part_id=p.id),0)
            FROM inventree_links i JOIN parts p ON p.id=i.part_id WHERE i.site=?1 ORDER BY p.id")?;
        let rows = stmt.query_map([site], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Link and seed a dedicated local part atomically. Legacy links require
    /// the original endpoint and a matching SKU on the first pull.
    pub fn import_inventree(&mut self, site: &str, pk: i64, input: PartInput, qty: f64, legacy: bool)
        -> crate::Result<(String, bool, f64)> {
        let mut result = self.import_inventree_batch(site, [(pk, input, qty)], legacy)?;
        Ok(result.pop().expect("one input row"))
    }

    pub fn import_inventree_batch(&mut self, site: &str, rows: impl IntoIterator<Item = (i64, PartInput, f64)>, legacy: bool)
        -> crate::Result<Vec<(String, bool, f64)>> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let events = self.events.len();
        let result = rows.into_iter().map(|(pk, input, qty)| self.import_inventree_row(site, pk, input, qty, legacy))
            .collect::<crate::Result<Vec<_>>>().and_then(|value| { self.conn.execute_batch("COMMIT")?; Ok(value) });
        if result.is_err() {
            self.events.truncate(events);
            self.conn.execute_batch("ROLLBACK")?;
        }
        result
    }

    fn import_inventree_row(&mut self, site: &str, pk: i64, mut input: PartInput, qty: f64, legacy: bool)
        -> crate::Result<(String, bool, f64)> {
        if pk <= 0 || site.trim().is_empty() {
            return invalid("invalid InvenTree site or part ID");
        }
        input.sku = input.sku.trim().to_owned();
        if !qty.is_finite() || qty < 0.0 {
            return invalid("invalid InvenTree quantity");
        }
        if legacy {
            self.conn.execute("UPDATE inventree_links SET site=?1 WHERE site IS NULL AND pk=?2
                AND part_id=(SELECT id FROM parts WHERE sku=?3)
                AND NOT EXISTS(SELECT 1 FROM inventree_links WHERE site=?1 AND pk=?2)",
                params![site, pk, input.sku])?;
        }
        let id: Option<i64> = self.conn.query_row("SELECT part_id FROM inventree_links WHERE site=? AND pk=?",
            params![site, pk], |r| r.get(0)).optional()?;
        if let Some(id) = id {
            return Ok((self.part_by_id(id)?.sku, false, self.on_hand(id)?));
        }
        let mut suffix = 0;
        while self.find_part(&input.sku)?.is_some() {
            suffix += 1;
            input.sku = format!("IT-{pk}-{suffix}");
        }
        let part = self.upsert_part(&input)?;
        if qty > 0.0 {
            self.receive(&LotInput { sku: part.sku.clone(), quantity: qty, location: Some("InvenTree".into()), ..Default::default() }, "inventree import")?;
        }
        self.conn.execute("INSERT INTO inventree_links(part_id,site,pk) VALUES(?,?,?)", params![part.id,site,pk])?;
        Ok((part.sku, true, qty))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ErpRow {
    pub id: String,
    pub sku: String,
    pub name: String,
    pub quantity: f64,
}

impl Inventory {
    /// Seed each remote part once, preserving subsequent local stock movements.
    pub fn import_erp(&mut self, site: &str, rows: &[ErpRow]) -> crate::Result<usize> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let events = self.events.len();
        let result = (|| {
            let mut added = 0;
            let mut suffix = 0;
            let mut seen = std::collections::HashSet::new();
            for row in rows {
                if row.id.trim().is_empty() || !seen.insert(&row.id) || !row.quantity.is_finite() || row.quantity < 0.0 {
                    return invalid(format!("invalid or duplicate ERP row {}", row.id));
                }
                let linked: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM erp_links WHERE site=? AND external_id=?)",
                    params![site, row.id], |r| r.get(0))?;
                if linked { continue; }
                let mut sku = row.sku.clone();
                while self.find_part(&sku)?.is_some() {
                    suffix += 1;
                    sku = format!("ERP-{suffix}");
                }
                let part = self.upsert_part(&PartInput { sku, name: row.name.clone(), category: "misc".into(), ..Default::default() })?;
                if row.quantity > 0.0 {
                    self.receive(&LotInput { sku: part.sku, quantity: row.quantity, ..Default::default() }, "ERP import")?;
                }
                self.conn.execute("INSERT INTO erp_links(site,external_id,part_id) VALUES(?,?,?)", params![site,row.id,part.id])?;
                added += 1;
            }
            self.conn.execute_batch("COMMIT")?;
            Ok(added)
        })();
        if result.is_err() {
            self.events.truncate(events);
            self.conn.execute_batch("ROLLBACK")?;
        }
        result
    }
}
