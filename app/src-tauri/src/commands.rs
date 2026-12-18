//! Commands of the Settings window.

use tauri::{AppHandle, Emitter, Manager, State};

use crate::dictation::mode::{Mode, SpeechModelId};
use crate::hotkeys::{self, HotkeyId};
use crate::lookup::{AppState, save_settings};
use crate::models::{self, ModelInfo};
use crate::settings::{PromptId, PromptSpec, SettingsView, default_prompt};
use crate::translator::Lang;

#[tauri::command]
pub fn get_settings(app: AppHandle) -> SettingsView {
    let mut view = SettingsView::from(&app.state::<AppState>().settings());
    let s = app.state::<AppState>().settings();
    view.hotkey_active = hotkeys::active(&app, &s, HotkeyId::Translate);
    view.record_audio_hotkey_active = hotkeys::active(&app, &s, HotkeyId::RecordAudio);
    view.record_live_hotkey_active = hotkeys::active(&app, &s, HotkeyId::RecordLive);
    view.inactive_target_hotkeys = s
        .targets
        .iter()
        .filter(|t| {
            !t.hotkey.is_empty() && !hotkeys::active(&app, &s, HotkeyId::TranslateInto(t.lang))
        })
        .map(|t| t.lang)
        .collect();
    view
}

#[tauri::command]
pub fn set_prompt(app: AppHandle, id: PromptId, spec: PromptSpec) -> Result<(), String> {
    save_settings(&app, |s| {
        s.set_prompt(id, spec);
        Ok(())
    })
}

#[tauri::command]
pub fn reset_prompt(app: AppHandle, id: PromptId) -> Result<PromptSpec, String> {
    let spec = default_prompt(id);
    let stored = spec.clone();
    save_settings(&app, |s| {
        s.set_prompt(id, stored);
        Ok(())
    })?;
    Ok(spec)
}

/// Trimmed; an empty key removes the stored one.
#[tauri::command]
pub fn set_api_key(app: AppHandle, key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    save_settings(&app, |s| {
        s.api_key = key;
        Ok(())
    })
}

/// Adds a target-language card at the end.
#[tauri::command]
pub fn add_target(app: AppHandle, lang: Lang) -> Result<(), String> {
    save_settings(&app, |s| s.add_target(lang))
}

/// Removes a card; the default one is refused.
#[tauri::command]
pub fn remove_target(app: AppHandle, lang: Lang) -> Result<(), String> {
    let hotkey = hotkeys::HotkeyId::TranslateInto(lang)
        .of(&app.state::<AppState>().settings())
        .to_string();
    save_settings(&app, |s| s.remove_target(lang))?;
    hotkeys::forget(&app, &hotkey);
    Ok(())
}

/// Makes `lang` the language every lookup starts with.
#[tauri::command]
pub fn set_default_target(app: AppHandle, lang: Lang) -> Result<(), String> {
    save_settings(&app, |s| s.set_default_target(lang))
}

/// Adds a dictation mode or replaces the one with its id.
#[tauri::command]
pub fn save_mode(app: AppHandle, mode: Mode) -> Result<(), String> {
    save_settings(&app, |s| s.save_mode(mode))?;
    rewatch(&app);
    Ok(())
}

#[tauri::command]
pub fn delete_mode(app: AppHandle, id: String) -> Result<(), String> {
    crate::dictation::coordinator::send(
        &app,
        crate::dictation::coordinator::Command::CancelMode(id.clone()),
    );
    save_settings(&app, |s| s.delete_mode(&id))?;
    rewatch(&app);
    Ok(())
}

/// The key listener follows the saved modes.
fn rewatch(app: &AppHandle) {
    crate::tray::refresh(app);
    let modes = app.state::<AppState>().settings().modes;
    crate::dictation::keys_tap::set_watched(crate::dictation::watched_keys(&modes));
}

fn models_dir(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("models"))
        .map_err(|e| format!("No app data folder: {e}"))
}

fn downloads() -> std::collections::HashMap<SpeechModelId, u64> {
    models::DOWNLOADS
        .lock()
        .map(|d| d.clone().unwrap_or_default())
        .unwrap_or_default()
}

