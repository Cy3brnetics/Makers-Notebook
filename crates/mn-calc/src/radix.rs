//! Integer base conversion.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    Bin,
    Oct,
    Dec,
    Hex,
}

impl Base {
    pub fn parse(name: &str) -> Option<Base> {
        Some(match name.to_ascii_lowercase().as_str() {
            "bin" | "binary" | "base 2" | "base2" => Base::Bin,
            "oct" | "octal" | "base 8" | "base8" => Base::Oct,
            "dec" | "decimal" | "base 10" | "base10" => Base::Dec,
            "hex" | "hexadecimal" | "base 16" | "base16" => Base::Hex,
            _ => return None,
        })
    }
}

/// `0x1F`, `0b1010`, `0o17`, or plain decimal. `_` separators are allowed.
pub fn parse_int(s: &str) -> Option<u128> {
    let t = s.trim().replace('_', "").to_ascii_lowercase();
    let (digits, radix) = if let Some(d) = t.strip_prefix("0x") {
        (d, 16)
    } else if let Some(d) = t.strip_prefix("0b") {
        (d, 2)
    } else if let Some(d) = t.strip_prefix("0o") {
        (d, 8)
    } else {
        (t.as_str(), 10)
    };
    if digits.is_empty() {
        return None;
    }
    u128::from_str_radix(digits, radix).ok()
}

pub fn format_int(v: u128, base: Base) -> String {
    match base {
        Base::Bin => format!("0b{v:b}"),
        Base::Oct => format!("0o{v:o}"),
        Base::Dec => v.to_string(),
        Base::Hex => format!("0x{v:X}"),
    }
}

/// All four bases on one line.
pub fn all_bases(v: u128) -> String {
    format!("{} = {} = {} = {}", format_int(v, Base::Dec), format_int(v, Base::Hex), format_int(v, Base::Bin), format_int(v, Base::Oct))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts() {
        assert_eq!(parse_int("0x1F"), Some(31));
        assert_eq!(parse_int("0b1010_1010"), Some(170));
        assert_eq!(parse_int("0o17"), Some(15));
        assert_eq!(parse_int("255"), Some(255));
        assert_eq!(format_int(255, Base::Bin), "0b11111111");
        assert_eq!(format_int(255, Base::Hex), "0xFF");
        assert_eq!(format_int(8, Base::Oct), "0o10");
        assert_eq!(parse_int("0x"), None);
        assert_eq!(parse_int("12a"), None);
        assert_eq!(parse_int("-1"), None);
        assert_eq!(Base::parse("Hexadecimal"), Some(Base::Hex));
    }
}
