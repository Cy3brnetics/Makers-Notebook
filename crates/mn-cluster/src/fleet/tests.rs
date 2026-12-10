use super::*;

const M9: &str = "Qwen3.5-9B:UD-Q4_K_XL";
const M4: &str = "Qwen3.5-4B:UD-Q4_K_XL";
const M1: &str = "Qwen3.5-0.8B:Q8_0";
const M27: &str = "Qwen3.5-27B:UD-Q4_K_XL";

fn gpu(total: u64, free: u64) -> GpuState {
    GpuState { name: "GPU".into(), vram_total_mb: total, vram_free_mb: free }
}

fn fit(id: &str, size_mb: u64) -> ModelFit {
    ModelFit { id: id.into(), size_mb, fits_gpu: true, fits_split: true }
}

fn worker(id: &str, model: &str, slots: u32) -> WorkerState {
    WorkerState {
        id: id.into(),
        model: model.into(),
        ctx: 8192,
        port: 18100,
        slots,
        busy: 0,
        queued: 0,
        tok_per_s: None,
        started_ms: 0,
        lease_until_ms: None,
        health: Health::Ready,
    }
}

fn host(id: &str, vram_total: u64, vram_free: u64) -> HostState {
    let mut h = HostState::new(id, id.to_uppercase());
    h.gpus = vec![gpu(vram_total, vram_free)];
    h.ram_free_mb = 16_000;
    h.models_present = vec![fit(M9, 5_600), fit(M4, 2_900)];
    h
}

fn job(id: &str, model: &str) -> Job {
    Job {
        id: id.into(),
        model: ModelWant::Exact(model.into()),
        est_tokens: 500,
        affinity: None,
        pin_host: None,
        priority: 0,
    }
}

fn two_hosts() -> Fleet {
    let mut a = host("a", 8192, 2000);
    a.workers = vec![worker("wa", M9, 1)];
    let mut b = host("b", 12288, 5000);
    b.workers = vec![worker("wb", M9, 1)];
    Fleet::new(vec![a, b])
}

const OK: JobOutcome = JobOutcome { ok: true, tokens: 100, ms: 4000 };
const FAIL: JobOutcome = JobOutcome { ok: false, tokens: 0, ms: 10 };

fn busy_total(f: &Fleet) -> u32 {
    f.hosts().iter().flat_map(|h| &h.workers).map(|w| w.busy).sum()
}

fn assert_no_oversubscription(f: &Fleet) {
    for h in f.hosts() {
        for w in &h.workers {
            assert!(w.busy <= w.slots, "{} on {} has {} of {} slots", w.id, h.node_id, w.busy, w.slots);
        }
    }
}

#[test]
fn ten_jobs_alternate_between_two_hosts_without_oversubscription() {
    let mut f = two_hosts();
    let mut per_host: BTreeMap<String, u32> = BTreeMap::new();
    for i in 0..10 {
        let d = f.dispatch(&job(&format!("j{i}"), M9), 1000 + i);
        let Decision::Run { host, .. } = d else { panic!("job {i}: {d:?}") };
        *per_host.entry(host.clone()).or_default() += 1;
        assert_no_oversubscription(&f);
        // Two jobs in flight at most: the next dispatch must find a free slot.
        assert!(busy_total(&f) <= 2);
        // Finish every other job so both hosts keep alternating.
        if i % 2 == 1 {
            assert!(f.complete(&format!("j{}", i - 1), OK));
            assert!(f.complete(&format!("j{i}"), OK));
        }
    }
    assert_eq!(per_host.get("a"), Some(&5));
    assert_eq!(per_host.get("b"), Some(&5));
}

#[test]
fn full_workers_queue_and_release_in_priority_order() {
    let mut f = two_hosts();
    assert!(matches!(f.dispatch(&job("r1", M9), 1), Decision::Run { .. }));
    assert!(matches!(f.dispatch(&job("r2", M9), 2), Decision::Run { .. }));
    // Both full, both hosts at worker limit? max_workers 2, one worker each: spawn possible.
    for h in ["a", "b"] {
        f.apply(UserCmd::SetMaxWorkers { host: h.into(), max: 1 }).unwrap();
    }
    let low = job("low", M9);
    let mut high = job("high", M9);
    high.priority = 5;
    let mut mid = job("mid", M9);
    mid.priority = 1;
    assert!(matches!(f.dispatch(&low, 3), Decision::Queue { position: 1, .. }));
    assert!(matches!(f.dispatch(&mid, 4), Decision::Queue { position: 1, .. }));
    assert!(matches!(f.dispatch(&high, 5), Decision::Queue { position: 1, .. }));
    assert_no_oversubscription(&f);
    assert!(f.next_queued(6).is_empty());

    f.complete("r1", OK);
    let first = f.next_queued(7);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, "high");
    f.complete("r2", OK);
    let second = f.next_queued(8);
    assert_eq!(second.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["mid"]);
    assert_no_oversubscription(&f);
    let view = f.snapshot();
    assert_eq!(view.queue.len(), 1);
    assert_eq!(view.queue[0].job_id, "low");
    assert_eq!(view.running.len(), 2);
}

