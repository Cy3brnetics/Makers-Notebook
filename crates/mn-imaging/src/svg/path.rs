//! SVG path data and transforms: parse, re-serialize with rounding, and
//! flatten to polylines (beziers and arcs within a tolerance).

pub type Pt = (f64, f64);

/// Affine matrix `[a c e; b d f; 0 0 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl M {
    pub const ID: M = M { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// `self * n`: apply `n` first, then `self`.
    pub fn then_apply(self, n: M) -> M {
        M {
            a: self.a * n.a + self.c * n.b,
            b: self.b * n.a + self.d * n.b,
            c: self.a * n.c + self.c * n.d,
            d: self.b * n.c + self.d * n.d,
            e: self.a * n.e + self.c * n.f + self.e,
            f: self.b * n.e + self.d * n.f + self.f,
        }
    }

    pub fn apply(&self, p: Pt) -> Pt {
        (self.a * p.0 + self.c * p.1 + self.e, self.b * p.0 + self.d * p.1 + self.f)
    }

    /// Approximate uniform scale (for tolerance conversion).
    pub fn scale(&self) -> f64 {
        ((self.a * self.d - self.b * self.c).abs()).sqrt().max(1e-9)
    }
}

/// Parse an SVG `transform` list.
pub fn parse_transform(s: &str) -> Result<M, String> {
    let mut m = M::ID;
    let mut rest = s.trim();
    while !rest.is_empty() {
        let open = rest.find('(').ok_or_else(|| format!("bad transform {s:?}"))?;
        let close = rest.find(')').ok_or_else(|| format!("bad transform {s:?}"))?;
        if close < open {
            return Err(format!("bad transform {s:?}"));
        }
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let mut lx = Lexer::new(&rest[open + 1..close]);
        let mut v = Vec::new();
        while let Some(x) = lx.number() {
            v.push(x);
            if v.len() > 6 {
                return Err(format!("too many numbers in {name}()"));
            }
        }
        let g = |i: usize, d: f64| v.get(i).copied().unwrap_or(d);
        let t = match (name, v.len()) {
            ("matrix", 6) => M { a: v[0], b: v[1], c: v[2], d: v[3], e: v[4], f: v[5] },
            ("translate", 1 | 2) => M { e: v[0], f: g(1, 0.0), ..M::ID },
            ("scale", 1 | 2) => M { a: v[0], d: g(1, v[0]), ..M::ID },
            ("rotate", 1 | 3) => {
                let r = v[0].to_radians();
                let rot = M { a: r.cos(), b: r.sin(), c: -r.sin(), d: r.cos(), ..M::ID };
                let (cx, cy) = (g(1, 0.0), g(2, 0.0));
                M { e: cx, f: cy, ..M::ID }.then_apply(rot).then_apply(M { e: -cx, f: -cy, ..M::ID })
            }
            ("skewX", 1) => M { c: v[0].to_radians().tan(), ..M::ID },
            ("skewY", 1) => M { b: v[0].to_radians().tan(), ..M::ID },
            _ => return Err(format!("unsupported transform {name}() with {} numbers", v.len())),
        };
        m = m.then_apply(t);
        rest = rest[close + 1..].trim();
    }
    Ok(m)
}

