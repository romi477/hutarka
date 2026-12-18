//! App settings: API key, hotkey, translation targets and prompts. Stored
//! in `settings.json` in the app data directory (never in `~/Hutarka`),
//! written by Hutarka itself (see `settings_file`), never sent to a webview.
//! Starting values come from `resources/default-settings.json`, not code.

use crate::meeting::translation::Selection;
use std::sync::OnceLock;

use hutarka_llm::{Effort, Request};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::dictation::mode::{Mode, normalize_modes};
use crate::settings_file::{self, Loaded};
use crate::translator::{Kind, Lang, Style, render};

const DEFAULTS_JSON: &str = include_str!("../resources/default-settings.json");
const STORE_FILE: &str = "settings.json";
const STORE_KEY: &str = "settings";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSpec {
    pub system: String,
    pub model: String,
    pub effort: Effort,
}

/// One target-language card: what to translate into, with which prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub lang: Lang,
    /// Every lookup starts with the default card; exactly one has it.
    pub default: bool,
    pub prompt: PromptSpec,
    /// Translates the selection straight into this language; empty for none.
    #[serde(default)]
    pub hotkey: String,
}

/// The prompts shared by every target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompts {
    pub word: PromptSpec,
    pub explain: PromptSpec,
    /// Checks a sentence: correct or not, and a better version.
    pub check: PromptSpec,
    /// Translates one line of a meeting transcript into Russian.
    pub meeting: PromptSpec,
    /// Corrects the recognition errors of a batch of meeting lines.
    pub correction: PromptSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub api_key: String,
    /// The translator's hotkey.
    pub hotkey: String,
    /// Starts an audio-only meeting recording.
    pub record_audio_hotkey: String,
    /// Starts a meeting recording with a live transcript.
    pub record_live_hotkey: String,
    pub explain: bool,
    /// The popup's Check switch; not on together with `explain`.
    pub check: bool,
    /// Ordered as in Settings and in the popup menu. Never empty, no language
    /// twice, exactly one default (see `normalize`).
    pub targets: Vec<Target>,
    pub prompts: Prompts,
    /// Dictation modes, in Settings order. No id and no key twice.
    pub modes: Vec<Mode>,
    /// The microphone dictation and meetings record from: a CoreAudio
    /// device UID, or `None` for the Mac's default input.
    #[serde(default)]
    pub microphone: Option<String>,
    /// What live meetings are spoken in; picks the live model.
    #[serde(default)]
    pub meeting_language: MeetingLanguage,
    /// The longest piece of continuous speech a live transcript reads at
    /// once, in seconds (4 to 15): shorter shows fast talk sooner.
    #[serde(default = "default_live_cut_s")]
    pub live_cut_s: u64,
    /// The meeting window shows a translation next to every line.
    #[serde(default)]
    pub meeting_translate: bool,
    /// The other side's lines are translated without asking.
    #[serde(default)]
    pub meeting_translate_auto: bool,
    /// What meeting lines are translated into.
    #[serde(default = "default_translate_to")]
    pub meeting_translate_to: Lang,
    /// Which of the other side's lines Auto translates.
    #[serde(default)]
    pub meeting_translate_selection: Selection,
    /// A dictated text is pasted without the full stop that ends it
    /// (Settings › Speech).
    #[serde(default = "default_true")]
    pub drop_final_period: bool,
    /// A dictated single word is pasted in lower case unless it is a name,
    /// an abbreviation or a word of the dictionary (Settings › Speech).
    #[serde(default = "default_true")]
    pub lowercase_single_word: bool,
    /// A meeting recording starts with Auto-stop on: it stops after five
    /// minutes without sound.
    #[serde(default)]
    pub stop_on_silence: bool,
}

fn default_true() -> bool {
    true
}

fn default_translate_to() -> Lang {
    Lang::Ru
}

pub const LIVE_CUT_MIN_S: u64 = 4;
pub const LIVE_CUT_MAX_S: u64 = 15;
/// Measured on a live English interview (2026-11-30): 6 s cuts the errors of
/// 4 s by about a fifth for one second more of waiting.
pub const LIVE_CUT_DEFAULT_S: u64 = 6;

fn default_live_cut_s() -> u64 {
    LIVE_CUT_DEFAULT_S
}

/// A live meeting's language. Parakeet Ultra ignores language hints, so the
/// choice is the model: Auto is Parakeet Ultra (English, Polish and more,
/// language detected per piece), Russian is GigaAM v3 CTC, which writes
/// nothing but Russian and drops fewer phrases than its RNN-T twin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeetingLanguage {
    #[default]
    Auto,
    Russian,
}

impl MeetingLanguage {
    pub const ALL: [Self; 2] = [Self::Auto, Self::Russian];

    /// As the menu and the windows name it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Russian => "Russian",
        }
    }

    /// The same word as in `settings.json` and `meeting.json`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Russian => "russian",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == id)
    }
}

impl Default for Settings {
    fn default() -> Self {
        defaults().clone()
    }
}

/// The default file, read with every field required.
#[derive(Deserialize)]
struct DefaultFile {
    api_key: String,
    hotkey: String,
    record_audio_hotkey: String,
    record_live_hotkey: String,
    explain: bool,
    translate_template: PromptSpec,
    /// Earlier shipped templates: a stored card still carrying one of them
    /// unedited gets the current template on load.
    previous_translate_templates: Vec<String>,
    targets: Vec<DefaultTarget>,
    prompts: Prompts,
    /// Earlier shipped Word and Explain prompts, replaced on load when stored
    /// unedited.
    previous_prompts: PreviousPrompts,
    /// The prompt a new mode, or a mode given a prompt, starts with.
    mode_template: PromptSpec,
    dictation_output_format: String,
    modes: Vec<Mode>,
}

#[derive(Deserialize)]
struct PreviousPrompts {
    word: Vec<String>,
    explain: Vec<String>,
    check: Vec<String>,
    meeting: Vec<String>,
}

#[derive(Deserialize)]
struct DefaultTarget {
    lang: Lang,
    default: bool,
}

struct Shipped {
    settings: Settings,
    template: PromptSpec,
    previous_templates: Vec<String>,
    previous_word: Vec<String>,
    previous_explain: Vec<String>,
    previous_check: Vec<String>,
    previous_meeting: Vec<String>,
    mode_template: PromptSpec,
    dictation_output_format: String,
}

