//! Global hotkeys: the translator (into the default language, and one per
//! language card that has its own), and starting a meeting recording audio
//! only or with a live transcript. The fixed ones are set in Settings ›
//! General, a card's in Settings › Translation.

use std::str::FromStr;

use serde::Deserialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::lookup::{AppState, save_settings};
use crate::settings::Settings;
use crate::translator::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyId {
    Translate,
    RecordAudio,
    RecordLive,
    /// A language card's own hotkey.
    TranslateInto(Lang),
}

impl HotkeyId {
    const FIXED: [HotkeyId; 3] = [Self::Translate, Self::RecordAudio, Self::RecordLive];

    /// The fixed hotkeys, then every card that has one.
    pub fn all(s: &Settings) -> Vec<HotkeyId> {
        let cards = s
            .targets
            .iter()
            .filter(|t| !t.hotkey.is_empty())
            .map(|t| Self::TranslateInto(t.lang));
        Self::FIXED.into_iter().chain(cards).collect()
    }

    /// As Settings names it.
    pub fn label(self) -> String {
        match self {
            Self::Translate => "Translate".into(),
            Self::RecordAudio => "Record audio only".into(),
            Self::RecordLive => "Record live transcript".into(),
            Self::TranslateInto(lang) => format!("{} translation", lang.name()),
        }
    }

    /// Empty for a card with no hotkey, or no card.
    pub fn of(self, s: &Settings) -> &str {
        match self {
            Self::Translate => &s.hotkey,
            Self::RecordAudio => &s.record_audio_hotkey,
            Self::RecordLive => &s.record_live_hotkey,
            Self::TranslateInto(lang) => s
                .targets
                .iter()
                .find(|t| t.lang == lang)
                .map_or("", |t| t.hotkey.as_str()),
        }
    }

    fn set(self, s: &mut Settings, hotkey: String) -> Result<(), String> {
        match self {
            Self::Translate => s.hotkey = hotkey,
            Self::RecordAudio => s.record_audio_hotkey = hotkey,
            Self::RecordLive => s.record_live_hotkey = hotkey,
            Self::TranslateInto(lang) => {
                s.targets
                    .iter_mut()
                    .find(|t| t.lang == lang)
                    .ok_or_else(|| format!("{} is not in the list", lang.name()))?
                    .hotkey = hotkey
            }
        }
        Ok(())
    }
}

