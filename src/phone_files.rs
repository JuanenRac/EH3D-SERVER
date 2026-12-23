// =============================================================================
// EH3D-SERVER - src/phone_files.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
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
/// The deepest peck (`G83 Q`) a CNC file may carry, in the units of the file.
const MAX_PECK_MM: f64 = 100.0;

/// The applications of the phones: their logins make no CNC or laser job except through the route of the files.
pub const PHONE_APPS: [&str; 3] = ["android", "ios", "watch"];
/// The applications whose logins may authorize, start or resume a job that came from a phone. A program token and a login with no application are not among them.
pub const START_APPS: [&str; 4] = ["studio", "hmi", "phoenix-cnc", "phoenix-laser"];

/// Who is asking, as the server knows it, never as the client says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Client {
    /// The token of a program.
    Program,
    /// A login made with the key of a registered station: the application is the one the station was registered as.
    Station(String),
    /// Any other login of a person, with the application it named (empty for none).
    Unbound(String),
}

impl Client {
    /// Tells the client of a request apart from the login of its token.
    pub fn of(auth: &crate::auth::Auth, who: &crate::auth::Identity, token: &str) -> Client {
        if who.is_token {
            return Client::Program;
        }
        if let Some(app) = auth.station_app_of(token) {
            return Client::Station(app);
        }
        Client::Unbound(auth.app_of(token).unwrap_or_default())
    }

    /// Whether the request is taken to come from a phone. A login that names a phone is one; with `auth_start_needs_station` on, so is any login that was not made at
    /// a registered station, whatever application it names: a phone that says `studio` is still a phone.
    pub fn is_phone(&self, needs_station: bool) -> bool {
        match self {
            Client::Program => false,
            Client::Station(app) => PHONE_APPS.contains(&app.as_str()),
            Client::Unbound(app) => needs_station || PHONE_APPS.contains(&app.as_str()),
        }
    }

    /// Whether the request may authorize, start or resume a job that came from a phone: a login at Studio or at a panel, which with `auth_start_needs_station` on
    /// means a login made at a registered station of one of the [`START_APPS`].
    pub fn may_release(&self, needs_station: bool) -> bool {
        match self {
            Client::Program => false,
            Client::Station(app) => START_APPS.contains(&app.as_str()),
            Client::Unbound(app) => !needs_station && START_APPS.contains(&app.as_str()),
        }
    }
}

/// Whether a program token names a scope in its own list: a token without a list (all its role allows) does not set a machine going. A login of a person always
/// passes (its role was checked already).
pub fn explicit_scope(who: &crate::auth::Identity, scope: &str) -> bool {
    !who.is_token
        || who
            .scopes
            .as_ref()
            .is_some_and(|list| list.iter().any(|s| s == scope))
}

/// The hold-to-run button of a phone: a jog or a test fire from a phone needs a hold that was asked for apart (`POST .../hold` with `"confirm": true`) and that the
/// phone keeps alive with a beat at least every `phone_deadman_ms`. The hold belongs to the login that asked for it and to one machine, and it ends at the latest
/// `phone_hold_max_s` after it was given. A hold that ends (no beat, released, or too old) while a move it allowed may still be going asks for that move to stop.
#[derive(Default)]
pub struct Holds {
    list: std::collections::HashMap<String, Hold>,
    /// A task of the server looks at the holds while there are any.
    watching: bool,
}

struct Hold {
    machine: String,
    /// The SHA-256 of the token of the login that asked for it.
    owner: String,
    beat_until: std::time::Instant,
    end: std::time::Instant,
    /// A move it allowed may still be going.
    moving: bool,
}

/// Why a hold does not allow a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldError {
    /// No hold was named, or it ended, or it is of another login or another machine.
    Missing,
}

/// The most holds kept at once (one per phone and machine is the usual case).
const MAX_HOLDS: usize = 256;

fn owner_of(token: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(token.as_bytes()))
}

impl Holds {
    /// Whether a watcher has to be started now (none is running); the one that gets `true` runs it.
    pub fn start_watch(&mut self) -> bool {
        !std::mem::replace(&mut self.watching, true)
    }

