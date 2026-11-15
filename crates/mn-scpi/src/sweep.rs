//! Attended voltage (or load current) sweeps with measurement at each step.
//!
//! The person starting a sweep sets a hard ceiling; every step is checked
//! against it before it is sent. The output is switched off when the sweep
//! ends, fails or is stopped, and that is attempted even after an error.

use crate::profile::{Kind, Profile};
use crate::transport::Conn;
use crate::{Result, ScpiError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub channel: u32,
    /// Volts for a supply, amps for a load.
    pub start: f64,
    pub stop: f64,
    pub step: f64,
    pub dwell_ms: u64,
    /// Supply: current limit to set first (amps). Load: unused.
    pub limit: Option<f64>,
    /// Hard ceiling for the swept quantity, chosen by the person running it.
    pub ceiling: f64,
}

pub const MAX_POINTS: usize = 5000;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Point {
    pub ms: u64,
    pub set: f64,
    pub volts: Option<f64>,
    pub amps: Option<f64>,
}

impl Plan {
    /// The setpoints, checked against the ceiling and the point budget.
    pub fn steps(&self) -> Result<Vec<f64>> {
        let ok = |v: f64| v.is_finite() && v >= 0.0;
        if !(ok(self.start) && ok(self.stop) && ok(self.ceiling)) || !(self.step.is_finite() && self.step > 0.0) {
            return Err(ScpiError::Refused("start, stop and ceiling must be ≥ 0 and the step > 0".into()));
        }
        if self.start.max(self.stop) > self.ceiling + 1e-9 {
            return Err(ScpiError::Refused(format!("the sweep goes to {} but the ceiling is {}", self.start.max(self.stop), self.ceiling)));
        }
        let n = ((self.stop - self.start).abs() / self.step + 1e-9).floor() as usize + 1;
        if n > MAX_POINTS {
            return Err(ScpiError::Refused(format!("{n} points (at most {MAX_POINTS})")));
        }
        let dir = if self.stop >= self.start { 1.0 } else { -1.0 };
        let mut v: Vec<f64> = (0..n).map(|i| self.start + dir * self.step * i as f64).collect();
        if v.last().is_some_and(|&l| (l - self.stop).abs() > 1e-9) {
            v.push(self.stop);
        }
        Ok(v.into_iter().map(|x| (x * 1e6).round() / 1e6).collect())
    }
}