/// The embedded file is checked by the tests, so a broken one is a build bug.
fn shipped() -> &'static Shipped {
    static SHIPPED: OnceLock<Shipped> = OnceLock::new();
    SHIPPED.get_or_init(|| {
        let f: DefaultFile =
            serde_json::from_str(DEFAULTS_JSON).expect("resources/default-settings.json is valid");
        let template = f.translate_template;
        let targets = f
            .targets
            .into_iter()
            .map(|t| Target {
                lang: t.lang,
                default: t.default,
                prompt: template_for(&template, t.lang),
                hotkey: String::new(),
            })
            .collect();
        Shipped {
            settings: Settings {
                api_key: f.api_key,
                hotkey: f.hotkey,
                record_audio_hotkey: f.record_audio_hotkey,
                record_live_hotkey: f.record_live_hotkey,
                explain: f.explain,
                check: false,
                targets,
                prompts: f.prompts,
                modes: f.modes,
                microphone: None,
                meeting_language: MeetingLanguage::Auto,
                live_cut_s: LIVE_CUT_DEFAULT_S,
                meeting_translate: false,
                meeting_translate_auto: false,
                meeting_translate_to: Lang::Ru,
                meeting_translate_selection: Selection::Essential,
                drop_final_period: true,
                lowercase_single_word: true,
                stop_on_silence: false,
            },
            template,
            previous_templates: f.previous_translate_templates,
            previous_word: f.previous_prompts.word,
            previous_explain: f.previous_prompts.explain,
            previous_check: f.previous_prompts.check,
            previous_meeting: f.previous_prompts.meeting,
            mode_template: f.mode_template,
            dictation_output_format: f.dictation_output_format,
        }
    })
}

/// Settings as shipped.
pub fn defaults() -> &'static Settings {
    &shipped().settings
}

/// The output format appended to every LLM-backed dictation mode.
pub fn dictation_output_format() -> &'static str {
    &shipped().dictation_output_format
}

fn template_for(template: &PromptSpec, lang: Lang) -> PromptSpec {
    PromptSpec {
        system: render(&template.system, lang),
        ..template.clone()
    }
}

/// The shipped translation prompt for `lang`.
fn translate_default(lang: Lang) -> PromptSpec {
    template_for(&shipped().template, lang)
}

/// Makes a target list valid: a repeated language keeps its first card, the
/// first card marked default keeps the mark (the first card gets it when
/// none has it), and an empty list becomes the shipped cards.
pub fn normalize(targets: Vec<Target>) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::with_capacity(targets.len());
    for t in targets {
        if !out.iter().any(|o| o.lang == t.lang) {
            out.push(t);
        }
    }
    if out.is_empty() {
        return defaults().targets.clone();
    }
    let first_default = out.iter().position(|t| t.default).unwrap_or(0);
    for (i, t) in out.iter_mut().enumerate() {
        t.default = i == first_default;
    }
    out
}

/// One editable prompt: `"translate:ru"`, `"word"`, `"explain"`, `"check"`,
/// `"meeting"` or `"correction"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptId {
    Translate(Lang),
    Word,
    Explain,
    Check,
    Meeting,
    Correction,
}

impl Serialize for PromptId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            PromptId::Word => s.serialize_str("word"),
            PromptId::Explain => s.serialize_str("explain"),
            PromptId::Check => s.serialize_str("check"),
            PromptId::Meeting => s.serialize_str("meeting"),
            PromptId::Correction => s.serialize_str("correction"),
            PromptId::Translate(lang) => {
                let code = serde_json::to_value(lang).map_err(serde::ser::Error::custom)?;
                s.serialize_str(&format!("translate:{}", code.as_str().unwrap_or_default()))
            }
        }
    }
}

impl<'de> Deserialize<'de> for PromptId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        match raw.as_str() {
            "word" => Ok(PromptId::Word),
            "explain" => Ok(PromptId::Explain),
            "check" => Ok(PromptId::Check),
            "meeting" => Ok(PromptId::Meeting),
            "correction" => Ok(PromptId::Correction),
            other => {
                let code = other
                    .strip_prefix("translate:")
                    .ok_or_else(|| serde::de::Error::custom(format!("unknown prompt {other}")))?;
                serde_json::from_value(Value::from(code))
                    .map(PromptId::Translate)
                    .map_err(serde::de::Error::custom)
            }
        }
    }
}

impl Settings {
    /// The popup's remembered switch.
    pub fn style(&self) -> Style {
        if self.explain {
            Style::Explain
        } else if self.check {
            Style::Check
        } else {
            Style::Plain
        }
    }

    pub fn set_style(&mut self, style: Style) {
        self.explain = style == Style::Explain;
        self.check = style == Style::Check;
    }

    /// The language every lookup starts with.
    pub fn default_target(&self) -> Lang {
        self.targets
            .iter()
            .find(|t| t.default)
            .or_else(|| self.targets.first())
            .map_or(Lang::En, |t| t.lang)
    }

    /// The prompt to use. A target with no card (removed while the popup
    /// still shows it) gets the shipped translation prompt.
    pub fn prompt(&self, id: PromptId) -> PromptSpec {
        match id {
            PromptId::Translate(lang) => self
                .targets
                .iter()
                .find(|t| t.lang == lang)
                .map_or_else(|| translate_default(lang), |t| t.prompt.clone()),
            PromptId::Word => self.prompts.word.clone(),
            PromptId::Explain => self.prompts.explain.clone(),
            PromptId::Check => self.prompts.check.clone(),
            PromptId::Meeting => self.prompts.meeting.clone(),
            PromptId::Correction => self.prompts.correction.clone(),
        }
    }

    /// Ignored for a target with no card.
    pub fn set_prompt(&mut self, id: PromptId, spec: PromptSpec) {
        match id {
            PromptId::Translate(lang) => {
                if let Some(t) = self.targets.iter_mut().find(|t| t.lang == lang) {
                    t.prompt = spec;
                }
            }
            PromptId::Word => self.prompts.word = spec,
            PromptId::Explain => self.prompts.explain = spec,
            PromptId::Check => self.prompts.check = spec,
            PromptId::Meeting => self.prompts.meeting = spec,
            PromptId::Correction => self.prompts.correction = spec,
        }
    }

    /// Adds a card at the end with the shipped prompt.
    pub fn add_target(&mut self, lang: Lang) -> Result<(), String> {
        if self.targets.iter().any(|t| t.lang == lang) {
            return Err(format!("{} is already in the list", lang.name()));
        }
        self.targets.push(Target {
            lang,
            default: false,
            prompt: translate_default(lang),
            hotkey: String::new(),
        });
        Ok(())
    }

    /// The default card cannot be removed, so the list never ends up empty.
    pub fn remove_target(&mut self, lang: Lang) -> Result<(), String> {
        let i = self
            .targets
            .iter()
            .position(|t| t.lang == lang)
            .ok_or_else(|| format!("{} is not in the list", lang.name()))?;
        if self.targets[i].default {
            return Err("Make another language the default first".into());
        }
        self.targets.remove(i);
        Ok(())
    }

