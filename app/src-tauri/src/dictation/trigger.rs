//! Double-tap detection, fed with timestamped key events (no macOS here).

use std::time::Duration;

/// Longest press that still counts as a tap.
const TAP_MAX: Duration = Duration::from_millis(300);
/// Longest gap from the first tap's release to the second press.
const DOUBLE_TAP_GAP: Duration = Duration::from_millis(350);
const ESCAPE: u16 = 53;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    /// A key went down (modifiers from flagsChanged, others from keyDown).
    Down(u16),
    /// A key went down while another modifier was held (Shift with Right ⌘):
    /// part of a combination, never a tap.
    Chord(u16),
    /// A watched modifier went up.
    Up(u16),
    /// A mouse click, or anything else that makes a press not a lone tap.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Double-tap of this watched key while idle.
    Start(u16),
    /// One tap of the recording key.
    Stop,
    /// Esc while a dictation is up (recording, processing, error panel).
    Cancel,
}

#[derive(Debug)]
pub struct Detector {
    watched: Vec<u16>,
    recording: Option<u16>,
    /// A dictation is up after recording: Esc cancels it.
    busy: bool,
    /// The watched key held now: (key, pressed at, voided by another event).
    press: Option<(u16, Duration, bool)>,
    /// The last lone tap: (key, released at).
    last_tap: Option<(u16, Duration)>,
}

impl Detector {
    pub fn new(watched: Vec<u16>) -> Self {
        Detector {
            watched,
            recording: None,
            busy: false,
            press: None,
            last_tap: None,
        }
    }

    pub fn set_watched(&mut self, watched: Vec<u16>) {
        self.watched = watched;
        self.press = None;
        self.last_tap = None;
    }

    /// The key of the dictation being recorded (its one tap stops it).
    pub fn set_recording(&mut self, key: Option<u16>) {
        self.recording = key;
        self.press = None;
        self.last_tap = None;
    }

    /// A dictation is processing or shows an error: Esc cancels it.
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn feed(&mut self, ev: KeyEvent, at: Duration) -> Option<Action> {
        match ev {
            KeyEvent::Down(ESCAPE) if self.recording.is_some() || self.busy => {
                self.press = None;
                self.last_tap = None;
                Some(Action::Cancel)
            }
            KeyEvent::Down(key) if self.watched.contains(&key) || self.recording == Some(key) => {
                // A second key going down while one is held: neither is alone.
                if self.press.is_some() {
                    self.void();
                    return None;
                }
                self.press = Some((key, at, false));
                None
            }
            KeyEvent::Chord(key) if self.watched.contains(&key) || self.recording == Some(key) => {
                self.void();
                self.press = Some((key, at, true));
                None
            }
            KeyEvent::Down(_) | KeyEvent::Chord(_) | KeyEvent::Other => {
                self.void();
                None
            }
            KeyEvent::Up(key) => self.release(key, at),
        }
    }

    fn void(&mut self) {
        if let Some(press) = self.press.as_mut() {
            press.2 = true;
        }
        self.last_tap = None;
    }

    fn release(&mut self, key: u16, at: Duration) -> Option<Action> {
        let (held, down_at, voided) = self.press?;
        if held != key {
            return None;
        }
        self.press = None;
        if voided || at.saturating_sub(down_at) > TAP_MAX {
            self.last_tap = None;
            return None;
        }
        match self.recording {
            Some(rec) if rec == key => {
                self.last_tap = None;
                Some(Action::Stop)
            }
            Some(_) => None,
            None => match self.last_tap.take() {
                Some((prev, released))
                    if prev == key && down_at.saturating_sub(released) <= DOUBLE_TAP_GAP =>
                {
                    Some(Action::Start(key))
                }
                _ => {
                    self.last_tap = Some((key, at));
                    None
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const RCMD: u16 = 54;
    const LCMD: u16 = 55;
    const ROPT: u16 = 61;
    const ESC: u16 = 53;

    fn run(d: &mut Detector, events: &[(KeyEvent, u64)]) -> Vec<Action> {
        events
            .iter()
            .filter_map(|&(ev, ms)| d.feed(ev, Duration::from_millis(ms)))
            .collect()
    }

    fn detector() -> Detector {
        Detector::new(vec![RCMD, ROPT])
    }

    use KeyEvent::{Chord, Down, Other, Up};

    #[test]
    fn double_tap_starts() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Up(RCMD), 100),
                (Down(RCMD), 300),
                (Up(RCMD), 380),
            ],
        );
        assert_eq!(got, vec![Action::Start(RCMD)]);
    }

