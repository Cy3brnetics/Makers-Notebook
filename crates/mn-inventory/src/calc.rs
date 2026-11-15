//! Bench counting helpers (§3.15.6): cut-tape length to count, and counting by weight.

use serde::Serialize;

/// Component pitch on standard 8 mm embossed/paper tape (EIA-481), mm.
pub fn tape_pitch_mm(package: &str) -> Option<f64> {
    Some(match package.trim().to_uppercase().replace(['-', ' '], "").as_str() {
        "01005" | "0201" | "0402" => 2.0,
        "0603" | "0805" | "1206" | "1210" | "SOT23" | "SOT233" | "SOT235" | "SOT236" | "SOD123" | "SOD323" | "SOD523" | "SMA" => 4.0,
        "SOT223" | "SOT89" | "SMB" | "SMC" | "SOIC8" | "2512" => 8.0,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TapeCount {
    pub pitch_mm: f64,
    pub count: u64,
}

/// Parts in a strip of `length_mm`. Pass `pitch_mm` for packages not in the table.
pub fn cut_tape(length_mm: f64, package: &str, pitch_mm: Option<f64>) -> Option<TapeCount> {
    let pitch = pitch_mm.or_else(|| tape_pitch_mm(package))?;
    if !(length_mm >= 0.0) || pitch <= 0.0 {
        return None;
    }
    // A pocket cut in half still counts if its part is there: count whole pitches, rounding a hair up for ruler error.
    Some(TapeCount { pitch_mm: pitch, count: ((length_mm / pitch) + 0.05).floor() as u64 })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScaleCount {
    pub piece_g: f64,
    pub count: u64,
    /// The weight divides into a whole number of pieces within this many pieces.
    pub uncertainty: f64,
}

/// Count by weight: weigh `sample_n` pieces, then the whole lot (both net of the container, `tare_g`).
/// `resolution_g` is the scale's display step.
pub fn count_by_weight(sample_g: f64, sample_n: u32, total_g: f64, tare_g: f64, resolution_g: f64) -> Option<ScaleCount> {
    if sample_n == 0 || sample_g <= tare_g || total_g < tare_g || resolution_g < 0.0 {
        return None;
    }
    let piece = (sample_g - tare_g) / sample_n as f64;
    let n = (total_g - tare_g) / piece;
    // Error from rounding of both weighings, expressed in pieces.
    let unc = resolution_g / piece + n * resolution_g / (sample_g - tare_g);
    Some(ScaleCount { piece_g: piece, count: n.round() as u64, uncertainty: unc })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tape_and_scale() {
        assert_eq!(cut_tape(100.0, "0402", None).unwrap().count, 50);
        assert_eq!(cut_tape(99.9, "0603", None).unwrap().count, 25);
        assert_eq!(cut_tape(96.0, "SOT-23", None).unwrap().count, 24);
        assert_eq!(cut_tape(60.0, "QFN-32", Some(12.0)).unwrap().count, 5);
        assert!(cut_tape(60.0, "QFN-32", None).is_none());
        let c = count_by_weight(12.0, 10, 361.0, 2.0, 0.1).unwrap();
        assert_eq!(c.count, 359);
        assert!((c.piece_g - 1.0).abs() < 1e-9);
        assert!(c.uncertainty > 3.0, "a 10-piece sample on a 0.1 g scale is not exact for 359 pieces");
        assert!(count_by_weight(1.0, 0, 5.0, 0.0, 0.1).is_none());
    }
}