#[test]
fn chat_affinity_keeps_the_cached_worker() {
    let mut f = two_hosts();
    let mut chat = job("c1", M9);
    chat.affinity = Some("thread-7".into());
    let Decision::Run { host: first, .. } = f.dispatch(&chat, 1) else { panic!() };
    f.complete("c1", OK);
    // Make the other host look more attractive; affinity still wins while free.
    let other = if first == "a" { "b" } else { "a" };
    f.apply(UserCmd::SetPriority { host: other.into(), priority: 10 }).unwrap();
    for n in 2..5 {
        let mut next = job(&format!("c{n}"), M9);
        next.affinity = Some("thread-7".into());
        let Decision::Run { host, .. } = f.dispatch(&next, n) else { panic!() };
        assert_eq!(host, first);
        f.complete(&next.id, OK);
    }
    // Cached worker busy: the chat waits for it while its queue is short.
    assert!(matches!(f.dispatch(&job("filler", M9), 10), Decision::Run { .. }));
    let filler_host = f.snapshot().running[0].host.clone();
    let mut wait = job("c9", M9);
    wait.affinity = Some("thread-7".into());
    if filler_host == first {
        let d = f.dispatch(&wait, 11);
        let Decision::Queue { reason, .. } = d else { panic!("{d:?}") };
        assert!(reason.contains("prompt cache"));
        // A second job for the same busy worker goes elsewhere (queue limit 1).
        let mut wait2 = job("c10", M9);
        wait2.affinity = Some("thread-7".into());
        assert!(matches!(f.dispatch(&wait2, 12), Decision::Run { host, .. } if host == other));
        f.complete("filler", OK);
        let released = f.next_queued(13);
        assert_eq!(released, vec![("c9".to_string(), first.clone(), f.host(&first).unwrap().workers[0].id.clone())]);
    } else {
        assert!(matches!(f.dispatch(&wait, 11), Decision::Run { host, .. } if host == first));
    }
    assert_no_oversubscription(&f);
}

#[test]
fn paused_and_pinned_hosts_are_respected() {
    let mut f = two_hosts();
    f.apply(UserCmd::Pause { host: "a".into() }).unwrap();
    for i in 0..3 {
        if let Decision::Run { host, .. } = f.dispatch(&job(&format!("p{i}"), M9), i) {
            assert_eq!(host, "b");
            f.complete(&format!("p{i}"), OK);
        } else {
            panic!();
        }
    }
    let mut pinned = job("pin", M9);
    pinned.pin_host = Some("a".into());
    let d = f.dispatch(&pinned, 10);
    assert!(matches!(d, Decision::Reject { .. }), "{d:?}");
    f.apply(UserCmd::Resume { host: "a".into() }).unwrap();
    assert!(matches!(f.dispatch(&pinned, 11), Decision::Run { host, .. } if host == "a"));
    let mut ghost = job("ghost", M9);
    ghost.pin_host = Some("zzz".into());
    assert!(matches!(f.dispatch(&ghost, 12), Decision::Reject { .. }));
    // Duplicate job ids are refused.
    assert!(matches!(f.dispatch(&pinned, 13), Decision::Reject { .. }));
}