    #[test]
    fn slow_second_tap_does_not_start() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Up(RCMD), 100),
                (Down(RCMD), 451),
                (Up(RCMD), 500),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn long_press_is_not_a_tap() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Up(RCMD), 301),
                (Down(RCMD), 400),
                (Up(RCMD), 450),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn combo_voids_the_tap() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Other, 50),
                (Up(RCMD), 100),
                (Down(RCMD), 200),
                (Up(RCMD), 250),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn a_key_between_the_two_taps_voids_the_double_tap() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Up(RCMD), 50),
                (Other, 100),
                (Down(RCMD), 200),
                (Up(RCMD), 250),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn left_command_never_counts_for_right() {
        let mut d = Detector::new(vec![RCMD]);
        let got = run(
            &mut d,
            &[
                (Down(LCMD), 0),
                (Up(LCMD), 50),
                (Down(LCMD), 100),
                (Up(LCMD), 150),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn other_modifier_held_with_the_key_voids_the_tap() {
        let mut d = detector();
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 0),
                (Down(LCMD), 10),
                (Up(LCMD), 20),
                (Up(RCMD), 50),
                (Down(RCMD), 100),
                (Up(RCMD), 150),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn single_tap_stops_while_recording() {
        let mut d = detector();
        d.set_recording(Some(RCMD));
        let got = run(&mut d, &[(Down(RCMD), 0), (Up(RCMD), 80)]);
        assert_eq!(got, vec![Action::Stop]);
    }

    #[test]
    fn escape_cancels_only_while_a_dictation_is_up() {
        let mut d = detector();
        assert!(run(&mut d, &[(Down(ESC), 0)]).is_empty());
        d.set_recording(Some(RCMD));
        assert_eq!(run(&mut d, &[(Down(ESC), 10)]), vec![Action::Cancel]);
    }

    #[test]
    fn escape_cancels_while_busy_after_recording_stopped() {
        let mut d = detector();
        // Transcribing, correcting, or an error panel: not recording, busy.
        d.set_busy(true);
        assert_eq!(run(&mut d, &[(Down(ESC), 0)]), vec![Action::Cancel]);
        d.set_busy(false);
        assert!(run(&mut d, &[(Down(ESC), 10)]).is_empty());
    }

    #[test]
    fn tap_of_another_watched_key_while_recording_is_ignored() {
        let mut d = detector();
        d.set_recording(Some(RCMD));
        let got = run(
            &mut d,
            &[
                (Down(ROPT), 0),
                (Up(ROPT), 50),
                (Down(ROPT), 100),
                (Up(ROPT), 150),
            ],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn after_stop_a_new_double_tap_starts_again() {
        let mut d = detector();
        d.set_recording(Some(RCMD));
        assert_eq!(
            run(&mut d, &[(Down(RCMD), 0), (Up(RCMD), 50)]),
            vec![Action::Stop]
        );
        d.set_recording(None);
        let got = run(
            &mut d,
            &[
                (Down(RCMD), 100),
                (Up(RCMD), 150),
                (Down(RCMD), 250),
                (Up(RCMD), 300),
            ],
        );
        assert_eq!(got, vec![Action::Start(RCMD)]);
    }

    #[test]
    fn tap_with_another_modifier_held_does_not_start() {
        let mut d = detector();
        // Left Shift held through both taps: macOS reports each Right ⌘
        // press with the Shift flag still set.
        let held = run(
            &mut d,
            &[
                (Chord(RCMD), 0),
                (Up(RCMD), 100),
                (Chord(RCMD), 300),
                (Up(RCMD), 380),
            ],
        );
        assert!(held.is_empty());
        // Shift released: a plain double tap starts.
        let free = run(
            &mut d,
            &[
                (Down(RCMD), 1000),
                (Up(RCMD), 1100),
                (Down(RCMD), 1300),
                (Up(RCMD), 1380),
            ],
        );
        assert_eq!(free, vec![Action::Start(RCMD)]);
    }
}
