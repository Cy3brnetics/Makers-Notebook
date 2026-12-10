//! Planar ASCII DXF entities in drawing coordinates. Unitless drawings use mm.
use crate::svg::{Drawing, Shape};

pub const MAX_BYTES: usize = 16 * 1024 * 1024;

type Field<'a> = (u16, &'a str);

fn field<'a>(fields: &[Field<'a>], code: u16) -> Option<&'a str> {
    fields.iter().find(|f| f.0 == code).map(|f| f.1)
}

fn number(value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| "invalid DXF number".into())
}

fn entity(kind: &str, fields: &[Field], scale: f64) -> Result<Shape, String> {
    let n =
        |code| number(field(fields, code).ok_or_else(|| format!("{kind} missing group {code}"))?);
    for (code, value) in fields {
        match code {
            30 | 31 | 38 | 39 | 210 | 220 if number(value)? != 0.0 => {
                return Err("expected planar DXF geometry".into())
            }
            230 if number(value)? != 1.0 => return Err("unsupported extrusion direction".into()),
            _ => (),
        }
    }
    let pts = match kind {
        "LINE" => vec![(n(10)?, n(20)?), (n(11)?, n(21)?)],
        "CIRCLE" | "ARC" => {
            let (cx, cy, radius) = (n(10)?, n(20)?, n(40)?);
            let (start, sweep) = if kind == "CIRCLE" {
                (0.0, 360.0)
            } else {
                let start = n(50)?.rem_euclid(360.0);
                (start, (n(51)?.rem_euclid(360.0) - start).rem_euclid(360.0))
            };
            if radius <= 0.0 || sweep == 0.0 {
                return Err("invalid DXF arc".into());
            }
            // Bound chord deviation to 0.05 mm and include quadrant extrema.
            let step = (4.0 * (0.025 / (radius * scale)).min(1.0).sqrt().asin())
                .to_degrees()
                .min(45.0);
            if sweep / step > 65536.0 {
                return Err("DXF curve requires too many segments".into());
            }
            let point = |angle: f64| {
                (
                    cx + radius * angle.to_radians().cos(),
                    cy + radius * angle.to_radians().sin(),
                )
            };
            let mut points = vec![point(start)];
            let mut from = start;
            while from < start + sweep {
                let end = (((from / 90.0).floor() + 1.0) * 90.0).min(start + sweep);
                let count = ((end - from) / step).ceil() as usize;
                points.extend(
                    (1..=count).map(|i| point(from + (end - from) * i as f64 / count as f64)),
                );
                from = end;
            }
            if kind == "CIRCLE" {
                *points.last_mut().unwrap() = points[0];
            }
            points
        }
        "LWPOLYLINE" => {
            let mut points = Vec::new();
            let mut x = None;
            for &(code, value) in fields {
                match code {
                    10 if x.is_none() => x = Some(number(value)?),
                    20 if x.is_some() => points.push((x.take().unwrap(), number(value)?)),
                    10 | 20 => return Err("incomplete DXF vertex".into()),
                    42 if number(value)? != 0.0 => {
                        return Err("curved polyline segments are unsupported".into())
                    }
                    _ => (),
                }
            }
            if x.is_some() || points.len() < 2 || n(90)? != points.len() as f64 {
                return Err("invalid DXF vertex count".into());
            }
            if field(fields, 70)
                .unwrap_or("0")
                .parse::<u16>()
                .map_err(|_| "invalid polyline flags")?
                & 1
                != 0
            {
                points.push(points[0]);
            }
            points
        }
        _ => return Err(format!("unsupported DXF entity {kind}")),
    };
    Ok(Shape {
        color: field(fields, 8).unwrap_or("0").to_owned(),
        pts,
    })
}

