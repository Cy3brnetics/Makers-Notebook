//! Snapshots of each view: one display list rendered to SVG or, with a
//! small anti-aliased rasteriser and an uncompressed-deflate encoder, to PNG.

use crate::font;
use crate::geom::{point_in_poly, seg_dist, Anchor, Prim, P};
use crate::model::{Circuit, Layer};
use crate::views;
use crate::View;
use std::fmt::Write;

#[derive(Debug, Clone)]
enum Paint {
    Line {
        a: P,
        b: P,
        w: f64,
        color: String,
        dash: bool,
    },
    Circle {
        c: P,
        r: f64,
        fill: Option<String>,
        stroke: Option<(String, f64)>,
    },
    Poly {
        pts: Vec<P>,
        fill: Option<String>,
        stroke: Option<(String, f64)>,
        closed: bool,
    },
    Text {
        at: P,
        s: String,
        size: f64,
        color: String,
        anchor: Anchor,
    },
}

struct Scene {
    bounds: [f64; 4],
    bg: String,
    paints: Vec<Paint>,
}

fn arc_pts(a: P, m: P, b: P) -> Vec<P> {
    vec![a, m, b]
}

fn add_prim(out: &mut Vec<Paint>, p: &Prim, stroke: &str, fill: Option<&str>) {
    match p {
        Prim::Line { a, b, w } => out.push(Paint::Line {
            a: *a,
            b: *b,
            w: w.max(0.05),
            color: stroke.into(),
            dash: false,
        }),
        Prim::Rect { a, b, w, fill: f } => out.push(Paint::Poly {
            pts: vec![*a, [b[0], a[1]], *b, [a[0], b[1]]],
            fill: if *f { fill.map(String::from) } else { None },
            stroke: Some((stroke.into(), w.max(0.05))),
            closed: true,
        }),
        Prim::Circle { c, r, w, fill: f } => out.push(Paint::Circle {
            c: *c,
            r: *r,
            fill: if *f {
                Some(fill.unwrap_or(stroke).into())
            } else {
                None
            },
            stroke: (*w > 0.0 || !*f).then(|| (stroke.to_string(), w.max(0.05))),
        }),
        Prim::Arc { a, m, b, w } => out.push(Paint::Poly {
            pts: arc_pts(*a, *m, *b),
            fill: None,
            stroke: Some((stroke.into(), w.max(0.05))),
            closed: false,
        }),
        Prim::Poly {
            pts,
            w,
            fill: f,
            closed,
        } => out.push(Paint::Poly {
            pts: pts.clone(),
            fill: if *f {
                Some(fill.unwrap_or(stroke).into())
            } else {
                None
            },
            stroke: (*w > 0.0 || !*f).then(|| (stroke.to_string(), w.max(0.05))),
            closed: *closed,
        }),
        Prim::Text {
            at,
            s,
            size,
            anchor,
        } => out.push(Paint::Text {
            at: *at,
            s: s.clone(),
            size: *size,
            color: fill.unwrap_or(stroke).into(),
            anchor: *anchor,
        }),
    }
}

fn shape(out: &mut Vec<Paint>, s: &views::Shape, stroke: &str, fill: &str) {
    let st = s.stroke.as_deref().unwrap_or(stroke);
    let fi = s.fill.as_deref().unwrap_or(fill);
    add_prim(out, &s.prim, st, Some(fi));
}

