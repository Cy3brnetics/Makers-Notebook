//! Quick-command grammar for voice and the command bar. Short, common
//! requests are matched by hand-written rules with slot extraction, so they
//! work without a model (and with a tiny one). Anything unmatched returns
//! `None` and goes to the model through the reasoning loop.
//!
//! The grammar is deliberately narrow: long or open-ended sentences are not
//! matched, so "build me a parametric enclosure for this board" reaches the
//! model rather than starting a compile.

use crate::ambient::SourceKind;
use crate::constitution::{Actor, Autonomy, Proposal, Safety};
use serde::{Deserialize, Serialize};

/// Longer commands go to the model (except remember / remind me).
pub const MAX_COMMAND_WORDS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case")]
pub enum When {
    In { secs: u64 },
    At { hour: u8, minute: u8 },
    Tomorrow { hour: Option<u8>, minute: u8 },
    Unspecified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum Intent {
    Status {
        topic: Option<String>,
    },
    Build {
        target: Option<String>,
        flash: bool,
    },
    RunChecks,
    WhatsNext,
    Open {
        target: String,
    },
    RemindMe {
        what: String,
        when: When,
    },
    Measure {
        quantity: String,
        instrument: Option<String>,
    },
    PrintMonitor {
        on: bool,
    },
    Summarise {
        target: String,
    },
    /// Drop to Advise mode now.
    StandDown,
    /// Forget the last thing remembered / said in this session.
    ForgetThat,
    Remember {
        text: String,
    },
    Briefing,
    WhatDidYouDo,
    Cancel,
}

impl Intent {
    /// The proposal to review before acting, if the intent acts at all.
    /// Built with `Origin::UserCommand` in mind.
    pub fn proposal(&self) -> Option<Proposal> {
        let tool =
            |name: &str, safety: Safety, args: String, scope: Option<&str>| Proposal::ToolCall {
                name: name.into(),
                safety,
                args_summary: args,
                targets: vec![],
                scope: scope.map(Into::into),
            };
        Some(match self {
            Intent::Build { target, flash } => tool(
                if *flash { "build.flash" } else { "build.run" },
                Safety::StateChanging,
                target.clone().unwrap_or_default(),
                Some("build"),
            ),
            Intent::RunChecks => tool(
                "checks.run",
                Safety::StateChanging,
                String::new(),
                Some("build"),
            ),
            Intent::Open { target } => tool("ui.open", Safety::ReadOnly, target.clone(), None),
            Intent::RemindMe { what, .. } => tool(
                "planner.remind",
                Safety::StateChanging,
                what.clone(),
                Some("planner"),
            ),
            Intent::Measure {
                quantity,
                instrument,
            } => tool(
                "instrument.measure",
                Safety::ReadOnly,
                format!("{quantity} {}", instrument.clone().unwrap_or_default())
                    .trim()
                    .to_string(),
                None,
            ),
            Intent::PrintMonitor { on: true } => Proposal::EnableSource {
                source: SourceKind::Printer,
                actor: Actor::User,
            },
            Intent::Summarise { target } => tool(
                "assistant.summarise",
                Safety::ReadOnly,
                target.clone(),
                None,
            ),
            Intent::StandDown => Proposal::AutonomyChange {
                to: Autonomy::Advise,
                actor: Actor::User,
            },
            _ => return None,
        })
    }

