//! Agent skills (ADR 0026 §8). The `maker-plugin` skill ships inside the app
//! and can be written into a project for CLI agents; projects may add their own
//! under `.agents/skills/<name>/SKILL.md`.

use serde::Serialize;
use std::path::Path;

/// (relative path inside the skill folder, contents)
pub const MAKER_PLUGIN: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../../skills/maker-plugin/SKILL.md")),
    ("api.md", include_str!("../../../skills/maker-plugin/api.md")),
    ("examples/pin-map/plugin.json", include_str!("../../../skills/maker-plugin/examples/pin-map/plugin.json")),
    ("examples/pin-map/main.js", include_str!("../../../skills/maker-plugin/examples/pin-map/main.js")),
    ("examples/pin-map/ui/index.html", include_str!("../../../skills/maker-plugin/examples/pin-map/ui/index.html")),
    ("examples/pin-map/README.md", include_str!("../../../skills/maker-plugin/examples/pin-map/README.md")),
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    /// "app" for skills shipped with Maker's Notebook, "project" for `.agents/skills/*`.
    pub source: String,
}

/// `name` and `description` from YAML-style front matter.
pub fn front_matter(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let mut name = None;
    let mut desc = None;
    for line in rest[..end].lines() {
        if let Some(v) = line.strip_prefix("name:") {
            name = Some(v.trim().trim_matches('"').to_string());
        } else if let Some(v) = line.strip_prefix("description:") {
            desc = Some(v.trim().trim_matches('"').to_string());
        }
    }
    Some((name?, desc.unwrap_or_default()))
}

fn body(text: &str) -> &str {
    text.strip_prefix("---").and_then(|r| r.find("\n---").map(|i| r[i + 4..].trim_start())).unwrap_or(text)
}

/// Skills from `<project>/.agents/skills/*/SKILL.md`.
pub fn project_skills(root: &Path) -> Vec<(SkillInfo, std::path::PathBuf)> {
    let Ok(rd) = std::fs::read_dir(root.join(".agents").join("skills")) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path().join("SKILL.md");
        if let Ok(t) = std::fs::read_to_string(&p) {
            if let Some((name, description)) = front_matter(&t) {
                out.push((SkillInfo { name, description, source: "project".into() }, p));
            }
        }
    }
    out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    out
}

/// Every skill an agent can load: the app's, then the project's (a project skill with the app's name is ignored).
pub fn list(project_root: Option<&Path>) -> Vec<SkillInfo> {
    let mut out = Vec::new();
    if let Some((name, description)) = front_matter(MAKER_PLUGIN[0].1) {
        out.push(SkillInfo { name, description, source: "app".into() });
    }
    if let Some(r) = project_root {
        for (s, _) in project_skills(r) {
            if !out.iter().any(|o: &SkillInfo| o.name == s.name) {
                out.push(s);
            }
        }
    }
    out
}

/// The full text an agent reads: the skill body, then (for the app skill) the API reference.
pub fn read(name: &str, project_root: Option<&Path>) -> Option<String> {
    if Some(name) == front_matter(MAKER_PLUGIN[0].1).map(|(n, _)| n).as_deref() {
        return Some(format!("{}\n\n---\n\n{}", body(MAKER_PLUGIN[0].1), MAKER_PLUGIN[1].1));
    }
    let r = project_root?;
    project_skills(r).into_iter().find(|(s, _)| s.name == name).and_then(|(_, p)| std::fs::read_to_string(p).ok()).map(|t| body(&t).to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// `.claude/skills/maker-plugin` (Claude Code)
    Claude,
    /// `.agents/skills/maker-plugin` (Antigravity and other agents)
    Agents,
    /// `.gemini/skills/maker-plugin` (Gemini CLI)
    Gemini,
}

impl Target {
    pub fn dir(self) -> &'static str {
        match self {
            Target::Claude => ".claude/skills/maker-plugin",
            Target::Agents => ".agents/skills/maker-plugin",
            Target::Gemini => ".gemini/skills/maker-plugin",
        }
    }
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct InstallReport {
    pub written: Vec<String>,
    /// Files that exist with different content; never overwritten.
    pub skipped: Vec<String>,
    pub unchanged: Vec<String>,
}

/// Write the `maker-plugin` skill into a project for the given agents.
pub fn install(project_root: &Path, targets: &[Target]) -> Result<InstallReport, String> {
    let mut rep = InstallReport::default();
    for t in targets {
        for (rel, text) in MAKER_PLUGIN {
            let shown = format!("{}/{rel}", t.dir());
            let p = project_root.join(t.dir()).join(rel);
            match std::fs::read_to_string(&p) {
                Ok(cur) if cur == *text => rep.unchanged.push(shown),
                Ok(_) => rep.skipped.push(shown),
                Err(_) => {
                    if let Some(parent) = p.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&p, text).map_err(|e| format!("{shown}: {e}"))?;
                    rep.written.push(shown);
                }
            }
        }
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_reads_and_installs() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let skills = list(Some(root));
        assert_eq!(skills[0].name, "maker-plugin");
        assert!(skills[0].description.contains("plugin"));
        let text = read("maker-plugin", None).unwrap();
        assert!(text.contains("Writing a Maker's Notebook plugin") && text.contains("Maker's Notebook plugin API"));
        assert!(!text.starts_with("---"), "front matter is stripped");

        let rep = install(root, &[Target::Claude, Target::Agents]).unwrap();
        assert_eq!(rep.written.len(), 2 * MAKER_PLUGIN.len());
        std::fs::write(root.join(".agents/skills/maker-plugin/SKILL.md"), "edited by the user").unwrap();
        let rep = install(root, &[Target::Agents]).unwrap();
        assert_eq!(rep.skipped, vec![".agents/skills/maker-plugin/SKILL.md".to_string()]);
        assert_eq!(std::fs::read_to_string(root.join(".agents/skills/maker-plugin/SKILL.md")).unwrap(), "edited by the user");

        std::fs::create_dir_all(root.join(".agents/skills/release")).unwrap();
        std::fs::write(root.join(".agents/skills/release/SKILL.md"), "---\nname: release\ndescription: Cut a release\n---\nSteps.").unwrap();
        let all = list(Some(root));
        assert!(all.iter().any(|s| s.name == "release" && s.source == "project"));
        assert_eq!(read("release", Some(root)).unwrap(), "Steps.");
    }
}