fn breadboard_scene(c: &Circuit) -> Scene {
    let m = c.breadboard_view();
    let mut p = Vec::new();
    for b in &m.boards {
        p.push(Paint::Poly {
            pts: vec![
                [b.x, b.y],
                [b.x + b.w, b.y],
                [b.x + b.w, b.y + b.h],
                [b.x, b.y + b.h],
            ],
            fill: Some("#f3f1ea".into()),
            stroke: Some(("#c9c4b5".into(), 0.1)),
            closed: true,
        });
        if b.kind.has_rails() {
            for (y, col) in [
                (0.4, "#d1242f"),
                (2.6, "#0969da"),
                (16.4, "#d1242f"),
                (18.6, "#0969da"),
            ] {
                p.push(Paint::Line {
                    a: [b.x + 1.0, b.y + y],
                    b: [b.x + b.w - 1.0, b.y + y],
                    w: 0.08,
                    color: col.into(),
                    dash: false,
                });
            }
        }
        let ch = if b.kind.has_rails() { 9.5 } else { 6.5 };
        p.push(Paint::Poly {
            pts: vec![
                [b.x + 0.5, b.y + ch - 0.4],
                [b.x + b.w - 0.5, b.y + ch - 0.4],
                [b.x + b.w - 0.5, b.y + ch + 0.4],
                [b.x + 0.5, b.y + ch + 0.4],
            ],
            fill: Some("#e2ded2".into()),
            stroke: None,
            closed: true,
        });
        for h in &b.holes {
            p.push(Paint::Poly {
                pts: vec![
                    [h.x - 0.18, h.y - 0.18],
                    [h.x + 0.18, h.y - 0.18],
                    [h.x + 0.18, h.y + 0.18],
                    [h.x - 0.18, h.y + 0.18],
                ],
                fill: Some("#3b3b3b".into()),
                stroke: None,
                closed: true,
            });
        }
    }
    for part in &m.parts {
        for s in &part.body {
            shape(&mut p, s, "#333333", "#888888");
        }
        for pin in &part.pins {
            p.push(Paint::Circle {
                c: [pin.x, pin.y],
                r: 0.16,
                fill: Some("#b8b8b8".into()),
                stroke: None,
            });
        }
    }
    for w in &m.wires {
        p.push(Paint::Line {
            a: w.a,
            b: w.b,
            w: 0.3,
            color: views::wire_hex(&w.color).into(),
            dash: false,
        });
        for e in [w.a, w.b] {
            p.push(Paint::Circle {
                c: e,
                r: 0.2,
                fill: Some("#9a9a9a".into()),
                stroke: None,
            });
        }
    }
    for r in &m.ratsnest {
        p.push(Paint::Line {
            a: r.a,
            b: r.b,
            w: 0.08,
            color: "#e11d48".into(),
            dash: true,
        });
    }
    Scene {
        bounds: m.bounds,
        bg: "#ffffff".into(),
        paints: p,
    }
}

fn schematic_scene(c: &Circuit) -> Scene {
    let m = c.schematic_view();
    let mut p = Vec::new();
    for s in &m.symbols {
        for b in &s.body {
            shape(&mut p, b, "#7a1f1f", "#fff6d6");
        }
        for pin in &s.pins {
            p.push(Paint::Line {
                a: pin.at,
                b: pin.inner,
                w: 0.15,
                color: "#7a1f1f".into(),
                dash: false,
            });
            if s.show_pin_names {
                let left = pin.inner[0] >= pin.at[0];
                p.push(Paint::Text {
                    at: [
                        pin.inner[0] + if left { 0.5 } else { -0.5 },
                        pin.inner[1] + 0.4,
                    ],
                    s: pin.name.clone(),
                    size: 1.0,
                    color: "#0b4f6c".into(),
                    anchor: if left { Anchor::Start } else { Anchor::End },
                });
            }
        }
    }
    for w in &m.wires {
        for s in w.pts.windows(2) {
            p.push(Paint::Line {
                a: s[0],
                b: s[1],
                w: 0.2,
                color: "#1a6e1a".into(),
                dash: false,
            });
        }
    }
    for l in &m.labels {
        p.push(Paint::Line {
            a: l.pin_at,
            b: l.at,
            w: 0.2,
            color: "#1a6e1a".into(),
            dash: false,
        });
        if l.power {
            let up = if l.ground { 1.0 } else { -1.0 };
            p.push(Paint::Line {
                a: [l.at[0] - 1.27, l.at[1]],
                b: [l.at[0] + 1.27, l.at[1]],
                w: 0.25,
                color: "#7a1f1f".into(),
                dash: false,
            });
            p.push(Paint::Text {
                at: [
                    l.at[0],
                    l.at[1] + up * 2.2 + if up > 0.0 { 0.6 } else { 0.0 },
                ],
                s: l.net.clone(),
                size: 1.0,
                color: "#7a1f1f".into(),
                anchor: Anchor::Middle,
            });
        } else {
            p.push(Paint::Text {
                at: [l.at[0] + 0.4, l.at[1] - 0.4],
                s: l.net.clone(),
                size: 1.1,
                color: "#0b4f6c".into(),
                anchor: Anchor::Start,
            });
        }
    }
    for r in &m.ratsnest {
        p.push(Paint::Line {
            a: r.a,
            b: r.b,
            w: 0.12,
            color: "#e11d48".into(),
            dash: true,
        });
    }
    Scene {
        bounds: m.bounds,
        bg: "#ffffff".into(),
        paints: p,
    }
}

