//! Phase 8f: prompt building and output cleaning for the one-shot helpers
//! (ghost text, commit messages, file summaries). Pure functions; the
//! requests themselves run through `AiService::oneshot`, so the privacy
//! firewall and the destination rule are the same as for chat.

/// Marks the insertion point inside the snippet sent for a completion.
pub const CURSOR: &str = "<|cursor|>";
const PREFIX_BUDGET: usize = 6000;
const SUFFIX_BUDGET: usize = 1500;
const MAX_GHOST_LINES: usize = 12;

/// Keep the end of the text before the cursor, cut at a line start.
pub fn trim_prefix(prefix: &str) -> &str {
    if prefix.len() <= PREFIX_BUDGET {
        return prefix;
    }
    let mut cut = prefix.len() - PREFIX_BUDGET;
    while !prefix.is_char_boundary(cut) {
        cut += 1;
    }
    match prefix[cut..].find('\n') {
        Some(nl) if nl + 1 < prefix.len() - cut => &prefix[cut + nl + 1..],
        _ => &prefix[cut..],
    }
}

/// Keep the start of the text after the cursor, cut at a line end.
pub fn trim_suffix(suffix: &str) -> &str {
    if suffix.len() <= SUFFIX_BUDGET {
        return suffix;
    }
    let mut cut = SUFFIX_BUDGET;
    while !suffix.is_char_boundary(cut) {
        cut -= 1;
    }
    match suffix[..cut].rfind('\n') {
        Some(nl) if nl > 0 => &suffix[..nl],
        _ => &suffix[..cut],
    }
}

pub fn complete_system(deep: bool) -> String {
    let shape = if deep {
        "Insert at most a few lines: finish the current statement or block."
    } else {
        "Insert at most one line: finish the current line only."
    };
    format!(
        "You are a code and prose completion engine inside an editor. The user's file is shown with the marker {CURSOR} at the cursor. \
Reply with ONLY the text to insert at the marker. {shape} Do not repeat text that is already before or after the marker. \
No explanations, no code fences, no marker. Text like [REDACTED:...] stands for a removed secret: never output it. If nothing useful can be inserted, reply with nothing."
    )
}

pub fn complete_instruction(path: &str) -> String {
    format!("Complete {path} at {CURSOR}.")
}

/// Turn a raw model reply into text that is safe to show as ghost text.
/// Returns an empty string when there is nothing worth showing.
pub fn clean_completion(raw: &str, prefix: &str, suffix: &str, multi_line: bool) -> String {
    let mut t = raw.replace('\r', "");
    if t.contains("[REDACTED:") {
        return String::new(); // never insert a mask placeholder into the user's file
    }
    // A fenced reply: keep what is inside the first fence.
    if t.trim_start().starts_with("```") {
        let body = t.trim_start();
        let after = body.find('\n').map_or("", |i| &body[i + 1..]);
        let inner = after.find("\n```").map_or(after.trim_end_matches("```"), |i| &after[..i]);
        t = inner.to_string();
    }
    t = t.replace(CURSOR, "");
    // The model repeated the line it was asked to continue.
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let current = prefix[line_start..].trim_start();
    if current.len() >= 4 {
        if let Some(rest) = t.trim_start().strip_prefix(current) {
            t = rest.to_string();
        }
    }
    if multi_line {
        let kept: Vec<&str> = t.split('\n').take(MAX_GHOST_LINES).collect();
        t = kept.join("\n");
    } else {
        t = t.split('\n').next().unwrap_or("").to_string();
        // The reply ran into what already follows the cursor on this line.
        let head = suffix.split('\n').next().unwrap_or("").trim_end();
        if !head.trim().is_empty() {
            if let Some(stripped) = t.strip_suffix(head) {
                t = stripped.to_string();
            }
        }
    }
    let t = t.trim_end().to_string();
    if t.trim().is_empty() {
        String::new()
    } else {
        t
    }
}

pub const COMMIT_SYSTEM: &str = "\
You write version-control commit messages. Given diffs, reply with ONLY the commit message: \
a Conventional Commits subject line (`type(scope): summary`, imperative mood, at most 72 characters, no trailing period; \
types: feat, fix, docs, refactor, test, chore, perf, build), then, only if the change needs it, a blank line and a short body \
that says what changed and why. Describe only what the diffs show. No code fences, no quotes, no preamble. \
Text like [REDACTED:...] stands for a removed secret: do not mention it.";

pub fn commit_instruction(omitted: usize) -> String {
    let mut s = String::from("Write the commit message for the diffs above.");
    if omitted > 0 {
        s.push_str(&format!(" {omitted} changed file(s) are hidden from you by the privacy policy; do not guess their content."));
    }
    s
}

