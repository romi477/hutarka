//! The global key listener: a CGEventTap on its own thread with its own run
//! loop. It feeds the double-tap [`Detector`] and passes every event on,
//! except Esc while a dictation is in progress, which it drops so the app in
//! front does not also get it.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use objc2_core_foundation::{CFMachPort, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType, CGPreflightListenEventAccess,
    CGRequestListenEventAccess,
};

use super::trigger::{Action, Detector, KeyEvent};

const ESCAPE: u16 = 53;

/// Device-dependent modifier bits (IOKit `NX_DEVICE*KEYMASK`): they tell the
/// left and right key apart, which the device-independent flags do not.
fn side_mask(key: u16) -> Option<u64> {
    Some(match key {
        55 => 0x0008,                          // left ⌘
        54 => 0x0010,                          // right ⌘
        58 => 0x0020,                          // left ⌥
        61 => 0x0040,                          // right ⌥
        59 => 0x0001,                          // left ⌃
        62 => 0x2000,                          // right ⌃
        56 => 0x0002,                          // left ⇧
        60 => 0x0004,                          // right ⇧
        63 => CGEventFlags::MaskSecondaryFn.0, // Fn
        _ => return None,
    })
}

/// Every side-specific modifier bit.
const ALL_SIDES: [u16; 9] = [55, 54, 58, 61, 59, 62, 56, 60, 63];

/// Is a modifier other than `key` itself held, per the event's `flags`?
fn other_modifier_held(key: u16, flags: u64) -> bool {
    ALL_SIDES
        .iter()
        .filter(|&&k| k != key)
        .filter_map(|&k| side_mask(k))
        .any(|bit| flags & bit != 0)
}

struct Listener {
    detector: Detector,
    started: Instant,
    on_action: Arc<dyn Fn(Action) + Send + Sync>,
}

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
/// A dictation is recording or processing: Esc is dropped.
static BUSY: AtomicBool = AtomicBool::new(false);
/// The tap's mach port, to re-enable it when macOS disables it.
static PORT: AtomicUsize = AtomicUsize::new(0);

pub fn input_monitoring_granted() -> bool {
    CGPreflightListenEventAccess()
}

/// Shows macOS's Input Monitoring prompt (once; later it only lists the app).
pub fn request_input_monitoring() {
    let _ = CGRequestListenEventAccess();
}

pub fn set_watched(keys: Vec<u16>) {
    if let Ok(mut slot) = LISTENER.lock()
        && let Some(l) = slot.as_mut()
    {
        l.detector.set_watched(keys);
    }
}

pub fn set_recording(key: Option<u16>) {
    if let Ok(mut slot) = LISTENER.lock()
        && let Some(l) = slot.as_mut()
    {
        l.detector.set_recording(key);
    }
}

pub fn set_busy(busy: bool) {
    BUSY.store(busy, Ordering::SeqCst);
    if let Ok(mut listener) = LISTENER.lock()
        && let Some(l) = listener.as_mut()
    {
        l.detector.set_busy(busy);
    }
}

/// Starts the listener thread. Err when the tap cannot be created (no
/// permission); the rest of the app works without it.
pub fn start(
    watched: Vec<u16>,
    on_action: impl Fn(Action) + Send + Sync + 'static,
) -> Result<(), String> {
    if let Ok(mut slot) = LISTENER.lock() {
        *slot = Some(Listener {
            detector: Detector::new(watched),
            started: Instant::now(),
            on_action: Arc::new(on_action),
        });
    }
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("hutarka-keys".into())
        .spawn(move || run_tap(ready_tx))
        .map_err(|e| e.to_string())?;
    ready_rx
        .recv()
        .map_err(|_| "key listener thread ended".to_string())?
}

fn mask(t: CGEventType) -> CGEventMask {
    1 << t.0
}