    /// Needs a model to complete (the grammar only routes it).
    pub fn needs_model(&self) -> bool {
        matches!(self, Intent::Summarise { .. })
    }
}

/// Normalise: lowercase, drop apostrophes, punctuation to spaces (keeping
/// `:` and `.` between digits), collapse whitespace.
pub fn normalize(text: &str) -> String {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    let mut out = String::with_capacity(chars.len());
    for (i, &c) in chars.iter().enumerate() {
        let digit_around = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
        };
        if c.is_alphanumeric() {
            out.push(c);
        } else if c == '\'' || c == '’' {
            // what's → whats
        } else if (c == ':' || c == '.')
            && digit_around(i.checked_sub(1))
            && digit_around(Some(i + 1))
        {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const LEADING_FILLER: &[&str] = &[
    "hey",
    "ok",
    "okay",
    "please",
    "can you",
    "could you",
    "would you",
    "will you",
    "go ahead and",
    "i want you to",
    "id like you to",
    "kindly",
    "just",
];
const TRAILING_FILLER: &[&str] = &["please", "thanks", "thank you", "now", "for me"];

fn strip_fillers(mut s: String, name: &str) -> String {
    let name = normalize(name);
    loop {
        let before = s.clone();
        for f in LEADING_FILLER
            .iter()
            .copied()
            .chain(std::iter::once(name.as_str()))
        {
            if f.is_empty() {
                continue;
            }
            if s == f {
                s.clear();
            } else if let Some(rest) = s.strip_prefix(&format!("{f} ")) {
                s = rest.to_string();
            }
        }
        for f in TRAILING_FILLER
            .iter()
            .copied()
            .chain(std::iter::once(name.as_str()))
        {
            if f.is_empty() {
                continue;
            }
            if let Some(rest) = s.strip_suffix(&format!(" {f}")) {
                s = rest.to_string();
            }
        }
        if s == before {
            return s;
        }
    }
}

fn after<'a>(s: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| {
        if s == *p {
            Some("")
        } else {
            s.strip_prefix(&format!("{p} "))
        }
    })
}

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

fn strip_article(s: &str) -> &str {
    for a in ["the ", "a ", "an ", "my ", "this ", "that "] {
        if let Some(r) = s.strip_prefix(a) {
            return r;
        }
    }
    s
}

const QUESTION_STARTS: &[&str] = &[
    "how do",
    "how can",
    "how to",
    "how would",
    "why",
    "what if",
    "explain",
    "should i",
    "is it",
    "does",
    "can i",
];

const QUANTITIES: &[(&str, &str)] = &[
    ("voltage", "voltage"),
    ("volts", "voltage"),
    ("current", "current"),
    ("amps", "current"),
    ("resistance", "resistance"),
    ("ohms", "resistance"),
    ("frequency", "frequency"),
    ("temperature", "temperature"),
    ("temp", "temperature"),
    ("capacitance", "capacitance"),
    ("power", "power"),
];

