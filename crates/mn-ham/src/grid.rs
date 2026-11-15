//! Maidenhead locators and great-circle distance/bearing.

/// Locator (4, 6 or 8 characters) to the centre of its square: (lat, lon) degrees.
pub fn to_latlon(loc: &str) -> Option<(f64, f64)> {
    let l: Vec<char> = loc.trim().to_ascii_uppercase().chars().collect();
    if !matches!(l.len(), 2 | 4 | 6 | 8) {
        return None;
    }
    let (mut lon, mut lat) = (-180.0, -90.0);
    let (mut w, mut h) = (20.0, 10.0);
    for (k, pair) in l.chunks(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let (da, db, n) = match k {
            0 | 2 => {
                let lim = if k == 0 { 'R' } else { 'X' };
                if !(('A'..=lim).contains(&a) && ('A'..=lim).contains(&b)) {
                    return None;
                }
                (a as u32 - 'A' as u32, b as u32 - 'A' as u32, if k == 0 { 18.0 } else { 24.0 })
            }
            _ => {
                if !(a.is_ascii_digit() && b.is_ascii_digit()) {
                    return None;
                }
                (a as u32 - '0' as u32, b as u32 - '0' as u32, 10.0)
            }
        };
        if k > 0 {
            w /= n;
            h /= n;
        } else {
            w = 20.0;
            h = 10.0;
        }
        lon += da as f64 * w;
        lat += db as f64 * h;
    }
    Some((lat + h / 2.0, lon + w / 2.0))
}

/// (lat, lon) to a 6-character locator.
pub fn from_latlon(lat: f64, lon: f64) -> String {
    let lon = (lon + 180.0).clamp(0.0, 359.999_999);
    let lat = (lat + 90.0).clamp(0.0, 179.999_999);
    let c = |v: u32, base: u8| (base + v as u8) as char;
    let f1 = ((lon / 20.0) as u32, (lat / 10.0) as u32);
    let s1 = (((lon % 20.0) / 2.0) as u32, (lat % 10.0) as u32);
    let ss = (((lon % 2.0) * 12.0) as u32, ((lat % 1.0) * 24.0) as u32);
    format!("{}{}{}{}{}{}", c(f1.0, b'A'), c(f1.1, b'A'), c(s1.0, b'0'), c(s1.1, b'0'), c(ss.0, b'a'), c(ss.1, b'a'))
}

/// Great-circle distance (km) and initial bearing (degrees from north).
pub fn distance_bearing(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (p1, l1, p2, l2) = (a.0.to_radians(), a.1.to_radians(), b.0.to_radians(), b.1.to_radians());
    let dl = l2 - l1;
    let d = 2.0 * (((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2)).sqrt().asin();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    (d * 6371.0, (y.atan2(x).to_degrees() + 360.0) % 360.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locators() {
        // W1AW (Newington, CT) is in FN31pr.
        assert_eq!(from_latlon(41.714, -72.727), "FN31pr");
        let (lat, lon) = to_latlon("FN31pr").unwrap();
        assert!((lat - 41.729).abs() < 0.03 && (lon + 72.708).abs() < 0.05, "{lat} {lon}");
        assert_eq!(to_latlon("JO62"), Some((52.5, 13.0)));
        assert!(to_latlon("ZZ99").is_none());
        assert!(to_latlon("FN3").is_none());
    }

    #[test]
    fn great_circle() {
        // London → New York ≈ 5570 km, initial bearing ≈ 288°.
        let (d, b) = distance_bearing((51.5074, -0.1278), (40.7128, -74.0060));
        assert!((d - 5570.0).abs() < 15.0, "{d}");
        assert!((b - 288.3).abs() < 1.0, "{b}");
    }
}
