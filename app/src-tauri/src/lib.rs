//! Hutarka: menu bar app with the selection translator.

mod activation;
mod clipboard_lock;
mod commands;
mod corrections;
mod dictation;
mod dictionary;
mod hotkeys;
mod journal;
mod keep_awake;
mod keys;
mod live_window;
mod llm_text;
mod lookup;
mod meeting;
mod meeting_history;
mod microphone;
mod models;
mod panel;
mod paste;
mod pasteboard;
mod popup;
mod recorder;
mod selection;
mod session;
mod settings;
mod settings_file;
mod transcriptions;
mod translations;
mod translator;
mod tray;
mod waveform;
mod windows;
mod youtube;

use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{ActivationPolicy, AppHandle, Emitter, Manager};

use crate::lookup::AppState;

pub fn run() {
    let result = tauri::Builder::default()
        // ~/Library/Logs/dev.hutarka.app/Hutarka.log, plus stdout.
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                // The default (one 40 KB file, deleted when full) loses the
                // log within minutes of model loading.
                .max_file_size(10 * 1024 * 1024)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(5))
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("Hutarka".into()),
                    }),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                ])
                .build(),
        )
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_nspanel::init())
        .on_window_event(activation::on_window_event)
        .on_menu_event(on_menu_event)
        .manage(popup::Anchor::default())
        .manage(keep_awake::KeepAwake::default())
        .manage(live_window::Viewing::default())
        .invoke_handler(tauri::generate_handler![
            dictionary::dictionary_status,
            dictionary::dictionary_open,
            activation::window_clicked,
            lookup::popup_snapshot,
            lookup::rerun,
            lookup::choose_target,
            lookup::clear_popup,
            lookup::pin_popup,
            lookup::popup_pinned,
            lookup::translate_text,
            lookup::copy_result,
            lookup::copy_text,
            lookup::clipboard_text,
            lookup::replace_result,
            lookup::close_popup,
            lookup::resize_popup,
            windows::close_settings,
            lookup::popup_drag_start,
            lookup::popup_drag_to,
            lookup::popup_drag_end,
            lookup::popup_resize_start,
            lookup::popup_resize_to,
            lookup::popup_resize_end,
            lookup::open_settings,
            lookup::open_accessibility,
            commands::get_settings,
            commands::set_prompt,
            commands::reset_prompt,
            commands::set_api_key,
            commands::add_target,
            commands::remove_target,
            commands::set_default_target,
            hotkeys::set_hotkey,
            commands::save_mode,
            commands::list_models,
            commands::download_model,
            commands::delete_model,
            commands::history_list,
            commands::history_lookups,
            commands::speech_permissions,
            commands::open_privacy,
            commands::history_copy,
            dictation::coordinator::cancel_dictation,
            dictation::coordinator::retry_dictation,
            dictation::coordinator::paste_raw,
            dictation::coordinator::copy_raw,
            dictation::coordinator::copy_not_pasted,
            dictation::coordinator::edit_not_pasted,
            panel::panel_snapshot,
            panel::panel_settings,
            commands::delete_mode,
            commands::meeting_status,
            commands::open_meetings_folder,
            commands::microphones,
            commands::set_microphone,
            commands::set_drop_final_period,
            commands::set_lowercase_single_word,
            commands::set_stop_on_silence,
            commands::set_meeting_language,
            commands::set_live_cut,
            keep_awake::keep_awake,
            live_window::live_snapshot,
            live_window::live_set_name,
            live_window::live_set_topic,
            live_window::live_set_bookmark,
            live_window::meeting_translate,
            live_window::meeting_translate_auto,
            live_window::meeting_correct,
            live_window::meeting_correct_cancel,
            live_window::live_set_translate,
            transcriptions::meeting_transcribe,
            youtube::youtube_import,
            youtube::youtube_cancel,
            youtube::youtube_status,
            transcriptions::meeting_transcribe_cancel,
            transcriptions::meeting_find_voices,
            transcriptions::meeting_merge_voice,
            transcriptions::meeting_set_voice_name,
            live_window::live_set_pinned,
            live_window::live_copy_all,
            live_window::live_export,
            live_window::live_pause,
            live_window::live_stop,
            live_window::live_set_muted,
            waveform::meeting_sound,
            waveform::meeting_waveform,
            live_window::live_set_autostop,
            live_window::meeting_delete,
            meeting_history::meeting_list,
            meeting_history::meeting_copy,
            meeting_history::meeting_export,
            meeting_history::meeting_open,
            meeting_history::meeting_reveal,
        ])
        .setup(|app| {
            app.set_activation_policy(ActivationPolicy::Accessory);
            let handle = app.handle();
            install_menu(handle)?;
            let settings = settings::load(handle);
            app.manage(AppState::new(settings));
            let dictionary = std::sync::Arc::new(dictionary::DictionaryFile::new(
                journal::journal_root().join("dictionary.txt"),
            ));
            app.manage(dictionary.clone());
            let models_dir = app.path().app_data_dir()?.join("models");
            app.manage(dictation::coordinator::Dictation::new(models_dir.clone()));
            app.manage(transcriptions::Transcriptions::new(
                handle.clone(),
                models_dir.clone(),
                dictionary.clone(),
            ));
            app.manage(translations::Translations::new(handle.clone()));
            app.manage(corrections::Corrections::new(
                handle.clone(),
                models_dir.clone(),
            ));
            let on_change = handle.clone();
            let on_line = handle.clone();
            let language = handle.clone();
            let finished = handle.clone();
            let language_get = handle.clone();
            let language_set = handle.clone();
            let moved = handle.clone();
            let levels = handle.clone();
            let after_stop = app
                .state::<transcriptions::Transcriptions>()
                .inner()
                .clone();
            let meetings = meeting::Meetings::new(
                meeting::helper_path(),
                meeting::meetings_root(),
                Box::new(move || {
                    tray::refresh(&on_change);
                    live_window::emit_status(&on_change);
                }),
            )
            .with_live(
                meeting::live_factory(models_dir, move || {
                    language.state::<AppState>().settings().meeting_language
                }),
                dictionary,
                std::sync::Arc::new(move |line| {
                    let _ = on_line.emit_to(windows::LIVE, "live:line", line);
                }),
            )
            .with_language(
                Box::new(move || language_get.state::<AppState>().settings().meeting_language),
                Box::new(move |language| {
                    lookup::save_settings(&language_set, |s| {
                        s.meeting_language = language;
                        Ok(())
                    })
                }),
            )
            .with_level(std::sync::Arc::new(move |me, them, at, folder| {
                live_window::emit_level(&levels, me, them, at, folder);
            }))
            .with_finished(std::sync::Arc::new(move |dir| {
                // The text, in the language chosen at the start. Voices are
                // found only by the Find voices button.
                let chosen = meeting::name::language(dir)
                    .unwrap_or_else(|| finished.state::<AppState>().settings().meeting_language);
                if let Err(e) = after_stop.transcribe_after_stop(dir.to_owned(), chosen) {
                    log::info!("meeting transcript skipped in {}: {e}", dir.display());
                }
            }))
            .with_moved(std::sync::Arc::new(move |from, to| {
                moved.state::<translations::Translations>().moved(from, to);
            }));
            meetings.set_mic(app.state::<AppState>().settings().microphone);
            meetings.set_max_piece_ms(app.state::<AppState>().settings().live_cut_s * 1000);
            meetings.set_autostop_default(app.state::<AppState>().settings().stop_on_silence);
            youtube::clean_stale(meetings.root());
            app.manage(meetings);
            app.manage(youtube::Imports::default());
            quit_on_sigterm(handle);
            microphone::watch(handle);
            popup::create(handle)?;
            panel::create(handle)?;
            tray::build(handle)?;
            tray::start_clock(handle);
            let rejoin = handle.clone();
            std::thread::spawn(move || rejoin.state::<meeting::Meetings>().rejoin_interrupted());
            hotkeys::register_all(handle, &app.state::<AppState>().settings());
            dictation::start(handle, &app.state::<AppState>().settings().modes);
            Ok(())
        })
        .build(tauri::generate_context!());
    match result {
        // Closing the last window must not quit a menu bar app.
        Ok(app) => app.run(|app, event| match event {
            tauri::RunEvent::ExitRequested {
                api, code: None, ..
            } => api.prevent_exit(),
            tauri::RunEvent::Exit => {
                app.state::<youtube::Imports>()
                    .stop(std::time::Duration::from_secs(1));
                finish_meeting(app)
            }
            _ => {}
        }),
        Err(e) => eprintln!("hutarka: cannot start: {e}"),
    }
}

