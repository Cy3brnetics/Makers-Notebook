//! RF test bench (Phase 10, §3.14.11): vector network analyzer sweeps
//! (NanoVNA-H/H4/V2-style "scan" shell, Touchstone files), the maths on top
//! of them (impedance, VSWR, return loss, resonance, L-network matching, TDR)
//! and TinySA spectrum sweeps.

pub mod analysis;
pub mod device;
pub mod touchstone;

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum RfError {
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Format(String),
    #[error("no prompt from the instrument within {0} ms")]
    Timeout(u64),
}

pub type Result<T> = std::result::Result<T, RfError>;

/// A complex number (re, im).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct C {
    pub re: f64,
    pub im: f64,
}

impl C {
    pub const fn new(re: f64, im: f64) -> C {
        C { re, im }
    }
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
    pub fn arg(self) -> f64 {
        self.im.atan2(self.re)
    }
    pub fn scale(self, k: f64) -> C {
        C::new(self.re * k, self.im * k)
    }
    pub fn polar(mag: f64, rad: f64) -> C {
        C::new(mag * rad.cos(), mag * rad.sin())
    }
}

impl std::ops::Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        C::new(self.re + o.re, self.im + o.im)
    }
}

impl std::ops::Sub for C {
    type Output = C;
    fn sub(self, o: C) -> C {
        C::new(self.re - o.re, self.im - o.im)
    }
}

impl std::ops::Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        C::new(self.re * o.re - self.im * o.im, self.re * o.im + self.im * o.re)
    }
}

impl std::ops::Div for C {
    type Output = C;
    fn div(self, o: C) -> C {
        let d = o.re * o.re + o.im * o.im;
        C::new((self.re * o.re + self.im * o.im) / d, (self.im * o.re - self.re * o.im) / d)
    }
}

/// One sweep: frequencies with S11 and, for two-port sweeps, S21.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Sweep {
    pub z0: f64,
    pub freq: Vec<f64>,
    pub s11: Vec<C>,
    pub s21: Vec<C>,
}
