//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_ics() {
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1@x\r\nDTSTART:20261115T120000Z\r\nDTEND;TZID=America/Los_Angeles:20261115T130000\r\nSUMMARY:Solder the \r\n board\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VEVENT\r\nBEGIN:VTODO\r\nUID:2@x\r\nDUE;VALUE=DATE:20261120\r\nSUMMARY:Order parts\\, resistors\r\nSTATUS:COMPLETED\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    Fuzz::new("ics").seed(ics).dict(["BEGIN:VEVENT\r\n", "END:VEVENT\r\n", "DTSTART:", "RRULE:FREQ=SECONDLY;COUNT=4294967295", "RRULE:FREQ=DAILY;INTERVAL=0", ";VALUE=DATE:", "\r\n ", "\\n", "99991231T235959Z", "00000000T000000"]).run_str(|t| {
        let _ = mn_planner::ics::import(t);
    });
}

#[test]
fn fuzz_trigger_templates() {
    let now = chrono::NaiveDate::from_ymd_opt(2026, 11, 15).unwrap().and_hms_opt(12, 0, 0).unwrap();
    Fuzz::new("triggers").seeds(["Due {{date}} {{date+7d}} {{time}}", "{{date-1y}} {{weekday}}", "{{"]).dict(["{{", "}}", "+999999999d", "-999999999y", "date"]).run_str(|t| {
        let _ = mn_planner::triggers::render(t, now);
    });
}
