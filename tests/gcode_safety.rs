// =============================================================================
// EH3D-SERVER - tests/gcode_safety.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What a G-code program must not get past: the server refuses, with the reason, whatever the controller or the printer would read differently from the way the server read it.
//! Everything here is the reading of text; no machine is involved.

use eh3d_server::cam::{CamConfig, CamEngine};
use eh3d_server::gcode::{self, Entry};
use eh3d_server::laser::{self, LaserConfig, Limits};
use eh3d_server::printer3d::{scan_program, PrinterConfig};
use serde_json::json;

/// A GRBL job of this text is refused as `bad_gcode`, and the reason holds `why`.
fn refused(text: &str, why: &str) {
    match gcode::parse(text, 0, false) {
        Ok(p) => panic!("{text:?} was accepted: {:?}", p.entries),
        Err(e) => {
            assert_eq!(e.code, "bad_gcode", "{text:?}: {}", e.detail);
            assert!(e.detail.contains(why), "{text:?}: {}", e.detail);
        }
    }
}

fn entry(text: &str) -> Entry {
    Entry {
        raw: 0,
        text: text.into(),
    }
}

/// The rules that `verify` of the CAM worker finds in a program, with limits of 1000 mm/min and 10000 turns.
fn verify_rules(text: &str) -> Vec<String> {
    let cfg = CamConfig {
        max_feed: 1_000.0,
        max_rpm: 10_000.0,
        ..CamConfig::default()
    };
    let made = CamEngine::default()
        .prepare("w1", &cfg, &json!({"kind": "verify", "text": text}))
        .unwrap();
    made.view["result"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["rule"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn spaces_inside_a_number_do_not_hide_it() {
    assert_eq!(gcode::words("S3 000"), [('S', 3000.0)]);
    assert_eq!(gcode::words("F1 0 000"), [('F', 10000.0)]);
    let rules = verify_rules("G21 G90\nM3 S3 0000\nG1 X5 F5 000\nM5\nM2\n");
    for want in ["rpm_over_limit", "feed_over_limit"] {
        assert!(rules.iter().any(|r| r == want), "{want} in {rules:?}");
    }
    // what a job asks of the spindle of its machine is read the same way
    let read = gcode::read(&[entry("M3 S3 0000"), entry("G1 X5 F5 000")], 3_000.0);
    assert_eq!((read.max_rpm, read.max_feed_mm_min), (30_000.0, 5_000.0));
}

#[test]
fn the_unit_of_a_line_counts_for_all_of_it() {
    // F100 G20 is 100 in/min, wherever the G20 stands
    let read = gcode::read(&[entry("G1 X1 F100 G20")], 3_000.0);
    assert!((read.max_feed_mm_min - 2540.0).abs() < 1e-9, "{read:?}");
    assert!((read.points[0].0 - 25.4).abs() < 1e-9, "{read:?}");
    // the verification judges inches as millimetres
    let rules = verify_rules("G20 G90\nM3 S100\nG1 X1 F100\nM5\nM2\n");
    assert!(rules.iter().any(|r| r == "feed_over_limit"), "{rules:?}");
    // the feed of a jog is a feed too
    let read = gcode::read(&[entry("$J=G91 X1 F5 000")], 3_000.0);
    assert_eq!(read.max_feed_mm_min, 5_000.0);
}

#[test]
fn a_rapid_that_does_not_name_its_motion_is_still_seen_going_down() {
    let rules = verify_rules("G21 G90\nG0 Z2\nM3 S100\nZ-1\nM5\nM2\n");
    assert!(
        rules.iter().any(|r| r == "rapid_into_material"),
        "{rules:?}"
    );
    let rules = verify_rules("G21 G90\nG1 X5 F100\nX9\nM2\n");
    assert!(
        rules.iter().any(|r| r == "cut_with_spindle_off"),
        "{rules:?}"
    );
}

#[test]
fn a_command_of_the_controller_is_refused_wherever_it_stands() {
    for text in [
        "G0 X1 !",
        "G0 X1 ?",
        "G1 ~X1 F10",
        "G0 X1 $H",
        "N1 $RST=*",
        "G0 X1\u{18}",
        "G1 X1\u{e9}0 F10",
        "G0\u{85}X1",
        "/G0 X1",
    ] {
        refused(text, "line 1");
    }
    // what is only a comment is not sent, so it may say what it likes
    let p = gcode::parse(
        "\u{feff}(change the tool! 50% ~ $ ?)\nG21 ; ready? \u{e9}\nG0 X1\nM30\n%\n",
        0,
        false,
    )
    .unwrap();
    let sent: Vec<&str> = p.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(sent, ["G21", "G0 X1", "M30"]);
}

#[test]
fn the_wipe_of_the_memory_is_refused_however_it_is_spelled() {
    for text in [
        "$ RST=$",
        "$R ST=#",
        "$ r s t = $",
        "$H $RST=$",
        "$J=G91 X1 $H",
    ] {
        let e = gcode::parse_with(text, 0, false, true);
        assert!(e.is_err(), "{text:?} was accepted: {e:?}");
    }
    assert!(gcode::parse_with("$$\n$H\n$J=G91 X1 F10\n", 0, false, true).is_ok());
    // a homing written with blanks still takes the position away
    assert!(gcode::resume_point("G0 X1 Y1 Z1\n$ H\n", 2).is_err());
}

#[test]
fn a_line_the_controller_would_not_read_the_same_way_is_refused() {
    for (text, why) in [
        ("G1 X1..5 F100", "word-number-invalid"),
        ("G1 X1 F100 #1", "character-ignored"),
        ("G1 X1) F100", "character-ignored"),
        ("M3 S1000 S30000", "word-repeated"),
        ("G0 G1 X1", "word-repeated"),
        ("G93\nG1 X1 F2", "feed-mode-unsupported"),
        ("G95", "feed-mode-unsupported"),
        ("M3 S-100", "negative-spindle"),
        ("G1 X1 F-5", "negative-feed"),
        ("G81 X1 Z-1 R1 F10", "canned-cycle-unsupported"),
        ("G41 D1", "cutter-compensation-unsupported"),
        ("M3.5", "unknown-m-code"),
        ("G1 X1 E5 F10", "unknown-word"),
        ("G0 X1 (a note M5", "not closed"),
        ("M3 S1000 ; on\rM5", "carriage return"),
        ("G0 X1\nM30\nM3 S1000", "after the end"),
    ] {
        refused(text, why);
    }
    // lines ending the way Windows ends them are lines like any other
    assert!(gcode::parse("G0 X1\r\nM30\r\n", 0, false).is_ok());
}

#[test]
fn the_turns_are_cut_however_the_number_is_written() {
    assert_eq!(gcode::cut_speed("M3 S 30000", 24_000.0), "M3 S24000");
    assert_eq!(gcode::cut_speed("M3 S3 0000", 24_000.0), "M3 S24000");
    assert_eq!(gcode::cut_speed("S+30000 M3", 24_000.0), "S24000 M3");
    assert_eq!(gcode::cut_speed("M3 S 12000 X1", 24_000.0), "M3 S 12000 X1");
}

#[test]
fn a_printer_program_is_judged_as_the_firmware_reads_it() {
    let cfg = PrinterConfig::default();
    for text in [
        "F999999\nG1 X1\n",
        "G2 X1 Y1 I1 F999999\n",
        "M109 R999\n",
        "M190 R999\n",
        "M303 E0 S999 C8\n",
        "M104 S100 S999\n",
        "M104 (S999) S100\n",
        "M104 S100 (S999)\n",
        "M 104 S999\n",
        "M104 S1..0\n",
        "M117 ready ; x\rM104 S999\n",
        "; a note\rM104 S999\n",
        "M28 other.gco\n",
        "M29\n",
    ] {
        assert!(scan_program(text, &cfg).is_err(), "{text:?} was accepted");
    }
    let small = PrinterConfig {
        bed: [Some(200.0); 3],
        ..PrinterConfig::default()
    };
    assert!(scan_program("G2 X5000 Y1 I1 F600\n", &small).is_err());
    // what slicers write goes on being taken
    let usual = "M117 Hello! (50%) M104 S999 ?\nG28 X Y\nG1 X1 Y1 E0.5 F600 ; to the start (outer)!\nSET_PRESSURE_ADVANCE ADVANCE=0.04\nM862.6 P\"Input shaper\"\nEXCLUDE_OBJECT_START NAME=part_1\nM104 S200\nM109 R200\nM84\n";
    scan_program(usual, &cfg).unwrap();
}

#[test]
fn a_laser_program_is_not_cut_short_or_read_twice_in_silence() {
    let limits = Limits::of(&LaserConfig::default());
    for text in [
        "M4 S100\nG1 X10 F600\nM2\nG1 X20\n",
        "G1 X1 F99999999 F100\n",
        "M3 M5\n",
        "G0 G1 X1 F100\n",
        "G0 X1 (a note M5\n",
        "M3 S10 ; on\rM5\n",
    ] {
        let read = laser::analyze(text, &limits, (0.0, 0.0), 100.0);
        assert!(read.is_err(), "{text:?} was accepted: {read:?}");
    }
}

#[test]
fn a_printer_program_that_shifts_the_zero_or_swings_out_of_the_bed_is_refused() {
    let cfg = PrinterConfig {
        bed: [Some(200.0), Some(200.0), Some(200.0)],
        ..PrinterConfig::default()
    };
    let code = |text: &str| scan_program(text, &cfg).unwrap_err().code;
    // a position set for X, Y or Z moves the frame the limits are read in; the extruder is no axis of it
    for text in ["G92 X0\n", "G92 Z-50\nG1 Z0 F600\n", "G92\n", "G92 X0 E0\n"] {
        assert_eq!(code(text), "bad_gcode", "{text:?}");
    }
    assert!(scan_program("G92 E0\nG1 X10 E1 F600\nG92 E0\n", &cfg).is_ok());
    // arcs: the plane, and the swing of the arc between its ends
    assert_eq!(code("G18\nG2 X10 Z10 I5\n"), "bad_gcode");
    assert_eq!(code("G19\nG3 Y10 Z10 J5\n"), "bad_gcode");
    assert!(scan_program("G18\nG1 X10 F600\nG17\nG1 X20 F600\n", &cfg).is_ok());
    // an arc whose ends are inside and whose swing goes below zero
    assert_eq!(
        code("G1 X3 Y10 F600\nG3 X3 Y0 I0 J-5 F600\n"),
        "out_of_travel"
    );
    assert_eq!(
        code("G1 X100 Y100 F600\nG2 X100 Y100 R150 F600\n"),
        "bad_gcode"
    );
    assert!(scan_program("G1 X100 Y100 F600\nG2 X120 Y100 I10 J0 F600\n", &cfg).is_ok());
    // with no bed set the arcs are read as before
    let free = PrinterConfig::default();
    assert!(scan_program("G1 X3 Y10 F600\nG3 X3 Y0 I0 J-5 F600\n", &free).is_ok());
}

#[test]
fn the_macros_of_klipper_are_judged_where_they_can_be_and_counted() {
    let cfg = PrinterConfig::default();
    let code = |text: &str| scan_program(text, &cfg).unwrap_err().code;
    assert_eq!(
        code("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999\n"),
        "program_over_limit"
    );
    assert_eq!(
        code("set_heater_temperature heater=heater_bed target=500\n"),
        "program_over_limit"
    );
    assert_eq!(
        code("SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=500\n"),
        "program_over_limit"
    );
    assert_eq!(
        code("SET_HEATER_TEMPERATURE HEATER=my_heater TARGET=50\n"),
        "bad_gcode"
    );
    assert_eq!(
        code("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=hot\n"),
        "bad_gcode"
    );
    for name in [
        "EMERGENCY_STOP",
        "FIRMWARE_RESTART",
        "RESTART",
        "SHUTDOWN",
        "emergency_stop",
    ] {
        assert_eq!(code(&format!("{name}\n")), "bad_gcode", "{name}");
    }
    let text = "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200\nSET_HEATER_TEMPERATURE HEATER=extruder TARGET=0\nSTART_PRINT BED=60 EXTRUDER=200\nG1 X1 F600\nEND_PRINT\n";
    let scan = scan_program(text, &cfg).unwrap();
    assert_eq!(scan.macros, 4);
    assert_eq!(scan.max_hotend_c, 200.0);
    // numbered codes are no macros
    let plain = scan_program("G28\nM104 S200\nM84\nM862.6 P\"x\"\nT0\n", &cfg).unwrap();
    assert_eq!(plain.macros, 0);
}
