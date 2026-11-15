//! Battery cycler (§3.27.1): discharge with an electronic load in constant
//! current, power or resistance mode with coulomb and energy counting; DC
//! pulse internal resistance; CC/CV charge of lithium cells with a supply;
//! and charge/discharge cycles for a capacity-vs-cycle curve.
//!
//! Every run is started by a person, has hard stops (cutoff voltage, a
//! maximum time, an optional over-voltage limit while charging) and switches
//! its instrument off when it ends, fails or is stopped.

use crate::profile::{Kind, Profile};
use crate::transport::Conn;
use crate::{Result, ScpiError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Amps.
    Cc,
    /// Watts.
    Cp,
    /// Ohms.
    Cr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Discharge {
    pub channel: u32,
    pub mode: Mode,
    pub setpoint: f64,
    /// Stop when the cell falls to this voltage (two readings in a row).
    pub cutoff_v: f64,
    pub max_s: u64,
    pub sample_ms: u64,
    /// Highest current the load may be asked for (CC), checked before starting.
    pub max_current: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Charge {
    pub channel: u32,
    /// CV voltage, e.g. 4.2 for Li-ion, 3.65 for LiFePO4.
    pub cv_volts: f64,
    pub cc_amps: f64,
    /// End of charge when the current tapers below this.
    pub term_amps: f64,
    pub max_s: u64,
    pub sample_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sample {
    pub s: f64,
    pub volts: f64,
    pub amps: f64,
    pub mah: f64,
    pub wh: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub mah: f64,
    pub wh: f64,
    pub seconds: f64,
    pub end_volts: f64,
    /// Why it stopped: "cutoff", "terminated" (charge taper), "time".
    pub reason: String,
}

fn check_plan(d: &Discharge) -> Result<()> {
    let pos = |v: f64| v.is_finite() && v > 0.0;
    if !(pos(d.setpoint) && pos(d.cutoff_v) && pos(d.max_current)) || d.max_s == 0 || d.sample_ms < 20 {
        return Err(ScpiError::Refused("setpoint, cutoff and max current must be > 0, a time limit set, and sampling at least every 20 ms".into()));
    }
    if d.mode == Mode::Cc && d.setpoint > d.max_current {
        return Err(ScpiError::Refused(format!("{} A is above the {} A limit", d.setpoint, d.max_current)));
    }
    Ok(())
}

/// Lithium chemistries only: CV charging NiMH or lead-acid this way is wrong.
pub fn check_charge(c: &Charge) -> Result<()> {
    if !(c.cv_volts.is_finite() && (3.4..=4.4).contains(&c.cv_volts)) {
        return Err(ScpiError::Refused("CC/CV charging is for single lithium cells: CV must be 3.4–4.4 V".into()));
    }
    if !(c.cc_amps.is_finite() && c.cc_amps > 0.0 && c.term_amps > 0.0 && c.term_amps < c.cc_amps) || c.max_s == 0 || c.sample_ms < 20 {
        return Err(ScpiError::Refused("charge current > termination current > 0, a time limit, and sampling at least every 20 ms".into()));
    }
    Ok(())
}

fn wait(ms: u64, cancel: &AtomicBool) -> Result<()> {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        if cancel.load(Ordering::Relaxed) {
            return Err(ScpiError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(5).min(until.saturating_duration_since(Instant::now())));
    }
    Ok(())
}

/// Integrate one step (trapezoid) into mAh and Wh.
fn integrate(prev: &Sample, s: f64, v: f64, i: f64) -> Sample {
    let dt_h = (s - prev.s) / 3600.0;
    Sample { s, volts: v, amps: i, mah: prev.mah + (prev.amps + i) / 2.0 * dt_h * 1000.0, wh: prev.wh + (prev.volts * prev.amps + v * i) / 2.0 * dt_h }
}

/// Discharge until cutoff, time limit or stop. The load input is switched off afterwards.
pub fn discharge(c: &mut Conn, load: &Profile, d: &Discharge, cancel: &AtomicBool, mut on: impl FnMut(&Sample)) -> Result<Summary> {
    check_plan(d)?;
    if load.kind != Kind::Load {
        return Err(ScpiError::Refused(format!("{} is not an electronic load", load.name)));
    }
    let (mode_cmd, set_cmd) = match d.mode {
        Mode::Cc => ("mode_cc", "set_current"),
        Mode::Cp => ("mode_cp", "set_power"),
        Mode::Cr => ("mode_cr", "set_resistance"),
    };
    if !load.supports(set_cmd) {
        return Err(ScpiError::Unsupported(set_cmd.into(), load.name.clone()));
    }
    let ch = d.channel;
    let start = Instant::now();
    let mut result = Summary { mah: 0.0, wh: 0.0, seconds: 0.0, end_volts: 0.0, reason: String::new() };
    let body = (|| -> Result<()> {
        if load.supports(mode_cmd) {
            load.send(c, mode_cmd, ch, None)?;
        }
        load.send(c, set_cmd, ch, Some(d.setpoint))?;
        load.send(c, "output_on", ch, None)?;
        let mut prev = Sample { s: 0.0, volts: load.measure(c, "measure_voltage", ch)?, amps: 0.0, mah: 0.0, wh: 0.0 };
        let mut low = 0;
        loop {
            wait(d.sample_ms, cancel)?;
            let v = load.measure(c, "measure_voltage", ch)?;
            let i = load.measure(c, "measure_current", ch)?.abs();
            if i > d.max_current * 1.1 {
                return Err(ScpiError::Refused(format!("the load drew {i} A, above the {} A limit; stopped", d.max_current)));
            }
            let s = integrate(&prev, start.elapsed().as_secs_f64(), v, i);
            on(&s);
            prev = s;
            result = Summary { mah: prev.mah, wh: prev.wh, seconds: prev.s, end_volts: v, reason: String::new() };
            low = if v <= d.cutoff_v { low + 1 } else { 0 };
            if low >= 2 {
                result.reason = "cutoff".into();
                return Ok(());
            }
            if prev.s >= d.max_s as f64 {
                result.reason = "time".into();
                return Ok(());
            }
        }
    })();
    let off = load.send(c, "output_off", ch, None);
    body?;
    off?;
    Ok(result)
}

/// CC/CV charge with a supply until the current tapers below `term_amps`. Output off afterwards.
pub fn charge(c: &mut Conn, psu: &Profile, p: &Charge, cancel: &AtomicBool, mut on: impl FnMut(&Sample)) -> Result<Summary> {
    check_charge(p)?;
    if psu.kind != Kind::Psu || !psu.supports("set_current") {
        return Err(ScpiError::Refused(format!("{} cannot do CC/CV charging (needs a supply with a current limit)", psu.name)));
    }
    let ch = p.channel;
    let start = Instant::now();
    let mut result = Summary { mah: 0.0, wh: 0.0, seconds: 0.0, end_volts: 0.0, reason: String::new() };
    let body = (|| -> Result<()> {
        psu.send(c, "set_current", ch, Some(p.cc_amps))?;
        psu.send(c, "set_voltage", ch, Some(p.cv_volts))?;
        psu.send(c, "output_on", ch, None)?;
        let mut prev = Sample { s: 0.0, volts: 0.0, amps: 0.0, mah: 0.0, wh: 0.0 };
        let mut tapered = 0;
        loop {
            wait(p.sample_ms, cancel)?;
            let v = psu.measure(c, "measure_voltage", ch)?;
            let i = psu.measure(c, "measure_current", ch)?.abs();
            if v > p.cv_volts + 0.1 {
                return Err(ScpiError::Refused(format!("cell voltage {v} V is above CV {} V; stopped", p.cv_volts)));
            }
            let s = integrate(&prev, start.elapsed().as_secs_f64(), v, i);
            on(&s);
            prev = s;
            result = Summary { mah: prev.mah, wh: prev.wh, seconds: prev.s, end_volts: v, reason: String::new() };
            // Taper only counts once in CV (near the set voltage).
            tapered = if i < p.term_amps && v >= p.cv_volts - 0.05 { tapered + 1 } else { 0 };
            if tapered >= 2 {
                result.reason = "terminated".into();
                return Ok(());
            }
            if prev.s >= p.max_s as f64 {
                result.reason = "time".into();
                return Ok(());
            }
        }
    })();
    let off = psu.send(c, "output_off", ch, None);
    body?;
    off?;
    Ok(result)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pulse {
    pub channel: u32,
    pub i1: f64,
    pub i2: f64,
    pub settle_ms: u64,
    pub max_current: f64,
}

/// DC internal resistance: settle at `i1`, read V1; step to `i2`, read V2; R = (V1−V2)/(I2−I1).
pub fn internal_resistance(c: &mut Conn, load: &Profile, p: &Pulse, cancel: &AtomicBool) -> Result<f64> {
    let Pulse { channel: ch, i1, i2, settle_ms, max_current } = *p;
    if !(i1 >= 0.0 && i2 > i1 && i2 <= max_current) {
        return Err(ScpiError::Refused(format!("need 0 ≤ I1 < I2 ≤ {max_current} A")));
    }
    let body = (|| -> Result<f64> {
        if load.supports("mode_cc") {
            load.send(c, "mode_cc", ch, None)?;
        }
        load.send(c, "set_current", ch, Some(i1))?;
        load.send(c, "output_on", ch, None)?;
        wait(settle_ms, cancel)?;
        let (v1, a1) = (load.measure(c, "measure_voltage", ch)?, load.measure(c, "measure_current", ch)?.abs());
        load.send(c, "set_current", ch, Some(i2))?;
        wait(settle_ms, cancel)?;
        let (v2, a2) = (load.measure(c, "measure_voltage", ch)?, load.measure(c, "measure_current", ch)?.abs());
        if (a2 - a1).abs() < 1e-6 {
            return Err(ScpiError::Refused("the current did not change between the two steps".into()));
        }
        Ok((v1 - v2) / (a2 - a1))
    })();
    let off = load.send(c, "output_off", ch, None);
    let r = body?;
    off?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::builtin;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A simulated cell (OCV 4.2→3.0 V over `cap_ah`, 50 mΩ) behind a SCPI load or supply.
    fn sim_cell(cap_ah: f64, soc: f64) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            s.set_nodelay(true).unwrap();
            let mut w = s.try_clone().unwrap();
            let (mut soc, r) = (soc, 0.05);
            let (mut on, mut iset, mut vset, mut mode) = (false, 0.0f64, 0.0f64, "CURR".to_string());
            let mut last = Instant::now();
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                log2.lock().unwrap().push(line.clone());
                let ocv = |soc: f64| 3.0 + 1.2 * soc;
                // Current: + discharging through the load, − charging from the supply.
                let current = |soc: f64, on: bool, iset: f64, vset: f64, mode: &str| -> f64 {
                    if !on {
                        return 0.0;
                    }
                    match mode {
                        "CURR" => iset,
                        "CHG" => -(((vset - ocv(soc)) / r).clamp(0.0, iset)),
                        _ => 0.0,
                    }
                };
                let dt = last.elapsed().as_secs_f64();
                last = Instant::now();
                let i = current(soc, on, iset, vset, &mode);
                soc = (soc - i * dt / 3600.0 / cap_ah).clamp(0.0, 1.0);
                let arg = || line.split_whitespace().nth(1).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
                let reply = match line.trim() {
                    ":SOUR:FUNC CURR" => { mode = "CURR".into(); None }
                    l if l.starts_with(":SOUR:CURR") => { iset = arg(); None }
                    ":SOUR:INP:STAT ON" => { on = true; None }
                    ":SOUR:INP:STAT OFF" | "OUTP OFF" => { on = false; None }
                    l if l.starts_with("SOUR:CURR") => { iset = arg(); mode = "CHG".into(); None }
                    l if l.starts_with("SOUR:VOLT") => { vset = arg(); mode = "CHG".into(); None }
                    "OUTP ON" => { on = true; None }
                    ":MEAS:VOLT?" | "MEAS:VOLT?" => Some(format!("{:.4}", ocv(soc) - current(soc, on, iset, vset, &mode) * r)),
                    ":MEAS:CURR?" | "MEAS:CURR?" => Some(format!("{:.5}", current(soc, on, iset, vset, &mode).abs())),
                    _ => None,
                };
                if let Some(x) = reply {
                    let _ = writeln!(w, "{x}");
                }
            }
        });
        (addr, log)
    }

    fn conn(addr: String) -> Conn {
        Conn::open(&crate::Transport::Tcp { addr }, Duration::from_secs(2)).unwrap()
    }

    #[test]
    fn discharge_counts_capacity_to_cutoff() {
        // 1 mAh cell at 3 A: empty in 1.2 s.
        let (addr, log) = sim_cell(0.001, 1.0);
        let load = builtin().into_iter().find(|p| p.kind == Kind::Load).unwrap();
        let plan = Discharge { channel: 1, mode: Mode::Cc, setpoint: 3.0, cutoff_v: 3.2, max_s: 10, sample_ms: 20, max_current: 5.0 };
        let mut n = 0;
        let s = discharge(&mut conn(addr), &load, &plan, &AtomicBool::new(false), |_| n += 1).unwrap();
        assert_eq!(s.reason, "cutoff");
        assert!(n >= 5);
        // Cutoff at 3.2 V under load (OCV 3.35 V) leaves 12.5 % in the cell: expect ~0.87 mAh.
        // Sampling every 20 ms misses part of the first and last steps.
        assert!(s.mah > 0.6 && s.mah < 0.95, "{s:?}");
        assert!(s.wh > 0.002 && s.wh < 0.0035, "{s:?}");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(log.lock().unwrap().last().map(String::as_str), Some(":SOUR:INP:STAT OFF"));
    }

    #[test]
    fn plans_are_checked() {
        let load = builtin().into_iter().find(|p| p.kind == Kind::Load).unwrap();
        let (addr, _) = sim_cell(1.0, 1.0);
        let mut c = conn(addr);
        let bad = Discharge { channel: 1, mode: Mode::Cc, setpoint: 6.0, cutoff_v: 3.0, max_s: 10, sample_ms: 50, max_current: 5.0 };
        assert!(discharge(&mut c, &load, &bad, &AtomicBool::new(false), |_| {}).is_err());
        assert!(check_charge(&Charge { channel: 1, cv_volts: 1.45, cc_amps: 1.0, term_amps: 0.1, max_s: 10, sample_ms: 50 }).is_err(), "NiMH refused");
        assert!(check_charge(&Charge { channel: 1, cv_volts: 4.2, cc_amps: 1.0, term_amps: 0.1, max_s: 10, sample_ms: 50 }).is_ok());
        assert!(internal_resistance(&mut c, &load, &Pulse { channel: 1, i1: 1.0, i2: 0.5, settle_ms: 10, max_current: 5.0 }, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn internal_resistance_from_two_steps() {
        let (addr, _) = sim_cell(10.0, 0.8);
        let load = builtin().into_iter().find(|p| p.kind == Kind::Load).unwrap();
        let r = internal_resistance(&mut conn(addr), &load, &Pulse { channel: 1, i1: 0.5, i2: 2.5, settle_ms: 30, max_current: 5.0 }, &AtomicBool::new(false)).unwrap();
        assert!((r - 0.05).abs() < 0.005, "{r}");
    }

    #[test]
    fn cc_cv_charge_tapers_and_switches_off() {
        let (addr, log) = sim_cell(0.000_2, 0.5);
        let psu = builtin().into_iter().find(|p| p.id == "generic-scpi-psu").unwrap();
        let plan = Charge { channel: 1, cv_volts: 4.2, cc_amps: 2.0, term_amps: 0.2, max_s: 20, sample_ms: 20 };
        let s = charge(&mut conn(addr), &psu, &plan, &AtomicBool::new(false), |_| {}).unwrap();
        assert_eq!(s.reason, "terminated", "{s:?}");
        assert!(s.mah > 0.05, "{s:?}");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(log.lock().unwrap().last().map(String::as_str), Some("OUTP OFF"));
    }
}
