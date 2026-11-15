//! Standard mode 01 PIDs (SAE J1979) with their formulas.

use crate::formula;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Pid {
    pub pid: u8,
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub bytes: usize,
    pub formula: &'static str,
    pub min: f64,
    pub max: f64,
}

macro_rules! pids {
    ($( $pid:literal $key:literal $name:literal $unit:literal $bytes:literal $f:literal $min:literal $max:literal; )*) => {
        pub const STANDARD: &[Pid] = &[ $( Pid { pid: $pid, key: $key, name: $name, unit: $unit, bytes: $bytes, formula: $f, min: $min, max: $max } ),* ];
    };
}

pids! {
    0x04 "engine_load" "Calculated engine load" "%" 1 "A*100/255" 0.0 100.0;
    0x05 "coolant_temp" "Coolant temperature" "°C" 1 "A-40" -40.0 215.0;
    0x06 "stft_b1" "Short-term fuel trim bank 1" "%" 1 "(A-128)*100/128" -100.0 99.2;
    0x07 "ltft_b1" "Long-term fuel trim bank 1" "%" 1 "(A-128)*100/128" -100.0 99.2;
    0x08 "stft_b2" "Short-term fuel trim bank 2" "%" 1 "(A-128)*100/128" -100.0 99.2;
    0x09 "ltft_b2" "Long-term fuel trim bank 2" "%" 1 "(A-128)*100/128" -100.0 99.2;
    0x0A "fuel_pressure" "Fuel pressure (gauge)" "kPa" 1 "3*A" 0.0 765.0;
    0x0B "map" "Intake manifold pressure" "kPa" 1 "A" 0.0 255.0;
    0x0C "rpm" "Engine speed" "rpm" 2 "(256*A+B)/4" 0.0 16383.75;
    0x0D "speed" "Vehicle speed" "km/h" 1 "A" 0.0 255.0;
    0x0E "timing_advance" "Timing advance" "° before TDC" 1 "A/2-64" -64.0 63.5;
    0x0F "intake_temp" "Intake air temperature" "°C" 1 "A-40" -40.0 215.0;
    0x10 "maf" "Mass air flow" "g/s" 2 "(256*A+B)/100" 0.0 655.35;
    0x11 "throttle" "Throttle position" "%" 1 "A*100/255" 0.0 100.0;
    0x1F "run_time" "Run time since engine start" "s" 2 "256*A+B" 0.0 65535.0;
    0x21 "distance_mil" "Distance with MIL on" "km" 2 "256*A+B" 0.0 65535.0;
    0x2C "egr_commanded" "Commanded EGR" "%" 1 "A*100/255" 0.0 100.0;
    0x2F "fuel_level" "Fuel tank level" "%" 1 "A*100/255" 0.0 100.0;
    0x31 "distance_since_clear" "Distance since codes cleared" "km" 2 "256*A+B" 0.0 65535.0;
    0x33 "baro" "Barometric pressure" "kPa" 1 "A" 0.0 255.0;
    0x3C "cat_temp_b1s1" "Catalyst temperature bank 1 sensor 1" "°C" 2 "(256*A+B)/10-40" -40.0 6513.5;
    0x42 "module_voltage" "Control module voltage" "V" 2 "(256*A+B)/1000" 0.0 65.535;
    0x43 "abs_load" "Absolute load" "%" 2 "(256*A+B)*100/255" 0.0 25700.0;
    0x44 "lambda_cmd" "Commanded air-fuel equivalence ratio" "λ" 2 "(256*A+B)*2/65536" 0.0 2.0;
    0x45 "rel_throttle" "Relative throttle position" "%" 1 "A*100/255" 0.0 100.0;
    0x46 "ambient_temp" "Ambient air temperature" "°C" 1 "A-40" -40.0 215.0;
    0x49 "pedal_d" "Accelerator pedal position D" "%" 1 "A*100/255" 0.0 100.0;
    0x4C "throttle_actuator" "Commanded throttle actuator" "%" 1 "A*100/255" 0.0 100.0;
    0x4D "time_mil" "Time run with MIL on" "min" 2 "256*A+B" 0.0 65535.0;
    0x4E "time_since_clear" "Time since codes cleared" "min" 2 "256*A+B" 0.0 65535.0;
    0x51 "fuel_type" "Fuel type" "" 1 "A" 0.0 255.0;
    0x52 "ethanol" "Ethanol fuel" "%" 1 "A*100/255" 0.0 100.0;
    0x5B "hybrid_soc" "Hybrid battery pack remaining life" "%" 1 "A*100/255" 0.0 100.0;
    0x5C "oil_temp" "Engine oil temperature" "°C" 1 "A-40" -40.0 210.0;
    0x5E "fuel_rate" "Engine fuel rate" "L/h" 2 "(256*A+B)/20" 0.0 3276.75;
}