fn set_download(id: SpeechModelId, done: Option<u64>) {
    if let Ok(mut d) = models::DOWNLOADS.lock() {
        let map = d.get_or_insert_with(Default::default);
        match done {
            Some(done) => {
                map.insert(id, done);
            }
            None => {
                map.remove(&id);
            }
        }
    }
}

#[tauri::command]
pub fn list_models(app: AppHandle) -> Result<Vec<ModelInfo>, String> {
    Ok(models::list(&models_dir(&app)?, &downloads()))
}

#[derive(Clone, serde::Serialize)]
struct Progress {
    id: SpeechModelId,
    done: u64,
    size: u64,
}

/// Downloads a catalog model from Hugging Face. Emits `models:progress`
/// while it runs and `models:changed` when it starts and ends.
#[tauri::command]
pub async fn download_model(app: AppHandle, id: SpeechModelId) -> Result<(), String> {
    let dir = models_dir(&app)?;
    {
        let mut d = models::DOWNLOADS
            .lock()
            .map_err(|_| "download state poisoned".to_string())?;
        let map = d.get_or_insert_with(Default::default);
        if map.contains_key(&id) {
            return Err("This model is already downloading".into());
        }
        map.insert(id, 0);
    }
    let _ = app.emit("models:changed", ());
    let entry = models::entry(id);
    let client =
        models::download_client(models::READ_TIMEOUT).map_err(|e| format!("download failed: {e}"));
    let mut last = std::time::Instant::now();
    let result = match client {
        Ok(client) => {
            models::download(&client, models::HUGGING_FACE, &dir, entry, |done| {
                set_download(id, Some(done));
                if last.elapsed() >= std::time::Duration::from_millis(200) {
                    last = std::time::Instant::now();
                    let size = entry.size;
                    let _ = app.emit("models:progress", Progress { id, done, size });
                }
            })
            .await
        }
        Err(e) => Err(e),
    };
    set_download(id, None);
    let _ = app.emit("models:changed", ());
    match &result {
        Ok(()) => log::info!("model {} downloaded", entry.file),
        Err(e) => log::warn!("model {} download failed: {e}", entry.file),
    }
    result
}

#[tauri::command]
pub fn delete_model(app: AppHandle, id: SpeechModelId) -> Result<(), String> {
    if downloads().contains_key(&id) {
        return Err("This model is downloading".into());
    }
    let path = models::path_of(&models_dir(&app)?, id);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Cannot delete the model: {e}")),
    }
    let _ = app.emit("models:changed", ());
    Ok(())
}

/// Dictations for the History window, newest first. No cap on `limit`: a
/// reload asks for every page the window has opened.
#[tauri::command]
pub fn history_list(skip: usize, limit: usize) -> Vec<crate::journal::DictationRecord> {
    crate::journal::recent_dictations(&crate::journal::journal_root(), skip, limit)
}

/// Translator lookups for the History window, newest first.
#[tauri::command]
pub fn history_lookups(skip: usize, limit: usize) -> Vec<crate::journal::LookupEntry> {
    crate::journal::recent_lookups(&crate::journal::journal_root(), skip, limit)
}

#[tauri::command]
pub fn history_copy(app: AppHandle, text: String) -> Result<(), String> {
    crate::paste::copy_text(&app, &text)
}

#[derive(serde::Serialize)]
pub struct SpeechPermissions {
    microphone: &'static str,
    input_monitoring: bool,
    accessibility: bool,
}

/// What Settings › Speech shows in its permissions row. The microphone is
/// "granted", "denied" or "not_determined" (asked on the first recording).
#[tauri::command]
pub fn speech_permissions() -> SpeechPermissions {
    use handy_recorder::Permission;
    SpeechPermissions {
        microphone: match handy_recorder::permission_status() {
            Permission::Granted => "granted",
            Permission::Denied => "denied",
            _ => "not_determined",
        },
        input_monitoring: crate::dictation::keys_tap::input_monitoring_granted(),
        accessibility: crate::selection::accessibility_trusted(),
    }
}