fn pcb_scene(c: &Circuit) -> Scene {
    let m = c.pcb_view();
    let mut p = Vec::new();
    if let Some([w, h]) = m.board {
        p.push(Paint::Poly {
            pts: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
            fill: Some("#1f4d2b".into()),
            stroke: Some(("#e6e1c5".into(), 0.15)),
            closed: true,
        });
    }
    for layer in [Layer::Bottom, Layer::Top] {
        let col = if layer == Layer::Top {
            "#c8553d"
        } else {
            "#3d7cc8"
        };
        for (pts, _) in crate::export::pour_fill(c, layer) {
            p.push(Paint::Poly {
                pts,
                fill: Some(format!("{col}55")),
                stroke: None,
                closed: true,
            });
        }
        for t in m.traces.iter().filter(|t| t.layer == layer) {
            for s in t.pts.windows(2) {
                p.push(Paint::Line {
                    a: s[0],
                    b: s[1],
                    w: t.w,
                    color: col.into(),
                    dash: false,
                });
            }
        }
    }
    for f in &m.footprints {
        for d in &f.pads {
            let wp = crate::place::WorldPad {
                part: String::new(),
                pad: d.pad.clone(),
                at: d.at,
                shape: d.shape,
                size: d.size,
                rot: d.rot,
                drill: d.drill,
                layers: d.layers.clone(),
            };
            match wp.shape() {
                crate::geom::Shape::Capsule { a, b, r } => {
                    if crate::geom::dist(a, b) < 1e-9 {
                        p.push(Paint::Circle {
                            c: a,
                            r,
                            fill: Some("#d9b44a".into()),
                            stroke: None,
                        });
                    } else {
                        p.push(Paint::Line {
                            a,
                            b,
                            w: 2.0 * r,
                            color: "#d9b44a".into(),
                            dash: false,
                        });
                    }
                }
                crate::geom::Shape::Poly(pts) => p.push(Paint::Poly {
                    pts,
                    fill: Some("#d9b44a".into()),
                    stroke: None,
                    closed: true,
                }),
            }
            if let Some(dr) = d.drill {
                p.push(Paint::Circle {
                    c: d.at,
                    r: dr / 2.0,
                    fill: Some("#111111".into()),
                    stroke: None,
                });
            }
        }
        for s in &f.silk {
            add_prim(&mut p, s, "#f2f2f2", None);
        }
        p.push(Paint::Text {
            at: f.ref_at,
            s: f.reference.clone(),
            size: 1.0,
            color: "#f2f2f2".into(),
            anchor: Anchor::Middle,
        });
    }
    for v in &m.vias {
        p.push(Paint::Circle {
            c: v.at,
            r: v.d / 2.0,
            fill: Some("#bfbfbf".into()),
            stroke: None,
        });
        p.push(Paint::Circle {
            c: v.at,
            r: v.drill / 2.0,
            fill: Some("#111111".into()),
            stroke: None,
        });
    }
    for r in &m.ratsnest {
        p.push(Paint::Line {
            a: r.a,
            b: r.b,
            w: 0.1,
            color: "#f5d90a".into(),
            dash: true,
        });
    }
    Scene {
        bounds: m.bounds,
        bg: "#101418".into(),
        paints: p,
    }
}