    /// The watcher stops when no hold is left; `true` when it has to stop.
    pub fn stop_watch_if_idle(&mut self) -> bool {
        if self.list.is_empty() {
            self.watching = false;
            return true;
        }
        false
    }

    /// Ends the holds that are no longer beaten or are too old, and gives the machines on which one of them allowed a move that may still be going.
    pub fn sweep(&mut self, now: std::time::Instant) -> Vec<String> {
        let mut stop = Vec::new();
        self.list.retain(|_, h| {
            let alive = now < h.beat_until && now < h.end;
            if !alive && h.moving {
                stop.push(h.machine.clone());
            }
            alive
        });
        stop
    }

    /// Gives a hold of `machine` to the login of `token`. A hold the login had on the machine is replaced.
    pub fn arm(
        &mut self,
        machine: &str,
        token: &str,
        beat: std::time::Duration,
        longest: std::time::Duration,
        now: std::time::Instant,
    ) -> Option<String> {
        let owner = owner_of(token);
        self.list
            .retain(|_, h| !(h.machine == machine && h.owner == owner));
        if self.list.len() >= MAX_HOLDS {
            return None;
        }
        let id = {
            use rand::RngCore;
            let mut bytes = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut bytes);
            format!("hold-{}", hex::encode(bytes))
        };
        self.list.insert(
            id.clone(),
            Hold {
                machine: machine.to_string(),
                owner,
                beat_until: now + beat,
                end: now + longest,
                moving: false,
            },
        );
        Some(id)
    }

    fn find(
        &mut self,
        id: &str,
        machine: &str,
        token: &str,
        now: std::time::Instant,
    ) -> Option<&mut Hold> {
        let owner = owner_of(token);
        self.list.get_mut(id).filter(|h| {
            h.machine == machine && h.owner == owner && now < h.beat_until && now < h.end
        })
    }

    /// A beat of the button: the hold lives `beat` longer (never past its end).
    pub fn beat(
        &mut self,
        id: &str,
        machine: &str,
        token: &str,
        beat: std::time::Duration,
        now: std::time::Instant,
    ) -> Result<(), HoldError> {
        let h = self
            .find(id, machine, token, now)
            .ok_or(HoldError::Missing)?;
        h.beat_until = (now + beat).min(h.end);
        Ok(())
    }

    /// The hold allows one move now: it has to be alive, of this login and of this machine. The move is marked as one that may still be going.
    pub fn allow(
        &mut self,
        id: &str,
        machine: &str,
        token: &str,
        now: std::time::Instant,
    ) -> Result<(), HoldError> {
        let h = self
            .find(id, machine, token, now)
            .ok_or(HoldError::Missing)?;
        h.moving = true;
        Ok(())
    }

    /// The move the hold allowed is over (the machine answered that it is done).
    pub fn settled(&mut self, id: &str) {
        if let Some(h) = self.list.get_mut(id) {
            h.moving = false;
        }
    }

    /// Whether the hold is still alive for this login and machine.
    pub fn alive(&mut self, id: &str, machine: &str, token: &str, now: std::time::Instant) -> bool {
        self.find(id, machine, token, now).is_some()
    }

    /// Every hold of the login of `token` ends. Gives the machines on which one of them allowed a move that may still be going.
    pub fn release_owner(&mut self, token: &str) -> Vec<String> {
        let owner = owner_of(token);
        let mut stop = Vec::new();
        self.list.retain(|_, h| {
            let mine = h.owner == owner;
            if mine && h.moving {
                stop.push(h.machine.clone());
            }
            !mine
        });
        stop
    }

    /// The finger left the button: the hold ends. Whether a move it allowed may still be going (the caller stops the machine then).
    pub fn release(&mut self, id: &str, machine: &str, token: &str) -> Result<bool, HoldError> {
        let owner = owner_of(token);
        match self.list.get(id) {
            Some(h) if h.machine == machine && h.owner == owner => {}
            _ => return Err(HoldError::Missing),
        }
        Ok(self.list.remove(id).is_some_and(|h| h.moving))
    }
}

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
            Kind::Cnc => "GMNXYZIJRFSPQ",
            Kind::Laser => "GMNXYIJRFS",
        }
    }

    /// Whether a `G` word, in tenths (`G38.2` is 382), may be in the file.
    fn g_allowed(self, tenths: i64) -> bool {
        // only the first work offset (G54): the server does not know the others, so it could not check the travel against them
        let both = [0, 10, 20, 30, 170, 200, 210, 400, 540, 900, 910, 940];
        // the planes G18 and G19 only turn the arcs: the reading of a CNC job follows the straight moves and refuses an arc outside the XY plane
        // the drilling cycles G81, G82 and G83 (with G98 and G99) are taken for a CNC only: its reading follows each hole and judges it against the travel
        both.contains(&tenths)
            || (self == Kind::Cnc
                && [40, 180, 190, 490, 800, 810, 820, 830, 980, 990].contains(&tenths))
    }

    fn m_allowed(self, tenths: i64) -> bool {
        let both = [20, 30, 40, 50, 70, 80, 90, 300];
        both.contains(&tenths) || (self == Kind::Cnc && [0, 10].contains(&tenths))
    }
}

