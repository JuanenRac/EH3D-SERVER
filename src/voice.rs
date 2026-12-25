// =============================================================================
// EH3D-SERVER - src/voice.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The voice of the notices of a printer: the `speak` text of `GET /api/v1/printers/{id}/access` turned into a WAV by a program of this computer.
//!
//! The server holds no speech engine of its own and links no library for it. It runs the program that the person who installed the server named by its full path in
//! `server.cfg` (`voice_program`, never looked up in the search path), and only while the switch `voice_engine` is on (off by default). The text is the one the server wrote
//! itself (never text from a client), it goes to the standard input of the program, and the program writes a WAV to its standard output. The program is started with no
//! shell, with an empty environment, with the arguments of `voice_args` (`{lang}` is the language of the notice in lower case), under a time limit (`voice_timeout_s`) and a
//! limit on what it may write, and at most two run at once. What it writes must be a WAV, or it is refused.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::sync::Locked;

/// The longest text that is spoken, in characters (a notice is a few sentences).
pub const MAX_TEXT_CHARS: usize = 1_000;
/// The most bytes of audio that are taken from the program (about a minute of speech at 16 kHz, 16 bits, with room to spare).
pub const MAX_AUDIO_BYTES: usize = 4 * 1024 * 1024;
/// How many runs of the voice program may go on at the same time.
pub const MAX_PARALLEL: usize = 2;
/// The most runs of the engine one person may ask for in a minute (a notice that is kept does not count).
pub const MAX_RUNS_A_MINUTE: usize = 20;
const MINUTE: Duration = Duration::from_secs(60);
static ASKED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());

/// Notes one run for `who`; `false` when they have had their share of this minute.
fn count_run(who: &str) -> bool {
    let mut asked = ASKED.locked();
    asked.retain(|a| a.1.elapsed() < MINUTE);
    if asked.iter().filter(|a| a.0 == who).count() >= MAX_RUNS_A_MINUTE {
        return false;
    }
    asked.push((who.to_string(), Instant::now()));
    true
}

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// How long a notice that was spoken is given again without running the program.
const KEPT_FOR: Duration = Duration::from_secs(30);
/// The most spoken notices kept.
const MOST_KEPT: usize = 8;

/// What was asked of the program and the WAV it wrote.
type Spoken = (String, Instant, Vec<u8>);

static SPOKEN: Mutex<Vec<Spoken>> = Mutex::new(Vec::new());

/// Why a voice was not made.
#[derive(Debug, PartialEq)]
pub enum VoiceError {
    /// The switch `voice_engine` is off.
    Off,
    /// The switch is on but `voice_program` is not set.
    NotSet,
    /// As many runs as the server allows are going on.
    Busy,
    /// This person asked for too many runs in the last minute.
    TooMany,
    /// The program did not start, took too long, failed, or did not write a WAV.
    Failed(String),
}

/// A place taken among the runs that may go on at once; it is given back when it is dropped.
struct Place;