#[test]
fn drain_finishes_running_work_then_stops_workers() {
    let mut f = two_hosts();
    let Decision::Run { host, worker } = f.dispatch(&job("d1", M9), 1) else { panic!() };
    let actions = f.apply(UserCmd::Drain { host: host.clone() }).unwrap();
    assert!(actions.is_empty(), "busy worker must finish first: {actions:?}");
    // No new work goes to the draining host.
    for i in 0..3 {
        if let Decision::Run { host: h, .. } = f.dispatch(&job(&format!("n{i}"), M9), 2 + i) {
            assert_ne!(h, host);
            f.complete(&format!("n{i}"), OK);
        }
    }
    f.complete("d1", OK);
    let stops = f.take_actions();
    assert_eq!(stops, vec![Action::Stop { host: host.clone(), worker: WorkerId::new(&worker).unwrap() }]);
    assert_eq!(f.worker(&host, &worker).unwrap().health, Health::Stopped);
    assert!(stops[0].gate_request(0).unwrap().unwrap().wire().starts_with("mn1 stop "));
    // An idle host drains at once.
    let other = if host == "a" { "b" } else { "a" };
    let now = f.apply(UserCmd::Drain { host: other.into() }).unwrap();
    assert_eq!(now.len(), 1);
    assert!(matches!(f.dispatch(&job("late", M9), 99), Decision::Reject { .. } | Decision::Queue { .. }));
}

#[test]
fn unhealthy_backoff_and_recovery() {
    let mut a = host("a", 8192, 2000);
    a.workers = vec![worker("wa", M9, 1)];
    a.max_workers = 1;
    let mut f = Fleet::new(vec![a]);
    let mut t = 1000;
    for i in 0..3 {
        assert!(matches!(f.dispatch(&job(&format!("f{i}"), M9), t), Decision::Run { .. }));
        f.complete(&format!("f{i}"), FAIL);
        t += 1;
    }
    assert!(matches!(f.worker("a", "wa").unwrap().health, Health::Unhealthy { .. }));
    assert!(matches!(f.rebalance_hint()[0], Hint::Restart { .. }));
    // During backoff: no worker can take it, nothing to spawn: queued behind the unhealthy worker? No: rejected.
    let d = f.dispatch(&job("wait", M9), t);
    assert!(matches!(d, Decision::Reject { .. }), "{d:?}");
    let retry_at = f.snapshot().hosts[0].retry_at_ms["wa"];
    assert_eq!(retry_at, t - 1 + 15_000);
    // After backoff one probe goes through, a second job does not.
    t = retry_at;
    assert!(matches!(f.dispatch(&job("probe", M9), t), Decision::Run { .. }));
    assert!(!matches!(f.dispatch(&job("second", M9), t), Decision::Run { .. }));
    f.cancel("second");
    // Probe fails: backoff doubles.
    f.complete("probe", FAIL);
    assert_eq!(f.snapshot().hosts[0].retry_at_ms["wa"], t + 30_000);
    t += 30_000;
    assert!(matches!(f.dispatch(&job("probe2", M9), t), Decision::Run { .. }));
    f.complete("probe2", OK);
    assert_eq!(f.worker("a", "wa").unwrap().health, Health::Ready);
    // tok/s EWMA: first sample 25 tok/s, then 100 tok/s at alpha 0.3.
    assert_eq!(f.worker("a", "wa").unwrap().tok_per_s, Some(25.0));
    assert!(matches!(f.dispatch(&job("fast", M9), t + 1), Decision::Run { .. }));
    f.complete("fast", JobOutcome { ok: true, tokens: 100, ms: 1000 });
    let r = f.worker("a", "wa").unwrap().tok_per_s.unwrap();
    assert!((r - 47.5).abs() < 1e-3, "{r}");
    // A healthy poll does not hide a failing worker.
    let mut fail = Fleet::new(vec![{
        let mut h = host("a", 8192, 2000);
        h.workers = vec![worker("wa", M9, 1)];
        h
    }]);
    for i in 0..3 {
        fail.dispatch(&job(&format!("x{i}"), M9), i);
        fail.complete(&format!("x{i}"), FAIL);
    }
    fail.ingest_status("a", status_with(vec![ws("wa", M9, Some(Health::Ready))]));
    assert!(matches!(fail.worker("a", "wa").unwrap().health, Health::Unhealthy { .. }));
}

fn ws(id: &str, model: &str, health: Option<Health>) -> WorkerStatus {
    WorkerStatus {
        id: id.into(),
        model: model.into(),
        ctx: 8192,
        port: 18100,
        slots: 1,
        started_ms: 1,
        lease_until_ms: None,
        health,
    }
}

fn status_with(workers: Vec<WorkerStatus>) -> HostStatus {
    HostStatus {
        online: true,
        latency_ms: Some(3),
        gpus: vec![gpu(8192, 2000)],
        ram_free_mb: 16_000,
        workers,
        models_present: vec![fit(M9, 5_600), fit(M4, 2_900)],
    }
}

