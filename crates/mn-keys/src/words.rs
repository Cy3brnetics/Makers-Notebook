//! Share codes: `<number>-<word>-<word>`, like `417-amber-falcon`. The number
//! finds the sender; the whole code is the SPAKE2 password (16 bits from the
//! two words: one online guess in 65,536 before the share is cancelled).

pub const WORDS: [&str; 256] = [
    "acid", "acorn", "actor", "agent", "alarm", "album", "alien", "alpha", "amber", "anchor", "angle", "apple", "apron", "arch", "arrow", "atlas",
    "atom", "autumn", "badge", "bagel", "baker", "bamboo", "banjo", "barn", "basil", "beach", "beacon", "bean", "bear", "bell", "bench", "berry",
    "bison", "blade", "blanket", "bloom", "board", "boat", "bolt", "bonus", "boot", "brick", "bridge", "broom", "brush", "bucket", "buffalo", "bundle",
    "button", "cabin", "cable", "cactus", "camel", "candle", "canoe", "canyon", "carbon", "cargo", "carpet", "castle", "cedar", "cellar", "chalk", "cherry",
    "chess", "chimney", "cider", "circle", "citrus", "clay", "cliff", "clock", "cloud", "clover", "cobalt", "cocoa", "comet", "copper", "coral", "cotton",
    "crane", "crater", "cricket", "crown", "crystal", "cube", "dagger", "daisy", "delta", "desert", "diesel", "dingo", "disk", "dolphin", "domino", "dragon",
    "drum", "dune", "eagle", "echo", "ember", "engine", "falcon", "feather", "fern", "ferry", "fiddle", "filter", "flame", "flute", "forest", "fossil",
    "fox", "galaxy", "garden", "garlic", "gecko", "geyser", "ginger", "glacier", "globe", "goblin", "gold", "gopher", "granite", "grape", "gravel", "guitar",
    "hammer", "harbor", "hazel", "helmet", "heron", "hollow", "honey", "hornet", "igloo", "indigo", "iron", "island", "ivory", "jacket", "jaguar", "jasmine",
    "jelly", "jigsaw", "jungle", "kayak", "kernel", "kettle", "kiwi", "koala", "ladder", "lagoon", "lantern", "laser", "lemon", "lever", "lilac", "lime",
    "lizard", "lobster", "locket", "lotus", "magnet", "mango", "maple", "marble", "meadow", "melon", "meteor", "mint", "mirror", "mole", "moose", "mosaic",
    "motor", "nebula", "needle", "nickel", "noodle", "nutmeg", "oasis", "ocean", "olive", "onion", "opal", "orbit", "orchid", "otter", "oyster", "paddle",
    "panda", "paper", "parrot", "peach", "pebble", "pepper", "piano", "pickle", "pilot", "pine", "pixel", "planet", "plum", "pocket", "pollen", "pony",
    "prism", "pulsar", "pumpkin", "quartz", "quiver", "rabbit", "radar", "radish", "raven", "reef", "ribbon", "river", "robot", "rocket", "saddle", "salmon",
    "sandal", "saturn", "scarf", "shovel", "silver", "socket", "spider", "spoon", "spruce", "squid", "stone", "sugar", "summit", "tango", "teapot", "thunder",
    "tiger", "timber", "toast", "tomato", "topaz", "tulip", "tunnel", "turtle", "umbrella", "valley", "velvet", "violet", "walnut", "willow", "zebra", "zinc",
];

/// A fresh code. `nameplate` 1..=999 picks the sender on the LAN or the relay.
pub fn new_code() -> String {
    use rand::RngExt;
    let mut rng = rand::rng();
    let n: u16 = rng.random_range(1..=999);
    format!("{n}-{}-{}", WORDS[rng.random_range(0..256)], WORDS[rng.random_range(0..256)])
}

/// Normalise what someone typed ("417 Amber falcon") into (nameplate, "417-amber-falcon").
pub fn parse(code: &str) -> Result<(u16, String), String> {
    let parts: Vec<String> = code.trim().to_ascii_lowercase().split(|c: char| c == '-' || c.is_whitespace()).filter(|p| !p.is_empty()).map(str::to_string).collect();
    let bad = || "a share code looks like 417-amber-falcon".to_string();
    if parts.len() != 3 {
        return Err(bad());
    }
    let n: u16 = parts[0].parse().map_err(|_| bad())?;
    if !(1..=999).contains(&n) {
        return Err(bad());
    }
    for w in &parts[1..] {
        if !WORDS.contains(&w.as_str()) {
            return Err(format!("\"{w}\" is not one of the code words: check the spelling"));
        }
    }
    Ok((n, format!("{n}-{}-{}", parts[1], parts[2])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_unique_and_codes_parse() {
        let mut w = WORDS.to_vec();
        w.sort();
        w.dedup();
        assert_eq!(w.len(), 256, "duplicate code words");
        for _ in 0..50 {
            let c = new_code();
            let (n, norm) = parse(&c).unwrap();
            assert_eq!(norm, c);
            assert!((1..=999).contains(&n));
        }
        assert_eq!(parse(" 417 Amber  FALCON ").unwrap(), (417, "417-amber-falcon".into()));
        assert!(parse("417-amber").is_err());
        assert!(parse("0-amber-falcon").is_err());
        assert!(parse("417-amber-falcn").unwrap_err().contains("falcn"));
    }
}
