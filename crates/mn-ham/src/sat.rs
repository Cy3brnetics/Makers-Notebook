//! Satellite passes from TLEs (SGP4): look angles, Doppler, and AOS/TCA/LOS.

use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Observer {
    pub lat: f64,
    pub lon: f64,
    /// metres above the ellipsoid
    pub alt_m: f64,
}

pub struct Sat {
    pub name: String,
    elements: sgp4::Elements,
    constants: sgp4::Constants,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Look {
    pub az: f64,
    pub el: f64,
    pub range_km: f64,
    /// km/s, positive when moving away.
    pub range_rate: f64,
    pub sub_lat: f64,
    pub sub_lon: f64,
    pub alt_km: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pass {
    pub aos: DateTime<Utc>,
    pub tca: DateTime<Utc>,
    pub los: DateTime<Utc>,
    pub max_el: f64,
    pub aos_az: f64,
    pub los_az: f64,
}

/// Parse a TLE file (2- or 3-line sets) into satellites.
pub fn parse_tles(text: &str) -> Vec<Result<Sat, String>> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (name, l1, l2) = if lines[i].starts_with("1 ") && lines.get(i + 1).is_some_and(|l| l.starts_with("2 ")) {
            (lines[i].get(2..7).unwrap_or("").trim().to_string(), lines[i], lines[i + 1])
        } else if lines.get(i + 1).is_some_and(|l| l.starts_with("1 ")) && lines.get(i + 2).is_some_and(|l| l.starts_with("2 ")) {
            (lines[i].trim_start_matches("0 ").trim().to_string(), lines[i + 1], lines[i + 2])
        } else {
            i += 1;
            continue;
        };
        // `get`: short or non-ASCII lines must not panic (found by fuzzing).
        i += if name == l1.get(2..7).unwrap_or("").trim() && lines[i].starts_with("1 ") { 2 } else { 3 };
        out.push(Sat::new(&name, l1, l2));
    }
    out
}

const WGS_A: f64 = 6378.137;
const WGS_F: f64 = 1.0 / 298.257_223_563;

fn gmst(t: &NaiveDateTime) -> f64 {
    let jd = t.and_utc().timestamp_millis() as f64 / 86_400_000.0 + 2_440_587.5;
    (280.460_618_37 + 360.985_647_366_29 * (jd - 2_451_545.0)).rem_euclid(360.0).to_radians()
}

fn observer_ecef(o: &Observer) -> [f64; 3] {
    let (p, l) = (o.lat.to_radians(), o.lon.to_radians());
    let e2 = WGS_F * (2.0 - WGS_F);
    let n = WGS_A / (1.0 - e2 * p.sin().powi(2)).sqrt();
    let h = o.alt_m / 1000.0;
    [(n + h) * p.cos() * l.cos(), (n + h) * p.cos() * l.sin(), (n * (1.0 - e2) + h) * p.sin()]
}

impl Sat {
    pub fn new(name: &str, l1: &str, l2: &str) -> Result<Sat, String> {
        // sgp4 2.4 computes `checksum_char - b'0'` unchecked: a non-digit in
        // column 69 underflows (a panic in debug builds; found by fuzzing).
        // Check the shape here first.
        for (n, l) in [(1, l1), (2, l2)] {
            if !l.is_ascii() || l.len() < 69 || !l.as_bytes()[68].is_ascii_digit() {
                return Err(format!("{name}: TLE line {n} must be 69 ASCII characters ending in a checksum digit"));
            }
        }
        let elements = sgp4::Elements::from_tle(Some(name.to_string()), l1.as_bytes(), l2.as_bytes()).map_err(|e| format!("{name}: {e}"))?;
        let constants = sgp4::Constants::from_elements(&elements).map_err(|e| format!("{name}: {e}"))?;
        Ok(Sat { name: name.to_string(), elements, constants })
    }

    pub fn epoch(&self) -> DateTime<Utc> {
        self.elements.datetime.and_utc()
    }

    fn ecef(&self, t: &NaiveDateTime) -> Option<[f64; 3]> {
        let m = self.elements.datetime_to_minutes_since_epoch(t).ok()?;
        let p = self.constants.propagate(m).ok()?.position;
        let th = gmst(t);
        Some([p[0] * th.cos() + p[1] * th.sin(), -p[0] * th.sin() + p[1] * th.cos(), p[2]])
    }

    fn topo(&self, o: &Observer, t: &NaiveDateTime) -> Option<(f64, f64, f64, [f64; 3])> {
        let s = self.ecef(t)?;
        let ob = observer_ecef(o);
        let d = [s[0] - ob[0], s[1] - ob[1], s[2] - ob[2]];
        let (p, l) = (o.lat.to_radians(), o.lon.to_radians());
        let south = p.sin() * l.cos() * d[0] + p.sin() * l.sin() * d[1] - p.cos() * d[2];
        let east = -l.sin() * d[0] + l.cos() * d[1];
        let up = p.cos() * l.cos() * d[0] + p.cos() * l.sin() * d[1] + p.sin() * d[2];
        let range = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let az = east.atan2(-south).to_degrees().rem_euclid(360.0);
        Some((az, (up / range).asin().to_degrees(), range, s))
    }

