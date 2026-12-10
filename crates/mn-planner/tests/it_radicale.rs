//! Integration tier: our VTODOs are accepted by a real CalDAV server
//! (Radicale) and our multistatus parser reads its real REPORT reply.
//!   MN_IT=1 cargo test -p mn-planner --test it_radicale -- --ignored
use mn_planner::caldav;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs tests/integration services (MN_IT=1)"]
async fn vtodo_round_trip() {
    if std::env::var("MN_IT").is_err() {
        return;
    }
    let c = reqwest::Client::new();
    let coll = format!("http://127.0.0.1:15232/it/tasks-{}/", std::process::id());
    let mk = c.request(reqwest::Method::from_bytes(b"MKCALENDAR").unwrap(), &coll).basic_auth("it", Some("x")).send().await.expect("radicale reachable");
    assert!(mk.status().is_success(), "MKCALENDAR: {}", mk.status());

    let tasks = mn_markdown::tasks::extract("- [ ] Lubricate the Z rails @2026-11-20\n- [x] Order PETG @2026-11-10\n");
    assert_eq!(tasks.len(), 2);
    for t in &tasks {
        let uid = caldav::uid_for("notes/plan.md", &t.text);
        let body = caldav::vtodo(t, &uid, "20261115T100000Z");
        let r = c.put(format!("{coll}{uid}.ics")).basic_auth("it", Some("x")).header("content-type", "text/calendar; charset=utf-8").body(body.clone()).send().await.unwrap();
        assert!(r.status().is_success(), "PUT rejected ({}): {}\n{body}", r.status(), r.text().await.unwrap_or_default());
    }
    let rep = c
        .request(reqwest::Method::from_bytes(b"REPORT").unwrap(), &coll)
        .basic_auth("it", Some("x"))
        .header("depth", "1")
        .header("content-type", "application/xml; charset=utf-8")
        .body(caldav::REPORT_VTODO)
        .send()
        .await
        .unwrap();
    assert_eq!(rep.status().as_u16(), 207);
    let xml = rep.text().await.unwrap();
    let todos = caldav::parse_multistatus(&xml);
    assert_eq!(todos.len(), 2, "parsed {todos:?} from\n{xml}");
    let rails = todos.iter().find(|t| t.summary.contains("Lubricate")).expect("rails task");
    assert_eq!(rails.due, chrono::NaiveDate::from_ymd_opt(2026, 11, 20));
    assert!(!rails.done && !rails.etag.is_empty());
    assert!(todos.iter().any(|t| t.summary.contains("PETG") && t.done));
}