pub struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(s: &'a str) -> Self {
        Lexer { s: s.as_bytes(), i: 0 }
    }
    fn sep(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }
    pub fn done(&mut self) -> bool {
        self.sep();
        self.i >= self.s.len()
    }
    pub fn number(&mut self) -> Option<f64> {
        self.sep();
        let start = self.i;
        let s = self.s;
        let mut j = self.i;
        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        let mut digits = false;
        while j < s.len() && s[j].is_ascii_digit() {
            j += 1;
            digits = true;
        }
        if j < s.len() && s[j] == b'.' {
            j += 1;
            while j < s.len() && s[j].is_ascii_digit() {
                j += 1;
                digits = true;
            }
        }
        if !digits {
            return None;
        }
        if j < s.len() && (s[j] == b'e' || s[j] == b'E') {
            let mut k = j + 1;
            if k < s.len() && (s[k] == b'+' || s[k] == b'-') {
                k += 1;
            }
            if k < s.len() && s[k].is_ascii_digit() {
                while k < s.len() && s[k].is_ascii_digit() {
                    k += 1;
                }
                j = k;
            }
        }
        let v: f64 = std::str::from_utf8(&s[start..j]).ok()?.parse().ok()?;
        self.i = j;
        v.is_finite().then_some(v)
    }
    fn flag(&mut self) -> Option<f64> {
        self.sep();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Some(0.0)
            }
            Some(b'1') => {
                self.i += 1;
                Some(1.0)
            }
            _ => None,
        }
    }
    fn cmd(&mut self) -> Option<u8> {
        self.sep();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }
}

/// One path command with its numbers (implicit repeats expanded).
#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub cmd: u8,
    pub args: Vec<f64>,
}

fn arity(c: u8) -> Option<usize> {
    Some(match c.to_ascii_uppercase() {
        b'M' | b'L' | b'T' => 2,
        b'H' | b'V' => 1,
        b'C' => 6,
        b'S' | b'Q' => 4,
        b'A' => 7,
        b'Z' => 0,
        _ => return None,
    })
}

pub fn parse_path(d: &str) -> Result<Vec<Seg>, String> {
    if d.len() > 5_000_000 {
        return Err("path data too long".into());
    }
    let mut lx = Lexer::new(d);
    let mut out = Vec::new();
    let mut cur: Option<u8> = None;
    while !lx.done() {
        let c = match lx.cmd() {
            Some(c) => {
                arity(c).ok_or_else(|| format!("unknown path command {:?}", c as char))?;
                c
            }
            None => {
                let c = cur.ok_or("path data must start with a command")?;
                if c.eq_ignore_ascii_case(&b'Z') {
                    return Err("numbers after Z".into());
                }
                // After M, implicit repeats are L.
                match c {
                    b'M' => b'L',
                    b'm' => b'l',
                    c => c,
                }
            }
        };
        if out.is_empty() && !c.eq_ignore_ascii_case(&b'M') {
            return Err("path data must start with M".into());
        }
        let n = arity(c).unwrap_or(0);
        let mut args = Vec::with_capacity(n);
        for k in 0..n {
            let v = if c.eq_ignore_ascii_case(&b'A') && (k == 3 || k == 4) { lx.flag() } else { lx.number() };
            args.push(v.ok_or_else(|| format!("command {} needs {n} numbers", c as char))?);
        }
        out.push(Seg { cmd: c, args });
        cur = Some(c);
        if out.len() > 1_000_000 {
            return Err("path has too many segments".into());
        }
    }
    Ok(out)
}