pub fn by_key(key: &str) -> Option<&'static Pid> {
    STANDARD.iter().find(|p| p.key == key)
}

pub fn by_pid(pid: u8) -> Option<&'static Pid> {
    STANDARD.iter().find(|p| p.pid == pid)
}

/// Decode a mode 01 reply (`41 <pid> data…`).
pub fn decode(p: &Pid, reply: &[u8]) -> Result<f64, String> {
    if reply.len() < 2 || reply[0] != 0x41 || reply[1] != p.pid {
        return Err(format!("reply does not answer PID {:02X}", p.pid));
    }
    let e = formula::parse(p.formula)?;
    formula::eval(&e, &reply[2..])
}

/// Supported-PID bitmaps (replies to 0100, 0120, 0140…): the PIDs flagged.
pub fn supported(replies: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (base, r) in replies {
        // r = 41 <base> b0 b1 b2 b3
        if r.len() < 6 {
            continue;
        }
        for (k, byte) in r[2..6].iter().enumerate() {
            for bit in 0..8 {
                if byte & (0x80 >> bit) != 0 {
                    out.push(base + 1 + (k * 8 + bit) as u8);
                }
            }
        }
    }
    out
}

/// Monitor status (PID 01): MIL lamp and stored DTC count.
pub fn monitor_status(reply: &[u8]) -> Option<(bool, u8)> {
    (reply.len() >= 3 && reply[0] == 0x41 && reply[1] == 0x01).then(|| (reply[2] & 0x80 != 0, reply[2] & 0x7f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_standard_pids() {
        assert_eq!(decode(by_key("rpm").unwrap(), &[0x41, 0x0c, 0x1a, 0xf8]).unwrap(), 1726.0);
        assert_eq!(decode(by_key("coolant_temp").unwrap(), &[0x41, 0x05, 0x7b]).unwrap(), 83.0);
        assert_eq!(decode(by_key("speed").unwrap(), &[0x41, 0x0d, 0x32]).unwrap(), 50.0);
        assert_eq!(decode(by_key("module_voltage").unwrap(), &[0x41, 0x42, 0x37, 0x6e]).unwrap(), 14.19);
        assert_eq!(decode(by_key("stft_b1").unwrap(), &[0x41, 0x06, 0x80]).unwrap(), 0.0);
        assert!(decode(by_key("rpm").unwrap(), &[0x41, 0x0d, 0x32]).is_err());
        for p in STANDARD {
            assert!(formula::parse(p.formula).is_ok(), "{}", p.key);
        }
    }

    #[test]
    fn supported_bitmap_and_monitor() {
        // BE 1F A8 13: the classic example bitmap.
        let s = supported(&[(0x00, vec![0x41, 0x00, 0xbe, 0x1f, 0xa8, 0x13])]);
        assert_eq!(s, [0x01, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x13, 0x15, 0x1c, 0x1f, 0x20]);
        assert_eq!(monitor_status(&[0x41, 0x01, 0x83, 0x07, 0x65, 0x04]), Some((true, 3)));
    }
}
