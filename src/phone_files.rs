//! A program file chosen on a phone for a CNC or a laser machine (`POST /api/v1/work/machines/{id}/phone-file`). Nothing here starts anything: the job is always held, and a
//! job made this way is started, authorized or resumed only by a person at one of the applications of [`START_APPS`], never from a phone.
//!
//! The file is read with a short list of what it may hold, and anything else refuses the whole file. This comes before the checks every job of the machine gets (travel or bed,
//! spindle or power, feed), which still run.

/// The largest file a phone may send, in bytes.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// The most lines such a file may have.
pub const MAX_LINES: usize = 50_000;
/// The longest line, in characters.
pub const MAX_LINE_LEN: usize = 200;
/// The fastest feed word a file may carry, in its own unit.
const MAX_FEED: f64 = 30_000.0;
/// The longest dwell (`G4 P`) a CNC file may carry, in seconds.
const MAX_DWELL_S: f64 = 600.0;

/// The applications of the phones: their logins make no CNC or laser job except through the route of the files.
pub const PHONE_APPS: [&str; 3] = ["android", "ios", "watch"];
/// The applications whose logins may authorize, start or resume a job that came from a phone. A program token and a login with no application are not among them.
pub const START_APPS: [&str; 4] = ["studio", "hmi", "phoenix-cnc", "phoenix-laser"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cnc,
    Laser,
}

impl Kind {
    pub fn of(plugin: &str) -> Option<Kind> {
        match plugin {
            "cnc" => Some(Kind::Cnc),
            "laser" => Some(Kind::Laser),
            _ => None,
        }
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Kind::Cnc => &["nc", "ngc", "gcode", "gc", "tap"],
            Kind::Laser => &["nc", "ngc", "gcode", "gc"],
        }
    }

    fn letters(self) -> &'static str {
        match self {
            Kind::Cnc => "GMNXYZIJRFSP",
            Kind::Laser => "GMNXYIJRFS",
        }
    }

    /// Whether a `G` word, in tenths (`G38.2` is 382), may be in the file.
    fn g_allowed(self, tenths: i64) -> bool {
        // only the first work offset (G54): the server does not know the others, so it could not check the travel against them
        let both = [0, 10, 20, 30, 170, 200, 210, 400, 540, 900, 910, 940];
        both.contains(&tenths) || (self == Kind::Cnc && [40, 490, 800].contains(&tenths))
    }

    fn m_allowed(self, tenths: i64) -> bool {
        let both = [20, 30, 40, 50, 70, 80, 90, 300];
        both.contains(&tenths) || (self == Kind::Cnc && [0, 10].contains(&tenths))
    }
}

/// Whether the name of the file is one a phone may send to a machine of this kind.
fn check_name(kind: Kind, name: &str) -> Result<(), String> {
    if !crate::apps::valid_label(name, 80) || name.contains(['/', '\\']) {
        return Err("the name of the file is not a plain file name of 1 to 80 characters".into());
    }
    let known = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && kind
                .extensions()
                .contains(&ext.to_ascii_lowercase().as_str())
    });
    if !known {
        return Err(format!(
            "the file has to end in one of: .{}",
            kind.extensions().join(", .")
        ));
    }
    Ok(())
}

/// The code of a line without its comments.
fn code_of(line: &str, n: usize) -> Result<String, String> {
    let mut out = String::new();
    let mut open = false;
    for c in line.chars() {
        match c {
            '(' if open => return Err(format!("line {n}: a comment inside a comment")),
            '(' => open = true,
            ')' if !open => return Err(format!("line {n}: a comment is closed and was not open")),
            ')' => open = false,
            ';' if !open => break,
            _ if open => {}
            c => out.push(c),
        }
    }
    if open {
        return Err(format!("line {n}: a comment in parentheses is not closed"));
    }
    Ok(out)
}

/// The words of a line: a letter with its number right after it. Anything else (variables, expressions, subprograms, block delete, settings) refuses the file.
fn words_of(code: &str, n: usize) -> Result<Vec<(char, f64)>, String> {
    let mut chars = code.chars().peekable();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        if c == ' ' || c == '\t' {
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return Err(format!("line {n}: `{c}` is not part of a word of G-code"));
        }
        let mut text = String::new();
        while let Some(&d) = chars.peek() {
            if d.is_ascii_digit() || matches!(d, '+' | '-' | '.') {
                text.push(d);
                chars.next();
            } else {
                break;
            }
        }
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => out.push((c.to_ascii_uppercase(), v)),
            _ => {
                return Err(format!(
                    "line {n}: the word {} has no number",
                    c.to_ascii_uppercase()
                ))
            }
        }
    }
    Ok(out)
}