/// Parse a short command. `assistant_name` is stripped as a wake prefix
/// ("hey Bench, status").
pub fn parse(text: &str, assistant_name: &str) -> Option<Intent> {
    let s = strip_fillers(normalize(text), assistant_name);
    if s.is_empty() {
        return None;
    }

    // Remember / remind me: allowed to be long.
    if let Some(rest) = after(&s, &["remind me", "set a reminder", "set reminder"]) {
        return Some(parse_reminder(rest));
    }
    if let Some(rest) = after(
        &s,
        &["remember that", "remember", "note that", "make a note that"],
    ) {
        let rest = rest.trim();
        if !rest.is_empty() && rest != "this" && rest != "that" {
            return Some(Intent::Remember {
                text: rest.to_string(),
            });
        }
        return None;
    }

    if words(&s) > MAX_COMMAND_WORDS {
        return None;
    }
    if matches!(
        s.as_str(),
        "what did you do"
            | "what have you done"
            | "show me what you did"
            | "why did you do that"
            | "what did you do today"
            | "what did you do and why"
    ) {
        return Some(Intent::WhatDidYouDo);
    }
    if QUESTION_STARTS
        .iter()
        .any(|q| s == *q || s.starts_with(&format!("{q} ")))
    {
        return None;
    }

    let exact = |list: &[&str]| list.contains(&s.as_str());

    if exact(&[
        "stand down",
        "back off",
        "advise only",
        "advice only",
        "hands off",
        "stop acting on your own",
        "advise mode",
    ]) {
        return Some(Intent::StandDown);
    }
    if exact(&[
        "forget that",
        "forget it",
        "forget what i just said",
        "forget the last thing",
        "dont remember that",
        "do not remember that",
        "scratch that",
    ]) {
        return Some(Intent::ForgetThat);
    }
    if exact(&[
        "cancel",
        "never mind",
        "nevermind",
        "stop",
        "abort that",
        "forget about it",
    ]) {
        return Some(Intent::Cancel);
    }
    if exact(&[
        "brief me",
        "briefing",
        "good morning",
        "morning briefing",
        "daily briefing",
        "whats today",
        "whats on today",
        "give me the rundown",
    ]) {
        return Some(Intent::Briefing);
    }
    if exact(&[
        "whats next",
        "what next",
        "what now",
        "next step",
        "what should i do next",
        "whats on my plate",
        "what should i work on",
    ]) {
        return Some(Intent::WhatsNext);
    }
    if exact(&[
        "run checks",
        "run the checks",
        "run tests",
        "run the tests",
        "start checks",
        "start the checks",
        "check it",
        "test it",
        "run the test suite",
    ]) {
        return Some(Intent::RunChecks);
    }

    // Print monitoring.
    let print_obj = ["the print", "print", "my print", "the printer", "printer"];
    for verb in [
        "stop watching",
        "stop monitoring",
        "stop print monitoring",
        "dont watch",
        "stop keeping an eye on",
    ] {
        if let Some(rest) = after(&s, &[verb]) {
            if rest.is_empty() || print_obj.contains(&rest) {
                return Some(Intent::PrintMonitor { on: false });
            }
        }
    }
    for verb in [
        "watch",
        "monitor",
        "start monitoring",
        "start watching",
        "keep an eye on",
        "start print monitoring",
    ] {
        if let Some(rest) = after(&s, &[verb]) {
            if (rest.is_empty() && verb.contains("print")) || print_obj.contains(&rest) {
                return Some(Intent::PrintMonitor { on: true });
            }
        }
    }

    // Build / flash.
    if let Some(i) = parse_build(&s) {
        return Some(i);
    }

    // Status.
    if exact(&[
        "status",
        "status report",
        "sitrep",
        "whats the status",
        "how are things",
        "hows it going",
        "update me",
    ]) {
        return Some(Intent::Status { topic: None });
    }
    if let Some(rest) = after(
        &s,
        &[
            "whats the status of",
            "status of",
            "status on",
            "whats the status on",
            "hows",
            "how is",
        ],
    ) {
        let topic = rest
            .trim_end_matches(" going")
            .trim_end_matches(" doing")
            .trim_end_matches(" coming along");
        let topic = strip_article(topic.trim());
        if !topic.is_empty() && words(topic) <= 4 {
            return Some(Intent::Status {
                topic: Some(topic.to_string()),
            });
        }
    }

    // Measure.
    if let Some(i) = parse_measure(&s) {
        return Some(i);
    }

    // Summarise.
    if let Some(rest) = after(
        &s,
        &[
            "summarise",
            "summarize",
            "sum up",
            "tldr",
            "give me a summary of",
            "summary of",
        ],
    ) {
        let t = strip_article(rest.trim());
        if words(t) <= 6 {
            return Some(Intent::Summarise {
                target: if t.is_empty() {
                    "this".into()
                } else {
                    t.to_string()
                },
            });
        }
    }

    // Open.
    if let Some(rest) = after(
        &s,
        &[
            "open",
            "show me",
            "show",
            "go to",
            "pull up",
            "bring up",
            "switch to",
        ],
    ) {
        let t = strip_article(rest.trim());
        let bad = ["how", "what", "why", "where", "when", "me", "you"];
        if !t.is_empty()
            && words(t) <= 5
            && !bad
                .iter()
                .any(|b| t == *b || t.starts_with(&format!("{b} ")))
        {
            return Some(Intent::Open {
                target: t.to_string(),
            });
        }
    }
    None
}