#[test]
fn need_spawn_when_no_worker_serves_the_model() {
    let mut f = two_hosts();
    let d = f.dispatch(&job("s1", M4), 1);
    let Decision::NeedSpawn { host, model, ctx, why } = d else { panic!("{d:?}") };
    assert_eq!(host, "b", "more free VRAM wins");
    assert_eq!(model, M4);
    assert_eq!(ctx, 8192);
    assert!(why.contains("fits in GPU"));
    // While that worker starts, more jobs queue instead of asking again.
    f.ingest_status("b", HostStatus {
        gpus: vec![gpu(12288, 5000)],
        ..status_with(vec![ws("wb", M9, None), ws("fw1", M4, Some(Health::Starting))])
    });
    assert!(matches!(f.dispatch(&job("s2", M4), 2), Decision::Queue { .. }));
    f.ingest_status("b", HostStatus {
        gpus: vec![gpu(12288, 5000)],
        ..status_with(vec![ws("wb", M9, None), ws("fw1", M4, Some(Health::Ready))])
    });
    let started = f.next_queued(3);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].0, "s1");
    // Tier matching uses model sizes.
    let mut tiny = job("t1", M4);
    tiny.model = ModelWant::Tier(Tier::Tiny);
    // The only Tiny-sized model is M4 (2.9 GB); its worker is busy, so another copy is asked for.
    let d = f.dispatch(&tiny, 4);
    assert!(matches!(&d, Decision::NeedSpawn { model, .. } if model == M4), "{d:?}");
    // No host has it at all.
    assert!(matches!(f.dispatch(&job("u", "Nope:Q4"), 5), Decision::Reject { reason } if reason.contains("no host has")));
}

#[test]
fn placement_model_fits_only_on_one_host() {
    let mut a = host("a", 8192, 7000);
    a.models_present.push(fit(M27, 16_000));
    let b = host("b", 24576, 23000);
    let f = Fleet::new(vec![a, b]);
    let p = f.plan_placement(&[Want { model: M27.into(), copies: 1, ctx: 8192 }]);
    assert_eq!(p.assignments.len(), 1);
    assert_eq!(p.assignments[0].host, "b");
    assert_eq!(p.assignments[0].gpu_layers_hint, GpuLayers::All);
    assert!(p.assignments[0].needs_file);
    assert!(p.notes[0].contains("must be copied"));
}

#[test]
fn placement_spreads_two_copies_across_hosts() {
    let f = Fleet::new(vec![host("a", 12288, 11000), host("b", 12288, 11000)]);
    let p = f.plan_placement(&[Want { model: M9.into(), copies: 2, ctx: 8192 }]);
    let hosts: HashSet<&str> = p.assignments.iter().map(|a| a.host.as_str()).collect();
    assert_eq!(hosts.len(), 2, "{:?}", p.notes);
    assert!(p.unplaced.is_empty());
    assert_eq!(p.notes.len(), 2);
    assert!(p.notes.iter().all(|n| n.contains("file already there")));
}

#[test]
fn placement_explains_when_nothing_fits() {
    let mut a = host("a", 4096, 3000);
    a.ram_free_mb = 2000;
    a.models_present.push(fit(M27, 16_000));
    let mut b = host("b", 4096, 3000);
    b.ram_free_mb = 2000;
    let f = Fleet::new(vec![a, b]);
    let p = f.plan_placement(&[Want { model: M27.into(), copies: 1, ctx: 8192 }]);
    assert!(p.assignments.is_empty());
    assert_eq!(p.unplaced.len(), 1);
    assert!(p.unplaced[0].1.contains("needed"), "{:?}", p.unplaced);
    let unknown = f.plan_placement(&[Want { model: "Nope".into(), copies: 1, ctx: 8192 }]);
    assert!(unknown.unplaced[0].1.contains("unknown"));
}

#[test]
fn placement_splits_into_ram_and_bin_packs_largest_first() {
    // 27B only fits split on b; 9B goes to a so b keeps room.
    let mut a = host("a", 8192, 7900);
    a.models_present.push(fit(M27, 16_000));
    let mut b = host("b", 12288, 12000);
    b.ram_free_mb = 32_000;
    let f = Fleet::new(vec![a, b]);
    let p = f.plan_placement(&[
        Want { model: M9.into(), copies: 1, ctx: 8192 },
        Want { model: M27.into(), copies: 1, ctx: 8192 },
    ]);
    assert_eq!(p.assignments[0].model, M27, "largest first");
    assert!(matches!(p.assignments[0].gpu_layers_hint, GpuLayers::Partial(_)));
    let nine = p.assignments.iter().find(|x| x.model == M9).unwrap();
    assert_eq!(nine.gpu_layers_hint, GpuLayers::All);
}

