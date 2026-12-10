//! What a plan step needs, read deterministically from the step itself:
//! its task family, whether it touches hardware, money or deletion, and
//! whether it edits files. Keyword tables, never a model's judgment.

use crate::skills::Family;
use crate::worker::PrivacyClass;
use mn_workflow::{Risk, Step};
use serde::{Deserialize, Serialize};

/// Things the human always decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensitive {
    /// `@risk(…)` of any other kind (safety, irreversible, a word the human wrote).
    Risk,
    Hardware,
    Money,
    Deletion,
}

impl Sensitive {
    pub fn as_str(self) -> &'static str {
        match self {
            Sensitive::Risk => "marked @risk",
            Sensitive::Hardware => "touches hardware",
            Sensitive::Money => "spends money",
            Sensitive::Deletion => "deletes things",
        }
    }
}

const HARDWARE_TOOLS: &[&str] = &["flash", "serial_write", "serial_send", "jog", "actuate", "power", "gpio", "cnc_", "scpi_write", "upload_firmware", "probe_"];
const HARDWARE_WORDS: &[&str] = &["flash", "solder", "wire up", "wiring", "plug in", "power on", "power up", "measure", "multimeter", "oscilloscope", "upload firmware", "burn", "jog", "mill", "print the", "assemble", "mount the", "crimp"];
const MONEY_TOOLS: &[&str] = &["buy", "order", "purchase", "pay", "checkout"];
const MONEY_WORDS: &[&str] = &["buy", "order ", "purchase", "pay ", "checkout", "subscribe"];
const DELETE_TOOLS: &[&str] = &["delete", "remove", "rm_", "wipe", "erase", "drop_", "purge"];
const DELETE_WORDS: &[&str] = &["delete", "remove file", "remove the file", "wipe", "erase", "drop table", "purge", "rm -"];

fn has_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

/// Every reason a step must go to the human, in a stable order.
pub fn sensitive(step: &Step) -> Vec<Sensitive> {
    let title = format!(" {} ", step.plain_title().to_ascii_lowercase());
    let tools: Vec<String> = step.tools.iter().map(|t| t.to_ascii_lowercase()).collect();
    let tool_has = |list: &[&str]| tools.iter().any(|t| has_any(t, list));
    let mut out = Vec::new();
    match &step.risk {
        Some(Risk::Hardware) => out.push(Sensitive::Hardware),
        Some(Risk::Money) => out.push(Sensitive::Money),
        Some(_) => out.push(Sensitive::Risk),
        None => {}
    }
    if tool_has(HARDWARE_TOOLS) || has_any(&title, HARDWARE_WORDS) {
        out.push(Sensitive::Hardware);
    }
    if tool_has(MONEY_TOOLS) || has_any(&title, MONEY_WORDS) {
        out.push(Sensitive::Money);
    }
    if tool_has(DELETE_TOOLS) || has_any(&title, DELETE_WORDS) {
        out.push(Sensitive::Deletion);
    }
    out.sort();
    out.dedup();
    out
}

const EDIT_TOOLS: &[&str] = &["write", "edit", "create", "patch", "apply", "rename", "move", "replace"];

/// The step changes files (by its tools, or when it names none and its title says so).
pub fn edits_files(step: &Step) -> bool {
    if !step.tools.is_empty() {
        return step.tools.iter().any(|t| has_any(&t.to_ascii_lowercase(), EDIT_TOOLS));
    }
    // The leading verb of the title (steps are written as imperatives).
    let t = step.plain_title().to_ascii_lowercase();
    let verb = t.split_whitespace().next().unwrap_or("");
    ["write", "add", "implement", "fix", "change", "edit", "refactor", "create", "update", "rename", "draft", "move", "replace"].contains(&verb)
}