/// Starts a meeting recording, live or audio only; the menu follows. A
/// `language` (the menu's choice) becomes the Meeting language before the
/// recording starts, so a live transcript uses it from its first phrase,
/// and the meeting keeps it for Transcribe after Stop; `None` (the hotkeys)
/// keeps the last one.
pub fn start_meeting(
    app: &AppHandle,
    live: bool,
    language: Option<settings::MeetingLanguage>,
) -> Result<(), String> {
    let mode = if live {
        meeting::Mode::Live
    } else {
        meeting::Mode::AudioOnly
    };
    // One recording at a time: a start during one changes nothing (the
    // Meeting language included), though the live hotkey still brings up
    // the window.
    let result = app
        .state::<meeting::Meetings>()
        .start_in(mode, language)
        .map(|_| ());
    tray::refresh(app);
    if live && result.is_ok() {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || live_window::open(&handle));
    }
    live_window::emit_status(app);
    result
}

/// Set by the SIGTERM handler; `quit_on_sigterm`'s thread acts on it.
static TERMINATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_sigterm(_: libc::c_int) {
    // Only an atomic store: all a signal handler may safely do.
    TERMINATE.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// SIGTERM (what `scripts/app.sh install` sends, since a menu bar app ignores
/// the Apple-event quit) quits like the tray's Quit: a recording meeting is
/// finished and joined first (`finish_meeting`) instead of being cut off.
fn quit_on_sigterm(app: &AppHandle) {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        libc::signal(libc::SIGTERM, on_sigterm as *const () as libc::sighandler_t);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        while !TERMINATE.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        log::info!("SIGTERM: quitting");
        app.exit(0);
    });
}