/// Another hotkey already set to the same keys (`Cmd+Ctrl+A` is
/// `Ctrl+Cmd+A`).
fn taken_by(s: &Settings, id: HotkeyId, hotkey: &Shortcut) -> Option<HotkeyId> {
    HotkeyId::all(s)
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
                HotkeyId::Translate => crate::lookup::trigger(app, None),
                HotkeyId::TranslateInto(lang) => crate::lookup::trigger(app, Some(lang)),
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

/// Lets go of a hotkey that no longer does anything (its card was removed).
pub fn forget(app: &AppHandle, hotkey: &str) {
    if !hotkey.is_empty() {
        let _ = app.global_shortcut().unregister(hotkey);
    }
}

/// At startup: every hotkey; one taken by another app is logged and shows
/// as not active in Settings.
pub fn register_all(app: &AppHandle, s: &Settings) {
    for id in HotkeyId::all(s) {
        let hotkey = id.of(s);
        if let Err(e) = register(app, id, hotkey) {
            log::error!("cannot register the {} hotkey {hotkey}: {e}", id.label());
        }
    }
}

/// Whether `id`'s hotkey is registered (false when another app had it).
pub fn active(app: &AppHandle, s: &Settings, id: HotkeyId) -> bool {
    let hotkey = id.of(s);
    !hotkey.is_empty() && app.global_shortcut().is_registered(hotkey)
}

/// Switches one hotkey. On a bad, duplicate or taken shortcut, or a failed
/// save, the old one stays registered and the error comes back. Saving the
/// same hotkey registers it again when it is not registered (it was taken
/// when Hutarka started). An empty hotkey removes a card's; the fixed ones
/// cannot be empty.
#[tauri::command]
pub fn set_hotkey(app: AppHandle, id: HotkeyId, hotkey: String) -> Result<(), String> {
    let hotkey = hotkey.trim().to_string();
    let settings = app.state::<AppState>().settings();
    let old = id.of(&settings).to_string();
    let shortcuts = app.global_shortcut();
    if hotkey.is_empty() {
        if !matches!(id, HotkeyId::TranslateInto(_)) {
            return Err("Enter a shortcut".into());
        }
        save_settings(&app, |s| id.set(s, String::new()))?;
        forget(&app, &old);
        return Ok(());
    }
    let parsed = Shortcut::from_str(&hotkey).map_err(|e| format!("Not a valid shortcut: {e}"))?;
    if let Some(other) = taken_by(&settings, id, &parsed) {
        return Err(format!("{hotkey} is already the {} hotkey", other.label()));
    }
    if old == hotkey {
        if shortcuts.is_registered(hotkey.as_str()) {
            return Ok(());
        }
        return register(&app, id, &hotkey).map_err(|e| format!("Cannot use {hotkey}: {e}"));
    }
    let restore_old = || {
        if !old.is_empty()
            && let Err(back) = register(&app, id, &old)
        {
            log::error!("cannot restore hotkey {old}: {back}");
        }
    };
    forget(&app, &old);
    if let Err(e) = register(&app, id, &hotkey) {
        restore_old();
        return Err(format!("Cannot use {hotkey}: {e}"));
    }
    let new = hotkey.clone();
    if let Err(e) = save_settings(&app, |s| id.set(s, new)) {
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
    fn a_card_hotkey_conflicts_both_ways() {
        let mut s = defaults().clone();
        let lang = s.targets[1].lang;
        let card = HotkeyId::TranslateInto(lang);
        assert_eq!(card.of(&s), "");
        assert!(!HotkeyId::all(&s).contains(&card));
        card.set(&mut s, "Ctrl+Alt+P".into()).unwrap();
        assert_eq!(card.of(&s), "Ctrl+Alt+P");
        assert!(HotkeyId::all(&s).contains(&card));
        // A card cannot take a fixed hotkey's keys, nor a fixed one a card's.
        assert_eq!(
            taken_by(&s, card, &key("Alt+Ctrl+T")),
            Some(HotkeyId::Translate)
        );
        assert_eq!(
            taken_by(&s, HotkeyId::RecordLive, &key("Ctrl+Alt+P")),
            Some(card)
        );
        assert_eq!(card.label(), format!("{} translation", lang.name()));
        // Cleared, it is no hotkey at all.
        card.set(&mut s, String::new()).unwrap();
        assert!(!HotkeyId::all(&s).contains(&card));
        assert_eq!(taken_by(&s, HotkeyId::RecordLive, &key("Ctrl+Alt+P")), None);
    }

    #[test]
    fn a_language_without_a_card_has_no_hotkey_to_set() {
        let mut s = defaults().clone();
        let missing = crate::translator::Lang::ALL
            .into_iter()
            .find(|l| !s.targets.iter().any(|t| t.lang == *l))
            .unwrap();
        let card = HotkeyId::TranslateInto(missing);
        assert_eq!(card.of(&s), "");
        assert!(card.set(&mut s, "Ctrl+Alt+P".into()).is_err());
    }

    #[test]
    fn ids_read_as_settings_sends_them() {
        // The shapes of `HotkeyId` in app/src/lib/api.ts.
        let id = |json: &str| serde_json::from_str::<HotkeyId>(json).unwrap();
        assert_eq!(id(r#""translate""#), HotkeyId::Translate);
        assert_eq!(id(r#""record_audio""#), HotkeyId::RecordAudio);
        assert_eq!(id(r#""record_live""#), HotkeyId::RecordLive);
        assert_eq!(
            id(r#"{"translate_into":"pl"}"#),
            HotkeyId::TranslateInto(crate::translator::Lang::Pl)
        );
    }

    #[test]
    fn shipped_hotkeys_are_valid_and_distinct() {
        let s = defaults().clone();
        for id in HotkeyId::all(&s) {
            assert!(Shortcut::from_str(id.of(&s)).is_ok(), "{}", id.of(&s));
            assert_eq!(taken_by(&s, id, &key(id.of(&s))), None);
        }
    }
}
