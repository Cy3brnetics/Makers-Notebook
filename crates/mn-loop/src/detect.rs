//! Loop and repetition detection: same tool + args with nothing changed in
//! between, the same reply to the same job, and edits that oscillate back to
//! an earlier version of a file. Degenerate in-reply repetition is caught
//! with `mn_context::squeeze::is_looping`.

use std::collections::BTreeMap;

use crate::model::StepRole;
use crate::objective::ObjectiveId;

#[derive(Debug, Clone, Default)]
pub struct LoopDetector {
    tool_calls: BTreeMap<u64, u32>,
    last_reply: BTreeMap<(StepRole, ObjectiveId), (String, u32)>,
    file_versions: BTreeMap<String, Vec<u64>>,
}

impl LoopDetector {
    /// Count of this exact call (key includes the world version).
    pub fn tool(&mut self, key: u64) -> u32 {
        let n = self.tool_calls.entry(key).or_insert(0);
        *n += 1;
        *n
    }

    /// Consecutive identical replies for this role and job.
    pub fn reply(&mut self, role: StepRole, obj: ObjectiveId, norm: &str) -> u32 {
        let e = self.last_reply.entry((role, obj)).or_insert_with(|| (String::new(), 0));
        if e.0 == norm {
            e.1 += 1;
        } else {
            *e = (norm.to_string(), 1);
        }
        e.1
    }

    /// Record a new version of `path`. Returns true when the content went
    /// back to an earlier version that is not the immediately previous one
    /// (A → B → A): the edits are oscillating.
    pub fn file(&mut self, path: &str, hash: u64) -> bool {
        let v = self.file_versions.entry(path.to_string()).or_default();
        let osc = v.len() >= 2 && v[..v.len() - 1].contains(&hash) && v.last() != Some(&hash);
        v.push(hash);
        osc
    }
}

/// True when the reply is stuck repeating itself.
pub fn degenerate(text: &str) -> bool {
    mn_context::squeeze::is_looping(text)
}

#[cfg(test)]
mod t {
    use super::*;

    #[test]
    fn oscillation() {
        let mut d = LoopDetector::default();
        assert!(!d.file("a", 1));
        assert!(!d.file("a", 2));
        assert!(d.file("a", 1));
        assert!(!d.file("b", 1));
    }

    #[test]
    fn same_reply_counts_consecutive() {
        let mut d = LoopDetector::default();
        assert_eq!(d.reply(StepRole::Editor, ObjectiveId::EditBlock, "x"), 1);
        assert_eq!(d.reply(StepRole::Editor, ObjectiveId::EditBlock, "x"), 2);
        assert_eq!(d.reply(StepRole::Editor, ObjectiveId::EditBlock, "y"), 1);
        assert_eq!(d.reply(StepRole::Critic, ObjectiveId::Critique, "y"), 1);
    }

    #[test]
    fn degenerate_reply() {
        let s = "the value is ten and that is all.\n".repeat(8);
        assert!(degenerate(&s));
        assert!(!degenerate("one line\nanother line"));
    }
}
