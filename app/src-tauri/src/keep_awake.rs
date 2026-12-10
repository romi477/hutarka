//! Keeps the display (and so the Mac) awake while a meeting's sound plays.
//!
//! Playing a recording needs no touch of the trackpad, so the Mac would dim
//! and sleep the display halfway through. The meeting window asks for the
//! assertion when playback starts and lets it go when it stops or the window
//! goes. An assertion is the process's: it ends with the app too.

use std::sync::Mutex;

use objc2_core_foundation::CFString;
use tauri::State;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        assertion_type: *const CFString,
        level: u32,
        name: *const CFString,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

/// `kIOPMAssertionLevelOn`.
const LEVEL_ON: u32 = 255;

/// The assertion held now, if any.
#[derive(Default)]
pub struct KeepAwake(Mutex<Option<u32>>);

impl KeepAwake {
    /// Holds the assertion (or lets it go). Asking for what already is does
    /// nothing.
    pub fn set(&self, on: bool) -> Result<(), String> {
        let mut held = self.0.lock().map_err(|_| "Keep awake state is broken")?;
        match (on, *held) {
            (true, None) => {
                let kind = CFString::from_str("PreventUserIdleDisplaySleep");
                let name = CFString::from_str("Hutarka is playing a meeting");
                let mut id = 0u32;
                // SAFETY: both strings live through the call and `id` is a
                // valid place to write the assertion's id to.
                let status =
                    unsafe { IOPMAssertionCreateWithName(&*kind, LEVEL_ON, &*name, &mut id) };
                if status != 0 {
                    return Err(format!("Could not keep the display awake ({status})"));
                }
                *held = Some(id);
            }
            (false, Some(id)) => {
                *held = None;
                // SAFETY: `id` came from IOPMAssertionCreateWithName and is
                // released once, as it was just taken out of the state.
                unsafe { IOPMAssertionRelease(id) };
            }
            _ => {}
        }
        Ok(())
    }
}

#[tauri::command]
pub fn keep_awake(state: State<KeepAwake>, on: bool) -> Result<(), String> {
    state.set(on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_and_lets_go_once() {
        let awake = KeepAwake::default();
        awake.set(true).expect("take");
        assert!(awake.0.lock().expect("lock").is_some());
        awake.set(true).expect("again");
        awake.set(false).expect("release");
        assert!(awake.0.lock().expect("lock").is_none());
        awake.set(false).expect("release again");
    }
}