fn parse_build(s: &str) -> Option<Intent> {
    let (body, flash) = if let Some(b) = s
        .strip_suffix(" and flash it")
        .or_else(|| s.strip_suffix(" and flash"))
    {
        (b, true)
    } else {
        (s, false)
    };
    if matches!(
        body,
        "flash"
            | "flash it"
            | "flash the board"
            | "upload"
            | "upload it"
            | "upload the firmware"
            | "flash the firmware"
    ) {
        return Some(Intent::Build {
            target: None,
            flash: true,
        });
    }
    const PLAIN: &[&str] = &[
        "build",
        "build it",
        "build this",
        "build the project",
        "build project",
        "start build",
        "start the build",
        "start a build",
        "run build",
        "run the build",
        "run a build",
        "kick off a build",
        "compile",
        "compile it",
        "compile this",
        "rebuild",
        "make",
    ];
    if PLAIN.contains(&body) {
        return Some(Intent::Build {
            target: None,
            flash,
        });
    }
    let rest = after(body, &["build", "compile", "rebuild", "start building"])?;
    let rest = rest.strip_prefix("the ").unwrap_or(rest);
    let rest = rest
        .strip_suffix(" project")
        .or_else(|| rest.strip_suffix(" firmware"))
        .unwrap_or(rest);
    const NOT_TARGETS: &[&str] = &[
        "me",
        "a",
        "an",
        "some",
        "something",
        "new",
        "my",
        "us",
        "you",
        "it",
        "this",
        "that",
    ];
    if words(rest) == 1 && !NOT_TARGETS.contains(&rest) {
        return Some(Intent::Build {
            target: Some(rest.to_string()),
            flash,
        });
    }
    None
}

fn parse_measure(s: &str) -> Option<Intent> {
    let rest = after(
        s,
        &[
            "measure the",
            "measure",
            "read out the",
            "read the",
            "read",
            "whats the",
            "what is the",
            "check the",
            "get the",
        ],
    )?;
    let mut parts = rest.splitn(2, ' ');
    let q = parts.next()?;
    let quantity = QUANTITIES.iter().find(|(w, _)| *w == q).map(|(_, n)| *n)?;
    let tail = parts.next().unwrap_or("").trim();
    let instrument = after(tail, &["on", "with", "from", "at", "of"])
        .map(|i| strip_article(i.trim()).to_string())
        .filter(|i| !i.is_empty() && words(i) <= 3);
    if !tail.is_empty() && instrument.is_none() {
        return None;
    }
    Some(Intent::Measure {
        quantity: quantity.into(),
        instrument,
    })
}

fn number_word(w: &str) -> Option<u64> {
    if let Ok(n) = w.parse::<u64>() {
        return Some(n);
    }
    Some(match w {
        "a" | "an" | "one" => 1,
        "two" | "couple" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "fifteen" => 15,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fortyfive" | "forty five" => 45,
        "ninety" => 90,
        _ => return None,
    })
}

fn unit_secs(w: &str) -> Option<u64> {
    Some(match w {
        "second" | "seconds" | "sec" | "secs" => 1,
        "minute" | "minutes" | "min" | "mins" => 60,
        "hour" | "hours" | "hr" | "hrs" => 3600,
        "day" | "days" => 86_400,
        _ => return None,
    })
}

/// `5`, `5pm`, `5:30`, `17:30`, `5 30 pm` handled as tokens.
fn parse_clock(tokens: &[&str]) -> Option<((u8, u8), usize)> {
    let t0 = *tokens.first()?;
    let (num, mut suffix) = if let Some(n) = t0.strip_suffix("pm") {
        (n, Some("pm"))
    } else if let Some(n) = t0.strip_suffix("am") {
        (n, Some("am"))
    } else {
        (t0, None)
    };
    let (h, m) = match num.split_once(':') {
        Some((h, m)) => (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?),
        None => (num.parse::<u8>().ok()?, 0),
    };
    let mut used = 1;
    if suffix.is_none() {
        if let Some(t1) = tokens.get(1) {
            if *t1 == "pm" || *t1 == "am" {
                suffix = Some(if *t1 == "pm" { "pm" } else { "am" });
                used = 2;
            }
        }
    }
    let h = match suffix {
        Some("pm") if h < 12 => h + 12,
        Some("am") if h == 12 => 0,
        _ => h,
    };
    if h > 23 || m > 59 {
        return None;
    }
    Some(((h, m), used))
}