fn scene(c: &Circuit, v: View) -> Scene {
    match v {
        View::Breadboard => breadboard_scene(c),
        View::Schematic => schematic_scene(c),
        View::Pcb => pcb_scene(c),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn f(v: f64) -> String {
    crate::geom::num(v)
}

/// SVG snapshot of a view.
pub fn svg(c: &Circuit, v: View) -> String {
    let s = scene(c, v);
    let [x0, y0, x1, y1] = s.bounds;
    let (w, h) = (x1 - x0, y1 - y0);
    let mut o = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}mm\" height=\"{}mm\" stroke-linecap=\"round\" stroke-linejoin=\"round\">\n", f(x0), f(y0), f(w), f(h), f(w * if v == View::Breadboard { 2.54 } else { 1.0 }), f(h * if v == View::Breadboard { 2.54 } else { 1.0 }));
    let _ = writeln!(
        o,
        "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"/>",
        f(x0),
        f(y0),
        f(w),
        f(h),
        s.bg
    );
    let st = |st: &Option<(String, f64)>| {
        st.as_ref()
            .map(|(c, w)| format!(" stroke=\"{c}\" stroke-width=\"{}\"", f(*w)))
            .unwrap_or_default()
    };
    for p in &s.paints {
        match p {
            Paint::Line {
                a,
                b,
                w,
                color,
                dash,
            } => {
                let _ = writeln!(o, "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{color}\" stroke-width=\"{}\"{}/>", f(a[0]), f(a[1]), f(b[0]), f(b[1]), f(*w), if *dash { format!(" stroke-dasharray=\"{} {}\"", f(w * 4.0), f(w * 3.0)) } else { String::new() });
            }
            Paint::Circle { c, r, fill, stroke } => {
                let _ = writeln!(
                    o,
                    "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\"{}/>",
                    f(c[0]),
                    f(c[1]),
                    f(*r),
                    fill.as_deref().unwrap_or("none"),
                    st(stroke)
                );
            }
            Paint::Poly {
                pts,
                fill,
                stroke,
                closed,
            } => {
                let pts: Vec<String> = pts
                    .iter()
                    .map(|q| format!("{},{}", f(q[0]), f(q[1])))
                    .collect();
                let _ = writeln!(
                    o,
                    "<{} points=\"{}\" fill=\"{}\"{}/>",
                    if *closed { "polygon" } else { "polyline" },
                    pts.join(" "),
                    fill.as_deref().unwrap_or("none"),
                    st(stroke)
                );
            }
            Paint::Text {
                at,
                s,
                size,
                color,
                anchor,
            } => {
                let a = match anchor {
                    Anchor::Start => "start",
                    Anchor::Middle => "middle",
                    Anchor::End => "end",
                };
                let _ = writeln!(o, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" text-anchor=\"{a}\" dominant-baseline=\"middle\" fill=\"{color}\">{}</text>", f(at[0]), f(at[1]), f(*size), esc(s));
            }
        }
    }
    o.push_str("</svg>\n");
    o
}

// ------------------------------------------------------------------ raster

fn rgba(s: &str) -> [u8; 4] {
    let h = s.trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    match h.len() {
        8 => [p(0), p(2), p(4), p(6)],
        6 => [p(0), p(2), p(4), 255],
        _ => [128, 128, 128, 255],
    }
}

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
    x0: f64,
    y0: f64,
    k: f64,
}

const SUB: [(f64, f64); 4] = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];

impl Canvas {
    fn to_px(&self, p: P) -> P {
        [(p[0] - self.x0) * self.k, (p[1] - self.y0) * self.k]
    }
    /// Paint where `inside(pixel point)` holds, over a pixel bbox.
    fn cover(&mut self, bb: [f64; 4], color: [u8; 4], inside: &dyn Fn(P) -> bool) {
        let x0 = bb[0].floor().max(0.0) as usize;
        let y0 = bb[1].floor().max(0.0) as usize;
        let x1 = (bb[2].ceil().max(0.0) as usize).min(self.w);
        let y1 = (bb[3].ceil().max(0.0) as usize).min(self.h);
        let a = color[3] as f32 / 255.0;
        let col = [color[0] as f32, color[1] as f32, color[2] as f32];
        for y in y0..y1 {
            for x in x0..x1 {
                let n = SUB
                    .iter()
                    .filter(|(dx, dy)| inside([x as f64 + dx, y as f64 + dy]))
                    .count();
                if n > 0 {
                    let t = a * n as f32 / 4.0;
                    let px = &mut self.px[y * self.w + x];
                    for i in 0..3 {
                        px[i] = px[i] * (1.0 - t) + col[i] * t;
                    }
                }
            }
        }
    }
    fn line(&mut self, a: P, b: P, w: f64, color: [u8; 4]) {
        let (a, b) = (self.to_px(a), self.to_px(b));
        let r = (w * self.k / 2.0).max(0.5);
        self.cover(
            [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ],
            color,
            &|p| seg_dist(p, a, b) <= r,
        );
    }
}