    /// Saves a dictation mode: replaces the one with its id, or adds it at
    /// the end. A key another mode uses is refused.
    pub fn save_mode(&mut self, mode: Mode) -> Result<(), String> {
        if mode.model == hutarka_speech::catalog::SPEAKERS {
            return Err("Choose a speech recognition model for dictation".into());
        }
        if mode.id.trim().is_empty() || mode.name.trim().is_empty() {
            return Err("A mode needs a name".into());
        }
        if let Some(key) = mode.key
            && let Some(other) = self
                .modes
                .iter()
                .find(|m| m.key == Some(key) && m.id != mode.id)
        {
            return Err(format!("{} is already used by {}", key.label(), other.name));
        }
        match self.modes.iter_mut().find(|m| m.id == mode.id) {
            Some(slot) => *slot = mode,
            None => self.modes.push(mode),
        }
        Ok(())
    }

    pub fn delete_mode(&mut self, id: &str) -> Result<(), String> {
        let i = self
            .modes
            .iter()
            .position(|m| m.id == id)
            .ok_or_else(|| format!("No mode {id}"))?;
        self.modes.remove(i);
        Ok(())
    }

    pub fn set_default_target(&mut self, lang: Lang) -> Result<(), String> {
        if !self.targets.iter().any(|t| t.lang == lang) {
            return Err(format!("{} is not in the list", lang.name()));
        }
        for t in &mut self.targets {
            t.default = t.lang == lang;
        }
        Ok(())
    }
}

/// Settings as the Settings window sees them: the key itself never leaves
/// the Rust side.
#[derive(Debug, Clone, Serialize)]
pub struct SettingsView {
    /// The app's version, shown in Settings › General.
    pub version: &'static str,
    pub has_api_key: bool,
    /// The key's last six characters, to tell which key is saved; None for
    /// no key or a key too short to show part of it safely.
    pub api_key_end: Option<String>,
    pub hotkey: String,
    /// The hotkey is registered (false when another app had it at startup).
    /// Filled in by the command, which can ask the shortcut plugin.
    pub hotkey_active: bool,
    pub record_audio_hotkey: String,
    pub record_audio_hotkey_active: bool,
    pub record_live_hotkey: String,
    pub record_live_hotkey_active: bool,
    /// Cards whose hotkey is set but not registered (another app has it).
    /// Filled in by the command.
    pub inactive_target_hotkeys: Vec<Lang>,
    pub explain: bool,
    pub check: bool,
    pub targets: Vec<Target>,
    pub prompts: Prompts,
    pub modes: Vec<Mode>,
    /// The prompt Settings › Speech starts a new mode's prompt with.
    pub mode_template: PromptSpec,
    /// Every language a card can have, in list order.
    pub languages: Vec<Lang>,
    pub meeting_language: MeetingLanguage,
    pub live_cut_s: u64,
    pub meeting_translate: bool,
    pub meeting_translate_auto: bool,
    pub meeting_translate_to: Lang,
    pub meeting_translate_selection: Selection,
    pub drop_final_period: bool,
    pub lowercase_single_word: bool,
    pub stop_on_silence: bool,
}

/// Last six characters of a key of at least 20 (real keys are ~100).
fn key_end(key: &str) -> Option<String> {
    let chars: Vec<char> = key.trim().chars().collect();
    (chars.len() >= 20).then(|| chars[chars.len() - 6..].iter().collect())
}

impl From<&Settings> for SettingsView {
    fn from(s: &Settings) -> Self {
        SettingsView {
            version: env!("CARGO_PKG_VERSION"),
            has_api_key: !s.api_key.trim().is_empty(),
            api_key_end: key_end(&s.api_key),
            hotkey: s.hotkey.clone(),
            hotkey_active: true,
            record_audio_hotkey: s.record_audio_hotkey.clone(),
            record_audio_hotkey_active: true,
            record_live_hotkey: s.record_live_hotkey.clone(),
            record_live_hotkey_active: true,
            inactive_target_hotkeys: vec![],
            explain: s.explain,
            check: s.check,
            targets: s.targets.clone(),
            prompts: s.prompts.clone(),
            modes: s.modes.clone(),
            mode_template: shipped().mode_template.clone(),
            languages: Lang::ALL.to_vec(),
            meeting_language: s.meeting_language,
            live_cut_s: s.live_cut_s,
            meeting_translate: s.meeting_translate,
            meeting_translate_auto: s.meeting_translate_auto,
            drop_final_period: s.drop_final_period,
            lowercase_single_word: s.lowercase_single_word,
            stop_on_silence: s.stop_on_silence,
            meeting_translate_to: s.meeting_translate_to,
            meeting_translate_selection: s.meeting_translate_selection,
        }
    }
}

/// The shipped value of one prompt ("Reset to default").
pub fn default_prompt(id: PromptId) -> PromptSpec {
    match id {
        PromptId::Translate(lang) => translate_default(lang),
        PromptId::Word => defaults().prompts.word.clone(),
        PromptId::Explain => defaults().prompts.explain.clone(),
        PromptId::Check => defaults().prompts.check.clone(),
        PromptId::Meeting => defaults().prompts.meeting.clone(),
        PromptId::Correction => defaults().prompts.correction.clone(),
    }
}

/// The request for a lookup: prompt chosen by kind, placeholders filled.
pub fn build_request(settings: &Settings, text: &str, to: Lang, kind: Kind) -> Request {
    let id = match kind {
        Kind::Text => PromptId::Translate(to),
        Kind::Word => PromptId::Word,
        Kind::Explain => PromptId::Explain,
        Kind::Check => PromptId::Check,
    };
    let spec = settings.prompt(id);
    let mut req = Request::new(spec.model.clone(), render(&spec.system, to), text);
    req.effort = spec.effort;
    req
}

fn settings_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(STORE_FILE))
        .map_err(|e| format!("no app data folder: {e}"))
}

/// Stored settings, or the defaults when nothing is stored yet. A file that
/// cannot be read or parsed is moved aside (`settings.json.broken-<time>`) so
/// the key and prompts in it can still be recovered by hand, then defaults.
pub fn load(app: &AppHandle) -> Settings {
    let path = match settings_path(app) {
        Ok(path) => path,
        Err(e) => {
            log::error!("{e}");
            return Settings::default();
        }
    };
    let stored = match settings_file::read(&path) {
        Loaded::Missing => return Settings::default(),
        Loaded::Unreadable(e) => {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
            match settings_file::set_aside(&path, &stamp) {
                Ok(kept) => log::error!(
                    "cannot read settings ({e}); kept as {}, defaults used",
                    kept.display()
                ),
                Err(move_err) => log::error!(
                    "cannot read settings ({e}) nor move the file aside ({move_err}); defaults used"
                ),
            }
            return Settings::default();
        }
        Loaded::Stored(value) => value,
    };
    let (settings, bad) = match stored.get(STORE_KEY).cloned() {
        Some(stored) => from_stored(stored),
        None => (Settings::default(), vec![STORE_KEY.to_owned()]),
    };
    if !bad.is_empty() {
        // The next save drops what could not be read: keep a copy first.
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let kept = settings_file::copy_aside(&path, &stamp).map_or_else(
            |e| format!("no copy kept: {e}"),
            |p| format!("copy kept as {}", p.display()),
        );
        log::error!(
            "invalid stored settings, defaults used for: {} ({kept})",
            bad.join(", ")
        );
    }
    settings
}

