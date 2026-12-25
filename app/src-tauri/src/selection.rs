//! Reading the selected text of the frontmost app: Accessibility API first,
//! then a ⌘C round trip through the clipboard (all of it restored afterwards).

use std::ptr::NonNull;
use std::thread;
use std::time::{Duration, Instant};

use objc2_app_kit::NSWorkspace;
use objc2_application_services::{AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFRetained, CFString, CFType};
use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::clipboard_lock::ClipboardLock;
use crate::translator::is_blank;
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
    /// The app's bundle id, for the log.
    bundle: String,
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

    pub fn bundle(&self) -> &str {
        &self.bundle
    }

    /// Whether the focused element surely takes no text, so ⌘V would be lost.
    /// Asked right before a paste; logs what the app reports (never the text).
    pub fn takes_no_text(&self) -> bool {
        let role = self
            .element
            .as_ref()
            .and_then(|e| attribute(e, "AXRole"))
            .and_then(|r| r.downcast::<CFString>().ok())
            .map(|r| r.to_string());
        let has_range = self
            .element
            .as_ref()
            .is_some_and(|e| attribute(e, "AXSelectedTextRange").is_some());
        let no_text = no_text_role(&self.bundle, role.as_deref(), has_range);
        log::info!(
            "paste target: {}, focused {}, text range {has_range}, takes no text {no_text}",
            self.bundle,
            role.as_deref().unwrap_or("not reported"),
        );
        no_text
    }

    /// For the log: what differs when [`Target::same`] says no.
    pub fn mismatch(&self, now: &Target) -> String {
        if self.pid != now.pid {
            return format!("another app is in front ({})", now.bundle);
        }
        match (&self.window, &now.window) {
            (Some(then), Some(now)) if **then != **now => return "another window".into(),
            (Some(_), Some(_)) => {}
            _ => return "the front window was not reported".into(),
        }
        match (&self.element, &now.element) {
            (Some(_), None) => "the focused element is not reported now".into(),
            (Some(_), Some(_)) => "another focused element".into(),
            (None, _) => "nothing".into(),
        }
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
        let bundle = app
            .bundleIdentifier()
            .map(|b| b.to_string())
            .unwrap_or_default();
        // SAFETY: returns a new reference to the app's element.
        let element = unsafe { AXUIElement::new_application(pid) };
        let window =
            attribute(&element, "AXFocusedWindow").and_then(|w| w.downcast::<AXUIElement>().ok());
        let focused = attribute(&element, "AXFocusedUIElement")
            .and_then(|e| e.downcast::<AXUIElement>().ok());
        Some(Target {
            pid,
            bundle,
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
            bundle: String::new(),
            window: ax(window),
            element: ax(element),
        }
    }
}

/// The rule of [`Target::takes_no_text`]. Doubt counts as a text field: many
/// browsers, Electron apps and terminals do not report theirs.
/// shortcut: a web page with no field in focus (`AXWebArea`) is doubt too, add
/// it when the log shows that real fields never report it.
fn no_text_role(bundle: &str, role: Option<&str>, has_range: bool) -> bool {
    if has_range || matches!(role, Some("AXTextField" | "AXTextArea" | "AXComboBox")) {
        return false;
    }
    // Finder takes text only in its fields (search, rename).
    bundle == "com.apple.finder"
        || matches!(
            role,
            Some(
                "AXButton"
                    | "AXCheckBox"
                    | "AXRadioButton"
                    | "AXPopUpButton"
                    | "AXMenuButton"
                    | "AXDisclosureTriangle"
                    | "AXSlider"
                    | "AXLink"
                    | "AXList"
                    | "AXOutline"
                    | "AXBrowser"
                    | "AXToolbar"
                    | "AXTabGroup"
            )
        )
}

/// `CFRange`, as `AXSelectedTextRange` encodes it.
#[repr(C)]
#[derive(Default)]
struct Range {
    location: isize,
    length: isize,
}

/// What the focused element has selected: its text and, when the app says so,
/// where. Replace pastes only over the selection the lookup started from, so
/// a pinned popup cannot overwrite a different selection in the same field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    text: String,
    range: Option<(isize, isize)>,
}

