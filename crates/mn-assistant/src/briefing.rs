//! Briefings: morning, evening and "what did you do and why", assembled
//! deterministically (same inputs → byte-identical output) from plans,
//! calendar, observations, the audit log, fleet status, open approvals and
//! digest suggestions. No model involved; a model may rephrase the rendered
//! text later if the user wants.

use crate::ambient::Observation;
use crate::audit::{Entry, Stage};
use crate::proactive::Suggestion;
use crate::{fmt_hhmm, local_day, Now, Urgency};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub plan: String,
    pub step: String,
    pub waiting_on_user: bool,
    pub due_unix: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarItem {
    pub title: String,
    pub at_unix: u64,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatus {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApproval {
    pub id: String,
    pub summary: String,
    pub since_unix: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Inputs<'a> {
    pub plans: &'a [PlanItem],
    pub calendar: &'a [CalendarItem],
    pub observations: &'a [Observation],
    pub audit: &'a [Entry],
    pub fleet: &'a [HostStatus],
    pub approvals: &'a [PendingApproval],
    pub digest: &'a [Suggestion],
    pub pending_memories: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    Morning,
    Evening,
    /// Everything the assistant did on its own since `since_unix`.
    WhatIDid {
        since_unix: u64,
    },
}

/// A clickable action: the UI maps `command` to a Tauri command / panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub label: String,
    pub command: String,
    pub arg: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    pub link: Option<Link>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub heading: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Briefing {
    pub title: String,
    pub sections: Vec<Section>,
}

/// Items per section before "… and N more".
pub const MAX_ITEMS: usize = 6;

fn item(text: String, link: Option<(&str, &str, &str)>) -> Item {
    Item {
        text,
        link: link.map(|(l, c, a)| Link {
            label: l.into(),
            command: c.into(),
            arg: a.into(),
        }),
    }
}

fn push(sections: &mut Vec<Section>, heading: &str, mut items: Vec<Item>) {
    if items.is_empty() {
        return;
    }
    if items.len() > MAX_ITEMS {
        let more = items.len() - MAX_ITEMS;
        items.truncate(MAX_ITEMS);
        items.push(item(format!("… and {more} more"), None));
    }
    sections.push(Section {
        heading: heading.into(),
        items,
    });
}

pub fn build(kind: Kind, inp: &Inputs, now: Now) -> Briefing {
    let off = now.utc_offset_secs;
    let today = local_day(now.unix, off);
    let mut sections = Vec::new();

    let approvals = || {
        let mut a: Vec<&PendingApproval> = inp.approvals.iter().collect();
        a.sort_by(|x, y| x.since_unix.cmp(&y.since_unix).then(x.id.cmp(&y.id)));
        a.into_iter()
            .map(|p| item(p.summary.clone(), Some(("Review", "approvals.open", &p.id))))
            .collect::<Vec<_>>()
    };
    let waiting = || {
        let mut w: Vec<&PlanItem> = inp.plans.iter().filter(|p| p.waiting_on_user).collect();
        w.sort_by(|a, b| a.plan.cmp(&b.plan).then(a.step.cmp(&b.step)));
        w.into_iter()
            .map(|p| {
                item(
                    format!("{}: {}", p.plan, p.step),
                    Some(("Open plan", "plan.open", &p.plan)),
                )
            })
            .collect::<Vec<_>>()
    };
    let unhealthy = || {
        let mut f: Vec<&HostStatus> = inp.fleet.iter().filter(|h| !h.ok).collect();
        f.sort_by(|a, b| a.name.cmp(&b.name));
        f.into_iter()
            .map(|h| {
                item(
                    format!("{} is down: {}", h.name, h.detail),
                    Some(("Fleet", "fleet.open", &h.name)),
                )
            })
            .collect::<Vec<_>>()
    };
    let notable_obs = |since: u64| {
        let mut o: Vec<&Observation> = inp
            .observations
            .iter()
            .filter(|o| o.at >= since && o.urgency >= Urgency::Normal)
            .collect();
        o.sort_by(|a, b| a.at.cmp(&b.at).then(a.id.cmp(&b.id)));
        o.into_iter()
            .map(|o| item(format!("{} {}", fmt_hhmm(o.at, off), o.summary), None))
            .collect::<Vec<_>>()
    };
    let digest = || {
        let mut d: Vec<&Suggestion> = inp.digest.iter().filter(|s| s.expires > now.unix).collect();
        d.sort_by(|a, b| {
            b.urgency
                .cmp(&a.urgency)
                .then(a.created.cmp(&b.created))
                .then(a.id.cmp(&b.id))
        });
        d.into_iter()
            .map(|s| {
                item(
                    s.title.clone(),
                    Some(("Show", "assistant.suggestion", &s.id)),
                )
            })
            .collect::<Vec<_>>()
    };
    let day_start = (today * 86_400 - off as i64).max(0) as u64;

    let title = match kind {
        Kind::Morning => {
            let mut cal: Vec<&CalendarItem> = inp
                .calendar
                .iter()
                .filter(|c| !c.done && local_day(c.at_unix, off) == today)
                .collect();
            cal.sort_by(|a, b| a.at_unix.cmp(&b.at_unix).then(a.title.cmp(&b.title)));
            push(
                &mut sections,
                "Today",
                cal.into_iter()
                    .map(|c| {
                        item(
                            format!("{} {}", fmt_hhmm(c.at_unix, off), c.title),
                            Some(("Planner", "planner.open", &c.title)),
                        )
                    })
                    .collect(),
            );
            let mut due: Vec<&PlanItem> = inp
                .plans
                .iter()
                .filter(|p| {
                    !p.waiting_on_user
                        && p.due_unix
                            .map(|d| local_day(d, off) <= today)
                            .unwrap_or(false)
                })
                .collect();
            due.sort_by(|a, b| a.due_unix.cmp(&b.due_unix).then(a.step.cmp(&b.step)));
            push(
                &mut sections,
                "Due",
                due.into_iter()
                    .map(|p| {
                        item(
                            format!("{}: {}", p.plan, p.step),
                            Some(("Open plan", "plan.open", &p.plan)),
                        )
                    })
                    .collect(),
            );
            push(&mut sections, "Waiting on you", waiting());
            push(&mut sections, "Approvals", approvals());
            push(
                &mut sections,
                "Overnight",
                notable_obs(now.unix.saturating_sub(12 * 3600)),
            );
            push(&mut sections, "Saved for you", digest());
            push(&mut sections, "Fleet", unhealthy());
            if inp.pending_memories > 0 {
                push(
                    &mut sections,
                    "Memory",
                    vec![item(
                        format!(
                            "{} thing(s) I'd like to remember need your OK",
                            inp.pending_memories
                        ),
                        Some(("Review", "assistant.memory.pending", "")),
                    )],
                );
            }
            "Good morning".to_string()
        }
        Kind::Evening => {
            push(&mut sections, "Today", notable_obs(day_start));
            let done = inp
                .audit
                .iter()
                .filter(|e| {
                    e.at >= day_start && e.record.stage == Stage::Action && e.record.autonomous
                })
                .count();
            if done > 0 {
                push(
                    &mut sections,
                    "On my own",
                    vec![item(
                        format!("{done} action(s) today"),
                        Some(("What did you do?", "assistant.what_i_did", "today")),
                    )],
                );
            }
            push(&mut sections, "Still waiting on you", waiting());
            push(&mut sections, "Approvals", approvals());
            let mut tomorrow: Vec<&CalendarItem> = inp
                .calendar
                .iter()
                .filter(|c| !c.done && local_day(c.at_unix, off) == today + 1)
                .collect();
            tomorrow.sort_by(|a, b| a.at_unix.cmp(&b.at_unix).then(a.title.cmp(&b.title)));
            push(
                &mut sections,
                "Tomorrow",
                tomorrow
                    .into_iter()
                    .map(|c| item(format!("{} {}", fmt_hhmm(c.at_unix, off), c.title), None))
                    .collect(),
            );
            if inp.pending_memories > 0 {
                push(
                    &mut sections,
                    "Memory",
                    vec![item(
                        format!(
                            "{} thing(s) I'd like to remember need your OK",
                            inp.pending_memories
                        ),
                        Some(("Review", "assistant.memory.pending", "")),
                    )],
                );
            }
            "End of day".to_string()
        }
        Kind::WhatIDid { since_unix } => {
            let mut es: Vec<&Entry> = inp
                .audit
                .iter()
                .filter(|e| e.at >= since_unix && e.record.actor == "assistant")
                .filter(|e| {
                    matches!(
                        e.record.stage,
                        Stage::Action | Stage::Refusal | Stage::Memory | Stage::Setting
                    )
                })
                .collect();
            es.sort_by_key(|e| e.seq);
            let line = |e: &Entry| {
                let verdict = e
                    .record
                    .verdict
                    .as_ref()
                    .map(|v| v.label())
                    .unwrap_or("none");
                let why = if e.record.why.is_empty() {
                    String::new()
                } else {
                    format!(" Why: {}.", e.record.why)
                };
                let mode = if e.record.autonomous {
                    " (on my own)"
                } else {
                    ""
                };
                item(
                    format!(
                        "{} {}{mode}. Verdict: {verdict}.{why}",
                        fmt_hhmm(e.at, off),
                        e.record.summary
                    ),
                    Some(("Log entry", "assistant.audit.open", &e.seq.to_string())),
                )
            };
            let (refused, acted): (Vec<&Entry>, Vec<&Entry>) = es
                .into_iter()
                .partition(|e| e.record.stage == Stage::Refusal);
            if acted.is_empty() && refused.is_empty() {
                push(
                    &mut sections,
                    "Actions",
                    vec![item("Nothing. I haven't acted since then.".into(), None)],
                );
            }
            // Never truncated: the user asked for the full account.
            if !acted.is_empty() {
                sections.push(Section {
                    heading: "Actions".into(),
                    items: acted.into_iter().map(line).collect(),
                });
            }
            if !refused.is_empty() {
                sections.push(Section {
                    heading: "Things I declined".into(),
                    items: refused.into_iter().map(line).collect(),
                });
            }
            format!("What I did since {}", fmt_hhmm(since_unix, off))
        }
    };

    if sections.is_empty() {
        sections.push(Section {
            heading: "All clear".into(),
            items: vec![item("Nothing needs you right now.".into(), None)],
        });
    }
    Briefing { title, sections }
}

impl Briefing {
    /// Plain text for speech or a toast.
    pub fn render_text(&self) -> String {
        let mut s = format!("{}.\n", self.title);
        for sec in &self.sections {
            s.push_str(&format!("{}:\n", sec.heading));
            for it in &sec.items {
                s.push_str(&format!("- {}\n", it.text));
            }
        }
        s
    }

    /// Markdown with action links as `[label](mn://command/arg)`.
    pub fn render_markdown(&self) -> String {
        let mut s = format!("## {}\n", self.title);
        for sec in &self.sections {
            s.push_str(&format!("\n**{}**\n", sec.heading));
            for it in &sec.items {
                match &it.link {
                    Some(l) => s.push_str(&format!(
                        "- {} [{}](mn://{}/{})\n",
                        it.text, l.label, l.command, l.arg
                    )),
                    None => s.push_str(&format!("- {}\n", it.text)),
                }
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ambient::{ObsKind, SourceKind, SourceRegistry};
    use crate::audit::{chain, Record, GENESIS};
    use crate::constitution::{PrincipleId, Verdict};

    fn day0() -> u64 {
        1_795_046_400 // a UTC midnight
    }

    #[test]
    fn morning_is_deterministic_and_grouped() {
        let now = Now::new(day0() + 7 * 3600, 0);
        let plans = vec![
            PlanItem {
                plan: "Rover".into(),
                step: "Pick motor driver".into(),
                waiting_on_user: true,
                due_unix: None,
            },
            PlanItem {
                plan: "Clock".into(),
                step: "Order RTC".into(),
                waiting_on_user: false,
                due_unix: Some(day0() + 3600),
            },
        ];
        let cal = vec![
            CalendarItem {
                title: "Filament delivery".into(),
                at_unix: day0() + 15 * 3600,
                done: false,
            },
            CalendarItem {
                title: "Stand-up".into(),
                at_unix: day0() + 9 * 3600,
                done: false,
            },
            CalendarItem {
                title: "Tomorrow thing".into(),
                at_unix: day0() + 86_400 + 3600,
                done: false,
            },
        ];
        let mut reg = SourceRegistry::new();
        reg.set_enabled(SourceKind::Printer, true);
        let o = reg
            .observe(
                ObsKind::PrintFinished {
                    job: "bracket".into(),
                    secs: 7200,
                },
                "mk4",
                Now::new(day0() + 3 * 3600, 0),
            )
            .unwrap();
        let obs = vec![o];
        let fleet = vec![HostStatus {
            name: "rx580".into(),
            ok: false,
            detail: "no heartbeat".into(),
        }];
        let inp = Inputs {
            plans: &plans,
            calendar: &cal,
            observations: &obs,
            fleet: &fleet,
            pending_memories: 2,
            ..Default::default()
        };
        let a = build(Kind::Morning, &inp, now);
        let b = build(Kind::Morning, &inp, now);
        assert_eq!(a, b);
        assert_eq!(a.render_text(), b.render_text());
        let heads: Vec<&str> = a.sections.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(
            heads,
            vec![
                "Today",
                "Due",
                "Waiting on you",
                "Overnight",
                "Fleet",
                "Memory"
            ]
        );
        assert_eq!(a.sections[0].items[0].text, "09:00 Stand-up");
        assert_eq!(a.sections[0].items.len(), 2);
        assert!(a.render_markdown().contains("(mn://plan.open/Rover)"));

        // Order of inputs doesn't matter.
        let mut cal2 = cal.clone();
        cal2.reverse();
        let inp2 = Inputs {
            calendar: &cal2,
            ..inp.clone()
        };
        assert_eq!(build(Kind::Morning, &inp2, now), a);

        let empty = build(Kind::Morning, &Inputs::default(), now);
        assert_eq!(empty.sections[0].heading, "All clear");
    }

    #[test]
    fn what_i_did_reads_the_audit_trail() {
        let t = day0() + 10 * 3600;
        let e1 = chain(
            GENESIS,
            1,
            Record::new(
                Stage::Action,
                "assistant",
                "tool:build.run",
                "ran the build for rover",
            )
            .verdict(Verdict::Allow)
            .autonomous(true)
            .why("Delegate mode, scope build"),
            Now::new(t, 0),
        );
        let e2 = chain(
            &e1.hash,
            2,
            Record::new(
                Stage::Refusal,
                "assistant",
                "permission",
                "raise tool mode for flash",
            )
            .verdict(Verdict::Refuse {
                principle: PrincipleId::NoSelfEscalation,
                why: "no".into(),
            }),
            Now::new(t + 60, 0),
        );
        let e3 = chain(
            &e2.hash,
            3,
            Record::user_response("x", "k", "accepted"),
            Now::new(t + 70, 0),
        );
        let audit = vec![e1, e2, e3];
        let inp = Inputs {
            audit: &audit,
            ..Default::default()
        };
        let b = build(
            Kind::WhatIDid { since_unix: day0() },
            &inp,
            Now::new(t + 100, 0),
        );
        assert_eq!(b.title, "What I did since 00:00");
        assert_eq!(b.sections.len(), 2);
        assert_eq!(
            b.sections[0].items[0].text,
            "10:00 ran the build for rover (on my own). Verdict: allow. Why: Delegate mode, scope build."
        );
        assert!(b.sections[1].items[0].text.contains("Verdict: refuse"));
        let evening = build(Kind::Evening, &inp, Now::new(t + 100, 0));
        assert!(evening.render_text().contains("1 action(s) today"));
        let none = build(
            Kind::WhatIDid {
                since_unix: t + 1000,
            },
            &inp,
            Now::new(t + 2000, 0),
        );
        assert!(none.render_text().contains("Nothing."));
    }
}
