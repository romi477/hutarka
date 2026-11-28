//! Reading the selected text of the frontmost app: Accessibility API first,
//! then a ⌘C round trip through the clipboard (all of it restored afterwards).

use std::ptr::NonNull;
use std::thread;
use std::time::{Duration, Instant};

use objc2_app_kit::NSWorkspace;
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement};
use objc2_core_foundation::{CFRetained, CFString, CFType};
use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::clipboard_lock::ClipboardLock;
use crate::{keys, pasteboard};

/// Written to the clipboard before ⌘C: still there afterwards means the app
/// copied nothing.
const SENTINEL: &str = "\u{2063}hutarka-selection-probe\u{2063}";
const COPY_WAIT: Duration = Duration::from_millis(300);
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionError {
    /// Hutarka has no Accessibility permission.
    NotTrusted,
    /// Nothing is selected (or the app exposes no selection).
    Nothing,
}

pub fn accessibility_trusted() -> bool {
    // SAFETY: plain query, no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// System Settings › Privacy & Security › Accessibility.
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .status();
}

/// Where text came from or will be pasted: the frontmost app, its focused
/// window and its focused element. Replace and dictation paste only while it
/// is unchanged.
pub struct Target {
    pid: i32,
    window: Option<CFRetained<AXUIElement>>,
    element: Option<CFRetained<AXUIElement>>,
}

// SAFETY: an AXUIElement is an immutable reference to a UI element, usable
// from any thread; Target only compares it.
unsafe impl Send for Target {}
unsafe impl Sync for Target {}

impl Target {
    /// The app did not say which window was in front (nothing pastes then).
    pub fn window_unknown(&self) -> bool {
        self.window.is_none()
    }

    /// Same app; the same window, which must be known at both ends; the same focused
    /// element when it was known at the start (unknown now counts as moved).
    pub fn same(&self, now: &Target) -> bool {
        // A window unknown at either end could be any window of the app.
        let window = match (&self.window, &now.window) {
            (Some(then), Some(now)) => **then == **now,
            _ => false,
        };
        let element = match (&self.element, &now.element) {
            (Some(then), Some(now)) => **then == **now,
            (Some(_), None) => false,
            (None, _) => true,
        };
        self.pid == now.pid && window && element
    }

    /// The frontmost (active) app with its focused window and element. The
    /// popup and the dictation panel are non-activating, so they never count
    /// as frontmost; None when Hutarka itself is in front (its own window
    /// cannot be pasted into).
    pub fn capture() -> Option<Target> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = app.processIdentifier();
        if pid == std::process::id() as i32 {
            return None;
        }
        // SAFETY: returns a new reference to the app's element.
        let element = unsafe { AXUIElement::new_application(pid) };
        let window =
            attribute(&element, "AXFocusedWindow").and_then(|w| w.downcast::<AXUIElement>().ok());
        let focused = attribute(&element, "AXFocusedUIElement")
            .and_then(|e| e.downcast::<AXUIElement>().ok());
        Some(Target {
            pid,
            window,
            element: focused,
        })
    }

    /// Application elements of made-up numbers stand in for windows and
    /// elements: equal exactly when built from the same number.
    #[cfg(test)]
    pub fn for_test(pid: i32, window: Option<i32>, element: Option<i32>) -> Target {
        let ax = |n: Option<i32>| n.map(|n| unsafe { AXUIElement::new_application(n) });
        Target {
            pid,
            window: ax(window),
            element: ax(element),
        }
    }
}

fn clipboard_changed(sentinel: &str, now: Option<&str>) -> bool {
    matches!(now, Some(text) if text != sentinel)
}

pub fn read_selection(app: &AppHandle) -> Result<String, SelectionError> {
    if !accessibility_trusted() {
        return Err(SelectionError::NotTrusted);
    }
    if let Some(text) = ax_selected_text().filter(|t| !t.trim().is_empty()) {
        return Ok(text);
    }
    copy_selection(app).ok_or(SelectionError::Nothing)
}

/// One attribute of an element, retained.
fn attribute(element: &AXUIElement, name: &str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_str(name);
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: `value` is a valid out pointer; on success it holds a +1
    // reference that CFRetained takes over.
    let err = unsafe { element.copy_attribute_value(&name, NonNull::from(&mut value)) };
    if err != AXError::Success {
        return None;
    }
    NonNull::new(value.cast_mut()).map(|ptr| unsafe { CFRetained::from_raw(ptr) })
}

fn ax_selected_text() -> Option<String> {
    // SAFETY: returns a new reference to the system-wide element.
    let system = unsafe { AXUIElement::new_system_wide() };
    let focused = attribute(&system, "AXFocusedUIElement")?
        .downcast::<AXUIElement>()
        .ok()?;
    let text = attribute(&focused, "AXSelectedText")?
        .downcast::<CFString>()
        .ok()?;
    Some(text.to_string())
}

/// ⌘C fallback for apps without AX text (browsers, Electron, terminals).
fn copy_selection(app: &AppHandle) -> Option<String> {
    let _lock = ClipboardLock::acquire();
    let clipboard = app.clipboard();
    // Everything on the clipboard (images, files, rich text), not just text.
    let saved = pasteboard::save();
    if clipboard.write_text(SENTINEL).is_err() {
        pasteboard::restore(&saved);
        return None;
    }
    let copied = keys::command_c().ok().and_then(|_| {
        let start = Instant::now();
        loop {
            let now = clipboard.read_text().ok();
            if clipboard_changed(SENTINEL, now.as_deref()) {
                break now;
            }
            if start.elapsed() > COPY_WAIT {
                break None;
            }
            thread::sleep(POLL);
        }
    });
    pasteboard::restore(&saved);
    copied.filter(|t| !t.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(pid: i32, window: Option<i32>, element: Option<i32>) -> Target {
        Target::for_test(pid, window, element)
    }

    #[test]
    fn replace_needs_the_same_app_and_window() {
        assert!(target(10, Some(1), None).same(&target(10, Some(1), None)));
        assert!(!target(10, Some(1), None).same(&target(11, Some(1), None)));
        assert!(!target(10, Some(1), None).same(&target(10, Some(2), None)));
        // A window AX does not tell, at either end: not the same, so the
        // text is only copied.
        assert!(!target(10, None, None).same(&target(10, Some(2), None)));
        assert!(!target(10, Some(1), None).same(&target(10, None, None)));
        assert!(!target(10, Some(1), Some(100)).same(&target(10, None, Some(100))));
        assert!(!target(10, None, None).same(&target(10, None, None)));
    }

    #[test]
    fn target_with_changed_element_is_not_the_same() {
        let start = target(10, Some(1), Some(100));
        assert!(start.same(&target(10, Some(1), Some(100))));
        assert!(!start.same(&target(10, Some(1), Some(101))));
        // Known at the start, unknown now: not the same.
        assert!(!start.same(&target(10, Some(1), None)));
    }

    #[test]
    fn target_without_elements_falls_back_to_window() {
        assert!(target(10, Some(1), None).same(&target(10, Some(1), None)));
        assert!(!target(10, Some(1), None).same(&target(10, Some(2), None)));
        // Unknown at the start: app and window decide.
        assert!(target(10, Some(1), None).same(&target(10, Some(1), Some(5))));
    }

    #[test]
    fn sentinel_unchanged_means_nothing() {
        assert!(!clipboard_changed(SENTINEL, Some(SENTINEL)));
        assert!(!clipboard_changed(SENTINEL, None));
        assert!(clipboard_changed(SENTINEL, Some("leverage")));
    }
}
