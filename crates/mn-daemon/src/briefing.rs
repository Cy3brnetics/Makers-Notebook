//! Briefings from the daemon. Built with `mn_assistant::briefing::build`
//! (deterministic, no model) from plans, the daemon's observations, fleet
//! status and the approval queue.
//!
//! The morning briefing is the daemon's job only while the app is closed:
//! once per local day, within two hours after the assistant's morning time.
//! It is saved to `<data>/daemon/briefings/<day>-morning.md` and sent to
//! paired phones. When the app is attached, its own scheduler does it.

use crate::{now_ms, plans, Inner};
use chrono::Timelike;
use mn_assistant::ambient::Observation;
use mn_assistant::briefing::{self, HostStatus, Inputs, Kind, PendingApproval, PlanItem};
use mn_assistant::Now;
use mn_workflow::Owner;

fn now() -> Now {
    Now { unix: now_ms() / 1000, utc_offset_secs: chrono::Local::now().offset().local_minus_utc() }
}

pub fn build(inner: &Inner, kind: Kind) -> briefing::Briefing {
    let steps = plans::open_steps(&inner.projects());
    let plan_items: Vec<PlanItem> = steps
        .iter()
        .filter(|s| s.who != Owner::Ai)
        .map(|s| PlanItem { plan: if s.goal.is_empty() { s.plan.clone() } else { s.goal.clone() }, step: format!("{} {}", s.n, s.title), waiting_on_user: true, due_unix: None })
        .collect();
    let since = now_ms().saturating_sub(24 * 3_600_000);
    let observations: Vec<Observation> = inner
        .outbox
        .lock()
        .unwrap()
        .recent(since)
        .into_iter()
        .map(|o| Observation { id: o.seq, source: o.kind.source(), urgency: o.kind.urgency(), summary: o.summary, kind: o.kind, subject: o.subject, at: o.at_ms / 1000, expires: o.at_ms / 1000 + 86_400 })
        .collect();
    let fleet: Vec<HostStatus> = inner.heartbeat.lock().unwrap().last.iter().filter_map(|f| match &f.kind {
        mn_assistant::ambient::ObsKind::HostHealth { host, ok, detail } => Some(HostStatus { name: host.clone(), ok: *ok, detail: detail.clone() }),
        _ => None,
    }).collect();
    let approvals: Vec<PendingApproval> = inner.pending.lock().unwrap().waiting().into_iter().map(|i| PendingApproval { id: i.n.to_string(), summary: i.summary, since_unix: i.created_ms / 1000 }).collect();
    let inp = Inputs { plans: &plan_items, observations: &observations, fleet: &fleet, approvals: &approvals, ..Default::default() };
    briefing::build(kind, &inp, now())
}

pub fn text(inner: &Inner, kind: Kind) -> String {
    build(inner, kind).render_text()
}

/// Called once a minute by the main loop.
pub fn maybe_morning(inner: &Inner) {
    if inner.is_attached() {
        return;
    }
    let Some((h, m)) = crate::settings::morning_time(inner.data()) else { return };
    let local = chrono::Local::now();
    let minute = local.hour() * 60 + local.minute();
    let at = h * 60 + m;
    if minute < at || minute > at + 120 {
        return;
    }
    let day = local.format("%Y-%m-%d").to_string();
    {
        let mut g = inner.briefing_day.lock().unwrap();
        if g.is_none() {
            *g = std::fs::read_to_string(inner.dir().join("briefing_day")).ok().map(|s| s.trim().to_string());
        }
        if g.as_deref() == Some(day.as_str()) {
            return;
        }
        *g = Some(day.clone());
    }
    let _ = std::fs::write(inner.dir().join("briefing_day"), &day);
    let b = build(inner, Kind::Morning);
    let path = inner.dir().join("briefings").join(format!("{day}-morning.md"));
    let _ = mn_channels::write_private(&path, b.render_markdown().as_bytes());
    if [&inner.channels, &inner.matrix, &inner.signal].iter().any(|c| c.running()) {
        inner.broadcast(&b.render_text());
    }
}
