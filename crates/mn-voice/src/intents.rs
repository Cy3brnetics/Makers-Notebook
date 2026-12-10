//! Voice turns without a model: routing by name, a hard-coded intent table,
//! and edit detection.
//!
//! Model-independence rule: navigation and control ("go to line 40", "next
//! error", "stop", "read that again") are matched here and never need a
//! model. Anything that would change a file or circuit is classed as an
//! [`TurnKind::Edit`]: the shell sends it through the normal chat path and
//! the change only happens after a spoken "yes" or a click.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", content = "name", rename_all = "snake_case")]
pub enum OpenTarget {
    File(String),
    Circuit,
    Plans,
    Cad,
    Chat,
    Checks,
    Terminal,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum VoiceIntent {
    GoToLine { line: u32 },
    Open { open: OpenTarget },
    NextError,
    PreviousError,
    RunBuild,
    RunChecks,
    /// Stop talking (and cancel a running reply).
    Stop,
    Repeat,
    Louder,
    Quieter,
    Slower,
    Faster,
    Yes,
    No,
    EndConversation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TurnKind {
    /// Run locally, no model.
    Intent { intent: VoiceIntent },
    /// Would change something: goes to the chat, applied only after "yes".
    Edit { verb: String },
    /// A question about the code: short spoken answer, full answer in chat.
    Question,
    /// Anything else for the chat.
    Chat,
    /// Only a name ("hey Claude"): switch who you talk to.
    SwitchOnly,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedTurn {
    /// The mention name the turn is addressed to, if it named one
    /// (`"blade"` for the assistant itself).
    pub target: Option<String>,
    /// The words after the address, as spoken (trimmed).
    pub text: String,
    pub kind: TurnKind,
}

/// Lowercase, keep letters, digits, `.` inside words and spaces; "dot"
/// between words becomes "." ("main dot cpp" -> "main.cpp").
pub fn normalize(text: &str) -> String {
    let lower = text.to_lowercase().replace(['’', '\''], "");
    let chars: Vec<char> = lower.chars().collect();
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let word = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(|c| c.is_alphanumeric());
        if c.is_alphanumeric() || ((c == '.' || c == '_' || c == '-') && word(i.checked_sub(1)) && word(Some(i + 1))) {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    let mut joined: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if words[i] == "dot" && !joined.is_empty() && i + 1 < words.len() && is_ext(words[i + 1]) {
            let last = joined.pop().unwrap_or_default();
            joined.push(format!("{last}.{}", words[i + 1]));
            i += 2;
            continue;
        }
        joined.push(words[i].to_string());
        i += 1;
    }
    joined.join(" ")
}

fn is_ext(w: &str) -> bool {
    matches!(w, "cpp" | "c" | "h" | "hpp" | "ino" | "rs" | "py" | "ts" | "js" | "md" | "json" | "toml" | "txt" | "svelte" | "yaml" | "yml" | "ini" | "scad" | "stl" | "kicad_sch" | "go")
}

const FILLERS: &[&str] = &["hey", "hi", "ok", "okay", "so", "um", "uh", "please", "can you", "could you", "would you", "will you", "go ahead and", "just", "now", "and", "alright", "right"];
const TRAILING: &[&str] = &["please", "thanks", "thank you", "now", "for me"];

fn strip_fillers(mut s: String) -> String {
    loop {
        let before = s.clone();
        for f in FILLERS {
            if s == *f {
                s.clear();
            } else if let Some(r) = s.strip_prefix(&format!("{f} ")) {
                s = r.to_string();
            }
        }
        for f in TRAILING {
            if let Some(r) = s.strip_suffix(&format!(" {f}")) {
                s = r.to_string();
            }
        }
        if s == before {
            return s;
        }
    }
}

/// Number words to a number: "forty two" = 42, "one hundred and five" = 105,
/// "1,200" is handled by the digit path.
pub fn parse_number(words: &str) -> Option<u32> {
    let w = words.trim();
    if let Ok(n) = w.replace(',', "").parse::<u32>() {
        return Some(n);
    }
    let unit = |s: &str| -> Option<u32> {
        Some(match s {
            "zero" | "oh" => 0,
            "one" => 1,
            "two" | "to" | "too" => 2,
            "three" => 3,
            "four" | "for" => 4,
            "five" => 5,
            "six" => 6,
            "seven" => 7,
            "eight" => 8,
            "nine" => 9,
            "ten" => 10,
            "eleven" => 11,
            "twelve" => 12,
            "thirteen" => 13,
            "fourteen" => 14,
            "fifteen" => 15,
            "sixteen" => 16,
            "seventeen" => 17,
            "eighteen" => 18,
            "nineteen" => 19,
            "twenty" => 20,
            "thirty" => 30,
            "forty" | "fourty" => 40,
            "fifty" => 50,
            "sixty" => 60,
            "seventy" => 70,
            "eighty" => 80,
            "ninety" => 90,
            _ => return None,
        })
    };
    let (mut total, mut cur, mut any) = (0u32, 0u32, false);
    for t in w.split([' ', '-']) {
        match t {
            "" | "and" => continue,
            "hundred" => cur = cur.max(1) * 100,
            "thousand" => {
                total += cur.max(1) * 1000;
                cur = 0;
            }
            t => cur += unit(t)?,
        }
        any = true;
    }
    any.then_some(total + cur)
}

fn after<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| if s == *p { Some("") } else { s.strip_prefix(&format!("{p} ")) })
}

fn strip_article(s: &str) -> &str {
    for a in ["the ", "a ", "an ", "my ", "this ", "that ", "our "] {
        if let Some(r) = s.strip_prefix(a) {
            return r;
        }
    }
    s
}

/// The hard-coded intent table. `None` = not a local command.
pub fn match_intent(text: &str) -> Option<VoiceIntent> {
    let s = strip_fillers(normalize(text));
    if s.is_empty() || s.split_whitespace().count() > 8 {
        return None;
    }
    let one_of = |l: &[&str]| l.contains(&s.as_str());
    if one_of(&["yes", "yeah", "yep", "yes please", "do it", "go ahead", "confirm", "apply it", "apply", "sure", "approve", "yes do it", "correct", "that is right", "thats right"]) {
        return Some(VoiceIntent::Yes);
    }
    if one_of(&["no", "nope", "no thanks", "dont", "do not", "cancel", "never mind", "nevermind", "deny", "dont do it", "do not do it", "no dont"]) {
        return Some(VoiceIntent::No);
    }
    if one_of(&["stop", "stop talking", "be quiet", "quiet", "shut up", "hush", "silence", "enough", "stop it", "pause"]) {
        return Some(VoiceIntent::Stop);
    }
    if one_of(&["goodbye", "bye", "stop listening", "end conversation", "end the conversation", "thats all", "that is all", "were done", "we are done", "stop the conversation"]) {
        return Some(VoiceIntent::EndConversation);
    }
    if one_of(&["read that again", "say that again", "repeat that", "repeat", "again", "what did you say", "come again", "pardon", "read it again", "say it again"]) {
        return Some(VoiceIntent::Repeat);
    }
    if one_of(&["louder", "speak up", "volume up", "turn it up", "speak louder", "a bit louder"]) {
        return Some(VoiceIntent::Louder);
    }
    if one_of(&["quieter", "softer", "volume down", "turn it down", "speak quieter", "speak softer"]) {
        return Some(VoiceIntent::Quieter);
    }
    if one_of(&["slower", "slow down", "speak slower", "talk slower", "a bit slower", "more slowly"]) {
        return Some(VoiceIntent::Slower);
    }
    if one_of(&["faster", "speed up", "speak faster", "talk faster", "a bit faster", "more quickly"]) {
        return Some(VoiceIntent::Faster);
    }
    if one_of(&["next error", "go to the next error", "next problem", "next issue", "go to next error", "next warning", "next diagnostic", "show the next error"]) {
        return Some(VoiceIntent::NextError);
    }
    if one_of(&["previous error", "last error", "go to the previous error", "previous problem", "prev error", "go back an error", "previous issue", "go to previous error", "previous warning"]) {
        return Some(VoiceIntent::PreviousError);
    }
    if one_of(&["run the build", "build", "build it", "run build", "compile", "compile it", "start the build", "verify", "build the project", "compile the sketch", "run a build"]) {
        return Some(VoiceIntent::RunBuild);
    }
    if one_of(&["run the checks", "run checks", "run the tests", "run tests", "check it", "test it", "start the checks", "run the test suite"]) {
        return Some(VoiceIntent::RunChecks);
    }
    if let Some(rest) = after(&s, &["go to line", "goto line", "jump to line", "line", "go to line number", "show line", "move to line", "take me to line"]) {
        return parse_number(rest).filter(|&n| n > 0).map(|line| VoiceIntent::GoToLine { line });
    }
    if let Some(rest) = after(&s, &["open", "open up", "show me", "show", "switch to", "go to", "take me to", "bring up"]) {
        let t = strip_article(rest.trim());
        if t.is_empty() || t.split_whitespace().count() > 4 || t.split_whitespace().any(|w| w == "and") {
            return None;
        }
        let open = match t {
            "circuit" | "schematic" | "breadboard" | "circuit editor" | "wiring" => OpenTarget::Circuit,
            "plans" | "plan" | "plan board" | "board" | "kanban" | "tasks" => OpenTarget::Plans,
            "cad" | "design" | "model" | "3d model" | "enclosure" | "design workspace" => OpenTarget::Cad,
            "chat" | "chat column" => OpenTarget::Chat,
            "checks" | "problems" | "errors" | "diagnostics" => OpenTarget::Checks,
            "terminal" | "console" | "shell" => OpenTarget::Terminal,
            "assistant" | "blade" => OpenTarget::Assistant,
            // "show me the code" or "go to the top" are not files.
            f if f.contains('.') || f.split_whitespace().count() == 1 => OpenTarget::File(f.replace(' ', "")),
            _ => return None,
        };
        // "show me" + a non-file is a question ("show me why"), not a command.
        if matches!(open, OpenTarget::File(_)) && !t.contains('.') && !s.starts_with("open") {
            return None;
        }
        return Some(VoiceIntent::Open { open });
    }
    None
}

const EDIT_VERBS: &[&str] = &[
    "delete", "remove", "rename", "add", "insert", "replace", "change", "move", "create", "fix", "refactor", "write", "comment", "uncomment", "wire", "connect",
    "disconnect", "set", "swap", "make", "update", "edit", "append", "put", "drop", "undo", "revert", "increase", "decrease", "double", "halve",
];

const QUESTION_STARTS: &[&str] = &[
    "what", "whats", "why", "how", "where", "when", "which", "who", "is", "are", "does", "do", "did", "can", "could", "should", "would", "explain", "walk me through", "tell me",
    "describe", "summarize", "summarise",
];

/// Classify what is left after routing.
pub fn classify(text: &str) -> TurnKind {
    if let Some(intent) = match_intent(text) {
        return TurnKind::Intent { intent };
    }
    let s = strip_fillers(normalize(text));
    if s.is_empty() {
        return TurnKind::Empty;
    }
    let first = s.split_whitespace().next().unwrap_or("");
    // "can you add ..." was stripped to "add ..." above.
    if EDIT_VERBS.contains(&first) {
        return TurnKind::Edit { verb: first.to_string() };
    }
    if QUESTION_STARTS.iter().any(|q| s == *q || s.starts_with(&format!("{q} "))) {
        return TurnKind::Question;
    }
    TurnKind::Chat
}

/// Split "hey Claude, why is this failing" into target + rest. `names` are
/// the @mention names (`agents_mentions`), `assistant` is Blade's name.
pub fn route(text: &str, assistant: &str, names: &[String]) -> (Option<String>, String) {
    let s = normalize(text);
    let assistant_n = normalize(assistant);
    let mut cands: Vec<(String, String)> = names.iter().map(|n| (normalize(&n.replace(['-', '_'], " ")), n.clone())).filter(|(k, _)| !k.is_empty()).collect();
    if !assistant_n.is_empty() {
        cands.push((assistant_n.clone(), "blade".into()));
    }
    cands.push(("blade".into(), "blade".into()));
    // Longest names first ("claude code" before "claude").
    cands.sort_by_key(|c| std::cmp::Reverse(c.0.len()));
    let words: Vec<&str> = text.split_whitespace().collect();
    let lead: &[&[&str]] = &[&["hey"], &["hi"], &["ok"], &["okay"], &["ask", "the"], &["ask"], &["tell", "the"], &["tell"], &["talk", "to", "the"], &["talk", "to"], &["switch", "to", "the"], &["switch", "to"], &[]];
    for l in lead {
        let prefix = l.join(" ");
        let rest = if prefix.is_empty() { Some(s.as_str()) } else { after(&s, &[prefix.as_str()]) };
        let Some(rest) = rest else { continue };
        for (key, name) in &cands {
            if let Some(tail) = after(rest, &[key.as_str()]) {
                // Drop a joining word: "ask the reviewer to/about/whether/if ...".
                let tail = after(tail, &["to", "about", "whether", "if", "what"]).map(|t| if tail.starts_with("what ") { tail } else { t }).unwrap_or(tail);
                // Keep the user's original casing for the rest: count the
                // normalised words consumed and skip as many spoken words.
                let consumed = s.split_whitespace().count() - tail.split_whitespace().count();
                let original = words.get(consumed.min(words.len())..).unwrap_or(&[]).join(" ");
                let original = original.trim_start_matches([',', ':', ' ']).trim().to_string();
                return (Some(name.clone()), if tail.is_empty() { String::new() } else { original });
            }
        }
    }
    (None, text.trim().to_string())
}

/// Route then classify one transcribed turn.
pub fn parse_turn(text: &str, assistant: &str, names: &[String]) -> ParsedTurn {
    let (target, rest) = route(text, assistant, names);
    let kind = if rest.trim().is_empty() {
        if target.is_some() {
            TurnKind::SwitchOnly
        } else {
            TurnKind::Empty
        }
    } else {
        classify(&rest)
    };
    ParsedTurn { target, text: rest, kind }
}

/// Word error rate between a reference and a hypothesis (both normalised;
/// number words count as their digits).
pub fn word_error_rate(reference: &str, hypothesis: &str) -> f32 {
    let norm = |s: &str| -> Vec<String> { normalize(s).split_whitespace().map(|w| parse_number(w).map(|n| n.to_string()).unwrap_or_else(|| w.trim_end_matches('.').to_string())).collect() };
    let (r, h) = (norm(reference), norm(hypothesis));
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    for i in 1..=r.len() {
        let mut cur = vec![i; h.len() + 1];
        for j in 1..=h.len() {
            let sub = prev[j - 1] + usize::from(r[i - 1] != h[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    prev[h.len()] as f32 / r.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        ["claude", "claude-code", "cc", "gemini", "antigravity", "codex", "local", "reviewer", "coder", "planner", "chat"].iter().map(|s| s.to_string()).collect()
    }

    fn intent(s: &str) -> Option<VoiceIntent> {
        match_intent(s)
    }

    #[test]
    fn navigation_and_control_need_no_model() {
        use VoiceIntent::*;
        let table: &[(&str, VoiceIntent)] = &[
            ("Go to line 40.", GoToLine { line: 40 }),
            ("go to line forty two", GoToLine { line: 42 }),
            ("Jump to line one hundred and five", GoToLine { line: 105 }),
            ("line 7", GoToLine { line: 7 }),
            ("Open main.cpp", Open { open: OpenTarget::File("main.cpp".into()) }),
            ("open main dot cpp", Open { open: OpenTarget::File("main.cpp".into()) }),
            ("Open the circuit.", Open { open: OpenTarget::Circuit }),
            ("open plans", Open { open: OpenTarget::Plans }),
            ("Open the CAD", Open { open: OpenTarget::Cad }),
            ("show me the schematic", Open { open: OpenTarget::Circuit }),
            ("Next error.", NextError),
            ("go to the previous error", PreviousError),
            ("Run the build.", RunBuild),
            ("compile it please", RunBuild),
            ("run the checks", RunChecks),
            ("Stop.", Stop),
            ("be quiet", Stop),
            ("Read that again.", Repeat),
            ("say that again", Repeat),
            ("Louder!", Louder),
            ("slower please", Slower),
            ("Yes.", Yes),
            ("yes, do it", Yes),
            ("No.", No),
            ("goodbye", EndConversation),
            ("Okay, um, next error", NextError),
        ];
        for (said, want) in table {
            assert_eq!(intent(said).as_ref(), Some(want), "{said}");
        }
    }

    #[test]
    fn longer_or_open_sentences_are_not_commands() {
        for s in ["open the circuit and add a resistor", "show me why this fails", "what does line 40 do", "go to the top of the file and explain it", "build me a parametric enclosure for this board"] {
            assert_eq!(intent(s), None, "{s}");
        }
    }

    #[test]
    fn voice_edits_are_edits_never_direct_commands() {
        for s in ["delete main.cpp", "Delete main dot cpp.", "rename this to ledPin", "can you add a 220 ohm resistor", "remove the delay on line 12", "change the baud rate to 9600", "fix the build error"] {
            let p = parse_turn(s, "Blade", &names());
            assert!(matches!(p.kind, TurnKind::Edit { .. }), "{s}: {:?}", p.kind);
        }
        let p = parse_turn("delete main.cpp", "Blade", &names());
        assert_eq!(p.kind, TurnKind::Edit { verb: "delete".into() });
    }

    #[test]
    fn questions_and_chat() {
        assert_eq!(classify("What does this do?"), TurnKind::Question);
        assert_eq!(classify("why is this failing"), TurnKind::Question);
        assert_eq!(classify("walk me through the build"), TurnKind::Question);
        assert_eq!(classify("I think the speaker pin is wrong"), TurnKind::Chat);
        assert_eq!(classify("um"), TurnKind::Empty);
    }

    #[test]
    fn routing_by_mention_names() {
        let n = names();
        let r = |s: &str| route(s, "Blade", &n);
        assert_eq!(r("Hey Claude, why is this failing?"), (Some("claude".into()), "why is this failing?".into()));
        assert_eq!(r("ask the reviewer to check main.cpp"), (Some("reviewer".into()), "check main.cpp".into()));
        assert_eq!(r("Ask the reviewer about the pin map"), (Some("reviewer".into()), "the pin map".into()));
        assert_eq!(r("Blade, what's next?"), (Some("blade".into()), "what's next?".into()));
        assert_eq!(r("Claude code, run the tests"), (Some("claude-code".into()), "run the tests".into()));
        assert_eq!(r("tell codex to fix the build"), (Some("codex".into()), "fix the build".into()));
        assert_eq!(r("why is this failing"), (None, "why is this failing".into()));
        // A word that only starts like a name is not a name.
        assert_eq!(r("chatting about pins").0, None);
        // A renamed assistant is Blade too.
        assert_eq!(route("Jarvis, next error", "Jarvis", &n).0.as_deref(), Some("blade"));
        let p = parse_turn("hey gemini", "Blade", &n);
        assert_eq!((p.target.as_deref(), &p.kind), (Some("gemini"), &TurnKind::SwitchOnly));
        let p = parse_turn("Ask the reviewer what does this function do", "Blade", &n);
        assert_eq!((p.target.as_deref(), &p.kind), (Some("reviewer"), &TurnKind::Question));
    }

    #[test]
    fn numbers_and_word_error_rate() {
        assert_eq!(parse_number("forty"), Some(40));
        assert_eq!(parse_number("two thousand and twelve"), Some(2012));
        assert_eq!(parse_number("1,200"), Some(1200));
        assert_eq!(parse_number("banana"), None);
        assert_eq!(word_error_rate("Go to line forty.", "go to line 40"), 0.0);
        assert!((word_error_rate("open the main file", "open the man file") - 0.25).abs() < 1e-6);
    }
}