/// Format a number with at most `dec` decimals, no trailing zeros, no `-0`.
pub fn fmt(v: f64, dec: usize) -> String {
    let s = format!("{v:.dec$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

pub fn write_path(segs: &[Seg], dec: usize) -> String {
    let mut s = String::new();
    for (i, g) in segs.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push(g.cmd as char);
        for (k, a) in g.args.iter().enumerate() {
            if k > 0 || !g.args.is_empty() {
                s.push(if k == 0 { ' ' } else { ',' });
            }
            if g.cmd.eq_ignore_ascii_case(&b'A') && (k == 3 || k == 4) {
                s.push(if *a != 0.0 { '1' } else { '0' });
            } else {
                s.push_str(&fmt(*a, dec));
            }
        }
    }
    s
}

/// Round every number in a plain number list (points, viewBox, x, ...).
pub fn round_list(s: &str, dec: usize) -> String {
    let mut lx = Lexer::new(s);
    let mut v = Vec::new();
    while let Some(x) = lx.number() {
        v.push(fmt(x, dec));
    }
    if !lx.done() || v.is_empty() {
        return s.to_string(); // not a plain number list (units, keywords): leave it
    }
    v.join(" ")
}

/// Polylines from path data: (points, closed).
pub fn flatten(segs: &[Seg], tol: f64) -> Vec<(Vec<Pt>, bool)> {
    let tol = tol.max(1e-6);
    let mut out: Vec<(Vec<Pt>, bool)> = Vec::new();
    let mut poly: Vec<Pt> = Vec::new();
    let (mut cur, mut start) = ((0.0, 0.0), (0.0, 0.0));
    let mut last_ctrl: Option<Pt> = None; // reflected control for S/T
    let mut last_cmd = b'M';
    let flush = |poly: &mut Vec<Pt>, out: &mut Vec<(Vec<Pt>, bool)>, closed: bool| {
        if poly.len() >= 2 {
            out.push((std::mem::take(poly), closed));
        } else {
            poly.clear();
        }
    };
    for g in segs {
        let rel = g.cmd.is_ascii_lowercase();
        let up = g.cmd.to_ascii_uppercase();
        let a = &g.args;
        let p = |x: f64, y: f64| if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
        match up {
            b'M' => {
                flush(&mut poly, &mut out, false);
                cur = p(a[0], a[1]);
                start = cur;
                poly.push(cur);
                last_ctrl = None;
            }
            b'L' => {
                cur = p(a[0], a[1]);
                poly.push(cur);
                last_ctrl = None;
            }
            b'H' => {
                cur = (if rel { cur.0 + a[0] } else { a[0] }, cur.1);
                poly.push(cur);
                last_ctrl = None;
            }
            b'V' => {
                cur = (cur.0, if rel { cur.1 + a[0] } else { a[0] });
                poly.push(cur);
                last_ctrl = None;
            }
            b'C' | b'S' => {
                let (c1, c2, end) = if up == b'C' {
                    (p(a[0], a[1]), p(a[2], a[3]), p(a[4], a[5]))
                } else {
                    let c1 = match (last_ctrl, last_cmd.to_ascii_uppercase()) {
                        (Some(lc), b'C' | b'S') => (2.0 * cur.0 - lc.0, 2.0 * cur.1 - lc.1),
                        _ => cur,
                    };
                    (c1, p(a[0], a[1]), p(a[2], a[3]))
                };
                cubic(&mut poly, cur, c1, c2, end, tol);
                last_ctrl = Some(c2);
                cur = end;
            }
            b'Q' | b'T' => {
                let (c, end) = if up == b'Q' {
                    (p(a[0], a[1]), p(a[2], a[3]))
                } else {
                    let c = match (last_ctrl, last_cmd.to_ascii_uppercase()) {
                        (Some(lc), b'Q' | b'T') => (2.0 * cur.0 - lc.0, 2.0 * cur.1 - lc.1),
                        _ => cur,
                    };
                    (c, p(a[0], a[1]))
                };
                let dd = ((cur.0 - 2.0 * c.0 + end.0).powi(2) + (cur.1 - 2.0 * c.1 + end.1).powi(2)).sqrt();
                let n = ((0.25 * dd / tol).sqrt().ceil() as usize).clamp(1, 256);
                for i in 1..=n {
                    let t = i as f64 / n as f64;
                    let u = 1.0 - t;
                    poly.push((u * u * cur.0 + 2.0 * u * t * c.0 + t * t * end.0, u * u * cur.1 + 2.0 * u * t * c.1 + t * t * end.1));
                }
                last_ctrl = Some(c);
                cur = end;
            }
            b'A' => {
                let end = p(a[5], a[6]);
                arc(&mut poly, cur, a[0], a[1], a[2], a[3] != 0.0, a[4] != 0.0, end, tol);
                cur = end;
                last_ctrl = None;
            }
            b'Z' => {
                cur = start;
                flush(&mut poly, &mut out, true);
                poly.push(cur);
                last_ctrl = None;
            }
            _ => {}
        }
        last_cmd = g.cmd;
    }
    flush(&mut poly, &mut out, false);
    // Drop the duplicated closing point.
    for (pts, closed) in out.iter_mut() {
        if *closed && pts.len() > 2 {
            let (f, l) = (pts[0], pts[pts.len() - 1]);
            if (f.0 - l.0).abs() < 1e-9 && (f.1 - l.1).abs() < 1e-9 {
                pts.pop();
            }
        }
    }
    out
}

fn cubic(poly: &mut Vec<Pt>, p0: Pt, p1: Pt, p2: Pt, p3: Pt, tol: f64) {
    let d1 = ((p0.0 - 2.0 * p1.0 + p2.0).powi(2) + (p0.1 - 2.0 * p1.1 + p2.1).powi(2)).sqrt();
    let d2 = ((p1.0 - 2.0 * p2.0 + p3.0).powi(2) + (p1.1 - 2.0 * p2.1 + p3.1).powi(2)).sqrt();
    let n = ((0.75 * d1.max(d2) / tol).sqrt().ceil() as usize).clamp(1, 256);
    for i in 1..=n {
        let t = i as f64 / n as f64;
        let u = 1.0 - t;
        let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        poly.push((b0 * p0.0 + b1 * p1.0 + b2 * p2.0 + b3 * p3.0, b0 * p0.1 + b1 * p1.1 + b2 * p2.1 + b3 * p3.1));
    }
}

/// Elliptical arc (SVG implementation notes, F.6.5).
#[allow(clippy::too_many_arguments)]
fn arc(poly: &mut Vec<Pt>, p0: Pt, rx: f64, ry: f64, phi_deg: f64, large: bool, sweep: bool, p1: Pt, tol: f64) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-12 || ry < 1e-12 || (p0.0 - p1.0).abs() + (p0.1 - p1.1).abs() < 1e-12 {
        poly.push(p1);
        return;
    }
    let phi = phi_deg.to_radians();
    let (cp, sp) = (phi.cos(), phi.sin());
    let dx = (p0.0 - p1.0) / 2.0;
    let dy = (p0.1 - p1.1) / 2.0;
    let x1 = cp * dx + sp * dy;
    let y1 = -sp * dx + cp * dy;
    let lam = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = (num / den).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1 / ry;
    let cyp = -coef * ry * x1 / rx;
    let cx = cp * cxp - sp * cyp + (p0.0 + p1.0) / 2.0;
    let cy = sp * cxp + cp * cyp + (p0.1 + p1.1) / 2.0;
    let ang = |ux: f64, uy: f64, vx: f64, vy: f64| {
        (ux * vy - uy * vx).atan2(ux * vx + uy * vy)
    };
    let th1 = ang(1.0, 0.0, (x1 - cxp) / rx, (y1 - cyp) / ry);
    let mut dth = ang((x1 - cxp) / rx, (y1 - cyp) / ry, (-x1 - cxp) / rx, (-y1 - cyp) / ry);
    if !sweep && dth > 0.0 {
        dth -= std::f64::consts::TAU;
    } else if sweep && dth < 0.0 {
        dth += std::f64::consts::TAU;
    }
    let r = rx.max(ry);
    let step = 2.0 * (1.0 - (tol / r).min(1.0)).acos();
    let n = ((dth.abs() / step.max(1e-3)).ceil() as usize).clamp(2, 720);
    for i in 1..=n {
        let t = th1 + dth * i as f64 / n as f64;
        let (x, y) = (rx * t.cos(), ry * t.sin());
        poly.push((cp * x - sp * y + cx, sp * x + cp * y + cy));
    }
    if let Some(last) = poly.last_mut() {
        *last = p1;
    }
}

/// Points of a circle/ellipse with sagitta within `tol`.
pub fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64, tol: f64) -> Vec<Pt> {
    let r = rx.max(ry).max(1e-9);
    let step = 2.0 * (1.0 - (tol / r).min(1.0)).acos();
    let n = ((std::f64::consts::TAU / step.max(1e-3)).ceil() as usize).clamp(8, 720);
    (0..n)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            (cx + rx * t.cos(), cy + ry * t.sin())
        })
        .collect()
}
