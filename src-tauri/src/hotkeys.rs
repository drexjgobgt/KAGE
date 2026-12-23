//! Global shortcut registration.
//!
//! `Alt + C`         : flush the rolling replay buffer to disk
//! `Alt + R`         : start / stop direct MP4 recording
//! `Alt + Shift + C` : arm / disarm the replay buffer

use std::str::FromStr;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::commands::{AppState, EVT_BUFFER_STATE, EVT_ERROR, EVT_HOTKEY, EVT_RECORDING_STATE};
use crate::media::recorder::ClipWriteResult;
use crate::media::soundboard::hotkey_rules::validate_soundboard_hotkey;
use crate::settings::Settings;

pub fn parse(accelerator: &str) -> Result<Shortcut, String> {
    Shortcut::from_str(accelerator).map_err(|e| format!("invalid shortcut '{accelerator}': {e}"))
}

pub fn validate(accelerator: &str) -> Result<Shortcut, String> {
    let sc = parse(accelerator)?;
    let has_modifier = accelerator.split('+').any(|part| {
        matches!(
            part.trim().to_ascii_lowercase().as_str(),
            "alt"
                | "ctrl"
                | "control"
                | "shift"
                | "super"
                | "win"
                | "cmd"
                | "meta"
                | "option"
                | "command"
        )
    });
    if !has_modifier {
        #[cfg(target_os = "macos")]
        return Err(format!(
            "'{accelerator}' needs a modifier (Option, Ctrl, Shift or Cmd): macOS reserves bare keys for typing"
        ));
        #[cfg(windows)]
        return Err(format!(
            "'{accelerator}' needs a modifier (Alt, Ctrl, Shift or Win): Windows reserves bare keys for typing"
        ));
        #[cfg(not(any(windows, target_os = "macos")))]
        return Err(format!(
            "'{accelerator}' needs a modifier (Alt, Ctrl, Shift or Super): the OS reserves bare keys for typing"
        ));
    }
    Ok(sc)
}

pub fn unregister_combo(app: &AppHandle, accelerator: &str) {
    if let Ok(sc) = parse(accelerator) {
        let gs = app.global_shortcut();
        if gs.is_registered(sc) {
            let _ = gs.unregister(sc);
        }
    }
}

pub fn register_combo(app: &AppHandle, accelerator: &str) -> Result<(), String> {
    let sc = validate(accelerator)?;
    let gs = app.global_shortcut();
    if gs.is_registered(sc) {
        return Ok(());
    }
    gs.register(sc)
        .map_err(|e| format!("could not register {accelerator}: {e}"))
}

