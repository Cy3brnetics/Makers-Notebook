//! Built-in engineering templates (roadmap §3.5.5).
//!
//! BOM pricing is a placeholder until the Phase 9 inventory database exists;
//! the BOM template totals quantities and any `unit_cost` column present in
//! the CSV.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Builtin {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub source: &'static str,
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "firmware-api",
        title: "Firmware API documentation",
        description: "Collects every header in the project into one reference document, with an optional AI overview.",
        source: FIRMWARE_API,
    },
    Builtin {
        id: "hardware-test-report",
        title: "Hardware test report",
        description: "Fill-in test report: device, firmware, conditions, measured results and sign-off.",
        source: TEST_REPORT,
    },
    Builtin {
        id: "changelog-entry",
        title: "Changelog entry",
        description: "A Keep a Changelog section for a new version.",
        source: CHANGELOG,
    },
    Builtin {
        id: "bom",
        title: "Bill of materials",
        description: "Renders a BOM CSV (ref, qty, part, unit_cost) as a table with totals.",
        source: BOM,
    },
];

pub fn get(id: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.id == id)
}

const FIRMWARE_API: &str = r#"# {{ input.title | prompt("Document title", default=(project.name ~ " firmware API")) }}

Generated {{ today() }}.

{% set headers = files.match(input.pattern | prompt("Header glob", default="**/*.h")) -%}
{% if input.overview | prompt("Include AI overview", default=false, choices=[true, false]) -%}
## Overview

{{ ai.prompt("Write a short overview of this firmware API for a new contributor. Headers: " ~ (headers | join(", "))) }}

{% endif -%}
## Headers ({{ headers | length }})

{% for h in headers -%}
### `{{ h.path }}`

{{ h.content | code("cpp") }}

{% else -%}
No headers matched.
{% endfor -%}
"#;

const TEST_REPORT: &str = r#"# Hardware test report: {{ input.device | prompt("Device under test") }}

| Field | Value |
| --- | --- |
| Date | {{ today() }} |
| Project | {{ project.name }} |
| Board / FQBN | {{ input.fqbn | prompt("Board or FQBN", default=project.fqbn) }} |
| Firmware version | {{ input.firmware | prompt("Firmware version", default="0.1.0") }} |
| Tester | {{ input.tester | prompt("Tester") }} |
| Supply | {{ input.supply | prompt("Supply voltage", default="5.0 V") }} |
| Ambient | {{ input.ambient | prompt("Ambient temperature", default="22 °C") }} |

## Procedure

{{ input.procedure | prompt("Procedure", default="1. Power on.\n2. Run the self-test.\n3. Record the readings.") }}

## Results

| Check | Expected | Measured | Pass |
| --- | --- | --- | --- |
| Idle current | | | ☐ |
| Self-test | PASS | | ☐ |

{% set captures = files.match(input.captures | prompt("Measurement CSV glob", default="measurements/**/*.csv")) -%}
{% for capture in captures -%}
### Measurements from `{{ capture.path }}`

{{ capture.content | code("csv") }}

{% endfor -%}
## Result

**{{ input.verdict | prompt("Overall verdict", default="PASS", choices=["PASS", "FAIL", "CONDITIONAL"]) }}**

Notes: {{ input.notes | prompt("Notes", default="none") }}
"#;

const CHANGELOG: &str = r#"## [{{ input.version | prompt("Version", default="0.1.0") }}] - {{ today() }}

{% set added = input.added | prompt("Added (one per line)") -%}
{% set changed = input.changed | prompt("Changed (one per line)") -%}
{% set fixed = input.fixed | prompt("Fixed (one per line)") -%}
{% for title, body in [("Added", added), ("Changed", changed), ("Fixed", fixed)] -%}
{% set items = body | lines -%}
{% if items -%}
### {{ title }}
{% for line in items -%}
- {{ line }}
{% endfor %}
{% endif -%}
{% endfor -%}
"#;

const BOM: &str = r#"# Bill of materials: {{ project.name }}

{% set path = input.csv | prompt("BOM CSV path", default="bom.csv") -%}
{% if file.exists(path) -%}
{% set rows = file.read(path) | csv_rows -%}
| Ref | Qty | Part | Unit cost | Line total |
| --- | ---: | --- | ---: | ---: |
{% set ns = namespace(qty=0, cost=0.0) -%}
{% for r in rows -%}
{% set q = r.qty | num | int -%}
{% set c = r.unit_cost | num -%}
{% set ns.qty = ns.qty + q -%}
{% set ns.cost = ns.cost + q * c -%}
| {{ r.ref }} | {{ q }} | {{ r.part }} | {{ "%.2f" | format(c) }} | {{ "%.2f" | format(q * c) }} |
{% endfor -%}
| **Total** | **{{ ns.qty }}** | | | **{{ "%.2f" | format(ns.cost) }}** |

Unit prices come from the CSV.
{% else -%}
`{{ path }}` not found. Create a CSV with columns `ref, qty, part, unit_cost`.
{% endif -%}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{render, Options};

    fn opts(d: &std::path::Path) -> Options {
        let mut o = Options::new(d);
        o.context.insert("project".into(), serde_json::json!({"name": "Rover", "fqbn": "arduino:avr:uno"}));
        o
    }

    #[test]
    fn every_builtin_renders_with_defaults() {
        let d = tempfile::tempdir().unwrap();
        for b in BUILTINS {
            let r = render(b.source, opts(d.path())).unwrap_or_else(|e| panic!("{}: {e}", b.id));
            assert!(!r.fields.is_empty(), "{} declares no inputs", b.id);
            assert!(!r.output.trim().is_empty());
        }
        assert!(get("bom").is_some() && get("nope").is_none());
    }

    #[test]
    fn firmware_api_collects_headers() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/motor.h"), "void motor_set(int speed);\n").unwrap();
        let r = render(get("firmware-api").unwrap().source, opts(d.path())).unwrap();
        assert!(r.output.contains("### `src/motor.h`"));
        assert!(r.output.contains("```cpp\nvoid motor_set(int speed);\n```"));
        assert!(r.ai_calls.is_empty(), "AI overview defaults to off");
        assert!(r.output.starts_with("# Rover firmware API"));
    }

    #[test]
    fn bom_totals() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("bom.csv"), "ref,qty,part,unit_cost\nR1,10,10k 0603,0.01\nU1,1,ATmega328P,2.50\n").unwrap();
        let r = render(get("bom").unwrap().source, opts(d.path())).unwrap();
        assert!(r.output.contains("| R1 | 10 | 10k 0603 | 0.01 | 0.10 |"), "{}", r.output);
        assert!(r.output.contains("| **Total** | **11** | | | **2.60** |"), "{}", r.output);
    }

    #[test]
    fn changelog_lists() {
        let d = tempfile::tempdir().unwrap();
        let mut o = opts(d.path());
        o.inputs.insert("version".into(), "0.2.0".into());
        o.inputs.insert("added".into(), "Kanban\nTemplates\n".into());
        o.inputs.insert("changed".into(), "".into());
        o.inputs.insert("fixed".into(), "Serial reconnect".into());
        let r = render(get("changelog-entry").unwrap().source, o).unwrap();
        assert!(r.output.contains("### Added\n- Kanban\n- Templates\n"), "{}", r.output);
        assert!(!r.output.contains("### Changed"));
        assert!(r.output.contains("### Fixed\n- Serial reconnect"));
    }
}