/// Run a sweep. `on_point` sees each measurement as it is taken. Returns all points.
pub fn run(c: &mut Conn, p: &Profile, plan: &Plan, cancel: &AtomicBool, mut on_point: impl FnMut(&Point)) -> Result<Vec<Point>> {
    let steps = plan.steps()?;
    let (set_action, measure_v, measure_i) = match p.kind {
        Kind::Psu => ("set_voltage", p.supports("measure_voltage"), p.supports("measure_current")),
        Kind::Load => ("set_current", p.supports("measure_voltage"), p.supports("measure_current")),
        Kind::Dmm | Kind::Scope => return Err(ScpiError::Refused("this instrument has no output to sweep".into())),
    };
    if !p.supports(set_action) || !p.supports("output_off") {
        return Err(ScpiError::Unsupported(set_action.into(), p.name.clone()));
    }
    let ch = plan.channel;
    let started = Instant::now();
    let mut points = Vec::with_capacity(steps.len());
    let body = (|| -> Result<()> {
        if p.kind == Kind::Psu {
            if let (Some(l), true) = (plan.limit, p.supports("set_current")) {
                p.send(c, "set_current", ch, Some(l))?;
            }
        } else if p.supports("mode_cc") {
            p.send(c, "mode_cc", ch, None)?;
        }
        p.send(c, set_action, ch, Some(steps[0]))?;
        if p.supports("output_on") {
            p.send(c, "output_on", ch, None)?;
        }
        for &v in &steps {
            if cancel.load(Ordering::Relaxed) {
                return Err(ScpiError::Cancelled);
            }
            if v > plan.ceiling + 1e-9 {
                return Err(ScpiError::Refused(format!("{v} is above the ceiling {}", plan.ceiling)));
            }
            p.send(c, set_action, ch, Some(v))?;
            let until = Instant::now() + Duration::from_millis(plan.dwell_ms);
            while Instant::now() < until {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ScpiError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(10).min(until.saturating_duration_since(Instant::now())));
            }
            let pt = Point {
                ms: started.elapsed().as_millis() as u64,
                set: v,
                volts: if measure_v { Some(p.measure(c, "measure_voltage", ch)?) } else { None },
                amps: if measure_i { Some(p.measure(c, "measure_current", ch)?) } else { None },
            };
            on_point(&pt);
            points.push(pt);
        }
        Ok(())
    })();
    // Always try to switch the output off, whatever happened above.
    let off = p.send(c, "output_off", ch, None);
    body?;
    off?;
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::builtin;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A simulated single-channel SCPI supply driving a 10 Ω resistor.
    fn sim() -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut w = s.try_clone().unwrap();
            let (mut v, mut ilim, mut on) = (0.0f64, 1.0f64, false);
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                log2.lock().unwrap().push(line.clone());
                let arg = |l: &str| l.split_whitespace().nth(1).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
                let i = if on { (v / 10.0).min(ilim) } else { 0.0 };
                let vout = if on { i * 10.0 } else { 0.0 };
                let reply = match line.trim() {
                    "*IDN?" => Some("SIM,PSU-1,0,1.0".to_string()),
                    l if l.starts_with("SOUR:VOLT") => { v = arg(l); None }
                    l if l.starts_with("SOUR:CURR") => { ilim = arg(l); None }
                    "OUTP ON" => { on = true; None }
                    "OUTP OFF" => { on = false; None }
                    "MEAS:VOLT?" => Some(format!("{vout:.4}")),
                    "MEAS:CURR?" => Some(format!("{i:.4}")),
                    _ => None,
                };
                if let Some(r) = reply {
                    let _ = writeln!(w, "{r}");
                }
            }
        });
        (addr, log)
    }

    #[test]
    fn steps_respect_the_ceiling() {
        let p = Plan { channel: 1, start: 0.0, stop: 1.0, step: 0.3, dwell_ms: 0, limit: None, ceiling: 1.0 };
        assert_eq!(p.steps().unwrap(), [0.0, 0.3, 0.6, 0.9, 1.0]);
        let down = Plan { start: 1.0, stop: 0.0, ..p.clone() };
        assert_eq!(down.steps().unwrap(), [1.0, 0.7, 0.4, 0.1, 0.0]);
        assert!(Plan { stop: 12.0, ..p.clone() }.steps().is_err());
        assert!(Plan { step: 0.0, ..p.clone() }.steps().is_err());
        assert!(Plan { step: 1e-6, stop: 1.0, ..p }.steps().is_err());
    }

    #[test]
    fn sweep_measures_and_switches_off() {
        let (addr, log) = sim();
        let mut c = Conn::open(&crate::Transport::Tcp { addr }, Duration::from_secs(2)).unwrap();
        assert_eq!(c.query("*IDN?").unwrap(), "SIM,PSU-1,0,1.0");
        let psu = builtin().into_iter().find(|p| p.id == "generic-scpi-psu").unwrap();
        let plan = Plan { channel: 1, start: 0.0, stop: 5.0, step: 1.0, dwell_ms: 1, limit: Some(0.3), ceiling: 5.0 };
        let mut seen = 0;
        let pts = run(&mut c, &psu, &plan, &AtomicBool::new(false), |_| seen += 1).unwrap();
        assert_eq!((pts.len(), seen), (6, 6));
        assert_eq!(pts[2].amps, Some(0.2));
        // Current limit at 0.3 A: 5 V into 10 Ω is clamped.
        assert_eq!(pts[5].amps, Some(0.3));
        assert_eq!(pts[5].volts, Some(3.0));
        std::thread::sleep(Duration::from_millis(100));
        let l = log.lock().unwrap();
        assert_eq!(l.first().map(String::as_str), Some("*IDN?"));
        assert_eq!(l.last().map(String::as_str), Some("OUTP OFF"));
    }

    #[test]
    fn stopping_still_switches_off() {
        let (addr, log) = sim();
        let mut c = Conn::open(&crate::Transport::Tcp { addr }, Duration::from_secs(2)).unwrap();
        let psu = builtin().into_iter().find(|p| p.id == "generic-scpi-psu").unwrap();
        let plan = Plan { channel: 1, start: 0.0, stop: 5.0, step: 1.0, dwell_ms: 1, limit: None, ceiling: 5.0 };
        let stop = AtomicBool::new(false);
        let r = run(&mut c, &psu, &plan, &stop, |pt| {
            if pt.set >= 2.0 {
                stop.store(true, Ordering::Relaxed);
            }
        });
        assert!(matches!(r, Err(ScpiError::Cancelled)));
        // Give the simulator a moment to read the last line.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(log.lock().unwrap().last().map(String::as_str), Some("OUTP OFF"));
    }
}