impl Anchor {
    /// The selection the focused element reports now; None when the app does
    /// not expose it (browsers, Electron, terminals).
    pub fn read() -> Option<Anchor> {
        // SAFETY: returns a new reference to the system-wide element.
        let system = unsafe { AXUIElement::new_system_wide() };
        let focused = attribute(&system, "AXFocusedUIElement")?
            .downcast::<AXUIElement>()
            .ok()?;
        let text = attribute(&focused, "AXSelectedText")?
            .downcast::<CFString>()
            .ok()?
            .to_string();
        let range = attribute(&focused, "AXSelectedTextRange")
            .and_then(|v| v.downcast::<AXValue>().ok())
            .and_then(|v| {
                let mut range = Range::default();
                // SAFETY: `range` is a CFRange-sized, writable struct.
                let ok = unsafe {
                    v.value(
                        AXValueType::CFRange,
                        NonNull::from(&mut range).cast::<std::ffi::c_void>(),
                    )
                };
                ok.then_some((range.location, range.length))
            });
        Some(Anchor { text, range })
    }

    /// Whether this is the selection the lookup came from: the same text, at
    /// the same place when the app tells the place (at both ends or neither).
    pub fn same(&self, now: &Anchor) -> bool {
        self.text == now.text && self.range == now.range
    }

    /// For the log (lengths and places, never the text): how the selection
    /// the lookup came from and the one now differ.
    pub fn mismatch(then: Option<&Anchor>, now: Option<&Anchor>) -> String {
        match (then, now) {
            (None, _) => "the app did not report the selection when it was read".into(),
            (Some(_), None) => "the app does not report a selection now".into(),
            (Some(then), Some(now)) => format!(
                "then {} chars at {:?}, now {} chars at {:?}{}",
                then.text.chars().count(),
                then.range,
                now.text.chars().count(),
                now.range,
                if then.text == now.text {
                    ", same text"
                } else {
                    ""
                }
            ),
        }
    }

    pub fn has_range(&self) -> bool {
        self.range.is_some()
    }

    /// The anchor of a selection read as `text`: None unless the focused
    /// element reports exactly that selection (a ⌘C fallback text cannot be
    /// checked later).
    pub fn of(text: &str) -> Option<Anchor> {
        Anchor::read().filter(|a| a.text == text)
    }

    #[cfg(test)]
    pub fn for_test(text: &str, range: Option<(isize, isize)>) -> Anchor {
        Anchor {
            text: text.into(),
            range,
        }
    }
}

/// A rectangle in points, in the global screen space AX reports (origin at the
/// top left of the main display, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// `CGRect`, `CGPoint` and `CGSize` as an `AXValue` holds them.
#[repr(C)]
#[derive(Default)]
struct RawRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[repr(C)]
#[derive(Default)]
struct RawPair {
    a: f64,
    b: f64,
}

/// The `AXValue` of `kind` in `value`, read into `T`.
///
/// # Safety
/// `T` must be the struct `kind` stands for.
unsafe fn ax_struct<T: Default>(value: CFRetained<CFType>, kind: AXValueType) -> Option<T> {
    let value = value.downcast::<AXValue>().ok()?;
    let mut out = T::default();
    // SAFETY: `out` is writable and the size of `kind`'s struct (caller).
    let ok = unsafe { value.value(kind, NonNull::from(&mut out).cast::<std::ffi::c_void>()) };
    ok.then_some(out)
}

/// Where the popup should open: the selection itself when the app tells where
/// it is, else the focused window of the app the text came from.
#[derive(Debug, Clone, Copy, Default)]
pub struct Spot {
    pub selection: Option<Rect>,
    pub window: Option<Rect>,
}

impl Spot {
    pub fn read() -> Spot {
        Spot {
            selection: selection_bounds(),
            window: front_window_bounds(),
        }
    }
}

fn sane(r: Rect) -> Option<Rect> {
    (r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite() && r.h > 0.0)
        .then_some(r)
}

