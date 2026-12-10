//! Part data. Footprint geometry follows the KiCad 8 standard libraries
//! (gitlab.com/kicad/libraries/kicad-footprints, checked 2026-11); module pin
//! maps cite the vendor source on each part.

mod basic;
mod modules;

use crate::library::*;
use crate::units::ValueKind;

pub(crate) fn all() -> Vec<PartDef> {
    let mut v = basic::parts();
    v.extend(modules::parts());
    v
}

/// A part with sensible defaults; callers fill the rest with struct update syntax.
#[allow(clippy::too_many_arguments)]
pub(crate) fn base(
    id: &str,
    name: &str,
    category: Category,
    prefix: &str,
    pins: Vec<PinDef>,
    bb: BbGraphic,
    symbol: SymbolDef,
    footprint: FootprintDef,
) -> PartDef {
    PartDef {
        id: id.into(),
        name: name.into(),
        category,
        prefix: prefix.into(),
        keywords: vec![],
        description: String::new(),
        value_kind: ValueKind::Text,
        default_value: String::new(),
        pins,
        bb,
        symbol,
        footprint,
        est_ma: 0.0,
        self_powered: false,
        mcu: false,
        i2c_pullups: false,
        needs_decoupling: false,
        breadboard_friendly: true,
        hidden: false,
        sku_hints: vec![],
        source: String::new(),
    }
}

pub(crate) fn kw(words: &[&str]) -> Vec<String> {
    words.iter().map(|s| s.to_string()).collect()
}

pub(crate) fn gfx(style: BodyStyle, body: [f64; 4], color: &str, label: &str) -> BbGraphic {
    BbGraphic {
        style,
        body,
        color: color.into(),
        label: label.into(),
        stretch: None,
    }
}

/// Place pins in a row (pin k at (k-1, 0)).
pub(crate) fn row(pins: Vec<PinDef>) -> Vec<PinDef> {
    pins.into_iter()
        .enumerate()
        .map(|(i, p)| p.at(i as f64, 0.0))
        .collect()
}