#[test]
fn parallel_slots_only_when_each_slot_keeps_full_context() {
    let hosts = vec![host("a", 24576, 24000), host("b", 24576, 24000)];
    let off = Fleet::new(hosts.clone()).plan_placement(&[Want { model: M4.into(), copies: 1, ctx: 8192 }]);
    assert_eq!(off.assignments[0].slots, 1);
    let cfg = FleetConfig { allow_parallel_slots: true, ..Default::default() };
    let on = Fleet::with_config(hosts, cfg).plan_placement(&[Want { model: M4.into(), copies: 1, ctx: 8192 }]);
    assert_eq!(on.assignments[0].slots, 4);
    assert!(on.notes[0].contains("server context 32768"));
    // Not enough room for a second full-context slot.
    let tight = Fleet::with_config(
        vec![host("a", 8192, 7600)],
        FleetConfig { allow_parallel_slots: true, ..Default::default() },
    )
    .plan_placement(&[Want { model: M9.into(), copies: 1, ctx: 8192 }]);
    assert_eq!(tight.assignments[0].slots, 1);
}

#[test]
fn rebalance_hint_points_at_the_idle_host() {
    let mut a = host("a", 8192, 2000);
    a.workers = vec![worker("wa", M9, 1)];
    a.max_workers = 1;
    let b = host("b", 12288, 5200);
    let mut f = Fleet::new(vec![a, b]);
    f.apply(UserCmd::SetMaxWorkers { host: "b".into(), max: 1 }).unwrap();
    f.apply(UserCmd::Pause { host: "b".into() }).unwrap();
    assert!(matches!(f.dispatch(&job("r", M9), 1), Decision::Run { .. }));
    for i in 0..3 {
        assert!(matches!(f.dispatch(&job(&format!("q{i}"), M9), 2), Decision::Queue { .. }));
    }
    let hints = f.rebalance_hint();
    assert!(matches!(&hints[0], Hint::Resume { host, .. } if host == "b"), "{hints:?}");
    f.apply(UserCmd::Resume { host: "b".into() }).unwrap();
    let hints = f.rebalance_hint();
    let Hint::Spawn { host, model, message } = &hints[0] else { panic!("{hints:?}") };
    assert_eq!((host.as_str(), model.as_str()), ("b", M9));
    assert!(message.contains("B is idle while 3 jobs queue for"), "{message}");
    assert!(message.contains("5.1 GB free"), "{message}");
}

#[test]
fn apply_returns_typed_actions() {
    let mut f = two_hosts();
    assert_eq!(f.apply(UserCmd::Pause { host: "a".into() }).unwrap(), vec![Action::SavePrefs]);
    assert!(f.apply(UserCmd::Pause { host: "nope".into() }).is_err());
    assert!(f.apply(UserCmd::SetMaxWorkers { host: "a".into(), max: 0 }).is_err());

    let pin = f.apply(UserCmd::PinModel { host: "b".into(), model: M4.into(), ctx: 16384 }).unwrap();
    let Action::Spawn { host, worker, model, ctx, lease_s } = &pin[0] else { panic!("{pin:?}") };
    assert_eq!((host.as_str(), model.as_str(), *ctx, *lease_s), ("b", M4, 16384, 3600));
    assert_eq!(pin[1], Action::SavePrefs);
    let req = pin[0].gate_request(18101).unwrap().unwrap();
    assert_eq!(req.wire(), format!("mn1 spawn {worker} {M4} ctx=16384 port=18101 lease=3600"));
    // Pinning a model already running spawns nothing.
    assert_eq!(f.apply(UserCmd::PinModel { host: "b".into(), model: M9.into(), ctx: 8192 }).unwrap(), vec![Action::SavePrefs]);
    assert!(f.apply(UserCmd::PinModel { host: "b".into(), model: "../x".into(), ctx: 8192 }).is_err());
    assert!(f.apply(UserCmd::Unpin { host: "b".into(), model: M9.into() }).is_ok());
    assert!(f.apply(UserCmd::Unpin { host: "b".into(), model: M9.into() }).is_err());

    let stop = f.apply(UserCmd::StopWorker { host: "a".into(), worker: "wa".into() }).unwrap();
    assert_eq!(stop, vec![Action::Stop { host: "a".into(), worker: WorkerId::new("wa").unwrap() }]);
    assert!(f.apply(UserCmd::StopWorker { host: "a".into(), worker: "zz".into() }).is_err());

    let slots = f.apply(UserCmd::SetParallelSlots { host: "b".into(), worker: "wb".into(), slots: 2 }).unwrap();
    assert_eq!(slots, vec![Action::Restart { host: "b".into(), worker: WorkerId::new("wb").unwrap(), slots: 2 }]);
    assert_eq!(f.worker("b", "wb").unwrap().slots, 1, "unchanged until the worker reports it");
    assert!(f.apply(UserCmd::SetParallelSlots { host: "b".into(), worker: "wb".into(), slots: 99 }).is_err());
}