/// Screen rectangle of the focused element's selected text (`AXBoundsForRange`
/// of `AXSelectedTextRange`); None when the app does not say.
fn selection_bounds() -> Option<Rect> {
    // SAFETY: returns a new reference to the system-wide element.
    let system = unsafe { AXUIElement::new_system_wide() };
    let focused = attribute(&system, "AXFocusedUIElement")?
        .downcast::<AXUIElement>()
        .ok()?;
    let range = attribute(&focused, "AXSelectedTextRange")?;
    let name = CFString::from_str("AXBoundsForRange");
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: `value` is a valid out pointer; on success it holds a +1 reference.
    let err = unsafe {
        focused.copy_parameterized_attribute_value(&name, &range, NonNull::from(&mut value))
    };
    if err != AXError::Success {
        return None;
    }
    let bounds = NonNull::new(value.cast_mut()).map(|ptr| unsafe { CFRetained::from_raw(ptr) })?;
    // SAFETY: AXBoundsForRange is a CGRect.
    let r = unsafe { ax_struct::<RawRect>(bounds, AXValueType::CGRect) }?;
    sane(Rect {
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
    })
}

/// Screen rectangle of the focused window of the frontmost app.
fn front_window_bounds() -> Option<Rect> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid == std::process::id() as i32 {
        return None;
    }
    // SAFETY: returns a new reference to the app's element.
    let element = unsafe { AXUIElement::new_application(pid) };
    let window = attribute(&element, "AXFocusedWindow")?
        .downcast::<AXUIElement>()
        .ok()?;
    // SAFETY: AXPosition is a CGPoint, AXSize a CGSize: two f64 each.
    let at =
        unsafe { ax_struct::<RawPair>(attribute(&window, "AXPosition")?, AXValueType::CGPoint) }?;
    let size = unsafe { ax_struct::<RawPair>(attribute(&window, "AXSize")?, AXValueType::CGSize) }?;
    sane(Rect {
        x: at.a,
        y: at.b,
        w: size.a,
        h: size.b,
    })
}

fn clipboard_changed(sentinel: &str, now: Option<&str>) -> bool {
    matches!(now, Some(text) if text != sentinel)
}

pub fn read_selection(app: &AppHandle) -> Result<String, SelectionError> {
    if !accessibility_trusted() {
        return Err(SelectionError::NotTrusted);
    }
    if let Some(text) = ax_selected_text().filter(|t| !is_blank(t)) {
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
    copied.filter(|t| !is_blank(t))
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
    fn only_a_sure_non_text_element_stops_a_paste() {
        let app = "com.example.app";
        assert!(no_text_role(app, Some("AXButton"), false));
        assert!(no_text_role(app, Some("AXOutline"), false));
        // Finder: the desktop, a file list, nothing in focus.
        assert!(no_text_role("com.apple.finder", None, false));
        assert!(no_text_role("com.apple.finder", Some("AXGroup"), false));
        assert!(!no_text_role(
            "com.apple.finder",
            Some("AXTextField"),
            false
        ));
        // Fields, and anything that may be one.
        assert!(!no_text_role(app, Some("AXTextArea"), true));
        assert!(!no_text_role(app, Some("AXList"), true));
        assert!(!no_text_role(app, Some("AXWebArea"), false));
        assert!(!no_text_role(app, Some("AXGroup"), false));
        assert!(!no_text_role(app, None, false));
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
    fn replace_needs_the_same_selection_text_and_place() {
        let start = Anchor::for_test("hello", Some((10, 5)));
        assert!(start.same(&Anchor::for_test("hello", Some((10, 5)))));
        // Another paragraph of the same field.
        assert!(!start.same(&Anchor::for_test("other", Some((40, 5)))));
        // The same words elsewhere.
        assert!(!start.same(&Anchor::for_test("hello", Some((90, 5)))));
        // A place known at one end only cannot be confirmed.
        assert!(!start.same(&Anchor::for_test("hello", None)));
        assert!(Anchor::for_test("hello", None).same(&Anchor::for_test("hello", None)));
    }

    #[test]
    fn sentinel_unchanged_means_nothing() {
        assert!(!clipboard_changed(SENTINEL, Some(SENTINEL)));
        assert!(!clipboard_changed(SENTINEL, None));
        assert!(clipboard_changed(SENTINEL, Some("leverage")));
    }
}