pub fn parse(text: &str) -> Result<Drawing, String> {
    if text.len() > MAX_BYTES {
        return Err("DXF exceeds the 16 MiB import limit".into());
    }
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let mut pairs = Vec::new();
    while let Some(code) = lines.next() {
        let code = code.trim().parse().map_err(|_| "invalid DXF group code")?;
        let value = lines.next().ok_or("missing DXF group value")?.trim();
        if code != 999 {
            pairs.push((code, value));
        }
    }
    let mut section = None;
    let mut shapes = Vec::new();
    let mut point_count = 0usize;
    let mut scale = 1.0;
    let mut cursor = 0;
    let mut eof = false;
    while cursor < pairs.len() {
        let (code, kind) = pairs[cursor];
        if code != 0 || eof {
            return Err("invalid DXF record".into());
        }
        cursor += 1;
        let start = cursor;
        while cursor < pairs.len() && pairs[cursor].0 != 0 {
            cursor += 1;
        }
        let fields = &pairs[start..cursor];
        match kind {
            "SECTION" if section.is_none() => {
                section = Some(field(fields, 2).ok_or("missing DXF section name")?);
                if section == Some("HEADER") {
                    for (i, pair) in fields.iter().enumerate() {
                        if *pair == (9, "$INSUNITS") {
                            scale = match fields.get(i + 1) {
                                Some((70, "0" | "4")) => 1.0,
                                Some((70, "1")) => 25.4,
                                Some((70, "2")) => 304.8,
                                Some((70, "5")) => 10.0,
                                Some((70, "6")) => 1000.0,
                                _ => return Err("unsupported DXF drawing units".into()),
                            };
                        }
                    }
                }
            }
            "ENDSEC" if section.take().is_some() && fields.is_empty() => (),
            "EOF" if section.is_none() && fields.is_empty() => eof = true,
            "SECTION" | "ENDSEC" | "EOF" => return Err("invalid DXF section boundary".into()),
            _ if section == Some("ENTITIES") => {
                let shape = entity(kind, fields, scale)?;
                point_count += shape.pts.len();
                if point_count > 1_000_000 {
                    return Err("DXF exceeds one million path points".into());
                }
                shapes.push(shape);
            }
            _ if section.is_some() => (),
            _ => return Err("DXF entity outside section".into()),
        }
    }
    if !eof || shapes.is_empty() {
        return Err("incomplete or empty DXF drawing".into());
    }
    let mut min = (f64::INFINITY, f64::INFINITY);
    let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in shapes.iter_mut().flat_map(|s| &mut s.pts) {
        p.0 *= scale;
        p.1 *= scale;
        if !p.0.is_finite() || !p.1.is_finite() {
            return Err("DXF coordinate overflow".into());
        }
        min = (min.0.min(p.0), min.1.min(p.1));
        max = (max.0.max(p.0), max.1.max(p.1));
    }
    let (width_mm, height_mm) = (max.0 - min.0, max.1 - min.1);
    if !width_mm.is_finite() || !height_mm.is_finite() {
        return Err("DXF extent overflow".into());
    }
    Ok(Drawing {
        width_mm,
        height_mm,
        shapes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "0\nSECTION\n2\nHEADER\n9\n$INSUNITS\n70\n1\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nscore\n10\n-1\n20\n0\n11\n1\n21\n1\n0\nLWPOLYLINE\n90\n3\n70\n1\n10\n0\n20\n0\n10\n1\n20\n0\n10\n1\n20\n1\n0\nCIRCLE\n10\n0\n20\n0\n40\n1\n0\nARC\n10\n0\n20\n0\n40\n1\n50\n270\n51\n90\n0\nENDSEC\n0\nEOF\n";
    #[test]
    fn layers_units_and_paths() {
        let d = parse(&FILE.replace('\n', "\r\n")).unwrap();
        assert_eq!((d.width_mm, d.height_mm), (50.8, 50.8));
        assert_eq!(d.shapes.len(), 4);
        assert_eq!(d.shapes[0].color, "score");
        assert_eq!(d.shapes[0].pts[0], (-25.4, 0.0));
        assert_eq!(d.shapes[1].pts.first(), d.shapes[1].pts.last());
        assert_eq!(d.shapes[2].pts.first(), d.shapes[2].pts.last());
        assert!(d.shapes[3].pts.iter().all(|p| p.0 >= -1e-10));
    }

    #[test]
    fn drawing_layer_drives_the_existing_toolpath_generator() {
        use crate::svg::{laser_gcode, Layer};
        use std::collections::BTreeMap;
        let d = parse(FILE).unwrap();
        let layers = BTreeMap::from([("score".to_owned(), Layer {
            enabled: true, passes: 1, speed: 600.0, power: 100.0,
        })]);
        let job = laser_gcode(&d, &layers, 1000.0, 3000.0);
        assert!((job.cut_mm - 50.8f64.hypot(25.4)).abs() < 1e-9);
        assert!(job.gcode.contains("S100 F600"));
    }

    #[test]
    fn rejects_partial_and_malformed_geometry() {
        for bad in [
            FILE.replace("EOF", ""),
            FILE.replace("21\n1", "21\nNaN"),
            FILE.replace("90\n3", "90\n2"),
            FILE.replace("CIRCLE", "SPLINE"),
            FILE.replace("ENDSEC", "SECTION"),
            FILE.replace("70\n1", "70\n99"),
        ] {
            assert!(parse(&bad).is_err());
        }
    }
}