fn paint(cv: &mut Canvas, p: &Paint) {
    match p {
        Paint::Line {
            a,
            b,
            w,
            color,
            dash,
        } => {
            let col = rgba(color);
            if *dash {
                let len = crate::geom::dist(*a, *b);
                let step = (w * 7.0).max(0.5);
                let mut t = 0.0;
                while t < len {
                    let e = (t + step * 4.0 / 7.0).min(len);
                    let pa = [
                        a[0] + (b[0] - a[0]) * t / len,
                        a[1] + (b[1] - a[1]) * t / len,
                    ];
                    let pb = [
                        a[0] + (b[0] - a[0]) * e / len,
                        a[1] + (b[1] - a[1]) * e / len,
                    ];
                    cv.line(pa, pb, *w, col);
                    t += step;
                }
            } else {
                cv.line(*a, *b, *w, col);
            }
        }
        Paint::Circle { c, r, fill, stroke } => {
            let cc = cv.to_px(*c);
            let rr = r * cv.k;
            if let Some(fl) = fill {
                cv.cover(
                    [cc[0] - rr, cc[1] - rr, cc[0] + rr, cc[1] + rr],
                    rgba(fl),
                    &|p| crate::geom::dist(p, cc) <= rr,
                );
            }
            if let Some((col, w)) = stroke {
                let hw = (w * cv.k / 2.0).max(0.5);
                cv.cover(
                    [
                        cc[0] - rr - hw,
                        cc[1] - rr - hw,
                        cc[0] + rr + hw,
                        cc[1] + rr + hw,
                    ],
                    rgba(col),
                    &|p| (crate::geom::dist(p, cc) - rr).abs() <= hw,
                );
            }
        }
        Paint::Poly {
            pts,
            fill,
            stroke,
            closed,
        } => {
            let px: Vec<P> = pts.iter().map(|q| cv.to_px(*q)).collect();
            if let (Some(fl), Some(bb)) = (fill, crate::geom::bbox_of(px.iter().copied())) {
                cv.cover(bb, rgba(fl), &|p| point_in_poly(p, &px));
            }
            if let Some((col, w)) = stroke {
                let n = pts.len();
                for i in 0..n.saturating_sub(usize::from(!closed)) {
                    cv.line(pts[i], pts[(i + 1) % n], *w, rgba(col));
                }
            }
        }
        Paint::Text {
            at,
            s,
            size,
            color,
            anchor,
        } => {
            let h = size * 0.75;
            let wd = font::width(s, h);
            let x = match anchor {
                Anchor::Start => at[0],
                Anchor::Middle => at[0] - wd / 2.0,
                Anchor::End => at[0] - wd,
            };
            for (a, b) in font::strokes(s, [x, at[1] - h / 2.0], h) {
                cv.line(a, b, h * 0.14, rgba(color));
            }
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for b in data {
        c ^= *b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend(crc32(&body).to_be_bytes());
}

/// PNG snapshot of a view at `px_per_unit` pixels per unit (mm, or pitch on the breadboard).
pub fn png(c: &Circuit, v: View, px_per_unit: f64) -> Vec<u8> {
    let s = scene(c, v);
    let [x0, y0, x1, y1] = s.bounds;
    let k = px_per_unit.clamp(0.5, 40.0);
    let w = (((x1 - x0) * k).ceil() as usize).clamp(1, 8000);
    let h = (((y1 - y0) * k).ceil() as usize).clamp(1, 8000);
    let bg = rgba(&s.bg);
    let mut cv = Canvas {
        w,
        h,
        px: vec![[bg[0] as f32, bg[1] as f32, bg[2] as f32]; w * h],
        x0,
        y0,
        k,
    };
    for p in &s.paints {
        paint(&mut cv, p);
    }
    // Raw scanlines (filter 0) in stored deflate blocks.
    let mut raw = Vec::with_capacity(h * (w * 3 + 1));
    for y in 0..h {
        raw.push(0u8);
        for x in 0..w {
            let p = cv.px[y * w + x];
            raw.extend([p[0].round() as u8, p[1].round() as u8, p[2].round() as u8]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i == blocks.len() - 1));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut bsum) = (1u32, 0u32);
    for x in &raw {
        a = (a + *x as u32) % 65521;
        bsum = (bsum + a) % 65521;
    }
    z.extend(((bsum << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend((w as u32).to_be_bytes());
    ihdr.extend((h as u32).to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}