/// Checks the name, the size and the content of a file for a machine of this kind. The error says why the file is refused.
pub fn check(kind: Kind, name: &str, text: &str) -> Result<(), String> {
    check_name(kind, name)?;
    if text.len() > MAX_BYTES {
        return Err(format!("the file is larger than {MAX_BYTES} bytes"));
    }
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        let plain = match b {
            b'\n' | b'\t' => true,
            // a lone carriage return would hide a second line from this reading
            b'\r' => bytes.get(i + 1) == Some(&b'\n'),
            // the real-time commands of a controller act even from inside a comment
            b'!' | b'~' | b'?' => false,
            other => (0x20..0x7f).contains(&other),
        };
        if !plain {
            return Err(format!(
                "the file holds a byte that is not plain G-code (byte {})",
                i + 1
            ));
        }
    }
    let mut moves = false;
    let mut ended = false;
    for (index, line) in text.lines().enumerate() {
        let n = index + 1;
        if n > MAX_LINES {
            return Err(format!("the file has more than {MAX_LINES} lines"));
        }
        if line.len() > MAX_LINE_LEN {
            return Err(format!("line {n}: longer than {MAX_LINE_LEN} characters"));
        }
        let code = code_of(line, n)?;
        let code = code.trim();
        if code.is_empty() || code == "%" {
            continue;
        }
        if ended {
            return Err(format!("line {n}: code after the end of the program"));
        }
        let words = words_of(code, n)?;
        let mut dwell = false;
        for &(letter, v) in &words {
            if !kind.letters().contains(letter) {
                return Err(format!(
                    "line {n}: the word {letter} is not taken from a phone"
                ));
            }
            let tenths = (v * 10.0).round() as i64;
            let exact = (v * 10.0 - tenths as f64).abs() < 1e-6;
            match letter {
                'G' if !(exact && kind.g_allowed(tenths)) => {
                    return Err(format!("line {n}: G{v} is not taken from a phone"))
                }
                'G' => dwell |= tenths == 40,
                'M' if !(exact && kind.m_allowed(tenths)) => {
                    return Err(format!("line {n}: M{v} is not taken from a phone"))
                }
                'M' => ended |= tenths == 20 || tenths == 300,
                'F' if !(v > 0.0 && v <= MAX_FEED) => {
                    return Err(format!(
                        "line {n}: the feed is not above 0 and up to {MAX_FEED}"
                    ))
                }
                'S' if v < 0.0 => return Err(format!("line {n}: S cannot be negative")),
                'X' | 'Y' | 'Z' => moves = true,
                _ => {}
            }
        }
        for &(letter, v) in &words {
            if letter == 'P' && !(dwell && (0.0..=MAX_DWELL_S).contains(&v)) {
                return Err(format!(
                    "line {n}: P is taken only as a dwell of G4, up to {MAX_DWELL_S} seconds"
                ));
            }
        }
    }
    if !moves {
        return Err("the file has no move".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CNC: &str =
        "%\n(part)\nG21 G90 G17\nM3 S8000\nG0 X1 Y1 Z5\nG1 Z-1 F100 ; down\nG4 P1\nM5\nM30\n%\n";
    const LASER: &str = "G21\r\nG90\r\nM4 S100\r\nG1 X10 Y10 F600\r\nM5\r\n";

    #[test]
    fn a_plain_program_is_taken() {
        assert_eq!(check(Kind::Cnc, "part.nc", CNC), Ok(()));
        assert_eq!(check(Kind::Cnc, "PART.TAP", CNC), Ok(()));
        assert_eq!(check(Kind::Laser, "logo.gcode", LASER), Ok(()));
    }

    #[test]
    fn the_name_has_to_be_a_program_of_the_kind() {
        for name in [
            "part", "part.exe", "part.stl", ".nc", "a/b.nc", "a\\b.nc", "",
        ] {
            assert!(check(Kind::Cnc, name, CNC).is_err(), "{name}");
        }
        assert!(check(Kind::Laser, "logo.tap", LASER).is_err());
    }

    #[test]
    fn what_is_not_on_the_list_refuses_the_whole_file() {
        for line in [
            "$H",
            "$X",
            "G28",
            "G30",
            "G92 X0",
            "G10 L2 P1 X0",
            "G53 G0 X0",
            "G55",
            "G38.2 Z-5",
            "G81 X1 Z-1 R1 F10",
            "M6 T1",
            "T1",
            "M98 P10",
            "#1=2",
            "X[1+2]",
            "O100",
            "/G0 X1",
            "G0 A10",
            "X 10",
            "G1 X1 F0",
            "G1 X1 F999999",
            "S-1",
            "G0 X1 P5",
            "G4 P9999",
            "G0 X1 !",
            "(stop ~ here)",
            "G0 X1 ?",
            "(open",
            "G0 X1\u{18}",
            "G0 X1\rM3",
            "G0 X1 \u{e9}",
            "\u{feff}G0 X1",
            "M30\nG0 X1",
        ] {
            let text = format!("G21\n{line}\nG0 X2\n");
            assert!(check(Kind::Cnc, "a.nc", &text).is_err(), "{line:?}");
        }
        // what a laser never takes from a phone: Z, a dwell (it would burn in place) and a pause with the program held
        for line in ["G0 Z5", "G4 P1", "M0", "M1", "$32=0", "G28", "M106 S255"] {
            let text = format!("G21\n{line}\nG0 X2\n");
            assert!(check(Kind::Laser, "a.nc", &text).is_err(), "{line:?}");
        }
    }

    #[test]
    fn the_size_and_the_shape_are_held() {
        assert!(check(Kind::Cnc, "a.nc", "").is_err());
        assert!(check(Kind::Cnc, "a.nc", "(only a comment)\n").is_err());
        assert!(check(Kind::Cnc, "a.nc", &"G0 X1\n".repeat(MAX_LINES + 1)).is_err());
        assert!(check(
            Kind::Cnc,
            "a.nc",
            &format!("G0 X1 ({})\n", "a".repeat(MAX_LINE_LEN))
        )
        .is_err());
        assert!(check(Kind::Cnc, "a.nc", &"G0 X1\n".repeat(MAX_BYTES / 6 + 1)).is_err());
    }
}