#[test]
fn move_model_spawns_then_retires_the_old_worker() {
    let mut a = host("a", 8192, 2000);
    a.workers = vec![worker("wa", M9, 1)];
    let b = host("b", 12288, 9000);
    let mut f = Fleet::new(vec![a, b]);
    let acts = f.apply(UserCmd::MoveModel { from: "a".into(), to: "b".into(), model: M9.into() }).unwrap();
    let Action::Spawn { worker, .. } = &acts[0] else { panic!() };
    let new_id = worker.to_string();
    // Old worker keeps serving until the new one is ready.
    assert!(matches!(f.dispatch(&job("m1", M9), 1), Decision::Run { host, .. } if host == "a"));
    f.ingest_status("b", HostStatus { gpus: vec![gpu(12288, 9000)], ..status_with(vec![ws(&new_id, M9, Some(Health::Ready))]) });
    assert!(f.take_actions().is_empty(), "old worker is busy");
    assert!(matches!(f.dispatch(&job("m2", M9), 2), Decision::Run { host, .. } if host == "b"));
    f.complete("m1", OK);
    assert_eq!(f.take_actions(), vec![Action::Stop { host: "a".into(), worker: WorkerId::new("wa").unwrap() }]);
    assert!(f.apply(UserCmd::MoveModel { from: "a".into(), to: "a".into(), model: M9.into() }).is_err());
}

