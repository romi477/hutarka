//! Menu bar icon and its menu. Pattern from Handy's `tray.rs` (MIT).

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::dictation::coordinator::Dictation;
use crate::journal;
use crate::lookup::AppState;
use crate::windows;

/// Dictations in the Recent submenu.
const RECENT: usize = 5;

pub const TRAY_ICON: &[u8] = include_bytes!("../icons/tray.png");

/// Menu label for a dictation: its first line, at most 40 characters.
fn recent_label(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(empty)".into();
    }
    let first = trimmed.lines().next().unwrap_or_default();
    let cut: String = first.chars().take(40).collect();
    if cut.chars().count() < trimmed.chars().count() {
        format!("{cut}…")
    } else {
        cut
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let recent = app.state::<Dictation>().recent();
    let modes = app.state::<AppState>().settings().modes;
    let has_ok = journal::last_ok(&recent).is_some();
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(
        app,
        "translate",
        "Translate",
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "paste-last",
        "Paste last dictation",
        has_ok,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "copy-last",
        "Copy last dictation",
        has_ok,
        None::<&str>,
    )?)?;
    let submenu = Submenu::with_id(app, "recent", "Recent dictations", !recent.is_empty())?;
    for (i, record) in recent.iter().take(RECENT).enumerate() {
        submenu.append(&MenuItem::with_id(
            app,
            format!("recent-{i}"),
            recent_label(&record.text),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    menu.append(&MenuItem::with_id(
        app,
        "history",
        "History…",
        true,
        None::<&str>,
    )?)?;
    if !modes.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        for mode in &modes {
            let label = format!("{} — double-tap {}", mode.name, mode.key.label());
            menu.append(&MenuItem::new(app, label, false, None::<&str>)?)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "settings",
        "Settings…",
        true,
        Some("CmdOrCtrl+,"),
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "quit",
        "Quit Hutarka",
        true,
        Some("CmdOrCtrl+Q"),
    )?)?;
    Ok(menu)
}

/// Rebuilds the menu: after a dictation and when modes change.
pub fn refresh(app: &AppHandle) {
    let built = menu(app);
    match (app.tray_by_id("main"), built) {
        (Some(tray), Ok(menu)) => {
            let _ = tray.set_menu(Some(menu));
        }
        (_, Err(e)) => log::error!("cannot build the tray menu: {e}"),
        _ => {}
    }
}

/// Paste last dictation: once the menu has closed, the app the user was
/// in is in front again.
fn paste_last(app: &AppHandle) {
    let recent = app.state::<Dictation>().recent();
    let Some(text) = journal::last_ok(&recent).map(|r| r.text.clone()) else {
        return;
    };
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let result = if crate::selection::accessibility_trusted() {
            crate::paste::paste_text(&handle, &text)
        } else {
            crate::paste::copy_text(&handle, &text)
        };
        if let Err(e) = result {
            log::error!("paste last dictation: {e}");
        }
    });
}

fn copy(app: &AppHandle, text: &str) {
    if let Err(e) = crate::paste::copy_text(app, text) {
        log::error!("copy dictation: {e}");
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id("main")
        .icon(Image::from_bytes(TRAY_ICON)?)
        .icon_as_template(true)
        .tooltip("Hutarka")
        .menu(&menu(app)?)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "translate" => crate::lookup::trigger(app),
            "paste-last" => paste_last(app),
            "copy-last" => {
                let recent = app.state::<Dictation>().recent();
                if let Some(r) = journal::last_ok(&recent) {
                    copy(app, &r.text);
                }
            }
            "history" => windows::open_history(app),
            "settings" => windows::open_settings(app, None),
            "quit" => app.exit(0),
            id => {
                if let Some(i) = id
                    .strip_prefix("recent-")
                    .and_then(|i| i.parse::<usize>().ok())
                    && let Some(r) = app.state::<Dictation>().recent().get(i)
                {
                    copy(app, &r.text);
                }
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_label_is_the_first_line_cut_at_40_chars() {
        assert_eq!(recent_label("Привет, мир."), "Привет, мир.");
        assert_eq!(recent_label("one\ntwo"), "one…");
        let long = "а".repeat(50);
        assert_eq!(recent_label(&long), format!("{}…", "а".repeat(40)));
        assert_eq!(recent_label("  "), "(empty)");
    }
}
