//! A chosen microphone that is unplugged is forgotten: the setting goes
//! back to the Mac default (normally the built-in microphone).

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use objc2_core_audio::{
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
};
use tauri::{AppHandle, Manager};

/// Devices often come and go in a burst of changes; check once it settles.
const SETTLE: Duration = Duration::from_millis(500);

/// Checks now and on every change in the Mac's audio devices; resets the
/// microphone setting when the chosen one is gone.
pub fn watch(app: &AppHandle) {
    let (tx, rx) = mpsc::channel::<()>();
    // Leaked on purpose: CoreAudio calls the listener for the app's lifetime.
    let tx: &'static Sender<()> = Box::leak(Box::new(tx));
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    // SAFETY: the address is read during the call; the client data is a
    // `'static` Sender, valid whenever CoreAudio calls the listener.
    let status = unsafe {
        AudioObjectAddPropertyListener(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&address),
            Some(devices_changed),
            (tx as *const Sender<()>).cast_mut().cast(),
        )
    };
    if status != 0 {
        log::warn!(
            "cannot watch audio devices (status {status}): an unplugged microphone stays chosen"
        );
    }
    let app = app.clone();
    std::thread::spawn(move || {
        check(&app);
        while rx.recv().is_ok() {
            std::thread::sleep(SETTLE);
            while rx.try_recv().is_ok() {}
            check(&app);
        }
    });
}

unsafe extern "C-unwind" fn devices_changed(
    _object: AudioObjectID,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    data: *mut c_void,
) -> i32 {
    // SAFETY: `data` is the leaked Sender passed in `watch`.
    let tx = unsafe { &*data.cast::<Sender<()>>() };
    let _ = tx.send(());
    0
}

fn check(app: &AppHandle) {
    let chosen = app.state::<crate::lookup::AppState>().settings().microphone;
    if !reset_needed(chosen.as_deref(), connected) {
        return;
    }
    log::info!("microphone {chosen:?} is gone: back to the Mac default");
    if let Err(e) = super::choose(app, None) {
        log::warn!("cannot reset the microphone setting: {e}");
    }
}

/// Whether the chosen microphone (`None`: the Mac default) is gone.
fn reset_needed(chosen: Option<&str>, connected: impl Fn(&str) -> bool) -> bool {
    chosen.is_some_and(|uid| !connected(uid))
}

fn connected(uid: &str) -> bool {
    super::mute::device_of(uid).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_never_reset() {
        assert!(!reset_needed(None, |_| false));
    }

    #[test]
    fn chosen_and_connected_stays() {
        assert!(!reset_needed(Some("usb-mic"), |uid| uid == "usb-mic"));
    }

    #[test]
    fn chosen_and_unplugged_is_reset() {
        assert!(reset_needed(Some("usb-mic"), |_| false));
    }

    #[test]
    fn real_devices() {
        assert!(connected("BuiltInMicrophoneDevice"));
        assert!(!connected("no-such-device-uid"));
    }
}
