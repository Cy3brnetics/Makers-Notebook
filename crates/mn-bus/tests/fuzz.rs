//! Mutation fuzzing (see crates/mn-fuzz): the parsers must not panic,
//! hang or blow up on malformed input. `MN_FUZZ_ITERS` raises the count.

use mn_fuzz::Fuzz;


const DBC: &str = "VERSION \"\"\n\nNS_ :\n\nBS_:\n\nBU_: ECU GW\n\nBO_ 291 Engine: 8 ECU\n SG_ Rpm : 0|16@1+ (0.25,0) [0|16383.75] \"rpm\" GW\n SG_ Temp : 16|8@1- (1,-40) [-40|215] \"degC\" GW\n SG_ Gear m0 : 24|4@0+ (1,0) [0|15] \"\" GW\n\nBO_ 2147484672 Ext: 4 GW\n SG_ Flag : 7|1@0+ (1,0) [0|1] \"\" ECU\n\nCM_ SG_ 291 Rpm \"engine speed\";\nVAL_ 291 Gear 0 \"P\" 1 \"R\" 2 \"N\" ;\n";

#[test]
fn fuzz_dbc_and_decode() {
    Fuzz::new("dbc").seed(DBC).dict(["BO_ ", " SG_ ", "@0+", "@1-", "|", "(", ",", ")", "[", "]", "4294967295", "64|64", "63|1", "VAL_ "]).run_str(|t| {
        if let Ok(db) = mn_bus::dbc::parse(t) {
            for data in [&[][..], &[0xff; 8][..], &[0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0][..], &[0xff; 64][..]] {
                let _ = db.decode(291, false, data);
                let _ = db.decode(1024, true, data);
            }
        }
    });
}

#[test]
fn fuzz_slcan() {
    Fuzz::new("slcan").seeds(["t1238DEADBEEF00112233", "T1234567841122334", "r1230", "R123456780", "t7FF0"]).dict(["t", "T", "r", "R", "F", "8", "\r"]).run_str(|l| {
        let _ = mn_bus::can::slcan_decode(l);
    });
}
