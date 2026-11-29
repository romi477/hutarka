//! Whether macOS has an input device muted (Audio MIDI Setup › Input ›
//! Mute): a muted device gives every app pure silence, with no error.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
    kAudioDevicePropertyMute, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectSystemObject,
};
use objc2_core_foundation::CFString;

/// `Some(true)` when the device (a CoreAudio UID, `None` for the default
/// input) is muted; `None` when it is not connected or has no mute control.
pub fn muted(uid: Option<&str>) -> Option<bool> {
    let device = match uid {
        Some(uid) => device_of(uid)?,
        None => default_input()?,
    };
    let mut mute: u32 = 0;
    read(
        device,
        kAudioDevicePropertyMute,
        kAudioObjectPropertyScopeInput,
        None,
        &mut mute,
    )?;
    Some(mute != 0)
}

fn default_input() -> Option<AudioObjectID> {
    let mut id: AudioObjectID = 0;
    read(
        kAudioObjectSystemObject as AudioObjectID,
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeGlobal,
        None,
        &mut id,
    )?;
    (id != 0).then_some(id)
}

pub(super) fn device_of(uid: &str) -> Option<AudioObjectID> {
    let uid = CFString::from_str(uid);
    let uid_ref: *const CFString = &*uid;
    let mut id: AudioObjectID = 0;
    read(
        kAudioObjectSystemObject as AudioObjectID,
        kAudioHardwarePropertyTranslateUIDToDevice,
        kAudioObjectPropertyScopeGlobal,
        Some((&uid_ref as *const *const CFString).cast()),
        &mut id,
    )?;
    (id != 0).then_some(id)
}

/// One fixed-size property; `qualifier` is a pointer to a CFStringRef.
fn read<T>(
    object: AudioObjectID,
    selector: u32,
    scope: u32,
    qualifier: Option<*const c_void>,
    out: &mut T,
) -> Option<()> {
    let mut address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size = std::mem::size_of::<T>() as u32;
    let (qualifier_size, qualifier) = match qualifier {
        Some(q) => (std::mem::size_of::<*const c_void>() as u32, q),
        None => (0, std::ptr::null()),
    };
    // SAFETY: every pointer is valid for the call and `out` has `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address),
            qualifier_size,
            qualifier,
            NonNull::from(&mut size),
            NonNull::from(out).cast(),
        )
    };
    (status == 0).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_device_is_none() {
        assert_eq!(muted(Some("no-such-device-uid")), None);
    }

    #[test]
    fn built_in_microphone_answers() {
        // Every Mac this runs on has one, with a mute control.
        assert!(muted(Some("BuiltInMicrophoneDevice")).is_some());
    }
}