/// Why a word that is not on the list is not taken, in the words of the person who sent the file. The reasons are the ones that hold for the checks of a job: what the
/// server cannot follow when it reads the travel (a zero that is shifted, a move to a stored place, a cycle that moves by itself) is never let in from a phone.
fn why_not(kind: Kind, letter: char, tenths: i64) -> &'static str {
    match (letter, tenths) {
        ('G', 280 | 300) => "it goes to a place the controller stored, which the server cannot follow",
        ('G', 100 | 920..=929) => "it shifts the zero of the coordinates, where the server cannot check the travel",
        ('G', 530 | 550..=590) => "a work offset other than G54 is not known to the server, so the travel could not be checked",
        ('G', 380..=389) => "a probe move stops where the machine finds something, which the server cannot follow",
        ('G', 410 | 420 | 430 | 490) if kind == Kind::Cnc => "the compensation of the cutter changes the path, which the server cannot follow",
        ('G', 730 | 810..=899) if kind == Kind::Cnc => "a canned cycle other than the drilling cycles G81, G82 and G83 moves by itself and is not judged by the server",
        ('G', 730 | 810..=899) => "a canned cycle moves by itself and is not judged by the server",
        ('M', 60) => "a tool change needs a person at the machine and is not taken from a phone",
        ('M', 980 | 990) => "a subprogram is not read by the server",
        _ if kind == Kind::Laser => "it is not part of the short list of a laser file",
        _ => "it is not part of the short list of a CNC file",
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

/// What a machine adds to the short list of a CNC file because its settings give the server what it needs to judge it: the work systems G55 to G59 with an origin,
/// G28 and G30 with a reference place, and G41/G42 (`D`) and G43 (`H`) with the tools of its table. A machine with nothing set adds nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extras {
    /// The `G` words, in tenths, that are taken besides the short list.
    pub g: Vec<i64>,
    /// The word `D` (the tool of `G41` and `G42`) is taken.
    pub d: bool,
    /// The word `H` (the tool of `G43`) is taken.
    pub h: bool,
}

/// Checks the name, the size and the content of a file for a machine of this kind. The error says why the file is refused.
pub fn check(kind: Kind, name: &str, text: &str) -> Result<(), String> {
    check_with(kind, name, text, &Extras::default())
}