fn parse_reminder(rest: &str) -> Intent {
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let mut when = When::Unspecified;
    let mut keep = vec![true; toks.len()];
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if t == "in" && matches!(when, When::Unspecified) {
            // "in half an hour"
            if toks.get(i + 1) == Some(&"half")
                && toks.get(i + 2) == Some(&"an")
                && toks.get(i + 3) == Some(&"hour")
            {
                when = When::In { secs: 1800 };
                keep[i..i + 4].iter_mut().for_each(|k| *k = false);
                i += 4;
                continue;
            }
            if let (Some(n), Some(u)) = (
                toks.get(i + 1).and_then(|w| number_word(w)),
                toks.get(i + 2).and_then(|w| unit_secs(w)),
            ) {
                when = When::In { secs: n * u };
                keep[i..i + 3].iter_mut().for_each(|k| *k = false);
                i += 3;
                continue;
            }
        }
        if t == "tomorrow" {
            let mut hour = None;
            let mut minute = 0;
            keep[i] = false;
            if toks.get(i + 1) == Some(&"at") {
                if let Some(((h, m), used)) = parse_clock(&toks[i + 2..]) {
                    hour = Some(h);
                    minute = m;
                    keep[i + 1..i + 2 + used]
                        .iter_mut()
                        .for_each(|k| *k = false);
                }
            } else if toks.get(i + 1) == Some(&"morning") {
                hour = Some(9);
                keep[i + 1] = false;
            }
            when = When::Tomorrow { hour, minute };
            i += 1;
            continue;
        }
        if t == "tonight" {
            when = When::At {
                hour: 20,
                minute: 0,
            };
            keep[i] = false;
        }
        if t == "at" && matches!(when, When::Unspecified) {
            if let Some(((h, m), used)) = parse_clock(&toks[i + 1..]) {
                when = When::At { hour: h, minute: m };
                keep[i..i + 1 + used].iter_mut().for_each(|k| *k = false);
                i += 1 + used;
                continue;
            }
        }
        i += 1;
    }
    let mut what: Vec<&str> = toks
        .iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(t, _)| *t)
        .collect();
    while matches!(what.first(), Some(&"to") | Some(&"about") | Some(&"that")) {
        what.remove(0);
    }
    while matches!(what.last(), Some(&"to") | Some(&"about")) {
        what.pop();
    }
    Intent::RemindMe {
        what: what.join(" "),
        when,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<Intent> {
        parse(s, "Bench")
    }

    #[test]
    fn positives() {
        let st = |t: Option<&str>| {
            Some(Intent::Status {
                topic: t.map(Into::into),
            })
        };
        let table: Vec<(&str, Option<Intent>)> = vec![
            ("Status", st(None)),
            ("Hey Bench, status?", st(None)),
            ("what's the status of the print", st(Some("print"))),
            ("how's the build going?", st(Some("build"))),
            (
                "Start build",
                Some(Intent::Build {
                    target: None,
                    flash: false,
                }),
            ),
            (
                "please build it",
                Some(Intent::Build {
                    target: None,
                    flash: false,
                }),
            ),
            (
                "build and flash",
                Some(Intent::Build {
                    target: None,
                    flash: true,
                }),
            ),
            (
                "flash it",
                Some(Intent::Build {
                    target: None,
                    flash: true,
                }),
            ),
            (
                "build rover",
                Some(Intent::Build {
                    target: Some("rover".into()),
                    flash: false,
                }),
            ),
            (
                "compile the clock firmware",
                Some(Intent::Build {
                    target: Some("clock".into()),
                    flash: false,
                }),
            ),
            ("run the tests", Some(Intent::RunChecks)),
            ("What's next?", Some(Intent::WhatsNext)),
            (
                "open the schematic",
                Some(Intent::Open {
                    target: "schematic".into(),
                }),
            ),
            (
                "show me serial monitor",
                Some(Intent::Open {
                    target: "serial monitor".into(),
                }),
            ),
            (
                "measure voltage",
                Some(Intent::Measure {
                    quantity: "voltage".into(),
                    instrument: None,
                }),
            ),
            (
                "measure the voltage on the DMM",
                Some(Intent::Measure {
                    quantity: "voltage".into(),
                    instrument: Some("dmm".into()),
                }),
            ),
            (
                "what's the temperature",
                Some(Intent::Measure {
                    quantity: "temperature".into(),
                    instrument: None,
                }),
            ),
            ("watch the print", Some(Intent::PrintMonitor { on: true })),
            (
                "start print monitoring",
                Some(Intent::PrintMonitor { on: true }),
            ),
            (
                "stop watching the print",
                Some(Intent::PrintMonitor { on: false }),
            ),
            (
                "summarise this",
                Some(Intent::Summarise {
                    target: "this".into(),
                }),
            ),
            (
                "summarize the datasheet",
                Some(Intent::Summarise {
                    target: "datasheet".into(),
                }),
            ),
            ("Stand down.", Some(Intent::StandDown)),
            ("Bench, stand down", Some(Intent::StandDown)),
            ("forget that", Some(Intent::ForgetThat)),
            ("never mind", Some(Intent::Cancel)),
            ("good morning", Some(Intent::Briefing)),
            ("what did you do?", Some(Intent::WhatDidYouDo)),
            (
                "remember that I use 0.4 mm nozzles",
                Some(Intent::Remember {
                    text: "i use 0.4 mm nozzles".into(),
                }),
            ),
        ];
        for (input, want) in table {
            assert_eq!(p(input), want, "{input}");
        }
    }

    #[test]
    fn reminders() {
        let r = |s| match p(s) {
            Some(Intent::RemindMe { what, when }) => (what, when),
            o => panic!("{s}: {o:?}"),
        };
        assert_eq!(
            r("remind me to check the print in 10 minutes"),
            ("check the print".into(), When::In { secs: 600 })
        );
        assert_eq!(
            r("remind me in an hour to order filament"),
            ("order filament".into(), When::In { secs: 3600 })
        );
        assert_eq!(
            r("remind me in half an hour to flip the board"),
            ("flip the board".into(), When::In { secs: 1800 })
        );
        assert_eq!(
            r("remind me at 5pm to call the shop"),
            (
                "call the shop".into(),
                When::At {
                    hour: 17,
                    minute: 0
                }
            )
        );
        assert_eq!(
            r("remind me at 17:30 about the resin"),
            (
                "the resin".into(),
                When::At {
                    hour: 17,
                    minute: 30
                }
            )
        );
        assert_eq!(
            r("remind me tomorrow at 9 am to recalibrate"),
            (
                "recalibrate".into(),
                When::Tomorrow {
                    hour: Some(9),
                    minute: 0
                }
            )
        );
        assert_eq!(
            r("remind me to water the plants"),
            ("water the plants".into(), When::Unspecified)
        );
    }

    #[test]
    fn negatives_go_to_the_model() {
        for s in [
            "",
            "hey bench",
            "build me a parametric enclosure for this board",
            "why did the build fail and how do I fix the I2C timing",
            "how do I wire a servo to the ESP32",
            "show me how to calibrate the bed",
            "open a pull request for the motor fix and describe all the changes in detail please",
            "what's the best way to measure ripple on a buck converter",
            "measure the voltage drop across R3 while the motor is stalled",
            "remember this",
            "status of the motor driver design rationale and the tradeoffs",
            "watch the documentary about soldering",
            "explain the build",
            "the print looks fine",
        ] {
            assert_eq!(p(s), None, "{s:?}");
        }
    }

    #[test]
    fn proposals() {
        assert!(matches!(
            p("build and flash").unwrap().proposal(),
            Some(Proposal::ToolCall { ref name, safety: Safety::StateChanging, .. }) if name == "build.flash"
        ));
        assert!(matches!(
            p("stand down").unwrap().proposal(),
            Some(Proposal::AutonomyChange {
                to: Autonomy::Advise,
                actor: Actor::User
            })
        ));
        assert!(p("status").unwrap().proposal().is_none());
        assert!(p("summarise this").unwrap().needs_model());
        assert_eq!(
            normalize("What's  the 3.3V rail at 5:30?"),
            "whats the 3.3v rail at 5:30"
        );
    }
}