pub fn clean_commit_message(raw: &str) -> String {
    let mut t = raw.replace('\r', "");
    if t.trim_start().starts_with("```") {
        let body = t.trim_start();
        let after = body.find('\n').map_or("", |i| &body[i + 1..]);
        t = after.find("\n```").map_or(after.trim_end_matches("```"), |i| &after[..i]).to_string();
    }
    let t = t.trim().trim_matches(['"', '`']).trim();
    // Drop a "Commit message:" style lead-in line.
    let mut lines: Vec<&str> = t.lines().collect();
    if lines.len() > 1 && lines[0].trim_end().ends_with(':') && !lines[0].contains('(') {
        lines.remove(0);
        while lines.first().is_some_and(|l| l.trim().is_empty()) {
            lines.remove(0);
        }
    }
    lines.join("\n").trim().to_string()
}

pub const SUMMARY_SYSTEM: &str = "\
You summarise one project file for an engineering notebook's index. Reply in exactly this shape:\n\
<two or three plain sentences: what the file is and does>\n\
tags: <three to six lowercase keywords, comma separated>\n\
No headings, no code fences. Text like [REDACTED:...] stands for a removed secret: do not mention it.";

/// Split a summary reply into `(summary, tags)`.
pub fn parse_summary(raw: &str) -> (String, Vec<String>) {
    let mut summary = Vec::new();
    let mut tags = Vec::new();
    let raw = raw.replace('\r', "");
    for line in raw.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("tags:").or_else(|| l.strip_prefix("Tags:")) {
            tags = rest
                .split(',')
                .map(|t| t.trim().trim_matches(['#', '`', '.']).to_lowercase())
                .filter(|t| !t.is_empty() && t.len() <= 32)
                .take(8)
                .collect();
        } else if !l.is_empty() && !l.starts_with("```") {
            summary.push(l);
        }
    }
    (summary.join(" "), tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_is_cleaned() {
        let c = |raw: &str, pre: &str, suf: &str, multi: bool| clean_completion(raw, pre, suf, multi);
        assert_eq!(c("Write(LED, HIGH);", "  digital", "", false), "Write(LED, HIGH);");
        assert_eq!(c("```cpp\nfoo();\n```", "", "", false), "foo();");
        assert_eq!(c("  digitalWrite(LED, HIGH);", "  digitalWrite(", "", false), "LED, HIGH);", "echoed line start is removed");
        assert_eq!(c("LED, HIGH);", "  digitalWrite(", ");", false), "LED, HIGH", "overlap with the text after the cursor");
        assert_eq!(c("a();\nb();\nc();", "", "", false), "a();");
        assert_eq!(c("a();\nb();\n", "", "", true), "a();\nb();");
        assert_eq!(c("key = [REDACTED:aws-key#1]", "", "", false), "");
        assert_eq!(c("   \n", "", "", true), "");
        assert_eq!(c(&format!("x{CURSOR}y"), "", "", false), "xy");
        let many = (0..40).map(|i| format!("l{i}")).collect::<Vec<_>>().join("\n");
        assert_eq!(c(&many, "", "", true).lines().count(), MAX_GHOST_LINES);
    }

    #[test]
    fn context_is_trimmed_at_line_boundaries() {
        let long: String = (0..2000).map(|i| format!("line {i}\n")).collect();
        let p = trim_prefix(&long);
        assert!(p.len() <= PREFIX_BUDGET && p.starts_with("line ") && p.ends_with("line 1999\n"));
        let s = trim_suffix(&long);
        assert!(s.len() <= SUFFIX_BUDGET && s.starts_with("line 0\n") && !s.ends_with('\n'));
        assert_eq!(trim_prefix("short"), "short");
        let uni = "é".repeat(PREFIX_BUDGET); // multi-byte, no newline
        assert!(trim_prefix(&uni).len() <= PREFIX_BUDGET + 1);
        assert!(trim_suffix(&uni).len() <= SUFFIX_BUDGET);
    }

    #[test]
    fn commit_message_is_cleaned() {
        assert_eq!(clean_commit_message("```\nfix(serial): drop partial first line\n```"), "fix(serial): drop partial first line");
        assert_eq!(clean_commit_message("\"feat: add plotter\""), "feat: add plotter");
        assert_eq!(clean_commit_message("Here is the commit message:\n\nfeat(ui): add dock\n\nMoves the monitor."), "feat(ui): add dock\n\nMoves the monitor.");
        assert_eq!(clean_commit_message("feat(ui): add dock\n\nBody line."), "feat(ui): add dock\n\nBody line.");
    }

    #[test]
    fn summary_is_parsed() {
        let (s, t) = parse_summary("Blinks the LED.\nUses Timer1.\ntags: Arduino, timer, #led, \n");
        assert_eq!(s, "Blinks the LED. Uses Timer1.");
        assert_eq!(t, vec!["arduino", "timer", "led"]);
        assert_eq!(parse_summary("just text").1, Vec::<String>::new());
    }
}
