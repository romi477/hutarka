//! Dictation modes: which key starts one, what is spoken, which model
//! recognizes it and which prompt runs after.

use serde::{Deserialize, Serialize};

use crate::settings::PromptSpec;
use crate::translator::Lang;

/// A key whose double-tap starts a mode. Side-specific: Right ⌘ is not Left ⌘.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKey {
    RightCommand,
    LeftCommand,
    RightOption,
    LeftOption,
    RightControl,
    RightShift,
    Fn,
}

impl TriggerKey {
    /// macOS virtual key code.
    pub fn key_code(self) -> u16 {
        match self {
            TriggerKey::RightCommand => 54,
            TriggerKey::LeftCommand => 55,
            TriggerKey::RightOption => 61,
            TriggerKey::LeftOption => 58,
            TriggerKey::RightControl => 62,
            TriggerKey::RightShift => 60,
            TriggerKey::Fn => 63,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TriggerKey::RightCommand => "Right ⌘",
            TriggerKey::LeftCommand => "Left ⌘",
            TriggerKey::RightOption => "Right ⌥",
            TriggerKey::LeftOption => "Left ⌥",
            TriggerKey::RightControl => "Right ⌃",
            TriggerKey::RightShift => "Right ⇧",
            TriggerKey::Fn => "Fn",
        }
    }
}

pub use hutarka_speech::ModelId as SpeechModelId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    /// Stable id ("english").
    pub id: String,
    /// What comes out ("English"): shown in Settings, the panel, History.
    pub name: String,
    /// Double-tap of this key starts the mode. None: the mode is inactive
    /// (kept in Settings, no key starts it).
    pub key: Option<TriggerKey>,
    /// What is spoken; passed to the speech model.
    pub language: Lang,
    pub model: SpeechModelId,
    /// None: the recognized text is pasted as is.
    pub prompt: Option<PromptSpec>,
}

/// A valid mode list: an id or a key already used keeps its first mode (any
/// number of modes may have no key).
pub fn normalize_modes(modes: Vec<Mode>) -> Vec<Mode> {
    let mut out: Vec<Mode> = Vec::with_capacity(modes.len());
    for m in modes {
        if !out
            .iter()
            .any(|o| o.id == m.id || (m.key.is_some() && o.key == m.key))
        {
            out.push(m);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::Lang;

    fn mode(id: &str, key: impl Into<Option<TriggerKey>>) -> Mode {
        Mode {
            id: id.into(),
            name: id.into(),
            key: key.into(),
            language: Lang::Ru,
            model: SpeechModelId::GigaamV3E2eRnnt,
            prompt: None,
        }
    }

    #[test]
    fn normalize_keeps_the_first_mode_of_a_key_and_of_an_id() {
        let out = normalize_modes(vec![
            mode("a", TriggerKey::RightOption),
            mode("b", TriggerKey::RightOption),
            mode("a", TriggerKey::Fn),
            mode("c", TriggerKey::Fn),
        ]);
        let ids: Vec<&str> = out.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
    }

    #[test]
    fn normalize_keeps_every_mode_without_a_key() {
        let out = normalize_modes(vec![mode("a", None), mode("b", None), mode("c", None)]);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn mode_without_prompt_round_trips() {
        let m = mode("raw", TriggerKey::RightShift);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["prompt"], serde_json::Value::Null);
        assert_eq!(json["model"], "gigaam-v3-e2e-rnnt");
        assert_eq!(json["key"], "right_shift");
        let back: Mode = serde_json::from_value(json).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn mode_without_a_key_round_trips() {
        let m = mode("off", None);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["key"], serde_json::Value::Null);
        let back: Mode = serde_json::from_value(json).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn key_codes_are_the_side_specific_ones() {
        assert_eq!(TriggerKey::RightCommand.key_code(), 54);
        assert_eq!(TriggerKey::LeftCommand.key_code(), 55);
        assert_eq!(TriggerKey::RightOption.key_code(), 61);
        assert_eq!(TriggerKey::LeftOption.key_code(), 58);
        assert_eq!(TriggerKey::RightControl.key_code(), 62);
        assert_eq!(TriggerKey::RightShift.key_code(), 60);
        assert_eq!(TriggerKey::Fn.key_code(), 63);
    }
}