/// The task family. Order: an explicit `@role(x)` / `#family` chip, then the
/// tools, then title keywords; default `code`.
pub fn family(step: &Step) -> Family {
    let t = step.title.to_ascii_lowercase();
    for (chip, f) in [("manager", Family::Manager), ("code", Family::Code), ("maker", Family::Maker), ("safety", Family::Safety), ("voice", Family::Voice)] {
        if t.contains(&format!("#{chip}")) {
            return f;
        }
    }
    if t.contains("@role(planner)") {
        return Family::Manager;
    }
    if t.contains("@role(cad)") {
        return Family::Maker;
    }
    if t.contains("@role(coder)") || t.contains("@role(tester)") || t.contains("@role(reviewer)") {
        return Family::Code;
    }
    let tools: Vec<String> = step.tools.iter().map(|x| x.to_ascii_lowercase()).collect();
    if tools.iter().any(|x| x.starts_with("plan_")) {
        return Family::Manager;
    }
    if tools.iter().any(|x| x.contains("scad") || x.contains("circuit") || x.contains("kicad") || x.contains("inventory") || x.contains("calc")) {
        return Family::Maker;
    }
    let plain = format!(" {} ", step.plain_title().to_ascii_lowercase());
    const MANAGER: &[&str] = &["plan ", "triage", "status report", "standup", "prioriti", "break down", "split the goal", "schedule"];
    const MAKER: &[&str] = &["resistor", "capacitor", "pin ", "pinout", "enclosure", "scad", "pcb", "schematic", "footprint", "bom", "circuit", "voltage", "current ", "stepper", "motor", "board", "3d print", "cad"];
    const SAFETY: &[&str] = &["safety", "security", "secret", "injection", "permission", "audit"];
    const VOICE: &[&str] = &["spoken", "speak", "voice", "read aloud"];
    if has_any(&plain, SAFETY) {
        Family::Safety
    } else if has_any(&plain, VOICE) {
        Family::Voice
    } else if has_any(&plain, MANAGER) {
        Family::Manager
    } else if has_any(&plain, MAKER) {
        Family::Maker
    } else {
        Family::Code
    }
}

/// What routing needs to know about one step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepNeed {
    pub family: Family,
    pub tools: Vec<String>,
    /// `Private` = local-only: never sent to a cloud worker.
    pub privacy: PrivacyClass,
    pub sensitive: Vec<Sensitive>,
    pub edits: bool,
}

impl StepNeed {
    /// `local_only`: the host's privacy policy says this step's data stays
    /// private (the project disallows cloud, or a context file is local-only).
    pub fn of(step: &Step, local_only: bool) -> Self {
        StepNeed { family: family(step), tools: step.tools.clone(), privacy: if local_only { PrivacyClass::Private } else { PrivacyClass::Cloud }, sensitive: sensitive(step), edits: edits_files(step) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mn_workflow::Owner;

    fn step(title: &str, tools: &[&str], risk: Option<Risk>) -> Step {
        let mut s = Step::new(1, title, Owner::Ai);
        s.tools = tools.iter().map(|t| t.to_string()).collect();
        s.risk = risk;
        s
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn sensitive_table() {
        let cases: &[(&str, &[&str], Option<Risk>, &[Sensitive])] = &[
            ("Write the stepper driver config", &["edit_file"], None, &[]),
            ("Flash the board", &[], None, &[Sensitive::Hardware]),
            ("Update firmware settings", &["serial_write"], None, &[Sensitive::Hardware]),
            ("Order the TMC2209 drivers", &[], None, &[Sensitive::Money]),
            ("Tidy old builds", &["delete_file"], None, &[Sensitive::Deletion]),
            ("Delete the old notes", &[], None, &[Sensitive::Deletion]),
            ("Check the mains wiring plan", &[], Some(Risk::Safety), &[Sensitive::Risk, Sensitive::Hardware]),
            ("Pick a PSU", &[], Some(Risk::Money), &[Sensitive::Money]),
        ];
        for (title, tools, risk, want) in cases {
            assert_eq!(sensitive(&step(title, tools, risk.clone())), want.to_vec(), "{title}");
        }
    }

    #[test]
    fn family_table() {
        let cases: &[(&str, &[&str], Family)] = &[
            ("Choose the resistor for the LED", &[], Family::Maker),
            ("Make the enclosure 2 mm wider", &["read_file"], Family::Maker),
            ("Fix the build error in main.cpp", &["edit_file"], Family::Code),
            ("Triage the open steps", &[], Family::Manager),
            ("Update the plan", &["plan_update"], Family::Manager),
            ("Check for secrets in the repo", &[], Family::Safety),
            ("Write the spoken summary #voice", &[], Family::Voice),
            ("Refactor the parser @role(cad)", &[], Family::Maker),
            ("Anything else", &[], Family::Code),
        ];
        for (title, tools, want) in cases {
            assert_eq!(family(&step(title, tools, None)), *want, "{title}");
        }
    }

    #[test]
    fn edits_and_need() {
        assert!(edits_files(&step("Look at it", &["read_file", "edit_file"], None)));
        assert!(!edits_files(&step("Fix it", &["read_file", "search_project"], None)), "the tools list wins over the title");
        assert!(edits_files(&step("Implement homing", &[], None)));
        assert!(!edits_files(&step("Explain the homing code", &[], None)));
        assert!(!edits_files(&step("Check main.cpp for unchecked buffer writes", &[], None)), "only the leading verb counts");
        let n = StepNeed::of(&step("Explain the homing code", &[], None), true);
        assert_eq!(n.privacy, PrivacyClass::Private);
    }
}
