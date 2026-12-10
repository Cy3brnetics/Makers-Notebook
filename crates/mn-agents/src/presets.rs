//! Ready-made role assignments. They use symbolic built-in models
//! (`model:@local`, `model:@cloud`, …) so they fit whatever models the user
//! has; routing replaces them with a concrete pool model.

use crate::roles::{Candidate, Condition, Privacy, Role, RoleAssignment, RoleAssignments, VERSION};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PresetInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

pub const PRESETS: [PresetInfo; 6] = [
    PresetInfo { id: "all-local", label: "All local", description: "Every role on this computer or your cluster. Nothing leaves your machines." },
    PresetInfo { id: "local-first", label: "Local first, cloud for hard tasks", description: "Chat, quick answers, writing and autocomplete stay local; planning, coding and review use cloud agents, with local fallbacks." },
    PresetInfo { id: "claude-codes-gemini-reviews", label: "Claude codes, Gemini reviews", description: "Claude Code implements and plans; Antigravity reviews as a second opinion from another vendor." },
    PresetInfo { id: "gemini-codes-claude-reviews", label: "Gemini codes, Claude reviews", description: "Antigravity implements and plans; Claude Code reviews as a second opinion from another vendor." },
    PresetInfo { id: "cheapest", label: "Cheapest", description: "Local models first, then free tiers, then subscriptions; metered APIs last." },
    PresetInfo { id: "best-quality", label: "Best quality", description: "The strongest agents first for every role, local models only as a last resort." },
];

fn c(a: &str) -> Candidate {
    Candidate::new(a)
}

fn r(list: Vec<Candidate>) -> RoleAssignment {
    RoleAssignment { candidates: list, ..Default::default() }
}

/// Roles every preset fills the same way: streaming-only roles on local models.
fn common(roles: &mut std::collections::BTreeMap<Role, RoleAssignment>, cloud_ok: bool) {
    roles.insert(Role::Autocomplete, r(vec![c("model:@autocomplete")]));
    roles.insert(Role::Embeddings, r(vec![c("model:@embed")]));
    let mut quick = vec![c("model:@local-small"), c("model:@private")];
    let mut vision = vec![c("model:@vision")];
    if cloud_ok {
        quick.push(c("model:@cloud"));
        vision.push(c("model:@cloud"));
    }
    roles.insert(Role::Quick, r(quick));
    roles.insert(Role::Vision, r(vision));
}