impl Place {
    fn take() -> Option<Place> {
        let before = RUNNING.fetch_add(1, Ordering::SeqCst);
        if before >= MAX_PARALLEL {
            RUNNING.fetch_sub(1, Ordering::SeqCst);
            None
        } else {
            Some(Place)
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The arguments of the program: the words of `voice_args` with `{lang}` replaced by the tag in lower case (`pt-pt`). No word is ever read by a shell.
pub fn arguments(template: &str, lang: &str) -> Vec<String> {
    let tag = lang.to_ascii_lowercase();
    template
        .split_whitespace()
        .map(|word| word.replace("{lang}", &tag))
        .collect()
}

/// Whether the bytes are a WAV file (`RIFF`, a size, `WAVE`) of a size the server takes.
pub fn is_wav(bytes: &[u8]) -> bool {
    bytes.len() > 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

/// Turns `text` into a WAV in the language `lang` with `program`, for the person `who`. This blocks until the program ends or is stopped: run it off the async threads.
pub fn speak(
    who: &str,
    program: &Path,
    args_template: &str,
    lang: &str,
    text: &str,
    timeout: Duration,
) -> Result<Vec<u8>, VoiceError> {
    let text: String = text.chars().take(MAX_TEXT_CHARS).collect();
    // the same notice asked again and again (anybody who sees the machines may) does not run the engine each time
    let asked = format!("{program:?}\n{args_template}\n{lang}\n{text}");
    {
        let mut kept = SPOKEN.locked();
        kept.retain(|k| k.1.elapsed() < KEPT_FOR);
        if let Some(k) = kept.iter().find(|k| k.0 == asked) {
            return Ok(k.2.clone());
        }
    }
    if crate::design::too_many_lingering() {
        return Err(VoiceError::Failed(
            "earlier runs of the voice program left something running: look at the computer".into(),
        ));
    }
    let _place = Place::take().ok_or(VoiceError::Busy)?;
    if !count_run(who) {
        return Err(VoiceError::TooMany);
    }
    let mut command = Command::new(program);
    command
        .args(arguments(args_template, lang))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    crate::design::own_group(&mut command);
    let mut child = command.spawn().map_err(|e| {
        VoiceError::Failed(format!("the voice program did not start ({:?})", e.kind()))
    })?;
    let group = crate::design::Started::of(&child);
    // the text is written apart so that a program that answers before it has read everything cannot block the server
    let input = child.stdin.take();
    // not waited for: something the program started may hold the pipe and never read it
    std::thread::spawn(move || {
        if let Some(mut pipe) = input {
            let _ = pipe.write_all(text.as_bytes());
        }
    });
    let output = crate::design::drain(child.stdout.take(), MAX_AUDIO_BYTES);
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    crate::design::kill_tree(&mut child, &group);
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                crate::design::kill_tree(&mut child, &group);
                break child.wait().ok();
            }
        }
    };
    let output = crate::design::collect(output, &group, crate::design::PIPE_WAIT);
    if timed_out {
        return Err(VoiceError::Failed(
            "the voice program took longer than voice_timeout_s".into(),
        ));
    }
    let Some((audio, cut)) = output else {
        return Err(VoiceError::Failed(
            "the voice program left something running that holds its output".into(),
        ));
    };
    if !status.map(|s| s.success()).unwrap_or(false) {
        return Err(VoiceError::Failed("the voice program failed".into()));
    }
    if cut {
        return Err(VoiceError::Failed(
            "the voice program wrote more than the server takes".into(),
        ));
    }
    if !is_wav(&audio) {
        return Err(VoiceError::Failed(
            "the voice program did not write a WAV file".into(),
        ));
    }
    let mut kept = SPOKEN.locked();
    if kept.len() >= MOST_KEPT {
        kept.remove(0);
    }
    kept.push((asked, Instant::now(), audio.clone()));
    Ok(audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_goes_into_the_arguments_in_lower_case_and_nothing_else_does() {
        assert_eq!(
            arguments("-v {lang} --stdout", "pt-PT"),
            vec!["-v", "pt-pt", "--stdout"]
        );
        assert!(arguments("", "en").is_empty());
        // a word with a quote or a semicolon is one argument for the program, never a command
        assert_eq!(arguments("a;b $x", "en"), vec!["a;b", "$x"]);
    }

    #[test]
    fn only_a_wav_is_taken() {
        let mut wav = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
        wav.resize(60, 0);
        assert!(is_wav(&wav));
        assert!(!is_wav(b"RIFF....WAVE"));
        wav[8] = b'X';
        assert!(!is_wav(&wav));
        assert!(!is_wav(b""));
    }

    #[test]
    fn a_program_that_does_not_exist_is_a_failure_and_gives_its_place_back() {
        let missing = std::env::temp_dir().join("eh3d-no-such-voice-program");
        for _ in 0..(MAX_PARALLEL + 3) {
            let r = speak("a", &missing, "", "en", "hello", Duration::from_secs(2));
            // the other tests of this module may hold the places for a moment
            assert!(
                matches!(r, Err(VoiceError::Failed(_) | VoiceError::Busy)),
                "{r:?}"
            );
        }
    }

    #[test]
    fn one_person_has_a_share_of_runs_a_minute_and_the_others_keep_theirs() {
        for _ in 0..MAX_RUNS_A_MINUTE {
            assert!(count_run("greedy"));
        }
        assert!(!count_run("greedy"));
        assert!(!count_run("greedy"));
        assert!(count_run("another"));
    }
}
