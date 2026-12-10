//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


#[test]
fn fuzz_drill() {
    let d = "M48\n; DRILL file\nMETRIC,TZ\nT1C0.800\nT2C1.000\n%\nT1\nX10.0Y10.0\nX20.0Y10.0\nT2\nX30000Y20000\nG85X1Y1\nM30\n";
    Fuzz::new("excellon").seed(d).dict(["T", "C", "X", "Y", "M48\n", "INCH,LZ\n", "METRIC,TZ\n", "%\n", "999999999999", "-", ".", "FMAT,1\n"]).run_str(|t| {
        let _ = mn_cnc::drill::parse(t);
    });
}

#[test]
fn fuzz_svg() {
    let s = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 100 50"><g transform="translate(10,10) scale(2) rotate(45)"><path d="M0 0 L10 0 C 10 10 20 10 20 0 Q 25 -5 30 0 A 5 5 0 1 1 40 0 Z m 5 5 h 10 v 10 z"/><rect x="1" y="1" width="5" height="5" rx="1"/><circle cx="50" cy="25" r="10"/><polyline points="0,0 10,10 20,0"/></g></svg>"#;
    Fuzz::new("svg").seed(s).dict(["M", "L", "C", "Q", "A", "Z", "h", "v", "1e308", "-1e308", "nan", "0.000001", "matrix(0,0,0,0,0,0)", "scale(0)", "r=\"1e300\"", ","]).run_str(|t| {
        let _ = mn_cnc::svg::parse(t, 0.01);
        let _ = mn_cnc::svg::parse(t, 0.0);
    });
}

#[test]
fn fuzz_grbl_replies() {
    let lines = ["<Idle|MPos:0.000,0.000,0.000|FS:0,0|WCO:0.000,0.000,0.000>", "<Run|WPos:1.0,2.0,3.0|Bf:15,128|FS:500,8000|Ov:100,100,100|Pn:XYZ>", "ok", "error:20", "ALARM:1", "[MSG:Reset to continue]", "Grbl 1.1h ['$' for help]"];
    Fuzz::new("grbl").seeds(lines).dict(["<", ">", "|", ":", ",", "MPos:", "WCO:", "FS:", "1e309"]).run_str(|l| {
        let mut wco = None;
        let _ = mn_cnc::grbl::parse_status(l, &mut wco);
        let _ = mn_cnc::grbl::classify(l, &mut wco);
        let _ = mn_cnc::grbl::prepare(l);
    });
}