pub fn preset(id: &str) -> Option<RoleAssignments> {
    let mut roles = std::collections::BTreeMap::new();
    let local = || vec![c("model:@local"), c("model:@private")];
    match id {
        "all-local" => {
            common(&mut roles, false);
            for role in [Role::Chat, Role::Planner, Role::Coder, Role::Reviewer, Role::Researcher, Role::Tester, Role::Cad, Role::Writer] {
                roles.insert(role, RoleAssignment { candidates: local(), privacy: Some(Privacy::Private), ..Default::default() });
            }
            for role in [Role::Quick, Role::Vision, Role::Autocomplete, Role::Embeddings] {
                if let Some(a) = roles.get_mut(&role) {
                    a.privacy = Some(Privacy::Private);
                }
            }
        }
        "local-first" => {
            common(&mut roles, true);
            for role in [Role::Chat, Role::Writer, Role::Tester] {
                roles.insert(role, r(vec![c("model:@local"), c("model:@private"), c("model:@cloud")]));
            }
            for role in [Role::Planner, Role::Coder, Role::Cad] {
                roles.insert(role, r(vec![c("claude-code"), c("antigravity"), c("codex"), c("model:@cloud"), c("model:@local").when(Condition::Offline)]));
            }
            roles.insert(Role::Reviewer, RoleAssignment { second_opinion: true, ..r(vec![c("antigravity"), c("claude-code"), c("codex"), c("model:@cloud"), c("model:@local")]) });
            roles.insert(Role::Researcher, r(vec![c("antigravity"), c("model:@cloud"), c("model:@local")]));
        }
        "claude-codes-gemini-reviews" | "gemini-codes-claude-reviews" => {
            let (first, second) = if id.starts_with("claude") { ("claude-code", "antigravity") } else { ("antigravity", "claude-code") };
            common(&mut roles, true);
            for role in [Role::Coder, Role::Planner, Role::Cad] {
                roles.insert(role, r(vec![c(first), c(second).when(Condition::OnLimit), c("model:@local").when(Condition::Offline)]));
            }
            roles.insert(Role::Reviewer, RoleAssignment { second_opinion: true, ..r(vec![c(second), c("codex"), c("model:@cloud"), c("model:@private")]) });
            roles.insert(Role::Researcher, r(vec![c("antigravity"), c("model:@cloud"), c("model:@local")]));
            roles.insert(Role::Tester, r(vec![c(first), c("model:@local")]));
            roles.insert(Role::Writer, r(vec![c("model:@local"), c(first)]));
            roles.insert(Role::Chat, r(vec![c("model:@local"), c("model:@cloud")]));
        }
        "cheapest" => {
            common(&mut roles, true);
            for role in [Role::Chat, Role::Writer, Role::Tester, Role::Researcher] {
                roles.insert(role, r(vec![c("model:@local"), c("model:@private"), c("antigravity"), c("model:@cloud")]));
            }
            for role in [Role::Planner, Role::Coder, Role::Cad] {
                roles.insert(role, r(vec![c("model:@private"), c("antigravity"), c("claude-code"), c("codex"), c("model:@cloud")]));
            }
            roles.insert(Role::Reviewer, RoleAssignment { second_opinion: true, ..r(vec![c("model:@private"), c("antigravity"), c("codex"), c("claude-code")]) });
        }
        "best-quality" => {
            common(&mut roles, true);
            roles.insert(Role::Coder, r(vec![c("claude-code:opus"), c("codex"), c("antigravity:gemini-4-argon-high"), c("model:@cloud"), c("model:@private")]));
            roles.insert(Role::Cad, r(vec![c("claude-code:opus"), c("antigravity:gemini-4-argon-high"), c("model:@private")]));
            roles.insert(Role::Planner, r(vec![c("claude-code:opus"), c("antigravity:gemini-4-argon-high"), c("model:@cloud"), c("model:@private")]));
            roles.insert(Role::Reviewer, RoleAssignment { second_opinion: true, ..r(vec![c("antigravity:gemini-4-argon-high"), c("codex"), c("claude-code:opus"), c("model:@cloud")]) });
            roles.insert(Role::Researcher, r(vec![c("antigravity:gemini-4-argon-high"), c("claude-code:opus"), c("model:@cloud")]));
            for role in [Role::Chat, Role::Writer, Role::Tester] {
                roles.insert(role, r(vec![c("model:@cloud"), c("claude-code"), c("model:@private")]));
            }
        }
        _ => return None,
    }
    Some(RoleAssignments { version: VERSION, preset: Some(id.to_string()), roles })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::AgentKind;
    use crate::builtin::ModelInfo;
    use crate::route::{resolve, ResolveCx};
    use mn_workflow::delegate::AgentClass;

    #[test]
    fn every_preset_is_valid_and_complete() {
        for p in PRESETS {
            let a = preset(p.id).unwrap_or_else(|| panic!("{}", p.id));
            assert_eq!(a.version, VERSION);
            for role in Role::ALL {
                assert!(!a.get(role).candidates.is_empty(), "{} leaves {role} empty", p.id);
            }
            // Agent CLIs never listed for roles they cannot fill.
            let w = a.warnings();
            assert!(w.is_empty(), "{}: {w:?}", p.id);
            // Round-trips through JSON unchanged.
            let j = serde_json::to_string_pretty(&a).unwrap();
            assert_eq!(serde_json::from_str::<RoleAssignments>(&j).unwrap(), a, "{}", p.id);
        }
        assert!(preset("nope").is_none());
    }

    #[test]
    fn all_local_never_resolves_to_cloud() {
        let a = preset("all-local").unwrap();
        let cx = ResolveCx {
            models: vec![
                ModelInfo { id: "engine/qwen3.5-9b".into(), provider: "engine".into(), tier: "small".into(), class: AgentClass::Local, usable: true, autocomplete: true, vision: true, embeddings: false, context_tokens: None, metered: false },
                ModelInfo { id: "engine/nomic-embed".into(), provider: "engine".into(), tier: "tiny".into(), class: AgentClass::Local, usable: true, autocomplete: false, vision: false, embeddings: true, context_tokens: None, metered: false },
                ModelInfo { id: "anthropic/claude-sonnet-5-5".into(), provider: "anthropic".into(), tier: "cloud".into(), class: AgentClass::Cloud, usable: true, autocomplete: true, vision: true, embeddings: true, context_tokens: None, metered: true },
            ],
            cloud_allowed: true,
            ..Default::default()
        };
        for role in Role::ALL {
            let r = resolve(role, &a, &cx).unwrap_or_else(|e| panic!("{role}: {}", e.message));
            assert_ne!(r.class, AgentClass::Cloud, "{role}");
            assert_eq!(r.agent.kind, AgentKind::Builtin);
        }
    }

    #[test]
    fn vendor_presets_put_the_other_vendor_on_review() {
        let a = preset("claude-codes-gemini-reviews").unwrap();
        assert_eq!(a.get(Role::Coder).candidates[0].agent.to_string(), "claude-code");
        assert_eq!(a.get(Role::Reviewer).candidates[0].agent.to_string(), "antigravity");
        assert!(a.get(Role::Reviewer).second_opinion);
        let b = preset("gemini-codes-claude-reviews").unwrap();
        assert_eq!(b.get(Role::Coder).candidates[0].agent.to_string(), "antigravity");
        assert_eq!(b.get(Role::Reviewer).candidates[0].agent.to_string(), "claude-code");
    }
}