/// Like [`check`], with what the settings of the machine add to the list of a CNC file (see [`Extras`]; a laser takes none).
pub fn check_with(kind: Kind, name: &str, text: &str, extras: &Extras) -> Result<(), String> {
    let extras = if kind == Kind::Cnc {
        extras.clone()
    } else {
        Extras::default()
    };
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
        let (mut dwell, mut peck) = (false, false);
        let (mut comp, mut length) = (false, false);
        for &(letter, v) in &words {
            if !(kind.letters().contains(letter)
                || (letter == 'D' && extras.d)
                || (letter == 'H' && extras.h))
            {
                return Err(format!(
                    "line {n}: the word {letter} is not taken from a phone{}",
                    if letter == 'T' {
                        ": a tool is chosen by a person at the machine, not by a file from a phone"
                    } else {
                        ""
                    }
                ));
            }
            let tenths = (v * 10.0).round() as i64;
            let exact = (v * 10.0 - tenths as f64).abs() < 1e-6;
            match letter {
                'G' if !(exact && (kind.g_allowed(tenths) || extras.g.contains(&tenths))) => {
                    return Err(format!(
                        "line {n}: G{v} is not taken from a phone: {}",
                        why_not(kind, 'G', tenths)
                    ))
                }
                'G' => {
                    comp |= tenths == 410 || tenths == 420;
                    length |= tenths == 430;
                    // P is a dwell of G4 or of G82, and Q a peck of G83
                    dwell |= tenths == 40 || tenths == 820;
                    peck |= tenths == 830;
                }
                'M' if !(exact && kind.m_allowed(tenths)) => {
                    return Err(format!(
                        "line {n}: M{v} is not taken from a phone: {}",
                        why_not(kind, 'M', tenths)
                    ))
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
        // a radius or a length is never made up: the code names its tool on its own line
        for (needs, word, code) in [(comp, 'D', "G41 or G42"), (length, 'H', "G43")] {
            if needs && !words.iter().any(|w| w.0 == word) {
                return Err(format!(
                    "line {n}: {code} needs {word}, the tool number of the table of the machine"
                ));
            }
        }
        for &(letter, v) in &words {
            // D names the tool of the table for G41 and G42, H for G43: a whole number of the table, and on the line of its code only
            if (letter == 'D' && !comp)
                || (letter == 'H' && !length)
                || (matches!(letter, 'D' | 'H')
                    && !(v.fract() == 0.0 && (1.0..=999.0).contains(&v)))
            {
                return Err(format!(
                    "line {n}: {letter} is taken only as the tool number (1 to 999) of {}",
                    if letter == 'D' { "G41 or G42" } else { "G43" }
                ));
            }
            if letter == 'P' && !(dwell && (0.0..=MAX_DWELL_S).contains(&v)) {
                return Err(format!(
                    "line {n}: P is taken only as a dwell of G4 or G82, up to {MAX_DWELL_S} seconds"
                ));
            }
            if letter == 'Q' && !(peck && v > 0.0 && v <= MAX_PECK_MM) {
                return Err(format!(
                    "line {n}: Q is taken only as the peck of G83, above 0 and up to {MAX_PECK_MM}"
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
            "G84 X1 Z-1 R1 F10",
            "G73 X1 Z-1 R1 Q1 F10",
            "G81 X1 Z-1 R1 Q1 F10",
            "G82 X1 Z-1 R1 P9999 F10",
            "G83 X1 Z-1 R1 F10 Q0",
            "G83 X1 Z-1 R1 F10 Q101",
            "G0 X1 Q1",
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
    fn a_refusal_says_why_in_the_words_of_the_file() {
        let why = |kind: Kind, line: &str| {
            check(kind, "a.nc", &format!("G21\n{line}\nG0 X2\n")).unwrap_err()
        };
        assert!(why(Kind::Cnc, "G28").contains("stored"));
        assert!(why(Kind::Cnc, "G92 X0").contains("shifts the zero"));
        assert!(why(Kind::Cnc, "G10 L2 P1 X0").contains("shifts the zero"));
        assert!(why(Kind::Cnc, "G55").contains("G54"));
        assert!(why(Kind::Cnc, "G59").contains("G54"));
        assert!(why(Kind::Cnc, "G38.2 Z-5").contains("probe"));
        assert!(why(Kind::Cnc, "G84 X1 Z-1 R1 F10").contains("other than the drilling cycles"));
        assert!(why(Kind::Laser, "G81 X1 R1").contains("canned cycle"));
        assert!(why(Kind::Cnc, "G41 D1").contains("cutter"));
        assert!(why(Kind::Cnc, "M6").contains("tool change"));
        assert!(why(Kind::Cnc, "T2").contains("tool"));
        assert!(why(Kind::Cnc, "M98 P10").contains("subprogram"));
        assert!(why(Kind::Laser, "G92 X0").contains("shifts the zero"));
        assert!(why(Kind::Laser, "G41").contains("laser"));
    }

    #[test]
    fn the_drilling_cycles_are_taken_for_a_cnc_only() {
        let text = "G21 G90 G17\nG0 X0 Y0 Z5\nG98\nG81 X1 Y1 Z-2 R1 F100\nX2 Y2\nG82 X3 Y3 Z-2 R1 P1\nG99\nG83 X4 Y4 Z-3 R1 Q1\nG80\nM30\n";
        assert_eq!(check(Kind::Cnc, "a.nc", text), Ok(()));
        assert!(check(Kind::Laser, "a.nc", text).is_err());
        // the other cycles and a peck that is not one are not
        for line in ["G73 X1 Z-3 R1 Q1", "G85 X1 Z-3 R1", "G89 X1 Z-3 R1 P1"] {
            assert!(
                check(Kind::Cnc, "a.nc", &format!("G21\n{line}\nG0 X2\n")).is_err(),
                "{line}"
            );
        }
    }

    #[test]
    fn what_the_machine_can_judge_is_added_to_the_list_and_nothing_else() {
        let all = Extras {
            g: vec![550, 590, 280, 300, 410, 420, 430],
            d: true,
            h: true,
        };
        let ok = |line: &str| check_with(Kind::Cnc, "a.nc", &format!("G21\n{line}\nG0 X2\n"), &all);
        for line in [
            "G55",
            "G59 G0 X1",
            "G28",
            "G30 Z0",
            "G41 D1",
            "G42 D12 G1 X5 F100",
            "G43 H3 Z5",
            "G40",
            "G49",
        ] {
            assert_eq!(ok(line), Ok(()), "{line}");
            // the machine that adds nothing refuses the same line
            assert!(
                check(Kind::Cnc, "a.nc", &format!("G21\n{line}\nG0 X2\n")).is_err()
                    == !matches!(line, "G40" | "G49"),
                "{line}"
            );
        }
        // what is not added stays refused, and D and H are tool numbers of their own codes
        for line in [
            "G56",
            "G28.1",
            "G30.1",
            "G53 G0 X1",
            "G92 X0",
            "G10 L2 P1 X0",
            "G43.1 Z1",
            "G44",
            "G41.1 D1",
            "G41",
            "G41 D0",
            "G41 D1.5",
            "G41 D1000",
            "G0 X1 D1",
            "G43",
            "G43 H0",
            "G0 X1 H1",
            "G42 H1",
            "G43 D1",
            "T1",
            "M6",
        ] {
            assert!(ok(line).is_err(), "{line}");
        }
        // a machine that adds only the origins takes no D or H, and a laser takes nothing of this
        let only = Extras {
            g: vec![550],
            d: false,
            h: false,
        };
        assert!(check_with(Kind::Cnc, "a.nc", "G55\nG0 X1\n", &only).is_ok());
        assert!(check_with(Kind::Cnc, "a.nc", "G41 D1\nG0 X1\n", &only).is_err());
        assert!(check_with(Kind::Laser, "a.nc", "G21\nG55\nG0 X1\n", &all).is_err());
    }

    #[test]
    fn the_planes_of_the_arcs_are_taken_for_a_cnc_only() {
        for plane in ["G18", "G19"] {
            let text = format!("G21\n{plane}\nG0 X1\nG17\nG0 X2\n");
            assert_eq!(check(Kind::Cnc, "a.nc", &text), Ok(()), "{plane}");
            assert!(check(Kind::Laser, "a.nc", &text).is_err(), "{plane}");
        }
        // a plane that does not exist is not one
        assert!(check(Kind::Cnc, "a.nc", "G17.1\nG0 X1\n").is_err());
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