    pub fn look(&self, o: &Observer, t: DateTime<Utc>) -> Option<Look> {
        let n = t.naive_utc();
        let (az, el, range, s) = self.topo(o, &n)?;
        let (_, _, r2, _) = self.topo(o, &(n + Duration::seconds(1)))?;
        let rho = (s[0] * s[0] + s[1] * s[1]).sqrt();
        Some(Look { az, el, range_km: range, range_rate: r2 - range, sub_lat: s[2].atan2(rho).to_degrees(), sub_lon: s[1].atan2(s[0]).to_degrees(), alt_km: (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt() - WGS_A })
    }

    /// Received frequency for a transmitter at `hz` (Doppler from the range rate).
    pub fn doppler(&self, o: &Observer, t: DateTime<Utc>, hz: f64) -> Option<f64> {
        self.look(o, t).map(|l| hz * (1.0 - l.range_rate / 299_792.458))
    }

    /// Passes above `min_el` degrees starting within `hours` of `from`.
    pub fn passes(&self, o: &Observer, from: DateTime<Utc>, hours: f64, min_el: f64) -> Vec<Pass> {
        let el_at = |t: DateTime<Utc>| self.topo(o, &t.naive_utc()).map(|x| x.1).unwrap_or(-90.0);
        let az_at = |t: DateTime<Utc>| self.topo(o, &t.naive_utc()).map(|x| x.0).unwrap_or(0.0);
        // Bisect the crossing of 0° between a (below) and b (above), or the reverse.
        let edge = |mut a: DateTime<Utc>, mut b: DateTime<Utc>, rising: bool| {
            while (b - a).num_milliseconds() > 1000 {
                let m = a + (b - a) / 2;
                if (el_at(m) > 0.0) == rising { b = m } else { a = m }
            }
            if rising { b } else { a }
        };
        let step = Duration::seconds(30);
        let end = from + Duration::seconds((hours * 3600.0) as i64);
        let mut out = Vec::new();
        let mut t = from;
        let mut prev = el_at(t);
        let mut aos: Option<DateTime<Utc>> = if prev > 0.0 { Some(t) } else { None };
        while t < end + Duration::hours(2) && out.len() < 200 {
            let n = t + step;
            let e = el_at(n);
            if prev <= 0.0 && e > 0.0 {
                if n > end {
                    break;
                }
                aos = Some(edge(t, n, true));
            } else if prev > 0.0 && e <= 0.0 {
                if let Some(a) = aos.take() {
                    let los = edge(t, n, false);
                    // Time of closest approach: highest elevation, 5 s resolution.
                    let mut tca = a;
                    let mut best = -90.0;
                    let mut k = a;
                    while k <= los {
                        let v = el_at(k);
                        if v > best {
                            best = v;
                            tca = k;
                        }
                        k += Duration::seconds(5);
                    }
                    if best >= min_el {
                        out.push(Pass { aos: a, tca, los, max_el: best, aos_az: az_at(a), los_az: az_at(los) });
                    }
                }
            }
            prev = e;
            t = n;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = "ISS (ZARYA)\n1 25544U 98067A   08264.51782528 -.00002182  00000-0 -11606-4 0  2927\n2 25544  51.6416 247.4627 0006703 130.5360 325.0288 15.72125391563537\n";

    #[test]
    fn iss_geometry_and_passes() {
        let sats = parse_tles(ISS);
        let iss = sats.into_iter().next().unwrap().unwrap();
        assert_eq!(iss.name, "ISS (ZARYA)");
        let o = Observer { lat: 51.5, lon: -0.13, alt_m: 20.0 };
        let t0 = iss.epoch();
        let l = iss.look(&o, t0).unwrap();
        assert!((300.0..450.0).contains(&l.alt_km), "{l:?}");
        assert!(l.sub_lat.abs() <= 51.7);
        let passes = iss.passes(&o, t0, 24.0, 0.0);
        // A 51.6° orbit over London: several passes a day.
        assert!((3..=8).contains(&passes.len()), "{}", passes.len());
        for p in &passes {
            assert!(p.aos < p.tca && p.tca < p.los && p.max_el > 0.0 && p.max_el <= 90.0, "{p:?}");
            let mins = (p.los - p.aos).num_seconds() as f64 / 60.0;
            assert!(mins > 0.5 && mins < 12.0, "{mins}");
            // At AOS the satellite approaches (lower range rate than at LOS).
            let up = iss.doppler(&o, p.aos + Duration::seconds(5), 145.8e6).unwrap();
            let down = iss.doppler(&o, p.los - Duration::seconds(5), 145.8e6).unwrap();
            assert!(up > 145.8e6 && down < 145.8e6 && up - 145.8e6 < 4000.0, "{up} {down}");
        }
        assert!(Sat::new("x", "1 bad", "2 bad").is_err());
    }
}