/// Reads stored settings field by field: an invalid field (hand edit) takes
/// its default and is named in the returned list, while the rest (the key,
/// edited prompts) is kept, so the next save does not wipe it. Fields of
/// older versions (`english_target`, `prompts.translate`) are ignored, and
/// prompts still carrying an earlier shipped text get the current one.
fn from_stored(stored: Value) -> (Settings, Vec<String>) {
    let mut s = Settings::default();
    let mut bad = Vec::new();
    let Some(obj) = stored.as_object() else {
        return (s, vec!["settings".into()]);
    };
    fn take<T: DeserializeOwned>(
        v: Option<&Value>,
        name: &str,
        slot: &mut T,
        bad: &mut Vec<String>,
    ) {
        if let Some(v) = v {
            match serde_json::from_value(v.clone()) {
                Ok(x) => *slot = x,
                Err(_) => bad.push(name.to_string()),
            }
        }
    }
    take(obj.get("api_key"), "api_key", &mut s.api_key, &mut bad);
    take(obj.get("hotkey"), "hotkey", &mut s.hotkey, &mut bad);
    take(
        obj.get("record_audio_hotkey"),
        "record_audio_hotkey",
        &mut s.record_audio_hotkey,
        &mut bad,
    );
    take(
        obj.get("record_live_hotkey"),
        "record_live_hotkey",
        &mut s.record_live_hotkey,
        &mut bad,
    );
    take(obj.get("explain"), "explain", &mut s.explain, &mut bad);
    take(obj.get("check"), "check", &mut s.check, &mut bad);
    if s.explain && s.check {
        s.check = false;
    }
    // `meeting_mic` was the meetings-only choice of 0.2.0 builds.
    take(
        obj.get("microphone").or(obj.get("meeting_mic")),
        "microphone",
        &mut s.microphone,
        &mut bad,
    );
    take(
        obj.get("meeting_language"),
        "meeting_language",
        &mut s.meeting_language,
        &mut bad,
    );
    take(
        obj.get("live_cut_s"),
        "live_cut_s",
        &mut s.live_cut_s,
        &mut bad,
    );
    s.live_cut_s = s.live_cut_s.clamp(LIVE_CUT_MIN_S, LIVE_CUT_MAX_S);
    take(
        obj.get("meeting_translate"),
        "meeting_translate",
        &mut s.meeting_translate,
        &mut bad,
    );
    take(
        obj.get("meeting_translate_auto"),
        "meeting_translate_auto",
        &mut s.meeting_translate_auto,
        &mut bad,
    );
    take(
        obj.get("stop_on_silence"),
        "stop_on_silence",
        &mut s.stop_on_silence,
        &mut bad,
    );
    take(
        obj.get("drop_final_period"),
        "drop_final_period",
        &mut s.drop_final_period,
        &mut bad,
    );
    take(
        obj.get("lowercase_single_word"),
        "lowercase_single_word",
        &mut s.lowercase_single_word,
        &mut bad,
    );
    take(
        obj.get("meeting_translate_to"),
        "meeting_translate_to",
        &mut s.meeting_translate_to,
        &mut bad,
    );
    take(
        obj.get("meeting_translate_selection"),
        "meeting_translate_selection",
        &mut s.meeting_translate_selection,
        &mut bad,
    );
    match obj.get("targets") {
        None => {}
        Some(Value::Array(cards)) => {
            s.targets = cards
                .iter()
                .enumerate()
                .filter_map(|(i, card)| {
                    let parsed = stored_target(card);
                    if parsed.is_none() {
                        bad.push(format!("targets[{i}]"));
                    }
                    parsed
                })
                .collect();
        }
        Some(_) => bad.push("targets".into()),
    }
    s.targets = normalize(std::mem::take(&mut s.targets));
    match obj.get("modes") {
        None => {}
        Some(Value::Array(modes)) => {
            s.modes = normalize_modes(
                modes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| {
                        let parsed = serde_json::from_value::<Mode>(m.clone()).ok();
                        if parsed.is_none() {
                            bad.push(format!("modes[{i}]"));
                        }
                        parsed.map(|mut mode| {
                            if mode.model == hutarka_speech::catalog::SPEAKERS {
                                mode.model = defaults()
                                    .modes
                                    .iter()
                                    .find(|default| default.id == mode.id)
                                    .map_or(hutarka_speech::ModelId::GigaamV3E2eRnnt, |default| {
                                        default.model
                                    });
                            }
                            mode
                        })
                    })
                    .collect(),
            );
        }
        Some(_) => bad.push("modes".into()),
    }
    match obj.get("prompts") {
        None => {}
        Some(Value::Object(prompts)) => {
            take(
                prompts.get("word"),
                "prompts.word",
                &mut s.prompts.word,
                &mut bad,
            );
            take(
                prompts.get("explain"),
                "prompts.explain",
                &mut s.prompts.explain,
                &mut bad,
            );
            take(
                prompts.get("check"),
                "prompts.check",
                &mut s.prompts.check,
                &mut bad,
            );
            take(
                prompts.get("meeting"),
                "prompts.meeting",
                &mut s.prompts.meeting,
                &mut bad,
            );
            take(
                prompts.get("correction"),
                "prompts.correction",
                &mut s.prompts.correction,
                &mut bad,
            );
        }
        Some(_) => bad.push("prompts".into()),
    }
    let base = &defaults().prompts;
    if shipped()
        .previous_meeting
        .contains(&s.prompts.meeting.system)
    {
        s.prompts.meeting.system = base.meeting.system.clone();
    }
    if shipped().previous_word.contains(&s.prompts.word.system) {
        s.prompts.word.system = base.word.system.clone();
    }
    if shipped()
        .previous_explain
        .contains(&s.prompts.explain.system)
    {
        s.prompts.explain.system = base.explain.system.clone();
    }
    if shipped().previous_check.contains(&s.prompts.check.system) {
        s.prompts.check.system = base.check.system.clone();
    }
    (s, bad)
}

/// One stored card; a card without a prompt gets the shipped one, so a
/// broken card costs only itself. An unedited earlier shipped prompt is
/// replaced by the current one (model and effort are kept).
fn stored_target(card: &Value) -> Option<Target> {
    #[derive(Deserialize)]
    struct Stored {
        lang: Lang,
        #[serde(default)]
        default: bool,
        prompt: Option<PromptSpec>,
        #[serde(default)]
        hotkey: String,
    }
    let c: Stored = serde_json::from_value(card.clone()).ok()?;
    let mut prompt = c.prompt.unwrap_or_else(|| translate_default(c.lang));
    let stale = shipped()
        .previous_templates
        .iter()
        .any(|old| render(old, c.lang) == prompt.system);
    if stale {
        prompt.system = translate_default(c.lang).system;
    }
    Some(Target {
        lang: c.lang,
        default: c.default,
        prompt,
        hotkey: c.hotkey,
    })
}