/// Opens the System Settings privacy pane for `kind`: "microphone",
/// "system_audio", "input_monitoring" or "accessibility". Input Monitoring is also asked
/// for, so Hutarka appears in its list.
#[tauri::command]
pub fn open_privacy(kind: String) {
    let pane = match kind.as_str() {
        "microphone" => "Privacy_Microphone",
        // System Audio Recording sits in Screen & System Audio Recording.
        "system_audio" => "Privacy_ScreenCapture",
        "input_monitoring" => {
            crate::dictation::keys_tap::request_input_monitoring();
            "Privacy_ListenEvent"
        }
        _ => "Privacy_Accessibility",
    };
    let _ = std::process::Command::new("open")
        .arg(format!(
            "x-apple.systempreferences:com.apple.preference.security?{pane}"
        ))
        .status();
}

#[tauri::command]
pub fn meeting_status(meetings: State<'_, crate::meeting::Meetings>) -> crate::meeting::Status {
    meetings.status()
}

#[tauri::command]
pub fn open_meetings_folder(meetings: State<'_, crate::meeting::Meetings>) -> Result<(), String> {
    let root = meetings.root();
    std::fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    std::process::Command::new("open")
        .arg(root)
        .status()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Microphones {
    /// The chosen microphone's UID; `None` is the Mac's default input.
    pub chosen: Option<String>,
    pub devices: Vec<crate::microphone::Microphone>,
    /// The chosen microphone (or the default input) is muted in macOS.
    pub muted: bool,
}

#[tauri::command]
pub fn microphones(app: AppHandle, state: State<'_, AppState>) -> Microphones {
    Microphones {
        chosen: state.settings().microphone,
        devices: crate::microphone::list(),
        muted: crate::microphone::chosen_muted(&app),
    }
}

/// The Meeting language (Settings › Audio capture, Live window); a meeting
/// recording now uses it from its next phrase. During a live recording only
/// a downloaded model: the transcript must not stop at the next phrase.
#[tauri::command]
pub fn set_meeting_language(
    app: AppHandle,
    language: crate::settings::MeetingLanguage,
) -> Result<(), String> {
    let status = app.state::<crate::meeting::Meetings>().status();
    if status.state != crate::meeting::State::Idle && status.live {
        crate::meeting::live_model_ready(&models_dir(&app)?, language)?;
    }
    save_settings(&app, |s| {
        s.meeting_language = language;
        Ok(())
    })?;
    // A recording keeps the language it ends with, for Transcribe after Stop.
    if status.state != crate::meeting::State::Idle
        && let Some(dir) = &status.dir
        && let Err(e) = crate::meeting::name::set_language(dir, language)
    {
        log::warn!("cannot save the meeting language in {}: {e}", dir.display());
    }
    // The menu checks the last choice.
    crate::tray::refresh(&app);
    Ok(())
}

/// The live transcript's longest piece of continuous speech, in seconds
/// (kept to 4-15); a meeting recording now uses it from its open piece.
#[tauri::command]
pub fn set_live_cut(app: AppHandle, seconds: u64) -> Result<(), String> {
    let seconds = seconds.clamp(
        crate::settings::LIVE_CUT_MIN_S,
        crate::settings::LIVE_CUT_MAX_S,
    );
    save_settings(&app, |s| {
        s.live_cut_s = seconds;
        Ok(())
    })?;
    app.state::<crate::meeting::Meetings>()
        .set_max_piece_ms(seconds * 1000);
    Ok(())
}

/// Settings › Audio capture: new meeting recordings start with Auto-stop on
/// (a recording now keeps its own choice).
#[tauri::command]
pub fn set_stop_on_silence(app: AppHandle, on: bool) -> Result<(), String> {
    save_settings(&app, |s| {
        s.stop_on_silence = on;
        Ok(())
    })?;
    app.state::<crate::meeting::Meetings>()
        .set_autostop_default(on);
    Ok(())
}

/// Settings › Speech: dictated text is pasted without its final full stop.
#[tauri::command]
pub fn set_drop_final_period(app: AppHandle, on: bool) -> Result<(), String> {
    save_settings(&app, |s| {
        s.drop_final_period = on;
        Ok(())
    })
}

/// Settings › Speech: a dictated single word is pasted in lower case.
#[tauri::command]
pub fn set_lowercase_single_word(app: AppHandle, on: bool) -> Result<(), String> {
    save_settings(&app, |s| {
        s.lowercase_single_word = on;
        Ok(())
    })
}

#[tauri::command]
pub fn set_microphone(app: AppHandle, uid: Option<String>) -> Result<(), String> {
    crate::microphone::choose(&app, uid)
}
