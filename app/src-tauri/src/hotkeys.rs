//! Global hotkeys: the translator, and starting a meeting recording audio
//! only or with a live transcript. Each is set in Settings › General.

use std::str::FromStr;

use serde::Deserialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::lookup::{AppState, save_settings};
use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyId {
    Translate,
    RecordAudio,
    RecordLive,
}

impl HotkeyId {
    pub const ALL: [HotkeyId; 3] = [Self::Translate, Self::RecordAudio, Self::RecordLive];

    /// As Settings › General names it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Translate => "Translate",
            Self::RecordAudio => "Record audio only",
            Self::RecordLive => "Record live transcript",
        }
    }

    pub fn of(self, s: &Settings) -> &str {
        match self {
            Self::Translate => &s.hotkey,
            Self::RecordAudio => &s.record_audio_hotkey,
            Self::RecordLive => &s.record_live_hotkey,
        }
    }

    fn set(self, s: &mut Settings, hotkey: String) {
        match self {
            Self::Translate => s.hotkey = hotkey,
            Self::RecordAudio => s.record_audio_hotkey = hotkey,
            Self::RecordLive => s.record_live_hotkey = hotkey,
        }
    }
}

/// Another hotkey already set to the same keys (`Cmd+Ctrl+A` is
/// `Ctrl+Cmd+A`).
fn taken_by(s: &Settings, id: HotkeyId, hotkey: &Shortcut) -> Option<HotkeyId> {
    HotkeyId::ALL
        .into_iter()
        .find(|&other| other != id && Shortcut::from_str(other.of(s)).is_ok_and(|o| o == *hotkey))
}

/// Makes `hotkey` do `id`'s action. Fires on release, so the hotkey's own
/// keys are up before Hutarka sends ⌘C to the source app.
fn register(app: &AppHandle, id: HotkeyId, hotkey: &str) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(hotkey, move |app, _shortcut, event| {
            if event.state != ShortcutState::Released {
                return;
            }
            match id {
                HotkeyId::Translate => crate::lookup::trigger(app),
                HotkeyId::RecordAudio | HotkeyId::RecordLive => {
                    let handle = app.clone();
                    std::thread::spawn(move || {
                        let live = id == HotkeyId::RecordLive;
                        if let Err(e) = crate::start_meeting(&handle, live, None) {
                            log::info!("{} hotkey: {e}", id.label());
                        }
                    });
                }
            }
        })
        .map_err(|e| e.to_string())
}

/// At startup: every hotkey; one taken by another app is logged and shows
/// as not active in Settings.
pub fn register_all(app: &AppHandle, s: &Settings) {
    for id in HotkeyId::ALL {
        let hotkey = id.of(s);
        if let Err(e) = register(app, id, hotkey) {
            log::error!("cannot register the {} hotkey {hotkey}: {e}", id.label());
        }
    }
}

/// Whether `id`'s hotkey is registered (false when another app had it).
pub fn active(app: &AppHandle, s: &Settings, id: HotkeyId) -> bool {
    app.global_shortcut().is_registered(id.of(s))
}

/// Switches one hotkey. On a bad, duplicate or taken shortcut, or a failed
/// save, the old one stays registered and the error comes back. Saving the
/// same hotkey registers it again when it is not registered (it was taken
/// when Hutarka started).
#[tauri::command]
pub fn set_hotkey(app: AppHandle, id: HotkeyId, hotkey: String) -> Result<(), String> {
    let hotkey = hotkey.trim().to_string();
    let parsed = Shortcut::from_str(&hotkey).map_err(|e| format!("Not a valid shortcut: {e}"))?;
    let settings = app.state::<AppState>().settings();
    if let Some(other) = taken_by(&settings, id, &parsed) {
        return Err(format!("{hotkey} is already the {} hotkey", other.label()));
    }
    let old = id.of(&settings).to_string();
    let shortcuts = app.global_shortcut();
    if old == hotkey {
        if shortcuts.is_registered(hotkey.as_str()) {
            return Ok(());
        }
        return register(&app, id, &hotkey).map_err(|e| format!("Cannot use {hotkey}: {e}"));
    }
    let restore_old = || {
        if let Err(back) = register(&app, id, &old) {
            log::error!("cannot restore hotkey {old}: {back}");
        }
    };
    let _ = shortcuts.unregister(old.as_str());
    if let Err(e) = register(&app, id, &hotkey) {
        restore_old();
        return Err(format!("Cannot use {hotkey}: {e}"));
    }
    let new = hotkey.clone();
    if let Err(e) = save_settings(&app, |s| {
        id.set(s, new);
        Ok(())
    }) {
        let _ = shortcuts.unregister(hotkey.as_str());
        restore_old();
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::defaults;

    fn key(s: &str) -> Shortcut {
        Shortcut::from_str(s).unwrap()
    }

    #[test]
    fn the_same_keys_in_another_order_are_taken() {
        let s = defaults().clone();
        assert_eq!(
            taken_by(&s, HotkeyId::RecordLive, &key("Cmd+Ctrl+A")),
            Some(HotkeyId::RecordAudio)
        );
        assert_eq!(
            taken_by(&s, HotkeyId::RecordAudio, &key("Ctrl+Alt+T")),
            Some(HotkeyId::Translate)
        );
        // Its own keys, or free ones, are not.
        assert_eq!(
            taken_by(&s, HotkeyId::RecordAudio, &key("Ctrl+Cmd+A")),
            None
        );
        assert_eq!(
            taken_by(&s, HotkeyId::RecordAudio, &key("Ctrl+Cmd+R")),
            None
        );
    }

    #[test]
    fn shipped_hotkeys_are_valid_and_distinct() {
        let s = defaults().clone();
        for id in HotkeyId::ALL {
            assert!(Shortcut::from_str(id.of(&s)).is_ok(), "{}", id.of(&s));
            assert_eq!(taken_by(&s, id, &key(id.of(&s))), None);
        }
    }
}