/// Quitting while a meeting records: its files are finished and joined
/// first, but quitting never waits more than 40 s.
fn finish_meeting(app: &AppHandle) {
    if !meeting::is_recording(app) {
        return;
    }
    let (done, wait) = std::sync::mpsc::channel();
    let handle = app.clone();
    std::thread::spawn(move || {
        handle.state::<meeting::Meetings>().stop();
        let _ = done.send(());
    });
    if wait
        .recv_timeout(std::time::Duration::from_secs(40))
        .is_err()
    {
        log::error!("quitting before the meeting recording finished");
    }
}

/// A menu bar app shows no menus, but without an Edit menu macOS gives the
/// windows no ⌘C, ⌘V, ⌘X, ⌘A, ⌘Z. This hidden one makes them work in
/// Settings (the popup does them itself: it never makes the app active).
/// The Window menu is where macOS puts its tiling commands (Window › Move &
/// Resize, Fn-Ctrl-arrows); without it they do nothing in Hutarka's windows.
/// The app menu's ⌘Q item.
const CLOSE_WINDOW: &str = "close-window";

/// ⌘Q: closes the focused window (Settings, History, a meeting window).
fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    if event.id() != CLOSE_WINDOW {
        return;
    }
    let focused = app
        .webview_windows()
        .into_values()
        .find(|w| activation::ordinary(w.label()) && w.is_focused().unwrap_or(false));
    if let Some(window) = focused
        && let Err(e) = window.close()
    {
        log::error!("cannot close the window: {e}");
    }
}

pub(crate) fn install_menu(app: &AppHandle) -> tauri::Result<()> {
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let app_menu = Submenu::with_items(
        app,
        "Hutarka",
        true,
        // ⌘Q closes the window in front, not the app: Hutarka keeps running
        // in the menu bar and quits only from its menu (Quit Hutarka).
        &[&MenuItem::with_id(
            app,
            CLOSE_WINDOW,
            "Close Window",
            true,
            Some("CmdOrCtrl+Q"),
        )?],
    )?;
    let window = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
        ],
    )?;
    app.set_menu(Menu::with_items(app, &[&app_menu, &edit, &window])?)?;
    // Only after set_menu: before it the submenu is in no menu bar, and
    // macOS never treats it as the Window menu (no Move & Resize, no list of
    // windows).
    window.set_as_windows_menu_for_nsapp()?;
    Ok(())
}