/// Formats a stored shortcut accelerator string for display on the current OS
/// (`Option` / `Cmd` on macOS, passthrough elsewhere).
pub fn format_hotkey_display(accel: &str) -> String {
    #[cfg(target_os = "macos")]
    {
        if accel.is_empty() {
            return String::new();
        }
        accel
            .split('+')
            .map(|raw| {
                let part = raw.trim();
                match part.to_ascii_lowercase().as_str() {
                    "alt" | "option" => "Option",
                    "win" | "super" | "meta" | "cmd" | "command" => "Cmd",
                    _ => part,
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }
    #[cfg(not(target_os = "macos"))]
    {
        accel.to_string()
    }
}

/// Checks if two accelerator strings resolve to the same OS shortcut.
pub fn combos_equal(a: &str, b: &str) -> bool {
    match (parse(a), parse(b)) {
        (Ok(sa), Ok(sb)) => sa == sb,
        _ => a.trim().eq_ignore_ascii_case(b.trim()),
    }
}

/// Registers all three shortcuts independently so a single conflict does not
/// leave the remaining shortcuts dead.
pub fn register_all(app: &AppHandle, save: &str, toggle: &str, record: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let mut errors = Vec::new();

    for (label, raw) in [
        ("Save replay", save),
        ("Arm/disarm buffer", toggle),
        ("Start/stop recording", record),
    ] {
        match validate(raw) {
            Ok(sc) => {
                if !gs.is_registered(sc) {
                    if let Err(e) = gs.register(sc) {
                        errors.push(format!(
                            "could not register {label} ({raw}): {e} (another app may own it)"
                        ));
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(" | "))
    }
}

pub fn register_soundboard(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let gs = app.global_shortcut();
    let mut errors = Vec::new();

    let mut try_reg = |label: &str, raw: &str| {
        if raw.trim().is_empty() {
            return;
        }
        if let Err(e) = validate_soundboard_hotkey(raw) {
            errors.push(format!("{label} ({raw}): {e}"));
            return;
        }
        match parse(raw) {
            Ok(sc) => {
                if !gs.is_registered(sc) {
                    if let Err(e) = gs.register(sc) {
                        errors.push(format!(
                            "could not register {label} ({raw}): {e} (another app may own it)"
                        ));
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    };

    try_reg("Stop all sounds", &settings.soundboard_stop_all_hotkey);
    for slot in &settings.soundboard_slots {
        if let Some(hk) = slot.hotkey.as_deref() {
            try_reg(&slot.name, hk);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join(" | "))
    }
}

pub fn unregister_soundboard(app: &AppHandle, settings: &Settings) {
    let is_kage_core = |accel: &str| {
        combos_equal(accel, &settings.hotkey_save)
            || combos_equal(accel, &settings.hotkey_toggle)
            || combos_equal(accel, &settings.hotkey_record)
    };

    if !settings.soundboard_stop_all_hotkey.trim().is_empty()
        && !is_kage_core(&settings.soundboard_stop_all_hotkey)
    {
        unregister_combo(app, &settings.soundboard_stop_all_hotkey);
    }
    for slot in &settings.soundboard_slots {
        if let Some(hk) = slot.hotkey.as_deref() {
            if !hk.trim().is_empty() && !is_kage_core(hk) {
                unregister_combo(app, hk);
            }
        }
    }
}

pub fn rebind(app: &AppHandle, previous: &str, next: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let sc = validate(next)?;
    let prev_sc = parse(previous).ok();
    if prev_sc.as_ref() == Some(&sc) {
        return Ok(());
    }
    gs.register(sc)
        .map_err(|e| format!("could not register {next}: {e}"))?;
    if let Some(prev) = prev_sc {
        if gs.is_registered(prev) {
            let _ = gs.unregister(prev);
        }
    }
    Ok(())
}

pub fn on_shortcut(app: &AppHandle, shortcut: &Shortcut, state: ShortcutState) {
    if state != ShortcutState::Pressed {
        return;
    }
    log::info!("[kage::hotkey] {shortcut}");

    let Some(app_state) = app.try_state::<AppState>() else {
        return;
    };
    let (save_key, toggle_key, record_key) = {
        let s = app_state.settings.read();
        (
            s.hotkey_save.clone(),
            s.hotkey_toggle.clone(),
            s.hotkey_record.clone(),
        )
    };

    let save_matches = parse(&save_key).map(|s| &s == shortcut).unwrap_or(false);
    let toggle_matches = parse(&toggle_key).map(|s| &s == shortcut).unwrap_or(false);
    let record_matches = parse(&record_key).map(|s| &s == shortcut).unwrap_or(false);

    if save_matches {
        let _ = app.emit(EVT_HOTKEY, save_key);
        trigger_save(app.clone());
    } else if record_matches {
        let _ = app.emit(EVT_HOTKEY, record_key);
        trigger_record_toggle(app.clone());
    } else if toggle_matches {
        let _ = app.emit(EVT_HOTKEY, toggle_key);
        trigger_toggle(app.clone());
    } else {
        let sb_action = {
            let s = app_state.settings.read();
            if !s.soundboard_enabled {
                None
            } else if !s.soundboard_stop_all_hotkey.trim().is_empty()
                && parse(&s.soundboard_stop_all_hotkey)
                    .map(|sc| &sc == shortcut)
                    .unwrap_or(false)
            {
                Some(SoundboardShortcutAction::StopAll)
            } else {
                s.soundboard_slots
                    .iter()
                    .find(|slot| {
                        slot.hotkey
                            .as_deref()
                            .filter(|hk| !hk.trim().is_empty())
                            .and_then(|hk| parse(hk).ok())
                            .is_some_and(|sc| &sc == shortcut)
                    })
                    .cloned()
                    .map(|slot| SoundboardShortcutAction::Play {
                        slot,
                        monitor_on: s.soundboard_monitor,
                        repress_stops: s.soundboard_repress_stops,
                    })
            }
        };

        match sb_action {
            Some(SoundboardShortcutAction::StopAll) => {
                app_state.soundboard.stop_all();
            }
            Some(SoundboardShortcutAction::Play {
                repress_stops: true,
                slot,
                ..
            }) if app_state.soundboard.stop_if_playing(&slot.id) => {}
            Some(SoundboardShortcutAction::Play {
                slot, monitor_on, ..
            }) if !app_state.soundboard.play_cached(&slot, monitor_on) => {
                let sb = Arc::clone(&app_state.soundboard);
                let app_c = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(e) = sb.play(&slot, monitor_on) {
                        let _ = app_c.emit(EVT_ERROR, e);
                    }
                });
            }
            _ => {}
        }
    }
}

enum SoundboardShortcutAction {
    StopAll,
    Play {
        slot: crate::settings::SoundSlot,
        monitor_on: bool,
        repress_stops: bool,
    },
}

pub fn clip_from_write(
    write: &ClipWriteResult,
    game: Option<String>,
) -> crate::media::library::ClipMetadata {
    crate::media::library::ClipMetadata {
        id: format!(
            "{}-{}",
            write.file_name,
            chrono::Utc::now().timestamp_millis()
        ),
        path: write.path.clone(),
        file_name: write.file_name.clone(),
        title: write
            .file_name
            .trim_end_matches(".mp4")
            .replace("KAGE_Replay_", "Replay ")
            .replace("KAGE_Rec_", "Rec ")
            .replace('_', " "),
        duration_seconds: write.duration_seconds,
        size_bytes: write.size_bytes,
        created_unix_ms: chrono::Utc::now().timestamp_millis(),
        width: write.width,
        height: write.height,
        fps: write.fps,
        has_audio: write.has_audio,
        game,
        thumbnail: None,
        favorite: false,
        tags: Vec::new(),
        external: false,
    }
}

pub fn publish_saved_clip(
    app: &AppHandle,
    write: &ClipWriteResult,
    game: Option<String>,
    triggered_by: &str,
    open_trimmer: bool,
    raise_deck: bool,
) -> crate::media::library::ClipMetadata {
    let clip = clip_from_write(write, game);
    let _ = app.emit(
        crate::commands::EVT_CLIP_SAVED,
        crate::commands::ClipSavedPayload {
            clip: clip.clone(),
            flush_ms: write.flush_ms,
            triggered_by: triggered_by.to_string(),
            open_trimmer,
        },
    );
    if raise_deck {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.show();
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
    }
    clip
}

pub fn trigger_save(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };

        let (toggle_key, open_trimmer, privacy_enabled) = {
            let s = state.settings.read();
            (
                s.hotkey_toggle.clone(),
                s.open_trimmer_after_save,
                s.privacy_pause_when_unfocused,
            )
        };

        let engine = Arc::clone(&state.engine);
        if !engine.is_running() || !engine.is_ring_enabled() {
            let toggle_display = format_hotkey_display(&toggle_key);
            let _ = app.emit(
                EVT_ERROR,
                format!(
                    "Replay buffer is not armed. Press Arm Buffer (or {toggle_display}) first."
                ),
            );
            return;
        }

        let game_folder = crate::commands::resolve_game_folder(&state, None);
        state.engine.set_output_subfolder(game_folder.clone());
        let result = tauri::async_runtime::spawn_blocking(move || {
            let focused = crate::foreground::get_foreground_game();
            let focused_err = focused.clone();
            if privacy_enabled {
                let gated = focused
                    .as_ref()
                    .is_some_and(|g| crate::commands::is_privacy_gated_exe(&g.exe));
                if gated {
                    return Err((
                        crate::media::recorder::RecorderError::Other(
                            "Privacy mode: nothing recorded because no game is focused. Focus a game to arm the buffer again."
                                .into(),
                        ),
                        focused_err,
                    ));
                }
            }
            engine
                .flush_to_disk(None)
                .map(|w| (w, focused))
                .map_err(|e| (e, focused_err))
        })
        .await;

        match result {
            Ok(Ok((write, focused))) => {
                let safe_to_raise = focused
                    .as_ref()
                    .is_some_and(|g| crate::commands::is_privacy_gated_exe(&g.exe));
                let raise_deck = open_trimmer && safe_to_raise;

                if !safe_to_raise {
                    use tauri_plugin_notification::NotificationExt;
                    let _ = app
                        .notification()
                        .builder()
                        .title("KAGE Replay Saved")
                        .body(format!("{} ({:.0} ms)", write.file_name, write.flush_ms))
                        .show();
                }

                publish_saved_clip(&app, &write, game_folder, "hotkey", raise_deck, raise_deck);
            }
            Ok(Err((e, _))) => {
                log::error!("[kage::hotkey] replay not saved: {e}");
                let _ = app.emit(EVT_ERROR, e.to_string());
            }
            Err(e) => {
                log::error!("[kage::hotkey] replay not saved: {e}");
                let _ = app.emit(EVT_ERROR, format!("flush task failed: {e}"));
            }
        }
    });
}

pub fn trigger_record_toggle(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let engine = Arc::clone(&state.engine);
        let is_rec = engine.is_recording();

        if is_rec {
            let res = tauri::async_runtime::spawn_blocking(move || {
                let focused = crate::foreground::get_foreground_game();
                let write = engine.stop_recording()?;
                Ok::<_, crate::media::recorder::RecorderError>((write, focused, engine.stats()))
            })
            .await;

            match res {
                Ok(Ok(((write, game_folder), focused, stats))) => {
                    let _ = app.emit(EVT_RECORDING_STATE, &stats);
                    let _ = app.emit(EVT_BUFFER_STATE, &stats);

                    let safe_to_raise = focused
                        .as_ref()
                        .is_some_and(|g| crate::commands::is_privacy_gated_exe(&g.exe));
                    if !safe_to_raise {
                        use tauri_plugin_notification::NotificationExt;
                        let _ = app
                            .notification()
                            .builder()
                            .title("KAGE Recording Saved")
                            .body(format!(
                                "{} ({:.1}s)",
                                write.file_name, write.duration_seconds
                            ))
                            .show();
                    }

                    publish_saved_clip(&app, &write, game_folder, "record-hotkey", false, false);
                }
                Ok(Err(e)) => {
                    let _ = app.emit(EVT_ERROR, e.to_string());
                    let stats = state.engine.stats();
                    let _ = app.emit(EVT_RECORDING_STATE, &stats);
                }
                Err(e) => {
                    let _ = app.emit(EVT_ERROR, format!("stop recording failed: {e}"));
                }
            }
        } else {
            if let Some(msg) = crate::commands::privacy_blocked_message(&state, None) {
                let _ = app.emit(EVT_ERROR, msg);
                return;
            }
            let (cfg, record_key) = {
                let s = state.settings.read();
                (
                    s.active_profile()
                        .map(|p| s.to_profile_config(p))
                        .unwrap_or_else(|| s.to_recorder_config()),
                    s.hotkey_record.clone(),
                )
            };
            let game_folder = crate::commands::resolve_game_folder(&state, None);
            let res = tauri::async_runtime::spawn_blocking(move || {
                let focused = crate::foreground::get_foreground_game();
                let path = engine.start_recording(cfg, game_folder)?;
                Ok::<_, crate::media::recorder::RecorderError>((path, focused, engine.stats()))
            })
            .await;

            match res {
                Ok(Ok((_path, focused, stats))) => {
                    let _ = app.emit(EVT_RECORDING_STATE, &stats);
                    let _ = app.emit(EVT_BUFFER_STATE, &stats);
                    let safe_to_raise = focused
                        .as_ref()
                        .is_some_and(|g| crate::commands::is_privacy_gated_exe(&g.exe));
                    if !safe_to_raise {
                        use tauri_plugin_notification::NotificationExt;
                        let record_display = format_hotkey_display(&record_key);
                        let _ = app
                            .notification()
                            .builder()
                            .title("KAGE Recording Started")
                            .body(format!(
                                "Press {record_display} again to stop and save MP4."
                            ))
                            .show();
                    }
                }
                Ok(Err(e)) => {
                    let _ = app.emit(EVT_ERROR, e.to_string());
                }
                Err(e) => {
                    let _ = app.emit(EVT_ERROR, format!("start recording failed: {e}"));
                }
            }
        }
    });
}

pub fn trigger_toggle(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let engine = Arc::clone(&state.engine);
        let cfg = {
            let s = state.settings.read();
            s.active_profile()
                .map(|p| s.to_profile_config(p))
                .unwrap_or_else(|| s.to_recorder_config())
        };

        let stats = tauri::async_runtime::spawn_blocking(move || {
            if engine.is_running() && engine.is_ring_enabled() {
                engine.disarm_buffer();
            } else if let Err(e) = engine.start(cfg) {
                return Err(e.to_string());
            }
            Ok(engine.stats())
        })
        .await;

        match stats {
            Ok(Ok(s)) => {
                let _ = app.emit(EVT_BUFFER_STATE, s);
            }
            Ok(Err(e)) => {
                let _ = app.emit(EVT_ERROR, e);
            }
            Err(e) => {
                let _ = app.emit(EVT_ERROR, format!("toggle failed: {e}"));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{combos_equal, format_hotkey_display, validate};

    #[test]
    fn validates_modifiers_and_alt_r() {
        assert!(validate("Alt+R").is_ok());
        assert!(validate("Alt+C").is_ok());
        assert!(validate("Alt+Shift+C").is_ok());
        let err = validate("R").unwrap_err();
        #[cfg(target_os = "macos")]
        {
            assert!(!err.contains("Windows reserves bare keys"));
            assert!(err.contains("macOS reserves bare keys"));
        }
        #[cfg(windows)]
        assert!(err.contains("Windows reserves bare keys"));
    }

    #[test]
    fn detects_equivalent_combos_case_insensitively() {
        assert!(combos_equal("Alt+R", "alt+r"));
        assert!(!combos_equal("Alt+R", "Alt+C"));
        assert!(!combos_equal("Alt+C", "Alt+Shift+C"));
    }

    #[test]
    fn formats_hotkey_display_for_current_os() {
        #[cfg(target_os = "macos")]
        {
            assert_eq!(format_hotkey_display("Alt+C"), "Option+C");
            assert_eq!(format_hotkey_display("Alt+Shift+C"), "Option+Shift+C");
            assert_eq!(format_hotkey_display("Option+R"), "Option+R");
            assert_eq!(format_hotkey_display("Win+Shift+S"), "Cmd+Shift+S");
            assert_eq!(format_hotkey_display("Super+R"), "Cmd+R");
            assert_eq!(format_hotkey_display("Meta+1"), "Cmd+1");
            assert_eq!(format_hotkey_display("Command+C"), "Cmd+C");
            assert_eq!(format_hotkey_display("Cmd+R"), "Cmd+R");
            assert_eq!(format_hotkey_display(""), "");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(format_hotkey_display("Alt+C"), "Alt+C");
            assert_eq!(format_hotkey_display("Alt+Shift+C"), "Alt+Shift+C");
            assert_eq!(format_hotkey_display("Win+Shift+S"), "Win+Shift+S");
        }
    }
}