#[test]
fn ingest_keeps_runtime_counters_and_drops_vanished_workers() {
    let mut f = two_hosts();
    assert!(matches!(f.dispatch(&job("k", M9), 1), Decision::Run { .. }));
    let host = f.snapshot().running[0].host.clone();
    let wid = f.snapshot().running[0].worker.clone();
    f.ingest_status(&host, status_with(vec![ws(&wid, M9, Some(Health::Ready))]));
    let w = f.worker(&host, &wid).unwrap();
    assert_eq!(w.busy, 1);
    assert_eq!(w.health, Health::Busy);
    f.ingest_status(&host, status_with(vec![]));
    assert!(f.host(&host).unwrap().workers.is_empty());
    // Completing a job whose worker vanished is harmless.
    assert!(f.complete("k", OK));
    assert!(!f.complete("k", OK));
    // Gate status converts to worker status.
    let gs = crate::spawn::parse_status(r#"{"v":1,"workers":[{"worker":"w1","model":"m1","ctx":4096,"port":18100,"started":1,"expires":2}],"max_workers":2,"port_min":18100,"port_max":18163,"max_lease_s":3600,"now":5}"#).unwrap();
    let list = workers_from_gate(&gs);
    assert_eq!(list[0].lease_until_ms, Some(2));
    assert_eq!(list[0].health, None);
    // Expired leases make a worker unusable.
    let mut g = Fleet::new(vec![{
        let mut h = host_fn();
        h.workers[0].lease_until_ms = Some(10);
        h
    }]);
    assert!(!matches!(g.dispatch(&job("late", M9), 11), Decision::Run { .. }));
}

fn host_fn() -> HostState {
    let mut h = host("a", 8192, 2000);
    h.workers = vec![worker("wa", M9, 1)];
    h
}

#[test]
fn prefs_and_view_round_trip_through_serde() {
    let tmp = tempfile::tempdir().unwrap();
    let mut f = two_hosts();
    f.apply(UserCmd::Pause { host: "a".into() }).unwrap();
    f.apply(UserCmd::SetPriority { host: "b".into(), priority: 3 }).unwrap();
    f.apply(UserCmd::PinModel { host: "b".into(), model: M9.into(), ctx: 8192 }).unwrap();
    let prefs = f.prefs();
    let path = FleetPrefs::path_in(tmp.path());
    assert!(FleetPrefs::load(&path).unwrap().hosts.is_empty());
    prefs.save(&path).unwrap();
    let loaded = FleetPrefs::load(&path).unwrap();
    assert_eq!(loaded, prefs);
    assert!(loaded.hosts["a"].paused);
    assert_eq!(loaded.hosts["b"].pins, vec![PinPref { model: M9.into(), ctx: 8192 }]);

    let mut fresh = two_hosts();
    fresh.apply_prefs(&loaded);
    assert!(fresh.host("a").unwrap().paused);
    assert_eq!(fresh.host("b").unwrap().priority, 3);
    assert_eq!(fresh.prefs(), prefs);
    assert!(fresh.missing_pins().is_empty(), "M9 already runs on b");

    f.dispatch(&job("v", M9), 1);
    let view = f.snapshot();
    let json = serde_json::to_string(&view).unwrap();
    let back: FleetView = serde_json::from_str(&json).unwrap();
    assert_eq!(back, view);
    assert!(json.contains("\"node_id\":\"a\""));
    let d = serde_json::to_string(&Decision::Run { host: "a".into(), worker: "w".into() }).unwrap();
    assert_eq!(d, r#"{"decision":"run","host":"a","worker":"w"}"#);
    let cmd: UserCmd = serde_json::from_str(r#"{"cmd":"pause","host":"a"}"#).unwrap();
    assert_eq!(cmd, UserCmd::Pause { host: "a".into() });
    let bad: std::result::Result<Action, _> = serde_json::from_str(r#"{"action":"stop","host":"a","worker":"../x"}"#);
    assert!(bad.is_err(), "worker ids are validated when actions are read back");
}

#[test]
fn presets_for_two_hosts() {
    let mut local = host(LOCAL_HOST_ID, 12288, 11500);
    local.name = "This machine".into();
    local.models_present = vec![fit(M9, 5_600), fit(M1, 900)];
    let mut big = host("big", 24576, 23500);
    big.models_present = vec![fit(M27, 16_000), fit(M9, 5_600)];
    let models = vec![fit(M27, 16_000), fit(M9, 5_600), fit(M1, 900)];
    let presets = suggest_setup(&[local.clone(), big.clone()], &models);
    let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, [PRESET_ONE_PER_HOST, PRESET_BIG_AND_ROUTER, PRESET_SAME_MODEL]);

    let one = &presets[0].placement;
    assert_eq!(one.assignments.len(), 2);
    assert!(one.assignments.iter().any(|a| a.host == "big" && a.model == M27));
    assert!(one.assignments.iter().any(|a| a.host == LOCAL_HOST_ID && a.model == M9));

    let router = &presets[1].placement;
    assert!(router.assignments.iter().any(|a| a.host == "big" && a.model == M27));
    assert!(router.assignments.iter().any(|a| a.host == LOCAL_HOST_ID && a.model == M1));

    let same = &presets[2].placement;
    assert!(same.assignments.iter().all(|a| a.model == M9));
    assert_eq!(same.assignments.iter().map(|a| a.host.as_str()).collect::<HashSet<_>>().len(), 2);
    assert!(presets.iter().all(|p| !p.what_you_get.is_empty()));

    // One usable host: no presets.
    big.paused = true;
    assert!(suggest_setup(&[local, big], &models).is_empty());
}

#[test]
fn removed_host_leaves_the_view_and_takes_no_work() {
    let mut f = two_hosts();
    f.remove_host("b");
    assert!(f.snapshot().hosts.iter().all(|h| h.state.node_id != "b"));
    // a's only worker is taken by the first job; the second must not go to b.
    assert!(matches!(f.dispatch(&job("r1", M9), 1), Decision::Run { ref host, .. } if host == "a"));
    let d = f.dispatch(&job("r2", M9), 2);
    assert!(!matches!(&d, Decision::Run { host, .. } | Decision::NeedSpawn { host, .. } if host == "b"), "{d:?}");
}

#[test]
fn removing_a_host_drops_queue_targets_on_it() {
    let mut f = two_hosts();
    let mut chat = job("c1", M9);
    chat.affinity = Some("t".into());
    let Decision::Run { host, .. } = f.dispatch(&chat, 1) else { panic!() };
    assert!(f.complete("c1", OK));
    // Fill both workers, then queue the chat behind its cached worker.
    f.dispatch(&job("x1", M9), 2);
    f.dispatch(&job("x2", M9), 2);
    let mut again = chat.clone();
    again.id = "c2".into();
    assert!(matches!(f.dispatch(&again, 3), Decision::Queue { .. }));
    f.remove_host(&host);
    assert!(f.snapshot().queue.iter().all(|q| q.waiting_for.is_none()), "no job waits for a removed worker");
    assert!(f.snapshot().running.iter().all(|r| r.host != host), "jobs on a removed host are dropped");
}

#[test]
fn hosts_without_a_recent_status_go_offline() {
    let mut f = two_hosts();
    f.ingest_status_at("a", status_with(vec![ws("wa", M9, Some(Health::Ready))]), 1_000);
    f.ingest_status_at("b", status_with(vec![ws("wb", M9, Some(Health::Ready))]), 1_000);
    let stale = f.config().stale_after_ms;
    // b keeps reporting, a falls silent.
    f.ingest_status_at("b", status_with(vec![ws("wb", M9, Some(Health::Ready))]), 1_000 + stale);
    let gone = f.expire_stale(1_000 + stale + 1);
    assert_eq!(gone, vec!["a".to_string()]);
    assert!(!f.host("a").unwrap().online);
    assert!(f.host("b").unwrap().online);
    // dispatch expires on its own too and never picks a stale host.
    for i in 0..2 {
        let d = f.dispatch(&job(&format!("s{i}"), M9), 1_000 + stale + 2);
        assert!(!matches!(&d, Decision::Run { host, .. } if host == "a"), "{d:?}");
    }
    // A fresh status brings it back.
    f.ingest_status_at("a", status_with(vec![ws("wa", M9, Some(Health::Ready))]), 2_000 + stale);
    assert!(f.host("a").unwrap().online);
    assert!(f.host("a").unwrap().last_seen_ms > 0);
}

#[test]
fn never_reported_and_local_hosts_are_not_expired() {
    let mut f = Fleet::new(vec![host(LOCAL_HOST_ID, 8192, 4000), host("x", 8192, 4000)]);
    assert!(f.expire_stale(10_000_000).is_empty());
    f.ingest_status_at(LOCAL_HOST_ID, status_with(vec![]), 1);
    assert!(f.expire_stale(10_000_000).is_empty(), "this machine is refreshed on demand, never by the poll");
}

#[test]
fn spawn_for_need_spawn_names_the_decision_host_and_model() {
    let mut f = two_hosts();
    let Decision::NeedSpawn { host, model, ctx, .. } = f.dispatch(&job("n1", M4), 1) else { panic!() };
    let a = f.spawn_for(&host, &model, ctx).unwrap();
    let Action::Spawn { host: h, model: m, .. } = &a else { panic!("{a:?}") };
    assert_eq!((h.as_str(), m.as_str()), ("b", M4));
    // The worker appears as starting at once, so a second job does not ask for another spawn.
    let d = f.dispatch(&job("n2", M4), 2);
    assert!(matches!(d, Decision::Queue { .. }), "{d:?}");
    // Once the worker reports ready, both queued jobs are released, one at a time.
    let Action::Spawn { worker, .. } = a else { unreachable!() };
    f.ingest_status_at("b", HostStatus { gpus: vec![gpu(12288, 2000)], ..status_with(vec![ws("wb", M9, Some(Health::Ready)), ws(worker.as_str(), M4, Some(Health::Ready))]) }, 3);
    let first = f.next_queued(4);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, "n1");
}

#[test]
fn a_starting_worker_marked_ready_takes_jobs_and_keeps_that_health_across_polls() {
    let mut f = two_hosts();
    f.ingest_status_at("b", status_with(vec![ws("wb", M9, Some(Health::Ready)), ws("g1", M4, None)]), 1);
    assert_eq!(f.host("b").unwrap().workers[1].health, Health::Starting);
    f.worker_ready("b", "g1");
    assert_eq!(f.host("b").unwrap().workers[1].health, Health::Ready);
    // A poll that does not know the health keeps it.
    f.ingest_status_at("b", status_with(vec![ws("wb", M9, Some(Health::Ready)), ws("g1", M4, None)]), 2);
    assert!(matches!(f.dispatch(&job("g", M4), 3), Decision::Run { ref worker, .. } if worker == "g1"));
    // Only a starting worker is promoted.
    f.worker_ready("b", "nope");
}
