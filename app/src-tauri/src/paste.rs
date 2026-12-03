//! Pasting into the frontmost app (Replace, dictation, Paste last
//! dictation): clipboard + ⌘V, then the previous clipboard (all of it)
//! comes back, unless something new was copied in the meantime.

use std::thread;
use std::time::Duration;

use tauri::AppHandle;
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::clipboard_lock::ClipboardLock;
use crate::{keys, pasteboard};

/// Time for the target app to read the clipboard before it is restored.
const RESTORE_AFTER: Duration = Duration::from_millis(300);

pub fn paste(app: &AppHandle, text: &str) -> Result<(), String> {
    paste_checked(app, text, || Ok(()))
}

/// `paste`, with `check` run after the clipboard is taken and right before
/// ⌘V: an `Err` from it pastes nothing and puts the clipboard back. The last
/// moment the target can still be verified.
pub fn paste_checked(
    app: &AppHandle,
    text: &str,
    check: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // Held until the previous clipboard is back, in the restore thread.
    let lock = ClipboardLock::acquire();
    // Everything on the clipboard (images, files, rich text), not just text.
    let saved = pasteboard::save();
    if let Err(e) = app.clipboard().write_text(text) {
        pasteboard::restore(&saved);
        return Err(e.to_string());
    }
    if let Err(e) = check() {
        pasteboard::restore(&saved);
        return Err(e);
    }
    // Pasting does not change the count; a copy by the user meanwhile does.
    let ours = pasteboard::change_count();
    if let Err(e) = keys::command_v() {
        pasteboard::restore(&saved);
        return Err(e);
    }
    thread::spawn(move || {
        let _lock = lock;
        thread::sleep(RESTORE_AFTER);
        if !pasteboard::restore_if_unchanged(&saved, ours) {
            log::info!("clipboard changed after a paste: the new content is kept");
        }
    });
    Ok(())
}

/// Copy: the text goes on the clipboard and stays there.
pub fn copy_text(app: &AppHandle, text: &str) -> Result<(), String> {
    let _lock = ClipboardLock::acquire();
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}
