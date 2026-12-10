//! Identifier rules and nearest-name suggestions (shared by validation,
//! ops and the expression language) so a small model can correct itself.

/// Node, trigger, port and sub-flow ids: `[a-z][a-z0-9_]*`, at most 48 chars.
pub fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some('a'..='z')) && s.len() <= 48 && c.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
}

/// Levenshtein distance (small inputs only).
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != *cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Up to three nearest names, best first (prefix / substring matches count as close).
pub fn nearest<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let w = word.to_lowercase().replace(['-', ' '], "_");
    let mut v: Vec<(usize, &str)> = names
        .into_iter()
        .map(|n| {
            let d = distance(&w, n);
            let d = if !w.is_empty() && (n.contains(&w) || w.contains(n)) { d.min(1) } else { d };
            (d, n)
        })
        .filter(|(d, n)| *d <= (n.len().max(w.len()) / 2).max(2))
        .collect();
    v.sort();
    v.dedup();
    v.into_iter().take(3).map(|(_, n)| n.to_string()).collect()
}

/// "unknown <what> 'x'; did you mean a or b?" (or the valid list when short).
pub fn unknown<'a>(what: &str, word: &str, names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    let near = nearest(word, names.iter().copied());
    if !near.is_empty() {
        format!("unknown {what} '{word}'; did you mean {}?", near.join(" or "))
    } else if names.len() <= 12 {
        format!("unknown {what} '{word}'; valid: {}", names.join(", "))
    } else {
        format!("unknown {what} '{word}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_names() {
        assert_eq!(nearest("tempreature", ["temperature", "light"]), vec!["temperature"]);
        assert_eq!(nearest("than", ["then", "else"]), vec!["then"]);
        assert!(nearest("zzzzzz", ["then", "else"]).is_empty());
        assert!(is_ident("sweep_1") && !is_ident("1x") && !is_ident("Sweep") && !is_ident("a.b") && !is_ident(""));
    }
}