/// Writes the settings; done only when the file is safely replaced.
pub fn save(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let path = settings_path(app)?;
    let value = serde_json::json!({ STORE_KEY: settings });
    settings_file::write(&path, &value).map_err(|e| format!("cannot save settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(lang: Lang, default: bool) -> Target {
        Target {
            lang,
            default,
            prompt: translate_default(lang),
            hotkey: String::new(),
        }
    }

    fn langs(targets: &[Target]) -> Vec<(Lang, bool)> {
        targets.iter().map(|t| (t.lang, t.default)).collect()
    }

    #[test]
    fn live_cut_is_kept_within_four_to_fifteen_seconds() {
        assert!(!from_stored(json!({})).0.stop_on_silence);
        assert!(
            from_stored(json!({"stop_on_silence": true}))
                .0
                .stop_on_silence
        );
        assert!(from_stored(json!({})).0.drop_final_period);
        assert!(
            !from_stored(json!({"drop_final_period": false}))
                .0
                .drop_final_period
        );
        assert!(from_stored(json!({})).0.lowercase_single_word);
        assert!(
            !from_stored(json!({"lowercase_single_word": false}))
                .0
                .lowercase_single_word
        );
        assert_eq!(from_stored(json!({})).0.live_cut_s, 6);
        assert_eq!(from_stored(json!({"live_cut_s": 6})).0.live_cut_s, 6);
        assert_eq!(from_stored(json!({"live_cut_s": 99})).0.live_cut_s, 15);
        assert_eq!(from_stored(json!({"live_cut_s": 1})).0.live_cut_s, 4);
        let (s, bad) = from_stored(json!({"live_cut_s": "fast"}));
        assert_eq!(s.live_cut_s, 6);
        assert_eq!(bad, vec!["live_cut_s".to_string()]);
    }

    #[test]
    fn meeting_language_ids_match_the_stored_words() {
        for language in MeetingLanguage::ALL {
            assert_eq!(MeetingLanguage::from_id(language.id()), Some(language));
            assert_eq!(
                serde_json::to_value(language).unwrap(),
                json!(language.id())
            );
        }
        assert_eq!(MeetingLanguage::from_id("klingon"), None);
    }

    #[test]
    fn meeting_language_is_kept_and_a_bad_one_falls_back_to_auto() {
        let (s, bad) = from_stored(json!({"meeting_language": "russian"}));
        assert_eq!(s.meeting_language, MeetingLanguage::Russian);
        assert!(bad.is_empty());
        assert_eq!(
            from_stored(json!({})).0.meeting_language,
            MeetingLanguage::Auto
        );
        let (s, bad) = from_stored(json!({"meeting_language": "klingon"}));
        assert_eq!(s.meeting_language, MeetingLanguage::Auto);
        assert_eq!(bad, vec!["meeting_language".to_string()]);
    }

    #[test]
    fn microphone_is_kept_and_absent_means_default_input() {
        let (s, bad) = from_stored(json!({"microphone": "BuiltInHeadphoneInputDevice"}));
        assert_eq!(s.microphone.as_deref(), Some("BuiltInHeadphoneInputDevice"));
        assert!(bad.is_empty());
        assert_eq!(from_stored(json!({})).0.microphone, None);
    }

    #[test]
    fn meeting_mic_of_the_earlier_version_becomes_the_microphone() {
        let (s, _) = from_stored(json!({"meeting_mic": "BuiltInHeadphoneInputDevice"}));
        assert_eq!(s.microphone.as_deref(), Some("BuiltInHeadphoneInputDevice"));
        let (s, _) = from_stored(json!({"meeting_mic": "Old", "microphone": "New"}));
        assert_eq!(s.microphone.as_deref(), Some("New"));
    }

    #[test]
    fn check_prompt_ships_and_the_switch_is_one_of_three() {
        let d = defaults();
        assert!(d.prompts.check.system.contains("{to}"));
        let req = build_request(d, "I has a idea.", Lang::Ru, Kind::Check);
        assert!(req.system.contains("Russian") && !req.system.contains("{to}"));
        let mut s = d.clone();
        assert_eq!(s.style(), Style::Plain);
        s.set_style(Style::Check);
        assert_eq!(s.style(), Style::Check);
        s.set_style(Style::Explain);
        assert_eq!((s.explain, s.check), (true, false));
        s.set_style(Style::Plain);
        assert_eq!((s.explain, s.check), (false, false));
    }

    #[test]
    fn stored_explain_and_check_together_keep_explain() {
        let mut stored = json!({"api_key": "k", "explain": true, "check": true});
        let (s, bad) = from_stored(stored.clone());
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.style(), Style::Explain);
        stored["explain"] = false.into();
        let (s, _) = from_stored(stored.clone());
        assert_eq!(s.style(), Style::Check);
    }

    #[test]
    fn defaults_have_three_modes() {
        use crate::dictation::mode::{SpeechModelId, TriggerKey};
        let m = &defaults().modes;
        let got: Vec<(&str, Option<TriggerKey>)> =
            m.iter().map(|m| (m.id.as_str(), m.key)).collect();
        assert_eq!(
            got,
            vec![
                ("english", Some(TriggerKey::RightCommand)),
                ("russian", Some(TriggerKey::RightOption)),
                ("belarusian", Some(TriggerKey::Fn))
            ]
        );
        assert!(m.iter().all(|m| m.model == SpeechModelId::GigaamV3E2eRnnt
            && m.language == Lang::Ru
            && m.prompt.is_some()));
    }

    #[test]
    fn save_mode_refuses_a_key_used_by_another_mode() {
        let mut s = defaults().clone();
        let mut new = s.modes[1].clone();
        new.id = "second".into();
        new.name = "Second".into();
        let err = s.save_mode(new).unwrap_err();
        assert!(err.contains("Right ⌥"), "{err}");
        let mut russian = s.modes[1].clone();
        russian.name = "Plain Russian".into();
        s.save_mode(russian).expect("replacing itself");
        assert_eq!(s.modes[1].name, "Plain Russian");
        assert_eq!(s.modes.len(), 3);
    }

    #[test]
    fn save_mode_allows_any_number_of_modes_without_a_key() {
        let mut s = defaults().clone();
        for id in ["off1", "off2"] {
            let mut m = s.modes[0].clone();
            m.id = id.into();
            m.name = id.into();
            m.key = None;
            s.save_mode(m).expect("a mode without a key");
        }
        assert_eq!(s.modes.len(), 5);
    }

    #[test]
    fn save_mode_adds_a_new_mode_at_the_end_and_delete_removes_it() {
        use crate::dictation::mode::TriggerKey;
        let mut s = defaults().clone();
        let mut new = s.modes[0].clone();
        new.id = "raw".into();
        new.key = Some(TriggerKey::RightShift);
        new.prompt = None;
        s.save_mode(new).expect("save");
        assert_eq!(s.modes.last().map(|m| m.id.as_str()), Some("raw"));
        s.delete_mode("raw").expect("delete");
        assert_eq!(s.modes.len(), 3);
        assert!(s.delete_mode("raw").is_err());
    }

    #[test]
    fn mode_with_the_speaker_model_falls_back() {
        let mut stored = serde_json::to_value(defaults()).unwrap();
        stored["modes"][0]["model"] = "sortformer-speakers".into();
        let (settings, _) = from_stored(stored);
        assert_eq!(settings.modes[0], defaults().modes[0]);
    }

    #[test]
    fn missing_modes_field_gives_defaults() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored.as_object_mut().unwrap().remove("modes");
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.modes, defaults().modes);
    }

    #[test]
    fn stored_modes_drop_a_broken_entry_and_duplicate_keys() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        let english = stored["modes"][0].clone();
        let mut dup = stored["modes"][1].clone();
        dup["id"] = "dup".into();
        stored["modes"] = json!([english, {"id": 5}, stored["modes"][1].clone(), dup]);
        let (s, bad) = from_stored(stored);
        assert_eq!(bad, vec!["modes[1]".to_string()]);
        let ids: Vec<&str> = s.modes.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["english", "russian"]);
    }

    #[test]
    fn defaults_have_three_targets_english_default() {
        let s = defaults();
        assert_eq!(
            langs(&s.targets),
            vec![(Lang::En, true), (Lang::Ru, false), (Lang::Pl, false)]
        );
        assert_eq!(s.default_target(), Lang::En);
        assert_eq!(s.hotkey, "Ctrl+Alt+T");
        assert_eq!(s.record_audio_hotkey, "Ctrl+Cmd+A");
        assert_eq!(s.record_live_hotkey, "Ctrl+Cmd+L");
        assert!(!s.explain);
        assert!(s.api_key.is_empty());
        for t in &s.targets {
            assert_eq!(t.prompt.model, "claude-haiku-5-5");
            assert_eq!(t.prompt.effort, Effort::Low);
            assert!(t.prompt.system.contains(t.lang.name()));
            assert!(!t.prompt.system.contains("{to}"));
        }
        assert!(s.prompts.word.system.contains("{to}"));
        assert!(!s.prompts.word.system.contains("{from}"));
        assert!(!s.prompts.explain.system.contains("{from}"));
    }

    #[test]
    fn old_settings_get_the_meeting_prompt_and_translate_off() {
        let (s, bad) = from_stored(json!({
            "api_key": "sk-old",
            "prompts": {"word": defaults().prompts.word, "explain": defaults().prompts.explain}
        }));
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.api_key, "sk-old");
        assert_eq!(s.prompts.meeting, defaults().prompts.meeting);
        assert_eq!(s.prompts.correction, defaults().prompts.correction);
        assert!(!s.meeting_translate);
        assert!(!s.meeting_translate_auto);
        assert_eq!(s.meeting_translate_to, Lang::Ru);
        assert_eq!(s.meeting_translate_selection, Selection::Essential);
    }

    #[test]
    fn correction_prompt_id_round_trips_and_resets() {
        assert_eq!(
            serde_json::to_string(&PromptId::Correction).unwrap(),
            "\"correction\""
        );
        let id: PromptId = serde_json::from_str("\"correction\"").unwrap();
        assert_eq!(id, PromptId::Correction);
        let mut s = defaults().clone();
        let mut mine = s.prompt(PromptId::Correction);
        mine.system = "mine".into();
        s.set_prompt(PromptId::Correction, mine);
        assert_eq!(s.prompts.correction.system, "mine");
        assert_eq!(
            default_prompt(PromptId::Correction),
            defaults().prompts.correction
        );
    }

    #[test]
    fn shipped_correction_prompt_names_the_blocks_and_the_answer_shape() {
        let p = defaults().prompts.correction.clone();
        for needle in [
            "<lines>",
            "<topic>",
            "<terms>",
            "<second>",
            "<context>",
            "JSON array",
        ] {
            assert!(p.system.contains(needle), "missing {needle}");
        }
        assert_eq!(p.model, "claude-haiku-5-5");
    }

    #[test]
    fn translation_language_and_selection_are_kept() {
        let (s, bad) = from_stored(json!({
            "meeting_translate_to": "de",
            "meeting_translate_selection": "full"
        }));
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.meeting_translate_to, Lang::De);
        assert_eq!(s.meeting_translate_selection, Selection::Full);
        let (s, bad) = from_stored(json!({"meeting_translate_to": "xx"}));
        assert_eq!(s.meeting_translate_to, Lang::Ru);
        assert_eq!(bad, vec!["meeting_translate_to".to_string()]);
    }

    #[test]
    fn meeting_prompt_and_translate_flags_are_kept() {
        let mut edited = defaults().prompts.meeting.clone();
        edited.system = "mine".into();
        let (s, bad) = from_stored(json!({
            "prompts": {"meeting": edited},
            "meeting_translate": true,
            "meeting_translate_auto": true
        }));
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.prompts.meeting.system, "mine");
        assert!(s.meeting_translate && s.meeting_translate_auto);
        let mut back = s.clone();
        back.set_prompt(PromptId::Meeting, defaults().prompts.meeting.clone());
        assert_eq!(
            back.prompt(PromptId::Meeting),
            default_prompt(PromptId::Meeting)
        );
    }

    #[test]
    fn unedited_old_meeting_prompt_gets_the_new_one() {
        assert!(shipped().previous_meeting.len() >= 3);
        for old in shipped().previous_meeting.clone() {
            let mut stored = defaults().prompts.meeting.clone();
            stored.system = old;
            let (s, _) = from_stored(json!({"prompts": {"meeting": stored}}));
            assert_eq!(s.prompts.meeting.system, defaults().prompts.meeting.system);
        }
    }

    #[test]
    fn shipped_meeting_prompt_has_no_keep_unchanged_rule() {
        // Haiku took it as leave to send Russian lines back untranslated.
        let p = &defaults().prompts.meeting.system;
        assert!(!p.contains("already in"), "{p}");
    }

    #[test]
    fn shipped_meeting_prompt_asks_for_the_tag_and_one_address() {
        let p = &defaults().prompts.meeting.system;
        for word in [
            "<translation>",
            "</translation>",
            "{to}",
            "informal",
            "formal",
        ] {
            assert!(p.contains(word), "{word}: {p}");
        }
    }

    #[test]
    fn meeting_prompt_id_round_trips() {
        let raw = serde_json::to_string(&PromptId::Meeting).expect("json");
        assert_eq!(raw, "\"meeting\"");
        let back: PromptId = serde_json::from_str(&raw).expect("parse");
        assert_eq!(back, PromptId::Meeting);
    }

    #[test]
    fn shipped_meeting_prompt_keeps_context_out_of_the_answer() {
        let p = &defaults().prompts.meeting;
        for word in ["<context>", "<line>", "{to}", "no Markdown"] {
            assert!(p.system.contains(word), "{word}: {}", p.system);
        }
        assert_eq!(p.model, "claude-haiku-5-5");
    }

    #[test]
    fn default_prompts_ask_for_plain_text() {
        let p = &defaults().prompts;
        for spec in [&p.word, &p.explain, &p.check, &p.meeting] {
            assert!(spec.system.contains("no Markdown"), "{}", spec.system);
        }
    }

    #[test]
    fn normalize_drops_duplicates_and_keeps_one_default() {
        let out = normalize(vec![
            card(Lang::Ru, false),
            card(Lang::De, true),
            card(Lang::Ru, true),
            card(Lang::Fr, true),
        ]);
        assert_eq!(
            langs(&out),
            vec![(Lang::Ru, false), (Lang::De, true), (Lang::Fr, false)]
        );
    }

    #[test]
    fn normalize_without_default_marks_first() {
        let out = normalize(vec![card(Lang::De, false), card(Lang::Fr, false)]);
        assert_eq!(langs(&out), vec![(Lang::De, true), (Lang::Fr, false)]);
    }

    #[test]
    fn normalize_empty_gives_shipped() {
        assert_eq!(normalize(vec![]), defaults().targets);
    }

    #[test]
    fn old_file_loads_without_bad_fields() {
        let stored = json!({
            "api_key": "sk-kept",
            "hotkey": "Ctrl+Cmd+T",
            "english_target": "pl",
            "explain": true,
            "prompts": {
                "translate": {"en-ru": {"system": "X", "model": "m", "effort": "low"}},
                "word": {"system": "my word prompt {from}", "model": "m", "effort": "high"},
                "explain": defaults().prompts.explain,
            }
        });
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.api_key, "sk-kept");
        assert_eq!(s.hotkey, "Ctrl+Cmd+T");
        // A file from before the meeting hotkeys gets them.
        assert_eq!(s.record_audio_hotkey, "Ctrl+Cmd+A");
        assert_eq!(s.record_live_hotkey, "Ctrl+Cmd+L");
        assert!(s.explain);
        assert_eq!(s.prompts.word.system, "my word prompt {from}");
        assert_eq!(s.targets, defaults().targets);
    }

    #[test]
    fn cards_stored_before_card_hotkeys_have_none() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        for card in stored["targets"].as_array_mut().expect("targets") {
            card.as_object_mut().expect("card").remove("hotkey");
        }
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert!(s.targets.iter().all(|t| t.hotkey.is_empty()));
    }

    #[test]
    fn a_card_hotkey_is_kept() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["targets"][1]["hotkey"] = "Ctrl+Alt+P".into();
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.targets[1].hotkey, "Ctrl+Alt+P");
    }

    #[test]
    fn invalid_targets_take_defaults() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["targets"] = 5.into();
        stored["api_key"] = "sk-kept".into();
        let (s, bad) = from_stored(stored);
        assert_eq!(bad, vec!["targets".to_string()]);
        assert_eq!(s.targets, defaults().targets);
        assert_eq!(s.api_key, "sk-kept");
    }

    #[test]
    fn stored_targets_are_normalized() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["targets"] =
            serde_json::to_value(vec![card(Lang::De, false), card(Lang::De, false)])
                .expect("value");
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty());
        assert_eq!(langs(&s.targets), vec![(Lang::De, true)]);
    }

    #[test]
    fn one_bad_card_keeps_the_other_cards() {
        let mut ru = card(Lang::Ru, false);
        ru.prompt.system = "my Russian prompt".into();
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["targets"] = json!([
            card(Lang::En, true),
            {"lang": "xx", "default": false, "prompt": defaults().prompts.word},
            ru,
            {"lang": "de", "default": false},
        ]);
        let (s, bad) = from_stored(stored);
        assert_eq!(bad, vec!["targets[1]".to_string()]);
        assert_eq!(
            langs(&s.targets),
            vec![(Lang::En, true), (Lang::Ru, false), (Lang::De, false)]
        );
        assert_eq!(s.targets[1].prompt.system, "my Russian prompt");
        assert_eq!(s.targets[2].prompt, translate_default(Lang::De));
    }

    #[test]
    fn card_with_an_old_shipped_prompt_gets_the_new_one() {
        let old = shipped().previous_templates[0].replace("{to}", "English");
        let mut stale = card(Lang::En, true);
        stale.prompt.system = old;
        let mut edited = card(Lang::Ru, false);
        edited.prompt.system = "my Russian prompt".into();
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["targets"] = serde_json::to_value(vec![stale, edited]).expect("value");
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty());
        assert_eq!(s.targets[0].prompt, translate_default(Lang::En));
        assert_eq!(s.targets[1].prompt.system, "my Russian prompt");
    }

    #[test]
    fn shipped_mode_prompts_allow_only_the_text() {
        let d = defaults();
        let template = &shipped().mode_template.system;
        for prompt in d
            .modes
            .iter()
            .filter_map(|m| m.prompt.as_ref())
            .map(|p| &p.system)
            .chain([template])
        {
            assert!(
                prompt.contains("one version, no notes")
                    || prompt.contains("адзін варыянт, без заўваг"),
                "{prompt}"
            );
            assert!(prompt.contains("5.5"), "numbers as spoken: {prompt}");
        }
    }

    #[test]
    fn new_modes_start_from_the_shipped_mode_template() {
        let view = SettingsView::from(defaults());
        let file: Value = serde_json::from_str(DEFAULTS_JSON).expect("defaults");
        assert_eq!(
            serde_json::to_value(&view.mode_template).expect("value"),
            file["mode_template"]
        );
        assert!(view.mode_template.system.contains("anglicisms"));
    }

    #[test]
    fn shipped_translator_prompts_keep_the_reply_to_the_entry() {
        let d = defaults();
        // The translation is written for a developer; the dictionary and
        // Explain treat IT as one meaning among others.
        assert!(
            translate_default(Lang::En)
                .system
                .contains("software developer")
        );
        for prompt in [&d.prompts.word.system, &d.prompts.explain.system] {
            assert!(prompt.contains("nothing else"), "{prompt}");
            assert!(prompt.contains("never comment on your answer"), "{prompt}");
            assert!(
                !prompt.contains("The reader is a software developer"),
                "{prompt}"
            );
        }
    }

    #[test]
    fn old_shipped_word_and_explain_prompts_get_the_new_ones() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["prompts"]["word"]["system"] = shipped().previous_word[0].clone().into();
        stored["prompts"]["word"]["model"] = "claude-sonnet-5-5".into();
        stored["prompts"]["explain"]["system"] = "my explain".into();
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty());
        assert_eq!(s.prompts.word.system, defaults().prompts.word.system);
        assert_eq!(s.prompts.word.model, "claude-sonnet-5-5");
        assert_eq!(s.prompts.explain.system, "my explain");
    }

    #[test]
    fn old_shipped_explain_and_check_prompts_get_the_new_ones() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["prompts"]["explain"]["system"] = shipped().previous_explain[0].clone().into();
        stored["prompts"]["check"]["system"] = shipped().previous_check[0].clone().into();
        stored["prompts"]["check"]["effort"] = "high".into();
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.prompts.explain.system, defaults().prompts.explain.system);
        assert_eq!(s.prompts.check.system, defaults().prompts.check.system);
        assert_ne!(s.prompts.check.effort, defaults().prompts.check.effort);
    }

    #[test]
    fn settings_stored_before_check_get_the_shipped_check_prompt() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["prompts"]
            .as_object_mut()
            .expect("prompts")
            .remove("check");
        stored["prompts"]["explain"]["system"] = "my explain".into();
        let (s, bad) = from_stored(stored);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(s.prompts.check, defaults().prompts.check);
        assert_eq!(s.prompts.explain.system, "my explain");
    }

    #[test]
    fn one_invalid_field_keeps_the_others() {
        let mut stored = serde_json::to_value(defaults()).expect("value");
        stored["api_key"] = "sk-kept".into();
        stored["explain"] = "x".into();
        stored["prompts"]["word"]["system"] = "my word prompt".into();
        let (s, bad) = from_stored(stored);
        assert_eq!(s.api_key, "sk-kept");
        assert_eq!(s.prompts.word.system, "my word prompt");
        assert_eq!(bad, vec!["explain".to_string()]);
    }

    #[test]
    fn valid_stored_settings_report_nothing() {
        let (s, bad) = from_stored(serde_json::to_value(defaults()).expect("value"));
        assert_eq!(&s, defaults());
        assert!(bad.is_empty());
    }

    #[test]
    fn add_target_refuses_repeat() {
        let mut s = defaults().clone();
        s.add_target(Lang::De).unwrap();
        assert_eq!(s.targets.last().unwrap().lang, Lang::De);
        assert!(!s.targets.last().unwrap().default);
        assert!(s.targets.last().unwrap().prompt.system.contains("German"));
        assert_eq!(
            s.add_target(Lang::Ru),
            Err("Russian is already in the list".into())
        );
    }

    #[test]
    fn remove_target_refuses_default() {
        let mut s = defaults().clone();
        assert_eq!(
            s.remove_target(Lang::En),
            Err("Make another language the default first".into())
        );
        s.remove_target(Lang::Pl).unwrap();
        assert_eq!(langs(&s.targets), vec![(Lang::En, true), (Lang::Ru, false)]);
        assert!(s.remove_target(Lang::Pl).is_err());
    }

    #[test]
    fn set_default_moves_mark() {
        let mut s = defaults().clone();
        s.set_default_target(Lang::Ru).unwrap();
        assert_eq!(s.default_target(), Lang::Ru);
        assert_eq!(
            langs(&s.targets),
            vec![(Lang::En, false), (Lang::Ru, true), (Lang::Pl, false)]
        );
        assert!(s.set_default_target(Lang::Fr).is_err());
    }

    #[test]
    fn prompt_for_missing_target_uses_template() {
        let s = defaults().clone();
        let spec = s.prompt(PromptId::Translate(Lang::El));
        assert_eq!(spec, default_prompt(PromptId::Translate(Lang::El)));
        assert!(spec.system.contains("into Greek"));
    }

    #[test]
    fn build_request_text_uses_card_prompt() {
        let mut s = defaults().clone();
        let mine = PromptSpec {
            system: "Into {to}, IT field".into(),
            model: "claude-sonnet-5-5".into(),
            effort: Effort::Medium,
        };
        s.set_prompt(PromptId::Translate(Lang::Ru), mine);
        let req = build_request(&s, "text ", Lang::Ru, Kind::Text);
        assert_eq!(req.system, "Into Russian, IT field");
        assert_eq!(req.model, "claude-sonnet-5-5");
        assert_eq!(req.effort, Effort::Medium);
        assert_eq!(req.text, "text ");
    }

    #[test]
    fn word_prompt_renders_to() {
        let s = defaults().clone();
        let req = build_request(&s, "leverage", Lang::Pl, Kind::Word);
        assert!(req.system.contains("Answer in Polish"));
        assert!(!req.system.contains("{to}"));
        let explain = build_request(&s, "t", Lang::De, Kind::Explain);
        assert!(explain.system.contains("German"));
    }

    #[test]
    fn prompt_id_serde() {
        assert_eq!(
            serde_json::from_str::<PromptId>("\"translate:pl\"").unwrap(),
            PromptId::Translate(Lang::Pl)
        );
        assert_eq!(
            serde_json::to_string(&PromptId::Translate(Lang::El)).unwrap(),
            "\"translate:el\""
        );
        assert_eq!(
            serde_json::to_string(&PromptId::Explain).unwrap(),
            "\"explain\""
        );
        assert!(serde_json::from_str::<PromptId>("\"translate:xx\"").is_err());
    }

    #[test]
    fn view_hides_key() {
        let mut s = defaults().clone();
        s.api_key = "sk-secret".into();
        let view = SettingsView::from(&s);
        assert!(view.has_api_key);
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("sk-secret"));
        assert!(!json.contains("\"api_key\""));
        assert!(!SettingsView::from(defaults()).has_api_key);
    }

    #[test]
    fn view_shows_only_the_last_six_characters_of_the_key() {
        let mut s = defaults().clone();
        s.api_key = "sk-ant-api03-secretvalue-AbC123".into();
        let view = SettingsView::from(&s);
        assert_eq!(view.api_key_end.as_deref(), Some("AbC123"));
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("secretvalue"));
        // A short key would be mostly revealed: no hint.
        s.api_key = "short-key".into();
        assert_eq!(SettingsView::from(&s).api_key_end, None);
        assert_eq!(SettingsView::from(defaults()).api_key_end, None);
    }

    #[test]
    fn reset_restores_default() {
        let mut s = defaults().clone();
        s.set_prompt(
            PromptId::Translate(Lang::Ru),
            PromptSpec {
                system: "mine".into(),
                model: "m".into(),
                effort: Effort::High,
            },
        );
        s.set_prompt(
            PromptId::Translate(Lang::Ru),
            default_prompt(PromptId::Translate(Lang::Ru)),
        );
        assert_eq!(s, *defaults());
    }
}
