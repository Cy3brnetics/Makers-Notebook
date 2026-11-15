//! Three-way text merge and conflict-copy names.

/// Text eligible for a line merge: valid UTF-8, no NUL, under 2 MiB.
pub fn mergeable(b: &[u8]) -> Option<&str> {
    if b.len() > 2 * 1024 * 1024 || b.contains(&0) {
        return None;
    }
    std::str::from_utf8(b).ok()
}

/// Line-based three-way merge. `None` when the edits overlap.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Option<String> {
    diffy::merge(base, ours, theirs).ok()
}

/// `notes/plan.md` → `notes/plan (conflict laptop 2026-11-14 0930).md`.
/// Dotfiles and extension-less names get the suffix at the end.
pub fn conflict_name(path: &str, device: &str, stamp: &str) -> String {
    let (dir, file) = match path.rsplit_once('/') {
        Some((d, f)) => (format!("{d}/"), f),
        None => (String::new(), path),
    };
    let device: String = device.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let tag = format!(" (conflict {device} {stamp})");
    match file.rfind('.') {
        Some(i) if i > 0 => format!("{dir}{}{tag}{}", &file[..i], &file[i..]),
        _ => format!("{dir}{file}{tag}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_overlapping_merges() {
        let base = "a\nb\nc\nd\ne\n";
        let ours = "A\nb\nc\nd\ne\n";
        let theirs = "a\nb\nc\nd\nE\n";
        assert_eq!(merge3(base, ours, theirs).unwrap(), "A\nb\nc\nd\nE\n");
        assert!(merge3(base, "x\nb\nc\nd\ne\n", "y\nb\nc\nd\ne\n").is_none());
    }

    #[test]
    fn names() {
        assert_eq!(conflict_name("notes/plan.md", "laptop", "2026-11-14 0930"), "notes/plan (conflict laptop 2026-11-14 0930).md");
        assert_eq!(conflict_name("Makefile", "pi 4", "s"), "Makefile (conflict pi-4 s)");
        assert_eq!(conflict_name(".env", "d", "s"), ".env (conflict d s)");
        assert_eq!(conflict_name("a.tar.gz", "d", "s"), "a.tar (conflict d s).gz");
    }

    #[test]
    fn binary_is_not_mergeable() {
        assert!(mergeable(b"hello\n").is_some());
        assert!(mergeable(&[0x89, b'P', b'N', b'G', 0, 1]).is_none());
        assert!(mergeable(&[0xff, 0xfe]).is_none());
    }
}