fn run_tap(ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let events = mask(CGEventType::FlagsChanged)
        | mask(CGEventType::KeyDown)
        | mask(CGEventType::LeftMouseDown)
        | mask(CGEventType::RightMouseDown);
    // An active tap (can drop Esc) needs Accessibility; a listen-only one
    // needs Input Monitoring. Try active first.
    // SAFETY: `callback` matches CGEventTapCallBack and uses no user data.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            events,
            Some(callback),
            ptr::null_mut(),
        )
    }
    .or_else(|| {
        log::warn!("active key tap refused, listening only (Esc reaches the app in front)");
        // SAFETY: as above.
        unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::ListenOnly,
                events,
                Some(callback),
                ptr::null_mut(),
            )
        }
    });
    let Some(port) = port else {
        let _ = ready.send(Err(
            "cannot listen to the keyboard: allow Hutarka in Privacy & Security › Input Monitoring"
                .into(),
        ));
        return;
    };
    let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
        let _ = ready.send(Err(
            "cannot create the key listener's run loop source".into()
        ));
        return;
    };
    let Some(run_loop) = CFRunLoop::current() else {
        let _ = ready.send(Err("no run loop for the key listener".into()));
        return;
    };
    // SAFETY: a constant provided by CoreFoundation.
    let mode = unsafe { kCFRunLoopCommonModes };
    run_loop.add_source(Some(&source), mode);
    CGEvent::tap_enable(&port, true);
    PORT.store(&*port as *const CFMachPort as usize, Ordering::SeqCst);
    let _ = ready.send(Ok(()));
    log::info!("key listener started");
    CFRunLoop::run();
    // `port` lives as long as the run loop runs: this thread never returns.
    drop(port);
}

unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _user: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        let addr = PORT.load(Ordering::SeqCst);
        if addr != 0 {
            // SAFETY: the port is kept alive by the tap thread for the app's life.
            CGEvent::tap_enable(unsafe { &*(addr as *const CFMachPort) }, true);
            log::warn!("key tap was disabled by macOS; enabled again");
        }
        return pass;
    }
    // SAFETY: macOS passes a valid event for the duration of the callback.
    let ev = unsafe { event.as_ref() };
    let code = CGEvent::integer_value_field(Some(ev), CGEventField::KeyboardEventKeycode) as u16;
    let flags = CGEvent::flags(Some(ev)).0;
    let key_event = match kind {
        CGEventType::FlagsChanged => match side_mask(code) {
            Some(bit) if flags & bit != 0 && other_modifier_held(code, flags) => {
                KeyEvent::Chord(code)
            }
            Some(bit) if flags & bit != 0 => KeyEvent::Down(code),
            Some(_) => KeyEvent::Up(code),
            None => KeyEvent::Other,
        },
        CGEventType::KeyDown => KeyEvent::Down(code),
        _ => KeyEvent::Other,
    };
    // The handler runs after the lock is released: it may call set_recording.
    let fired = LISTENER.lock().ok().and_then(|mut slot| {
        let l = slot.as_mut()?;
        let at = l.started.elapsed();
        let action = l.detector.feed(key_event, at)?;
        Some((action, Arc::clone(&l.on_action)))
    });
    if let Some((action, handler)) = fired {
        handler(action);
    }
    if kind == CGEventType::KeyDown && code == ESCAPE && BUSY.load(Ordering::SeqCst) {
        return ptr::null_mut();
    }
    pass
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_held_modifier_is_seen_but_the_key_itself_is_not() {
        let rcmd = side_mask(54).expect("right command");
        let lshift = side_mask(56).expect("left shift");
        assert!(!other_modifier_held(54, rcmd));
        assert!(other_modifier_held(54, rcmd | lshift));
        // Left ⌘ is another key than Right ⌘.
        assert!(other_modifier_held(
            54,
            rcmd | side_mask(55).expect("left command")
        ));
        assert!(!other_modifier_held(63, CGEventFlags::MaskSecondaryFn.0));
    }
}
