//! Arithmetic for PID formulas: `(256*A + B) / 4`, `A - 40`, `bit(C, 3)`,
//! `signed(A)`, `min(x, y)`, `max(x, y)`. Variables `A`…`H` are the data
//! bytes in order. Parsed once into a tree; no code is ever executed.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Expr {
    Num(f64),
    Byte(usize),
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

pub fn parse(src: &str) -> Result<Expr, String> {
    let toks = lex(src)?;
    let mut p = P { t: toks, i: 0 };
    let e = p.expr()?;
    if p.i != p.t.len() {
        return Err(format!("unexpected \"{}\" in {src}", p.t[p.i]));
    }
    Ok(e)
}

fn lex(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() || ch == '.' {
            let st = i;
            while i < c.len() && (c[i].is_ascii_digit() || c[i] == '.' || (c[i] == 'x' && i == st + 1) || (c[st..=i].starts_with(&['0', 'x']) && c[i].is_ascii_hexdigit())) {
                i += 1;
            }
            out.push(c[st..i].iter().collect());
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let st = i;
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(c[st..i].iter().collect());
        } else if "+-*/%(),&|".contains(ch) {
            out.push(ch.to_string());
            i += 1;
        } else if ch == '<' || ch == '>' {
            if c.get(i + 1) == Some(&ch) {
                out.push(format!("{ch}{ch}"));
                i += 2;
            } else {
                return Err(format!("unexpected '{ch}'"));
            }
        } else {
            return Err(format!("unexpected '{ch}'"));
        }
        if out.len() > 500 {
            return Err("formula too long".into());
        }
    }
    Ok(out)
}

struct P {
    t: Vec<String>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&str> {
        self.t.get(self.i).map(String::as_str)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == Some(s) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    // Precedence: | < & < shifts < + - < * / % < unary
    fn expr(&mut self) -> Result<Expr, String> {
        let mut l = self.and()?;
        while self.eat("|") {
            l = Expr::Bin('|', Box::new(l), Box::new(self.and()?));
        }
        Ok(l)
    }
    fn and(&mut self) -> Result<Expr, String> {
        let mut l = self.shift()?;
        while self.eat("&") {
            l = Expr::Bin('&', Box::new(l), Box::new(self.shift()?));
        }
        Ok(l)
    }
    fn shift(&mut self) -> Result<Expr, String> {
        let mut l = self.sum()?;
        loop {
            if self.eat("<<") {
                l = Expr::Bin('<', Box::new(l), Box::new(self.sum()?));
            } else if self.eat(">>") {
                l = Expr::Bin('>', Box::new(l), Box::new(self.sum()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn sum(&mut self) -> Result<Expr, String> {
        let mut l = self.prod()?;
        loop {
            let op = match self.peek() {
                Some("+") => '+',
                Some("-") => '-',
                _ => return Ok(l),
            };
            self.i += 1;
            l = Expr::Bin(op, Box::new(l), Box::new(self.prod()?));
        }
    }
    fn prod(&mut self) -> Result<Expr, String> {
        let mut l = self.unary()?;
        loop {
            let op = match self.peek() {
                Some("*") => '*',
                Some("/") => '/',
                Some("%") => '%',
                _ => return Ok(l),
            };
            self.i += 1;
            l = Expr::Bin(op, Box::new(l), Box::new(self.unary()?));
        }
    }
    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("-") {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat("(") {
            let e = self.expr()?;
            if !self.eat(")") {
                return Err("missing )".into());
            }
            return Ok(e);
        }
        let t = self.t.get(self.i).cloned().ok_or("formula ends early")?;
        self.i += 1;
        if let Some(h) = t.strip_prefix("0x") {
            return u64::from_str_radix(h, 16).map(|v| Expr::Num(v as f64)).map_err(|_| format!("bad number {t}"));
        }
        if t.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return t.parse().map(Expr::Num).map_err(|_| format!("bad number {t}"));
        }
        if t.len() == 1 && ('A'..='H').contains(&t.chars().next().unwrap()) {
            return Ok(Expr::Byte((t.as_bytes()[0] - b'A') as usize));
        }
        if matches!(t.as_str(), "bit" | "signed" | "signed16" | "min" | "max" | "abs") {
            if !self.eat("(") {
                return Err(format!("{t} needs ("));
            }
            let mut args = vec![self.expr()?];
            while self.eat(",") {
                args.push(self.expr()?);
            }
            if !self.eat(")") {
                return Err("missing )".into());
            }
            let want = match t.as_str() {
                "signed" | "abs" => 1,
                _ => 2,
            };
            if args.len() != want {
                return Err(format!("{t} takes {want} argument(s)"));
            }
            return Ok(Expr::Call(t, args));
        }
        Err(format!("unknown name \"{t}\" (use A–H for data bytes)"))
    }
}

/// Evaluate with `data` as A, B, C… Missing bytes are an error.
pub fn eval(e: &Expr, data: &[u8]) -> Result<f64, String> {
    Ok(match e {
        Expr::Num(v) => *v,
        Expr::Byte(i) => *data.get(*i).ok_or_else(|| format!("formula uses byte {} but the reply has {}", (b'A' + *i as u8) as char, data.len()))? as f64,
        Expr::Neg(x) => -eval(x, data)?,
        Expr::Bin(op, a, b) => {
            let (a, b) = (eval(a, data)?, eval(b, data)?);
            match op {
                '+' => a + b,
                '-' => a - b,
                '*' => a * b,
                '/' => a / b,
                '%' => a % b,
                '&' => ((a as i64) & (b as i64)) as f64,
                '|' => ((a as i64) | (b as i64)) as f64,
                '<' => ((a as i64) << (b as i64).clamp(0, 62)) as f64,
                '>' => ((a as i64) >> (b as i64).clamp(0, 62)) as f64,
                _ => unreachable!(),
            }
        }
        Expr::Call(f, args) => {
            let v: Vec<f64> = args.iter().map(|a| eval(a, data)).collect::<Result<_, _>>()?;
            match f.as_str() {
                "bit" => (((v[0] as i64) >> (v[1] as i64).clamp(0, 62)) & 1) as f64,
                "signed" => (v[0] as i64 as u8) as i8 as f64,
                "signed16" => (((v[0] as i64 as u16) << 8 | (v[1] as i64 as u16 & 0xff)) as i16) as f64,
                "min" => v[0].min(v[1]),
                "max" => v[0].max(v[1]),
                "abs" => v[0].abs(),
                _ => unreachable!(),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(s: &str, d: &[u8]) -> f64 {
        eval(&parse(s).unwrap(), d).unwrap()
    }

    #[test]
    fn formulas() {
        assert_eq!(f("(256*A + B) / 4", &[0x1a, 0xf8]), 1726.0);
        assert_eq!(f("A - 40", &[90]), 50.0);
        assert_eq!(f("A*100/255", &[255]), 100.0);
        assert_eq!(f("bit(C, 3)", &[0, 0, 0b1000]), 1.0);
        assert_eq!(f("signed(A)", &[0xff]), -1.0);
        assert_eq!(f("signed16(A, B) / 10", &[0xff, 0x9c]), -10.0);
        assert_eq!(f("-A + 2 * (B - 1)", &[3, 5]), 5.0);
        assert_eq!(f("(A << 8 | B) & 0x0fff", &[0xab, 0xcd]), 0xbcd as f64);
        assert!(parse("A +").is_err());
        assert!(parse("system(A)").is_err());
        assert!(parse("Z * 2").is_err());
        assert!(eval(&parse("C").unwrap(), &[1]).is_err());
    }
}
