//! Length and temperature conversion.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Mm,
    Cm,
    M,
    Inch,
    Mil,
    Foot,
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl Unit {
    pub fn parse(s: &str) -> Option<Unit> {
        Some(match s.trim().to_lowercase().as_str() {
            "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Unit::Mm,
            "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Unit::Cm,
            "m" | "meter" | "meters" | "metre" | "metres" => Unit::M,
            "in" | "inch" | "inches" | "\"" => Unit::Inch,
            "mil" | "mils" | "thou" => Unit::Mil,
            "ft" | "foot" | "feet" => Unit::Foot,
            "c" | "°c" | "degc" | "celsius" => Unit::Celsius,
            "f" | "°f" | "degf" | "fahrenheit" => Unit::Fahrenheit,
            "k" | "kelvin" => Unit::Kelvin,
            _ => return None,
        })
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::M => "m",
            Unit::Inch => "in",
            Unit::Mil => "mil",
            Unit::Foot => "ft",
            Unit::Celsius => "°C",
            Unit::Fahrenheit => "°F",
            Unit::Kelvin => "K",
        }
    }

    fn is_temp(self) -> bool {
        matches!(self, Unit::Celsius | Unit::Fahrenheit | Unit::Kelvin)
    }

    /// Millimetres per unit, for lengths.
    fn mm(self) -> f64 {
        match self {
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
            Unit::M => 1000.0,
            Unit::Inch => 25.4,
            Unit::Mil => 0.0254,
            Unit::Foot => 304.8,
            _ => f64::NAN,
        }
    }
}

/// `None` when the units are of different kinds (length vs temperature) or
/// the temperature is below absolute zero.
pub fn convert(v: f64, from: Unit, to: Unit) -> Option<f64> {
    if from.is_temp() != to.is_temp() {
        return None;
    }
    if !from.is_temp() {
        return Some(v * from.mm() / to.mm());
    }
    let kelvin = match from {
        Unit::Celsius => v + 273.15,
        Unit::Fahrenheit => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    };
    if kelvin < -1e-9 {
        return None;
    }
    Some(match to {
        Unit::Celsius => kelvin - 273.15,
        Unit::Fahrenheit => (kelvin - 273.15) * 9.0 / 5.0 + 32.0,
        _ => kelvin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 1e-9)
    }

    #[test]
    fn lengths_and_temperatures() {
        assert!(near(convert(1.0, Unit::Inch, Unit::Mm), 25.4));
        assert!(near(convert(25.4, Unit::Mm, Unit::Inch), 1.0));
        assert!(near(convert(100.0, Unit::Mil, Unit::Mm), 2.54));
        assert!(near(convert(1.0, Unit::Foot, Unit::Inch), 12.0));
        assert!(near(convert(100.0, Unit::Celsius, Unit::Fahrenheit), 212.0));
        assert!(near(convert(-40.0, Unit::Fahrenheit, Unit::Celsius), -40.0));
        assert!(near(convert(0.0, Unit::Celsius, Unit::Kelvin), 273.15));
        assert_eq!(convert(1.0, Unit::Mm, Unit::Celsius), None);
        assert_eq!(convert(-300.0, Unit::Celsius, Unit::Kelvin), None);
    }
}
