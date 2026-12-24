//! Every Tauri IPC handler lives here. Each returns `Result<T, String>`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::clipmeta::{ClipMetaEntry, ClipMetaStore};
use crate::foreground::ForegroundGame;
use crate::media::library::{self, ClipMetadata, FitExportResult, TrimResult};
use crate::media::recorder::{
    enumerate_monitors, free_disk_bytes, CaptureEngine, ClipWriteResult, Codec, EngineStats,
    MonitorInfo,
};
use crate::settings::{AudioIsolationMode, CaptureProfile, ProfileMapEntry, Settings};

pub struct AppState {
    pub engine: Arc<CaptureEngine>,
    pub soundboard: Arc<crate::media::soundboard::SoundboardEngine>,
    pub settings: RwLock<Settings>,
    pub clip_meta: Mutex<ClipMetaStore>,
    pub imported_videos: RwLock<std::collections::HashSet<PathBuf>>,
}

impl AppState {
    pub fn new() -> Self {
        let mut settings = Settings::load();
        settings.seed_default_profiles();
        let _ = settings.save();
        let engine = Arc::new(CaptureEngine::new());
        let denoise_cfg = settings.mic_denoise_config();
        engine.set_mic_denoise(denoise_cfg);
        let soundboard = Arc::new(crate::media::soundboard::SoundboardEngine::new(denoise_cfg));
        soundboard.set_volumes(
            settings.soundboard_friends_volume,
            settings.soundboard_monitor_volume,
        );
        Self {
            engine,
            soundboard,
            settings: RwLock::new(settings),
            clip_meta: Mutex::new(ClipMetaStore::load()),
            imported_videos: RwLock::new(std::collections::HashSet::new()),
        }
    }

    pub fn output_dir(&self) -> PathBuf {
        PathBuf::from(self.settings.read().output_dir.clone())
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

pub const EVT_CLIP_SAVED: &str = "kage://clip-saved";
pub const EVT_STATS: &str = "kage://stats";
pub const EVT_ERROR: &str = "kage://error";
pub const EVT_HOTKEY: &str = "kage://hotkey";
pub const EVT_BUFFER_STATE: &str = "kage://buffer-state";
pub const EVT_RECORDING_STATE: &str = "kage://recording-state";
pub const EVT_DECK_HIDDEN: &str = "kage://deck-hidden";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipSavedPayload {
    pub clip: ClipMetadata,
    pub flush_ms: f32,
    pub triggered_by: String,
    #[serde(default)]
    pub open_trimmer: bool,
}

// ---------------------------------------------------------------------------
// Buffer & direct recording lifecycle
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn start_replay_buffer(
    state: State<'_, AppState>,
    app: AppHandle,
    buffer_seconds: u32,
    target_fps: u32,
) -> Result<EngineStats, String> {
    let cfg = {
        let mut s = state.settings.write();
        s.buffer_seconds = buffer_seconds.clamp(5, 600);
        s.target_fps = target_fps.clamp(24, 240);
        let _ = s.save();
        s.to_recorder_config()
    };
    std::fs::create_dir_all(&cfg.output_dir).map_err(|e| e.to_string())?;

    let engine = Arc::clone(&state.engine);
    let stats = tauri::async_runtime::spawn_blocking(move || engine.start(cfg))
        .await
        .map_err(|e| format!("engine task panicked: {e}"))?
        .map_err(|e| e.to_string())?;

    let _ = app.emit(EVT_BUFFER_STATE, &stats);
    Ok(stats)
}

#[tauri::command]
pub async fn stop_replay_buffer(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<EngineStats, String> {
    let engine = Arc::clone(&state.engine);
    let stats = tauri::async_runtime::spawn_blocking(move || {
        engine.disarm_buffer();
        engine.stats()
    })
    .await
    .map_err(|e| format!("engine task panicked: {e}"))?;

    let _ = app.emit(EVT_BUFFER_STATE, &stats);
    Ok(stats)
}

#[tauri::command]
pub async fn start_recording(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<EngineStats, String> {
    if let Some(msg) = privacy_blocked_message(&state, None) {
        return Err(msg);
    }
    let cfg = {
        let s = state.settings.read();
        s.active_profile()
            .map(|p| s.to_profile_config(p))
            .unwrap_or_else(|| s.to_recorder_config())
    };
    let game_folder = resolve_game_folder(&state, None);
    let engine = Arc::clone(&state.engine);
    let stats = tauri::async_runtime::spawn_blocking(move || -> Result<EngineStats, String> {
        engine
            .start_recording(cfg, game_folder)
            .map_err(|e| e.to_string())?;
        Ok(engine.stats())
    })
    .await
    .map_err(|e| format!("recording start panicked: {e}"))??;

    let _ = app.emit(EVT_RECORDING_STATE, &stats);
    let _ = app.emit(EVT_BUFFER_STATE, &stats);
    Ok(stats)
}

#[tauri::command]
pub async fn stop_recording(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<ClipMetadata, String> {
    let engine = Arc::clone(&state.engine);
    let (result, game_folder, stats) = tauri::async_runtime::spawn_blocking(move || {
        let (w, sub) = engine.stop_recording().map_err(|e| e.to_string())?;
        Ok::<_, String>((w, sub, engine.stats()))
    })
    .await
    .map_err(|e| format!("recording stop panicked: {e}"))??;

    let _ = app.emit(EVT_RECORDING_STATE, &stats);
    let _ = app.emit(EVT_BUFFER_STATE, &stats);

    let clip = crate::hotkeys::publish_saved_clip(
        &app,
        &result,
        game_folder,
        "record-ui",
        false,
        false,
    );
    Ok(clip)
}

#[tauri::command]
pub async fn toggle_recording(
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<EngineStats, String> {
    if state.engine.is_recording() {
        let _ = stop_recording(state.clone(), app.clone()).await?;
        Ok(state.engine.stats())
    } else {
        start_recording(state, app).await
    }
}

#[tauri::command]
pub fn get_engine_stats(state: State<'_, AppState>) -> Result<EngineStats, String> {
    Ok(state.engine.stats())
}

#[tauri::command]
pub fn get_mic_meter(state: State<'_, AppState>) -> crate::media::denoise::MicMeterSnapshot {
    state.engine.mic_meter()
}

fn effective_mic_test_volume(capture_microphone: bool, mic_volume: u32) -> u32 {
    if !capture_microphone && mic_volume == 0 {
        100
    } else {
        mic_volume
    }
}

#[tauri::command]
pub fn set_mic_test_mode(
    state: State<'_, AppState>,
    mode: crate::media::denoise::MicTestMode,
) -> Result<crate::media::denoise::MicMeterSnapshot, String> {
    let (denoise_cfg, mic_device_id, test_vol) = {
        let s = state.settings.read();
        (
            s.mic_denoise_config(),
            s.mic_device_id.clone(),
            effective_mic_test_volume(s.capture_microphone, s.mic_volume),
        )
    };
    state.engine.set_mic_denoise(denoise_cfg);
    state.soundboard.set_denoise_config(denoise_cfg);
    state.engine.set_mic_device(mic_device_id);
    state.engine.set_mic_test_mode(mode, test_vol)
}

#[tauri::command]
pub fn get_disk_free_bytes(state: State<'_, AppState>) -> Result<Option<u64>, String> {
    let dir = state.output_dir();
    Ok(free_disk_bytes(&dir))
}

#[tauri::command]
pub fn set_buffer_seconds(state: State<'_, AppState>, seconds: u32) -> Result<(), String> {
    state.engine.set_buffer_seconds(seconds.clamp(5, 600));
    Ok(())
}

// ---------------------------------------------------------------------------
// The Alt+C flush path
// ---------------------------------------------------------------------------

pub fn sanitize_file_stem(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let upper = trimmed.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    let reserved = matches!(
        base,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

#[cfg(target_os = "macos")]
fn lexical_normalize_posix(raw: &str) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn check_system_dir_guard(raw_or_path: &str, verb: &str) -> Result<(), String> {
    let lower_win = raw_or_path.replace('/', "\\").to_ascii_lowercase();
    if lower_win.starts_with("c:\\windows")
        || lower_win.starts_with("c:\\program files")
        || lower_win.starts_with("c:\\programdata")
    {
        return Err(format!("Cannot {verb} inside Windows system directories"));
    }
    #[cfg(target_os = "macos")]
    {
        let normalized = lexical_normalize_posix(&raw_or_path.to_ascii_lowercase());
        for sys in ["/system", "/usr", "/bin", "/sbin", "/library"] {
            if normalized.starts_with(sys) {
                return Err(format!("Cannot {verb} inside macOS system directories"));
            }
        }
    }
    Ok(())
}

fn validate_output_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.starts_with("\\\\") {
        return Err("Invalid output folder path".into());
    }
    let p = PathBuf::from(trimmed);
    if !p.is_absolute() || p.parent().is_none() {
        return Err("Output folder cannot be a filesystem root".into());
    }
    check_system_dir_guard(trimmed, "store clips")?;
    Ok(p)
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.to_ascii_uppercase().starts_with("UNC\\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

fn retry_fs_op<F, T>(mut f: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    for attempt in 0..6 {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let retryable = e.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(e.raw_os_error(), Some(32) | Some(33));
                if !retryable || attempt == 5 {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    unreachable!()
}

fn is_supported_video_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "mov"))
}

fn validate_clip_path(output_dir: &Path, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.starts_with("\\\\") {
        return Err("Invalid clip path".into());
    }
    let candidate = Path::new(trimmed);
    if !is_supported_video_ext(candidate) {
        return Err("Only MP4, M4V, or MOV files inside the output directory are accessible".into());
    }
    let canon_root = std::fs::canonicalize(output_dir)
        .map_err(|e| format!("Output folder unavailable: {e}"))?;
    let canon_target = std::fs::canonicalize(candidate)
        .map_err(|_| "Clip file was not found".to_string())?;
    if !canon_target.starts_with(&canon_root) {
        return Err("Clip path must reside inside the configured output directory".into());
    }
    Ok(strip_verbatim_prefix(&canon_target))
}

fn validate_external_source_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.starts_with("\\\\") {
        return Err("Invalid video file path".into());
    }
    let candidate = Path::new(trimmed);
    if !is_supported_video_ext(candidate) {
        return Err("Unsupported video format. Please select an MP4, M4V, or MOV file.".into());
    }
    check_system_dir_guard(trimmed, "open videos")?;
    let canon_target = std::fs::canonicalize(candidate)
        .map_err(|_| "Video file was not found".to_string())?;
    let clean = strip_verbatim_prefix(&canon_target);
    check_system_dir_guard(&clean.to_string_lossy(), "open videos")?;
    if !clean.is_file() {
        return Err("Selected path is not a video file".into());
    }
    Ok(clean)
}

fn validate_accessible_video_path(
    output_dir: &Path,
    imported: &std::collections::HashSet<PathBuf>,
    raw: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") || trimmed.starts_with("\\\\") {
        return Err("Invalid clip path".into());
    }
    let candidate = Path::new(trimmed);
    if !is_supported_video_ext(candidate) {
        return Err("Unsupported video file extension".into());
    }
    if let Ok(canon_target) = std::fs::canonicalize(candidate) {
        let clean = strip_verbatim_prefix(&canon_target);
        if imported.contains(&clean) {
            return Ok(clean);
        }
    }
    validate_clip_path(output_dir, raw)
}

fn game_folder_name(exe: &str) -> Option<String> {
    let exe = exe.trim().to_ascii_lowercase();
    if exe.starts_with("kage") {
        return None;
    }
    let stem = exe
        .strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".app"))
        .unwrap_or(exe.as_str());
    let sanitized: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = sanitized.trim_matches('-').to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

pub fn resolve_game_folder(state: &AppState, game_override: Option<&str>) -> Option<String> {
    let s = state.settings.read();
    if !s.organize_by_game {
        return None;
    }
    if let Some(g) = game_override {
        return game_folder_name(g);
    }
    crate::foreground::foreground_exe().and_then(|exe| game_folder_name(&exe))
}

pub fn is_privacy_gated_exe(exe: &str) -> bool {
    let lower = exe.trim().to_ascii_lowercase();
    lower.starts_with("kage") || lower.starts_with("explorer") || lower.starts_with("finder")
}

pub fn privacy_should_gate() -> bool {
    crate::foreground::foreground_exe()
        .as_deref()
        .is_some_and(is_privacy_gated_exe)
}

pub fn privacy_blocked_message(state: &AppState, game_override: Option<&str>) -> Option<String> {
    let s = state.settings.read();
    if !s.privacy_pause_when_unfocused {
        return None;
    }
    if game_override.is_some() {
        return None;
    }
    if privacy_should_gate() {
        Some(
            "Privacy mode: nothing recorded because no game is focused. Focus a game to arm the buffer again."
                .to_string(),
        )
    } else {
        None
    }
}

#[tauri::command]
pub async fn save_instant_replay(
    state: State<'_, AppState>,
    app: AppHandle,
    max_seconds: Option<f32>,
    triggered_by: Option<String>,
    game_override: Option<String>,
) -> Result<ClipMetadata, String> {
    if let Some(msg) = privacy_blocked_message(&state, game_override.as_deref()) {
        return Err(msg);
    }
    let game_folder = resolve_game_folder(&state, game_override.as_deref());
    state.engine.set_output_subfolder(game_folder.clone());

    let engine = Arc::clone(&state.engine);
    let result: ClipWriteResult = tauri::async_runtime::spawn_blocking(move || {
        engine.flush_to_disk(max_seconds).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("flush task panicked: {e}"))??;

    let open_trimmer = match triggered_by.as_deref() {
        None | Some("ui") => state.settings.read().open_trimmer_after_save,
        _ => false,
    };
    let clip = crate::hotkeys::publish_saved_clip(
        &app,
        &result,
        game_folder,
        triggered_by.as_deref().unwrap_or("ui"),
        open_trimmer,
        false,
    );

    log::info!(
        "[kage] saved {} ({:.1}s, {:.1} MB) in {:.1} ms",
        clip.file_name,
        clip.duration_seconds,
        clip.size_bytes as f32 / 1_048_576.0,
        result.flush_ms
    );

    Ok(clip)
}

// ---------------------------------------------------------------------------
// Library
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_recorded_clips(
    state: State<'_, AppState>,
    with_thumbnails: Option<bool>,
) -> Result<Vec<ClipMetadata>, String> {
    let dir = state.output_dir();
    let thumbs = with_thumbnails.unwrap_or(false);
    let mut clips = tauri::async_runtime::spawn_blocking(move || {
        library::scan_directory(&dir, thumbs).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("scan task panicked: {e}"))??;
    let dir = state.output_dir();
    state.clip_meta.lock().merge_into(&dir, &mut clips);
    Ok(clips)
}

#[tauri::command]
pub async fn get_clip_thumbnail(
    state: State<'_, AppState>,
    path: String,
    at_seconds: Option<f32>,
) -> Result<String, String> {
    let dir = state.output_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let safe = validate_clip_path(&dir, &path)?;
        library::extract_thumbnail(&safe, at_seconds.unwrap_or(1.0)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("thumbnail task panicked: {e}"))?
}

fn split_at_seconds(duration_seconds: f32, at_seconds: f32) -> Result<f32, String> {
    if !duration_seconds.is_finite() || !at_seconds.is_finite() || duration_seconds <= 0.4 {
        return Err("clip is too short to split".to_string());
    }
    Ok(at_seconds.clamp(0.2, duration_seconds - 0.2))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitResult {
    pub part_a: TrimResult,
    pub part_b: TrimResult,
}

#[tauri::command]
pub async fn open_external_video(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<ClipMetadata, String> {
    let clean = validate_external_source_path(&path)?;
    let dir = state.output_dir();
    let probe_path = clean.clone();
    let probe_dir = dir.clone();
    let mut clip = tauri::async_runtime::spawn_blocking(move || {
        library::metadata_for_file(&probe_path, &probe_dir).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("probe task panicked: {e}"))??;

    if clip.width == 0 || clip.height == 0 || clip.duration_seconds <= 0.05 {
        return Err("Could not decode video stream metadata from the selected file".into());
    }

    if clip.external {
        {
            let mut imported = state.imported_videos.write();
            if imported.len() >= 32 {
                imported.clear();
            }
            imported.insert(clean.clone());
        }
        if let Err(e) = app.asset_protocol_scope().allow_file(&clean) {
            log::warn!(
                "[kage] could not allow imported file preview {}: {e}",
                clean.display()
            );
        }
    } else {
        state
            .clip_meta
            .lock()
            .merge_into(&dir, std::slice::from_mut(&mut clip));
    }

    Ok(clip)
}

#[tauri::command]
pub async fn split_clip(
    state: State<'_, AppState>,
    source_path: String,
    at_seconds: f32,
) -> Result<SplitResult, String> {
    let dir = state.output_dir();
    let imported = state.imported_videos.read().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let source = validate_accessible_video_path(&dir, &imported, &source_path)?;
        let duration = library::probe(&source)
            .map_err(|e| e.to_string())?
            .duration_seconds;
        let at = split_at_seconds(duration, at_seconds)?;

        let part_a = library::trim_stream_copy(
            &source,
            &library::suggested_trim_path(&source),
            0.0,
            at,
        )
        .map_err(|e| e.to_string())?;

        let dest_b = library::suggested_trim_path(&source);
        let part_b = match library::trim_stream_copy(&source, &dest_b, at, duration) {
            Ok(b) => b,
            Err(e) => {
                let _ = std::fs::remove_file(PathBuf::from(&part_a.path));
                let _ = std::fs::remove_file(&dest_b);
                return Err(e.to_string());
            }
        };

        Ok(SplitResult { part_a, part_b })
    })
    .await
    .map_err(|e| format!("split task panicked: {e}"))?
}

#[tauri::command]
pub async fn trim_clip(
    state: State<'_, AppState>,
    source_path: String,
    start_time: f32,
    end_time: f32,
    overwrite: Option<bool>,
    dest_in_library: Option<bool>,
) -> Result<TrimResult, String> {
    if !start_time.is_finite() || !end_time.is_finite() {
        return Err("invalid trim range".into());
    }
    let dir = state.output_dir();
    let imported = state.imported_videos.read().clone();
    let overwrite = overwrite.unwrap_or(true);
    let dest_in_library = dest_in_library.unwrap_or(false);

    let (source, result) = tauri::async_runtime::spawn_blocking(move || -> Result<(PathBuf, TrimResult), String> {
        let source = validate_accessible_video_path(&dir, &imported, &source_path)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dest = if dest_in_library && !overwrite {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            library::suggested_trim_path_in_dir(&dir, &source)
        } else if overwrite {
            source.with_extension(format!("trim.{}.{stamp}.tmp.mp4", std::process::id()))
        } else {
            library::suggested_trim_path(&source)
        };

        let mut result = library::trim_stream_copy(&source, &dest, start_time, end_time)
            .map_err(|e| e.to_string())?;

        if overwrite {
            if result.size_bytes == 0 {
                let _ = std::fs::remove_file(&dest);
                return Err("Trim produced an empty output file".into());
            }
            let is_mp4 = source
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
            if is_mp4 {
                if let Err(e) = retry_fs_op(|| std::fs::rename(&dest, &source)) {
                    let _ = std::fs::remove_file(&dest);
                    return Err(e.to_string());
                }
                result.path = source.to_string_lossy().to_string();
                result.file_name = source
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
            } else {
                let mut final_mp4 = source.with_extension("mp4");
                if final_mp4.exists() {
                    final_mp4 = library::suggested_trim_path(&source);
                }
                if let Err(e) = retry_fs_op(|| std::fs::rename(&dest, &final_mp4)) {
                    let _ = std::fs::remove_file(&dest);
                    return Err(e.to_string());
                }
                let _ = retry_fs_op(|| std::fs::remove_file(&source));
                result.path = final_mp4.to_string_lossy().to_string();
                result.file_name = final_mp4
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
            }
        }
        Ok((source, result))
    })
    .await
    .map_err(|e| format!("trim task panicked: {e}"))??;

    let final_path = PathBuf::from(&result.path);
    if overwrite && final_path != source {
        let mut imp = state.imported_videos.write();
        if imp.remove(&source) {
            imp.insert(final_path);
        }
    }

    Ok(result)
}

#[tauri::command]
pub async fn delete_clip(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let dir = state.output_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let safe = validate_clip_path(&dir, &path)?;
        retry_fs_op(|| std::fs::remove_file(&safe)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("delete task panicked: {e}"))?
}

#[tauri::command]
pub async fn delete_all_clips(state: State<'_, AppState>) -> Result<u32, String> {
    let dir = state.output_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let clips = library::scan_directory(&dir, false).map_err(|e| e.to_string())?;
        let mut deleted = 0u32;
        for c in &clips {
            if library::delete_clip(Path::new(&c.path)).is_ok() {
                deleted += 1;
            }
        }
        Ok(deleted)
    })
    .await
    .map_err(|e| format!("delete task panicked: {e}"))?
}

#[tauri::command]
pub async fn rename_clip(
    state: State<'_, AppState>,
    path: String,
    new_name: String,
) -> Result<String, String> {
    let dir = state.output_dir();
    let orig_path = path.clone();
    let dest = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf, String> {
        let src = validate_clip_path(&dir, &orig_path)?;
        let stem = sanitize_file_stem(&new_name, "");
        if stem.is_empty() {
            return Err("clip name cannot be empty".into());
        }
        let name = if stem.to_ascii_lowercase().ends_with(".mp4") {
            stem
        } else {
            format!("{stem}.mp4")
        };
        let dest = src
            .parent()
            .ok_or_else(|| "clip has no parent directory".to_string())?
            .join(name);
        if dest != src && dest.exists() {
            return Err("A clip with that name already exists".into());
        }
        retry_fs_op(|| std::fs::rename(&src, &dest)).map_err(|e| e.to_string())?;
        Ok(dest)
    })
    .await
    .map_err(|e| format!("rename task panicked: {e}"))??;

    let src_canon = validate_clip_path(&state.output_dir(), &dest.to_string_lossy())
        .unwrap_or_else(|_| strip_verbatim_prefix(&dest));
    state
        .clip_meta
        .lock()
        .migrate(&path, &src_canon.to_string_lossy());
    Ok(src_canon.to_string_lossy().to_string())
}

#[tauri::command]
pub fn copy_clip_to_clipboard(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let dir = state.output_dir();
    let imported = state.imported_videos.read();
    let safe = validate_accessible_video_path(&dir, &imported, &path)?;
    clipboard::copy_files(&[safe])
}

#[tauri::command]
pub async fn export_clip_for_size(
    state: State<'_, AppState>,
    source_path: String,
    start_time: f32,
    end_time: f32,
    target_mb: f32,
    copy_to_clipboard: Option<bool>,
) -> Result<FitExportResult, String> {
    let dir = state.output_dir();
    let imported = state.imported_videos.read().clone();
    let do_copy = copy_to_clipboard.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let safe = validate_accessible_video_path(&dir, &imported, &source_path)?;
        let mut res = library::export_fit_to_size(&safe, start_time, end_time, target_mb)
            .map_err(|e| e.to_string())?;
        if do_copy {
            let exported_path = strip_verbatim_prefix(Path::new(&res.path));
            clipboard::copy_files(&[exported_path])?;
            res.copied_to_clipboard = true;
        }
        Ok(res)
    })
    .await
    .map_err(|e| format!("export task panicked: {e}"))?
}

#[tauri::command]
pub fn copy_clips_to_clipboard(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<(), String> {
    let dir = state.output_dir();
    let mut clips = Vec::with_capacity(paths.len());
    for p in &paths {
        clips.push(validate_clip_path(&dir, p)?);
    }
    clipboard::copy_files(&clips)
}

#[tauri::command]
pub async fn delete_clips(state: State<'_, AppState>, paths: Vec<String>) -> Result<u32, String> {
    let dir = state.output_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let mut deleted = 0u32;
        for p in &paths {
            if let Ok(safe) = validate_clip_path(&dir, p) {
                if library::delete_clip(&safe).is_ok() {
                    deleted += 1;
                }
            }
        }
        Ok(deleted)
    })
    .await
    .map_err(|e| format!("delete task panicked: {e}"))?
}

#[tauri::command]
pub fn set_clips_favorite(
    state: State<'_, AppState>,
    paths: Vec<String>,
    favorite: bool,
) -> Result<u32, String> {
    Ok(state.clip_meta.lock().set_favorite_many(&paths, favorite))
}

#[tauri::command]
pub fn add_clips_tag(
    state: State<'_, AppState>,
    paths: Vec<String>,
    tag: String,
) -> Result<u32, String> {
    Ok(state.clip_meta.lock().add_tag_many(&paths, &tag))
}

#[tauri::command]
pub fn remove_clips_tag(
    state: State<'_, AppState>,
    paths: Vec<String>,
    tag: String,
) -> Result<u32, String> {
    Ok(state.clip_meta.lock().remove_tag_many(&paths, &tag))
}

#[tauri::command]
pub fn reveal_clip_in_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = state.output_dir();
    let imported = state.imported_videos.read();
    let safe = validate_accessible_video_path(&dir, &imported, &path)?;
    app.opener()
        .reveal_item_in_dir(safe)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_output_folder(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = state.output_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_clip_external(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = state.output_dir();
    let imported = state.imported_videos.read();
    let safe = validate_accessible_video_path(&dir, &imported, &path)?;
    app.opener()
        .open_path(safe.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn extract_png_frame(
    state: State<'_, AppState>,
    path: String,
    at_seconds: Option<f32>,
    max_width: Option<u32>,
) -> Result<String, String> {
    let dir = state.output_dir();
    let imported = state.imported_videos.read().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let safe = validate_accessible_video_path(&dir, &imported, &path)?;
        library::extract_frame_png(
            &safe,
            at_seconds.unwrap_or(0.0),
            max_width.unwrap_or(0),
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("snapshot task panicked: {e}"))?
}

#[tauri::command]
pub async fn save_png_snapshot(
    state: State<'_, AppState>,
    png_base64: String,
    base_name: String,
) -> Result<String, String> {
    let dir = state.output_dir();
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        use base64::Engine;
        const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
        let raw = png_base64.trim_start_matches("data:image/png;base64,");
        if raw.len() > MAX_SNAPSHOT_BYTES * 4 / 3 + 16 {
            return Err("snapshot exceeds 32 MB size limit".into());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw)
            .map_err(|e| format!("invalid png data: {e}"))?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err("snapshot exceeds 32 MB size limit".into());
        }
        if bytes.len() < 8 || bytes[..8] != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
            return Err("payload is not a PNG image".into());
        }
        let stem = sanitize_file_stem(&base_name, "snapshot");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut path = dir.join(format!("{stem}.png"));
        let mut n = 2u32;
        while path.exists() {
            path = dir.join(format!("{stem}_{n}.png"));
            n += 1;
        }
        std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
        Ok(path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| format!("snapshot task panicked: {e}"))?
}

// ---------------------------------------------------------------------------
// Settings / system
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    Ok(state.settings.read().clone())
}

fn deserialize_double_opt<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub buffer_seconds: Option<u32>,
    pub target_fps: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub codec: Option<Codec>,
    pub encoder_gpu: Option<crate::media::recorder::EncoderGpu>,
    pub monitor_index: Option<u32>,
    pub capture_system_audio: Option<bool>,
    pub capture_microphone: Option<bool>,
    pub output_dir: Option<String>,
    pub open_trimmer_after_save: Option<bool>,
    pub minimize_to_tray: Option<bool>,
    pub autostart_buffer: Option<bool>,
    pub play_save_sound: Option<bool>,
    pub hotkey_save: Option<String>,
    pub hotkey_toggle: Option<String>,
    pub hotkey_record: Option<String>,
    pub always_on_top: Option<bool>,
    pub auto_switch_profiles: Option<bool>,
    pub launch_at_startup: Option<bool>,
    pub auto_cleanup_days: Option<u32>,
    pub organize_by_game: Option<bool>,
    pub autosave_on_game_exit: Option<bool>,
    pub performance_mode: Option<bool>,
    pub privacy_pause_when_unfocused: Option<bool>,
    pub game_volume: Option<u32>,
    pub mic_volume: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_double_opt")]
    pub mic_device_id: Option<Option<String>>,
    pub audio_app_isolation: Option<bool>,
    pub audio_app_mode: Option<AudioIsolationMode>,
    pub audio_app_targets: Option<Vec<String>>,
    pub separate_audio_tracks: Option<bool>,
    pub adaptive_eco: Option<bool>,
    pub eco_battery_threshold_pct: Option<u32>,
    pub eco_ram_free_gbs: Option<u32>,
    pub mic_noise_suppression: Option<bool>,
    pub mic_suppression_strength: Option<u32>,
    pub mic_voice_gate: Option<bool>,
    pub mic_gate_auto: Option<bool>,
    pub mic_gate_sensitivity: Option<u32>,
    pub mic_gate_threshold_db: Option<i32>,
    pub mic_gate_hold_ms: Option<u32>,
    pub mic_highpass_filter: Option<bool>,
}

#[tauri::command]
pub fn update_settings(
    state: State<'_, AppState>,
    app: AppHandle,
    patch: SettingsPatch,
) -> Result<Settings, String> {
    let prev = state.settings.read().clone();
    let mut s = prev.clone();

    let next_save = patch.hotkey_save.clone().unwrap_or_else(|| s.hotkey_save.clone());
    let next_toggle = patch
        .hotkey_toggle
        .clone()
        .unwrap_or_else(|| s.hotkey_toggle.clone());
    let next_record = patch
        .hotkey_record
        .clone()
        .unwrap_or_else(|| s.hotkey_record.clone());

    if crate::hotkeys::combos_equal(&next_save, &next_toggle) {
        return Err(format!(
            "Save replay and arm/disarm hotkeys cannot share '{next_save}'"
        ));
    }
    if crate::hotkeys::combos_equal(&next_save, &next_record) {
        return Err(format!(
            "Save replay and recording hotkeys cannot share '{next_save}'"
        ));
    }
    if crate::hotkeys::combos_equal(&next_toggle, &next_record) {
        return Err(format!(
            "Arm/disarm and recording hotkeys cannot share '{next_toggle}'"
        ));
    }

    for (label, next_val) in [
        ("Save replay", patch.hotkey_save.as_deref()),
        ("Arm/disarm buffer", patch.hotkey_toggle.as_deref()),
        ("Start/stop recording", patch.hotkey_record.as_deref()),
    ] {
        if let Some(hk) = next_val {
            if let Some(owner) =
                crate::media::soundboard::kage_hotkey_conflicts_with_soundboard(&prev, hk)
            {
                return Err(format!("{label} hotkey '{hk}' conflicts with {owner}"));
            }
        }
    }

    if let Some(v) = patch.buffer_seconds {
        s.buffer_seconds = v.clamp(5, 600);
    }
    if let Some(v) = patch.target_fps {
        s.target_fps = v.clamp(24, 240);
    }
    if let Some(v) = patch.bitrate_kbps {
        s.bitrate_kbps = v.clamp(1_000, 150_000);
    }
    if let Some(v) = patch.codec {
        s.codec = v;
    }
    if let Some(v) = patch.encoder_gpu {
        s.encoder_gpu = v;
    }
    if let Some(v) = patch.monitor_index {
        s.monitor_index = v;
    }
    if let Some(v) = patch.capture_system_audio {
        s.capture_system_audio = v;
    }
    if let Some(v) = patch.capture_microphone {
        s.capture_microphone = v;
    }
    if let Some(v) = patch.output_dir.clone() {
        let dir_path = validate_output_dir(&v)?;
        std::fs::create_dir_all(&dir_path).map_err(|e| e.to_string())?;
        s.output_dir = dir_path.to_string_lossy().to_string();
    }
    if let Some(v) = patch.open_trimmer_after_save {
        s.open_trimmer_after_save = v;
    }
    if let Some(v) = patch.minimize_to_tray {
        s.minimize_to_tray = v;
    }
    if let Some(v) = patch.autostart_buffer {
        s.autostart_buffer = v;
    }
    if let Some(v) = patch.play_save_sound {
        s.play_save_sound = v;
    }
    if let Some(v) = patch.always_on_top {
        s.always_on_top = v;
    }
    if let Some(v) = patch.auto_switch_profiles {
        s.auto_switch_profiles = v;
    }
    if let Some(v) = patch.auto_cleanup_days {
        s.auto_cleanup_days = v;
    }
    if let Some(v) = patch.organize_by_game {
        s.organize_by_game = v;
    }
    if let Some(v) = patch.autosave_on_game_exit {
        s.autosave_on_game_exit = v;
    }
    if let Some(v) = patch.performance_mode {
        s.performance_mode = v;
    }
    if let Some(v) = patch.privacy_pause_when_unfocused {
        s.privacy_pause_when_unfocused = v;
    }
    if let Some(v) = patch.game_volume {
        s.game_volume = v.clamp(0, 100);
    }
    if let Some(v) = patch.mic_volume {
        s.mic_volume = v.clamp(0, 100);
    }
    if let Some(opt_v) = patch.mic_device_id.clone() {
        s.mic_device_id = opt_v.filter(|v| !(v.trim().is_empty() || v == "default"));
    }
    if let Some(v) = patch.audio_app_isolation {
        s.audio_app_isolation = v;
    }
    if let Some(v) = patch.audio_app_mode {
        s.audio_app_mode = v;
    }
    if let Some(v) = patch.audio_app_targets.clone() {
        s.audio_app_targets = crate::media::audio::AudioIsolationConfig::normalized_targets(&v);
    }
    if let Some(v) = patch.separate_audio_tracks {
        s.separate_audio_tracks = v;
    }
    if let Some(v) = patch.adaptive_eco {
        s.adaptive_eco = v;
    }
    if let Some(v) = patch.eco_battery_threshold_pct {
        s.eco_battery_threshold_pct = v.clamp(5, 100);
    }
    if let Some(v) = patch.eco_ram_free_gbs {
        s.eco_ram_free_gbs = v.clamp(1, 32);
    }
    if let Some(v) = patch.mic_noise_suppression {
        s.mic_noise_suppression = v;
    }
    if let Some(v) = patch.mic_suppression_strength {
        s.mic_suppression_strength = v.clamp(0, 100);
    }
    if let Some(v) = patch.mic_voice_gate {
        s.mic_voice_gate = v;
    }
    if let Some(v) = patch.mic_gate_auto {
        s.mic_gate_auto = v;
    }
    if let Some(v) = patch.mic_gate_sensitivity {
        s.mic_gate_sensitivity = v.clamp(0, 100);
    }
    if let Some(v) = patch.mic_gate_threshold_db {
        s.mic_gate_threshold_db = v.clamp(-70, -10);
    }
    if let Some(v) = patch.mic_gate_hold_ms {
        s.mic_gate_hold_ms = v.clamp(20, 500);
    }
    if let Some(v) = patch.mic_highpass_filter {
        s.mic_highpass_filter = v;
    }

    // Rebind changed hotkeys swap-safely (unregister changed old combos first,
    // register new ones, and restore originals if anything fails).
    let mut hk_changes: Vec<(String, String)> = Vec::new();
    if let Some(v) = patch.hotkey_save.clone() {
        crate::hotkeys::validate(&v)?;
        if !crate::hotkeys::combos_equal(&prev.hotkey_save, &v) {
            hk_changes.push((prev.hotkey_save.clone(), v.clone()));
        }
        s.hotkey_save = v;
    }
    if let Some(v) = patch.hotkey_toggle.clone() {
        crate::hotkeys::validate(&v)?;
        if !crate::hotkeys::combos_equal(&prev.hotkey_toggle, &v) {
            hk_changes.push((prev.hotkey_toggle.clone(), v.clone()));
        }
        s.hotkey_toggle = v;
    }
    if let Some(v) = patch.hotkey_record.clone() {
        crate::hotkeys::validate(&v)?;
        if !crate::hotkeys::combos_equal(&prev.hotkey_record, &v) {
            hk_changes.push((prev.hotkey_record.clone(), v.clone()));
        }
        s.hotkey_record = v;
    }

    if !hk_changes.is_empty() {
        for (old, _) in &hk_changes {
            crate::hotkeys::unregister_combo(&app, old);
        }
        let mut applied_new: Vec<&str> = Vec::new();
        for (_, new) in &hk_changes {
            if let Err(e) = crate::hotkeys::register_combo(&app, new) {
                for registered in applied_new {
                    crate::hotkeys::unregister_combo(&app, registered);
                }
                for (old, _) in &hk_changes {
                    let _ = crate::hotkeys::register_combo(&app, old);
                }
                return Err(e);
            }
            applied_new.push(new);
        }
    }

    let restore_hotkeys = || {
        if !hk_changes.is_empty() {
            for (_, new) in &hk_changes {
                crate::hotkeys::unregister_combo(&app, new);
            }
            for (old, _) in &hk_changes {
                let _ = crate::hotkeys::register_combo(&app, old);
            }
        }
    };

    if let Some(v) = patch.launch_at_startup {
        s.launch_at_startup = v;
        use tauri_plugin_autostart::ManagerExt;
        let res = if v {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        };
        if let Err(e) = res {
            restore_hotkeys();
            return Err(format!("could not update launch at startup: {e}"));
        }
    }

    {
        let current = state.settings.read();
        s.profiles = current.profiles.clone();
        s.profile_map = current.profile_map.clone();
        s.soundboard_enabled = current.soundboard_enabled;
        s.virtual_mic_enabled = current.virtual_mic_enabled;
        s.virtual_mic_input_device_id = current.virtual_mic_input_device_id.clone();
        s.soundboard_monitor = current.soundboard_monitor;
        s.soundboard_monitor_volume = current.soundboard_monitor_volume;
        s.soundboard_friends_volume = current.soundboard_friends_volume;
        s.soundboard_stop_all_hotkey = current.soundboard_stop_all_hotkey.clone();
        s.soundboard_slots = current.soundboard_slots.clone();
    }

    if let Err(e) = s.save() {
        restore_hotkeys();
        if patch.launch_at_startup.is_some() {
            use tauri_plugin_autostart::ManagerExt;
            let _ = if prev.launch_at_startup {
                app.autolaunch().enable()
            } else {
                app.autolaunch().disable()
            };
        }
        return Err(e);
    }

    if !hk_changes.is_empty() {
        crate::refresh_tray_labels(&app);
    }

    if patch.buffer_seconds.is_some() {
        state.engine.set_buffer_seconds(s.buffer_seconds);
    }
    if let Some(dir) = patch.output_dir {
        state.engine.set_output_dir(std::path::PathBuf::from(&dir));
        crate::allow_asset_dir(&app, &s.output_dir);
    }
    if let Some(v) = patch.always_on_top {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.set_always_on_top(v);
        }
    }
    if let Some(v) = patch.privacy_pause_when_unfocused {
        if v {
            state.engine.set_privacy_gate(privacy_should_gate());
        } else {
            state.engine.set_privacy_gate(false);
        }
    }
    if patch.game_volume.is_some()
        || patch.mic_volume.is_some()
        || patch.capture_system_audio.is_some()
        || patch.capture_microphone.is_some()
    {
        let eff_game = if s.capture_system_audio { s.game_volume } else { 0 };
        let eff_mic = if s.capture_microphone { s.mic_volume } else { 0 };
        state.engine.set_audio_volumes(eff_game, eff_mic);
        state
            .engine
            .set_mic_test_volume(effective_mic_test_volume(s.capture_microphone, s.mic_volume));
    }
    if patch.mic_device_id.is_some() {
        state.engine.set_mic_device(s.mic_device_id.clone());
        if s.virtual_mic_enabled
            && s.virtual_mic_input_device_id.is_none()
            && s.mic_device_id != prev.mic_device_id
        {
            let _ = state.soundboard.set_virtual_mic(true, s.virtual_mic_device());
        }
    }
    if patch.audio_app_isolation.is_some()
        || patch.audio_app_mode.is_some()
        || patch.audio_app_targets.is_some()
    {
        state.engine.set_audio_isolation(
            s.audio_app_isolation,
            s.audio_app_mode,
            s.audio_app_targets.clone(),
        );
    }
    if patch.mic_noise_suppression.is_some()
        || patch.mic_suppression_strength.is_some()
        || patch.mic_voice_gate.is_some()
        || patch.mic_gate_auto.is_some()
        || patch.mic_gate_sensitivity.is_some()
        || patch.mic_gate_threshold_db.is_some()
        || patch.mic_gate_hold_ms.is_some()
        || patch.mic_highpass_filter.is_some()
    {
        let denoise_cfg = s.mic_denoise_config();
        state.engine.set_mic_denoise(denoise_cfg);
        state.soundboard.set_denoise_config(denoise_cfg);
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn get_power_state() -> Result<crate::power::PowerState, String> {
    crate::power::read_power_state()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPermissionsStatus {
    pub screen_recording: String,
    pub microphone: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MacPermissionKind {
    Screen,
    Microphone,
}

fn parse_permission_kind(kind: &str) -> Result<MacPermissionKind, String> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "screen" | "screen_recording" | "screenrecording" => Ok(MacPermissionKind::Screen),
        "microphone" | "mic" => Ok(MacPermissionKind::Microphone),
        _ => Err(format!("Unknown macOS permission kind: {kind}")),
    }
}

#[tauri::command]
pub fn get_macos_permissions() -> Result<MacPermissionsStatus, String> {
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        let (screen, mic) = crate::media::macos_ffi::permissions_status();
        Ok(MacPermissionsStatus {
            screen_recording: screen.to_string(),
            microphone: mic.to_string(),
        })
    }
    #[cfg(any(not(target_os = "macos"), feature = "headless-sim"))]
    {
        Ok(MacPermissionsStatus {
            screen_recording: "granted".to_string(),
            microphone: "granted".to_string(),
        })
    }
}

pub(crate) fn request_macos_permission_blocking(kind: &str) -> Result<bool, String> {
    let parsed = parse_permission_kind(kind)?;
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        Ok(match parsed {
            MacPermissionKind::Screen => crate::media::macos_ffi::request_screen_permission(),
            MacPermissionKind::Microphone => crate::media::macos_ffi::request_microphone_permission(),
        })
    }
    #[cfg(any(not(target_os = "macos"), feature = "headless-sim"))]
    {
        let _ = parsed;
        Ok(true)
    }
}

#[tauri::command]
pub async fn request_macos_permission(kind: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || request_macos_permission_blocking(&kind))
        .await
        .map_err(|e| format!("permission request panicked: {e}"))?
}

#[tauri::command]
pub fn open_macos_privacy_settings(kind: String) -> Result<(), String> {
    let parsed = parse_permission_kind(&kind)?;
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        crate::media::macos_ffi::open_privacy_settings(matches!(parsed, MacPermissionKind::Screen))
    }
    #[cfg(any(not(target_os = "macos"), feature = "headless-sim"))]
    {
        let _ = parsed;
        Ok(())
    }
}

#[tauri::command]
pub fn set_clip_favorite(
    state: State<'_, AppState>,
    path: String,
    favorite: bool,
) -> Result<ClipMetaEntry, String> {
    if !std::path::Path::new(&path).exists() {
        return Err(format!("clip not found: {path}"));
    }
    state.clip_meta.lock().set_favorite(&path, favorite)
}

#[tauri::command]
pub fn set_clip_tags(
    state: State<'_, AppState>,
    path: String,
    tags: Vec<String>,
) -> Result<ClipMetaEntry, String> {
    if !std::path::Path::new(&path).exists() {
        return Err(format!("clip not found: {path}"));
    }
    state.clip_meta.lock().set_tags(&path, tags)
}

#[tauri::command]
pub fn set_privacy_gate(state: State<'_, AppState>, gate: bool) -> Result<(), String> {
    state.engine.set_privacy_gate(gate);
    Ok(())
}

#[tauri::command]
pub async fn cleanup_old_clips(state: State<'_, AppState>, days: u32) -> Result<u32, String> {
    let dir = state.output_dir();
    let days = days.max(1);
    let cutoff = chrono::Utc::now() - chrono::Duration::days(days as i64);
    let mut clips = tauri::async_runtime::spawn_blocking(move || {
        library::scan_directory(&dir, false).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("cleanup scan panicked: {e}"))??;

    let meta_dir = state.output_dir();
    state.clip_meta.lock().merge_into(&meta_dir, &mut clips);

    tauri::async_runtime::spawn_blocking(move || {
        let mut deleted = 0u32;
        for c in &clips {
            if c.favorite {
                continue;
            }
            if let Some(created) = chrono::DateTime::from_timestamp_millis(c.created_unix_ms) {
                if created < cutoff && library::delete_clip(Path::new(&c.path)).is_ok() {
                    deleted += 1;
                }
            }
        }
        Ok(deleted)
    })
    .await
    .map_err(|e| format!("cleanup task panicked: {e}"))?
}

#[tauri::command]
pub async fn get_foreground_game() -> Result<Option<ForegroundGame>, String> {
    tauri::async_runtime::spawn_blocking(crate::foreground::get_foreground_game)
        .await
        .map_err(|e| format!("foreground query panicked: {e}"))
}

#[tauri::command]
pub fn get_profiles(state: State<'_, AppState>) -> Result<Vec<CaptureProfile>, String> {
    Ok(state.settings.read().profiles.clone())
}

#[tauri::command]
pub fn save_profile(
    state: State<'_, AppState>,
    profile: CaptureProfile,
) -> Result<Settings, String> {
    let mut s = state.settings.read().clone();
    let id = profile.id.trim().to_ascii_lowercase();
    if id.is_empty() {
        return Err("profile id cannot be empty".into());
    }
    let mut profile = profile;
    profile.id = id.clone();
    if profile.name.trim().is_empty() {
        profile.name = id.clone();
    } else {
        profile.name = profile.name.trim().to_string();
    }
    profile.buffer_seconds = profile.buffer_seconds.clamp(5, 600);
    profile.target_fps = profile.target_fps.clamp(24, 240);
    profile.bitrate_kbps = profile.bitrate_kbps.clamp(1_000, 150_000);

    if let Some(existing) = s.profiles.iter_mut().find(|p| p.id == id) {
        *existing = profile;
    } else {
        s.profiles.push(profile);
    }
    s.save()?;
    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn delete_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Settings, String> {
    let mut s = state.settings.read().clone();
    let before = s.profiles.len();
    s.profiles.retain(|p| p.id != profile_id);
    if s.profiles.len() == before {
        return Err(format!("profile '{profile_id}' not found"));
    }
    s.profile_map.retain(|m| m.profile_id != profile_id);
    s.save()?;
    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn set_profile_map(
    state: State<'_, AppState>,
    map: Vec<ProfileMapEntry>,
) -> Result<Settings, String> {
    let mut s = state.settings.read().clone();
    let mut seen = std::collections::HashSet::new();
    let cleaned: Vec<ProfileMapEntry> = map
        .into_iter()
        .filter_map(|m| {
            let exe = m.exe_name.trim().to_ascii_lowercase();
            if exe.is_empty() || s.profile_by_id(&m.profile_id).is_none() {
                return None;
            }
            if !seen.insert(exe.clone()) {
                return None;
            }
            Some(ProfileMapEntry {
                profile_id: m.profile_id,
                exe_name: exe,
            })
        })
        .collect();
    s.profile_map = cleaned;
    s.save()?;
    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn apply_profile(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<Settings, String> {
    let mut s = state.settings.read().clone();
    let profile = s
        .profile_by_id(&profile_id)
        .cloned()
        .ok_or_else(|| format!("profile '{profile_id}' not found"))?;
    s.apply_profile_values(&profile);
    s.save()?;
    state.engine.set_buffer_seconds(s.buffer_seconds);
    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub async fn get_monitors() -> Result<Vec<MonitorInfo>, String> {
    tauri::async_runtime::spawn_blocking(enumerate_monitors)
        .await
        .map_err(|e| format!("monitor query panicked: {e}"))
}

#[tauri::command]
pub async fn get_audio_input_devices() -> Result<Vec<crate::media::audio::AudioDevice>, String> {
    tauri::async_runtime::spawn_blocking(crate::media::audio::enumerate_audio_devices)
        .await
        .map_err(|e| format!("audio device query panicked: {e}"))
}

#[tauri::command]
pub async fn get_audio_sessions() -> Result<Vec<crate::media::audio::AudioSessionApp>, String> {
    tauri::async_runtime::spawn_blocking(crate::media::audio::enumerate_audio_sessions)
        .await
        .map_err(|e| format!("audio session query panicked: {e}"))
}

#[tauri::command]
pub fn hide_main_window(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.engine.stop_mic_test();
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    let _ = app.emit(EVT_DECK_HIDDEN, ());
    if !state.engine.is_running() {
        crate::trim_working_set();
    }
    Ok(())
}

#[tauri::command]
pub fn quit_app(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.soundboard.shutdown();
    let engine = Arc::clone(&state.engine);
    let _ = std::thread::Builder::new()
        .name("kage-shutdown".into())
        .spawn(move || {
            engine.stop_mic_test();
            engine.stop();
        });
    app.exit(0);
    Ok(())
}

// ---------------------------------------------------------------------------
// Soundboard & Virtual Mic (Windows only; macOS returns an explicit error)
// ---------------------------------------------------------------------------

#[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
const SOUNDBOARD_WINDOWS_ONLY: &str = "Soundboard is only available on Windows";

fn ensure_soundboard_supported() -> Result<(), String> {
    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    {
        Err(SOUNDBOARD_WINDOWS_ONLY.to_string())
    }
    #[cfg(not(all(target_os = "macos", not(feature = "headless-sim"))))]
    {
        Ok(())
    }
}

/// Command argument wrapper distinguishing an omitted JSON key (`None`),
/// an explicit `null` (`Some(None)`), and a value (`Some(Some(T))`).
pub struct PatchOption<T>(pub Option<Option<T>>);

impl<'de, T: serde::Deserialize<'de>, R: tauri::Runtime> tauri::ipc::CommandArg<'de, R>
    for PatchOption<T>
{
    fn from_command(
        command: tauri::ipc::CommandItem<'de, R>,
    ) -> Result<Self, tauri::ipc::InvokeError> {
        let name = command.name;
        let arg = command.key;
        match command.message.payload() {
            tauri::ipc::InvokeBody::Json(v) => match v.get(arg) {
                None => Ok(Self(None)),
                Some(serde_json::Value::Null) => Ok(Self(Some(None))),
                Some(val) => T::deserialize(val)
                    .map(|inner| Self(Some(Some(inner))))
                    .map_err(|e| tauri::Error::InvalidArgs(name, arg, e).into()),
            },
            tauri::ipc::InvokeBody::Raw(_) => Err(tauri::Error::InvalidArgs(
                name,
                arg,
                serde::de::Error::custom("expected JSON payload"),
            )
            .into()),
        }
    }
}

#[tauri::command]
pub async fn soundboard_get_state(
    state: State<'_, AppState>,
) -> Result<crate::media::soundboard::SoundboardRuntime, String> {
    ensure_soundboard_supported()?;
    let sb = Arc::clone(&state.soundboard);
    tauri::async_runtime::spawn_blocking(move || sb.snapshot())
        .await
        .map_err(|e| format!("soundboard state task panicked: {e}"))
}

#[tauri::command]
pub fn soundboard_set_enabled(
    state: State<'_, AppState>,
    app: AppHandle,
    enabled: bool,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let mut s = state.settings.read().clone();
    s.soundboard_enabled = enabled;
    s.save()?;

    if enabled {
        if let Err(e) = crate::hotkeys::register_soundboard(&app, &s) {
            log::warn!("[kage::soundboard] hotkey registration: {e}");
            let _ = app.emit(EVT_ERROR, e);
        }
    } else {
        crate::hotkeys::unregister_soundboard(&app, &s);
        state.soundboard.stop_all();
        state.soundboard.stop_monitor();
        state.soundboard.release_cache();
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub async fn soundboard_set_virtual_mic(
    state: State<'_, AppState>,
    app: AppHandle,
    enabled: bool,
    device_id: Option<String>,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let mut s = state.settings.read().clone();
    s.virtual_mic_enabled = enabled;
    s.virtual_mic_input_device_id =
        device_id.filter(|v| !(v.trim().is_empty() || v == "default"));
    s.save()?;

    let target_mic = s.virtual_mic_device();
    let sb = Arc::clone(&state.soundboard);
    tauri::async_runtime::spawn_blocking(move || sb.set_virtual_mic(enabled, target_mic))
        .await
        .map_err(|e| format!("virtual mic task panicked: {e}"))??;

    *state.settings.write() = s.clone();
    crate::refresh_tray_labels(&app);
    Ok(s)
}

#[tauri::command]
pub fn soundboard_set_audio(
    state: State<'_, AppState>,
    monitor: Option<bool>,
    monitor_volume: Option<u32>,
    friends_volume: Option<u32>,
    repress_stops: Option<bool>,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let mut s = state.settings.read().clone();
    if let Some(r) = repress_stops {
        s.soundboard_repress_stops = r;
    }
    if let Some(m) = monitor {
        s.soundboard_monitor = m;
    }
    if let Some(mv) = monitor_volume {
        s.soundboard_monitor_volume = mv.min(100);
    }
    if let Some(fv) = friends_volume {
        s.soundboard_friends_volume = fv.min(100);
    }
    s.save()?;

    state
        .soundboard
        .set_volumes(s.soundboard_friends_volume, s.soundboard_monitor_volume);
    if monitor == Some(false) {
        state.soundboard.stop_monitor();
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub async fn soundboard_add_slot(
    state: State<'_, AppState>,
    path: String,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Err("Select an audio file to add.".to_string());
    }

    let id = {
        let s = state.settings.read();
        crate::media::soundboard::generate_slot_id(&s.soundboard_slots)
    };
    let default_name = Path::new(&trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Sound".to_string());

    let src_path = PathBuf::from(&trimmed);
    let id_clone = id.clone();
    let imported = tauri::async_runtime::spawn_blocking(move || {
        crate::media::soundboard::sounds::import_file(&src_path, &id_clone)
    })
    .await
    .map_err(|e| format!("import task panicked: {e}"))??;

    let mut s = state.settings.read().clone();
    s.soundboard_slots.push(crate::settings::SoundSlot {
        id: id.clone(),
        name: default_name,
        file: imported.path.to_string_lossy().to_string(),
        hotkey: None,
        volume: 100,
        trim_start_ms: 0,
        trim_end_ms: None,
        duration_ms: imported.duration_ms,
    });
    if let Err(e) = s.save() {
        let _ = std::fs::remove_file(&imported.path);
        return Err(e);
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn soundboard_update_slot(
    state: State<'_, AppState>,
    app: AppHandle,
    id: String,
    name: Option<String>,
    hotkey: PatchOption<String>,
    volume: Option<u32>,
    trim_start_ms: Option<u32>,
    trim_end_ms: PatchOption<u32>,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let mut s = state.settings.read().clone();
    let outcome = crate::media::soundboard::apply_slot_patch(
        &mut s,
        &id,
        crate::media::soundboard::SlotPatch {
            name,
            hotkey: hotkey.0,
            volume,
            trim_start_ms,
            trim_end_ms: trim_end_ms.0,
        },
    )?;

    let prev_hk = outcome.prev_hotkey;
    let next_hk = outcome.next_hotkey;
    let hk_changed = match (&prev_hk, &next_hk) {
        (Some(a), Some(b)) => !crate::hotkeys::combos_equal(a, b),
        (None, None) => false,
        _ => true,
    };

    if s.soundboard_enabled && hk_changed {
        match (&prev_hk, &next_hk) {
            (Some(old), Some(new)) => crate::hotkeys::rebind(&app, old, new)?,
            (None, Some(new)) => crate::hotkeys::register_combo(&app, new)?,
            (Some(old), None) => crate::hotkeys::unregister_combo(&app, old),
            (None, None) => {}
        }
    }

    if let Err(e) = s.save() {
        if s.soundboard_enabled && hk_changed {
            match (&prev_hk, &next_hk) {
                (Some(old), Some(new)) => {
                    let _ = crate::hotkeys::rebind(&app, new, old);
                }
                (None, Some(new)) => crate::hotkeys::unregister_combo(&app, new),
                (Some(old), None) => {
                    let _ = crate::hotkeys::register_combo(&app, old);
                }
                (None, None) => {}
            }
        }
        return Err(e);
    }

    if outcome.trim_changed {
        state.soundboard.invalidate_slot(&id);
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn soundboard_delete_slot(
    state: State<'_, AppState>,
    app: AppHandle,
    id: String,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let mut s = state.settings.read().clone();
    let removed = crate::media::soundboard::remove_slot(&mut s, &id)?;
    s.save()?;

    if s.soundboard_enabled {
        if let Some(hk) = removed.hotkey.as_deref() {
            if !hk.trim().is_empty() {
                crate::hotkeys::unregister_combo(&app, hk);
            }
        }
    }
    state.soundboard.forget_slot(&id);
    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub fn soundboard_set_stop_all_hotkey(
    state: State<'_, AppState>,
    app: AppHandle,
    hotkey: String,
) -> Result<Settings, String> {
    ensure_soundboard_supported()?;
    let trimmed = hotkey.trim().to_string();
    crate::media::soundboard::hotkey_rules::validate_soundboard_hotkey(&trimmed)?;

    let mut s = state.settings.read().clone();
    if let Some(owner) = crate::media::soundboard::hotkey_rules::find_conflict(
        &s,
        &trimmed,
        Some(crate::media::soundboard::hotkey_rules::STOP_ALL_SLOT_ID),
    ) {
        return Err(format!("Conflicts with {owner}"));
    }

    let prev = s.soundboard_stop_all_hotkey.clone();
    let changed = !crate::hotkeys::combos_equal(&prev, &trimmed);
    if s.soundboard_enabled && changed {
        if prev.trim().is_empty() {
            crate::hotkeys::register_combo(&app, &trimmed)?;
        } else {
            crate::hotkeys::rebind(&app, &prev, &trimmed)?;
        }
    }

    s.soundboard_stop_all_hotkey = trimmed.clone();
    if let Err(e) = s.save() {
        if s.soundboard_enabled && changed {
            if prev.trim().is_empty() {
                crate::hotkeys::unregister_combo(&app, &trimmed);
            } else {
                let _ = crate::hotkeys::rebind(&app, &trimmed, &prev);
            }
        }
        return Err(e);
    }

    *state.settings.write() = s.clone();
    Ok(s)
}

#[tauri::command]
pub async fn soundboard_play(state: State<'_, AppState>, id: String) -> Result<(), String> {
    ensure_soundboard_supported()?;
    let (slot, monitor_on, repress_stops) = {
        let s = state.settings.read();
        let slot = s
            .soundboard_slots
            .iter()
            .find(|sl| sl.id == id)
            .cloned()
            .ok_or_else(|| "Sound slot not found.".to_string())?;
        (slot, s.soundboard_monitor, s.soundboard_repress_stops)
    };
    if repress_stops && state.soundboard.stop_if_playing(&slot.id) {
        return Ok(());
    }
    let sb = Arc::clone(&state.soundboard);
    tauri::async_runtime::spawn_blocking(move || sb.play(&slot, monitor_on))
        .await
        .map_err(|e| format!("play task panicked: {e}"))?
}

#[tauri::command]
pub fn soundboard_stop_all(state: State<'_, AppState>) -> Result<(), String> {
    ensure_soundboard_supported()?;
    state.soundboard.stop_all();
    Ok(())
}

#[tauri::command]
pub fn soundboard_test_chime(state: State<'_, AppState>) -> Result<(), String> {
    ensure_soundboard_supported()?;
    state.soundboard.play_test_chime();
    Ok(())
}

#[tauri::command]
pub fn soundboard_get_meter(
    state: State<'_, AppState>,
) -> Result<crate::media::denoise::MicMeterSnapshot, String> {
    ensure_soundboard_supported()?;
    Ok(state.soundboard.meter_snapshot())
}

#[tauri::command]
pub async fn soundboard_get_waveform(
    state: State<'_, AppState>,
    id: String,
    bins: u32,
) -> Result<crate::media::soundboard::sounds::WaveformData, String> {
    ensure_soundboard_supported()?;
    let file_path = {
        let s = state.settings.read();
        s.soundboard_slots
            .iter()
            .find(|sl| sl.id == id)
            .map(|sl| PathBuf::from(&sl.file))
            .ok_or_else(|| "Sound slot not found.".to_string())?
    };
    let clamped_bins = bins.clamp(
        crate::media::soundboard::sounds::MIN_WAVEFORM_BINS as u32,
        crate::media::soundboard::sounds::MAX_WAVEFORM_BINS as u32,
    ) as usize;
    tauri::async_runtime::spawn_blocking(move || {
        crate::media::soundboard::sounds::extract_waveform(&file_path, clamped_bins)
    })
    .await
    .map_err(|e| format!("waveform task panicked: {e}"))?
}

#[tauri::command]
pub async fn soundboard_preview(
    state: State<'_, AppState>,
    id: String,
    start_ms: u32,
    end_ms: u32,
) -> Result<(), String> {
    ensure_soundboard_supported()?;
    let slot = {
        let s = state.settings.read();
        s.soundboard_slots
            .iter()
            .find(|sl| sl.id == id)
            .cloned()
            .ok_or_else(|| "Sound slot not found.".to_string())?
    };
    let sb = Arc::clone(&state.soundboard);
    tauri::async_runtime::spawn_blocking(move || sb.play_preview(&slot, start_ms, end_ms))
        .await
        .map_err(|e| format!("preview task panicked: {e}"))?
}

mod clipboard {
    use std::path::PathBuf;

    #[cfg(all(windows, not(feature = "headless-sim")))]
    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Foundation::{GlobalFree, HANDLE};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        use windows::Win32::System::Ole::CF_HDROP;
        use windows::Win32::UI::Shell::DROPFILES;

        if paths.is_empty() {
            return Err("no clips selected".into());
        }

        for p in paths {
            if !p.exists() {
                return Err(format!("clip not found: {}", p.display()));
            }
        }

        let mut wide: Vec<u16> = Vec::new();
        for p in paths {
            wide.extend(p.as_os_str().encode_wide());
            wide.push(0);
        }
        wide.push(0);

        let header = std::mem::size_of::<DROPFILES>();
        let total = header + wide.len() * 2;

        unsafe {
            OpenClipboard(None).map_err(|e| format!("OpenClipboard: {e}"))?;
            let result = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| format!("EmptyClipboard: {e}"))?;
                let hmem =
                    GlobalAlloc(GMEM_MOVEABLE, total).map_err(|e| format!("GlobalAlloc: {e}"))?;
                let ptr = GlobalLock(hmem);
                if ptr.is_null() {
                    let _ = GlobalFree(hmem);
                    return Err("GlobalLock returned null".into());
                }
                std::ptr::write_bytes(ptr as *mut u8, 0, total);
                let df = ptr as *mut DROPFILES;
                (*df).pFiles = header as u32;
                (*df).fWide = true.into();
                std::ptr::copy_nonoverlapping(
                    wide.as_ptr(),
                    (ptr as *mut u8).add(header) as *mut u16,
                    wide.len(),
                );
                let _ = GlobalUnlock(hmem);
                if let Err(e) = SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0)) {
                    let _ = GlobalFree(hmem);
                    return Err(format!("SetClipboardData: {e}"));
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            result
        }
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        if paths.is_empty() {
            return Err("no clips selected".into());
        }
        for p in paths {
            if !p.exists() {
                return Err(format!("clip not found: {}", p.display()));
            }
        }
        crate::media::macos_ffi::copy_files_to_clipboard(paths)
    }

    #[cfg(any(not(any(windows, target_os = "macos")), feature = "headless-sim"))]
    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        for p in paths {
            if !p.exists() {
                return Err(format!("clip not found: {}", p.display()));
            }
        }
        let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        log::info!("[kage] (stub) copied {} to clipboard", names.join(", "));
        Ok(())
    }
}

#[tauri::command]
pub fn simulate_device_loss(state: State<'_, AppState>) -> Result<(), String> {
    #[cfg(any(debug_assertions, feature = "headless-sim"))]
    {
        state.engine.simulate_device_loss();
        Ok(())
    }
    #[cfg(not(any(debug_assertions, feature = "headless-sim")))]
    {
        let _ = state;
        Err("Device-loss simulation is disabled in release builds".into())
    }
}

#[cfg(test)]
mod tests {
    use super::split_at_seconds;

    #[test]
    fn rejects_clips_too_short_to_split() {
        assert!(split_at_seconds(0.4, 0.2).is_err());
        assert!(split_at_seconds(0.3, 0.1).is_err());
        assert!(split_at_seconds(0.0, 0.0).is_err());
    }

    #[test]
    fn passes_through_playheads_inside_the_media() {
        assert_eq!(split_at_seconds(10.0, 5.0).unwrap(), 5.0);
        assert_eq!(split_at_seconds(60.0, 30.0).unwrap(), 30.0);
        assert_eq!(split_at_seconds(10.0, 3.25).unwrap(), 3.25);
    }

    #[test]
    fn clamps_playhead_to_a_minimum_half_length() {
        assert_eq!(split_at_seconds(10.0, 0.0).unwrap(), 0.2);
        assert_eq!(split_at_seconds(10.0, -5.0).unwrap(), 0.2);
        assert_eq!(split_at_seconds(10.0, 9.9).unwrap(), 9.8);
        assert_eq!(split_at_seconds(10.0, 999.0).unwrap(), 9.8);
    }

    #[test]
    fn clamp_keeps_both_halves_inside_the_media() {
        for at in [-100.0, -0.1, 0.0, 0.2, 1.0, 5.0, 9.8, 10.0, 100.0] {
            let cut = split_at_seconds(10.0, at).unwrap();
            assert!(cut >= 0.2);
            assert!(cut <= 9.8);
        }
    }

    #[test]
    fn validate_clip_path_strips_verbatim_prefix() {
        let dir = std::env::temp_dir().join(format!("kage-val-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.mp4");
        std::fs::write(&file, b"mp4").unwrap();
        let safe = super::validate_clip_path(&dir, &file.to_string_lossy()).unwrap();
        let s = safe.to_string_lossy();
        assert!(!s.starts_with(r"\\?\"), "unexpected verbatim prefix: {s}");
        assert!(safe.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_accessible_video_path_allows_explicit_import_and_blocks_unlisted_external() {
        let lib_dir = std::env::temp_dir().join(format!("kage-lib-acc-{}", std::process::id()));
        let ext_dir = std::env::temp_dir().join(format!("kage-ext-acc-{}", std::process::id()));
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(&ext_dir).unwrap();

        let unlisted = ext_dir.join("outside.mov");
        let imported_file = ext_dir.join("imported.mov");
        let lib_file = lib_dir.join("clip.mp4");
        std::fs::write(&unlisted, b"x").unwrap();
        std::fs::write(&imported_file, b"x").unwrap();
        std::fs::write(&lib_file, b"x").unwrap();

        let mut imported = std::collections::HashSet::new();
        assert!(super::validate_accessible_video_path(
            &lib_dir,
            &imported,
            &unlisted.to_string_lossy()
        )
        .is_err());

        let clean_import = super::validate_external_source_path(&imported_file.to_string_lossy()).unwrap();
        imported.insert(clean_import.clone());

        assert_eq!(
            super::validate_accessible_video_path(
                &lib_dir,
                &imported,
                &imported_file.to_string_lossy()
            )
            .unwrap(),
            clean_import
        );
        assert!(super::validate_accessible_video_path(
            &lib_dir,
            &imported,
            &lib_file.to_string_lossy()
        )
        .is_ok());

        let _ = std::fs::remove_dir_all(&lib_dir);
        let _ = std::fs::remove_dir_all(&ext_dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_macos_system_directories() {
        for bad in [
            "/System",
            "/System/Library",
            "/usr",
            "/usr/local/clips",
            "/bin",
            "/bin/clips",
            "/sbin",
            "/sbin/clips",
            "/Library",
            "/Library/Application Support/KAGE",
            "/system/library",
            "/library/clips",
        ] {
            assert!(
                super::validate_output_dir(bad).is_err(),
                "expected validate_output_dir to reject {bad}"
            );
        }

        let home = std::env::var("HOME").expect("HOME set on macOS");
        let user_lib = format!("{home}/Library/Application Support/KAGE/clips");
        let user_movies = format!("{home}/Movies/KAGE");
        assert!(super::validate_output_dir(&user_lib).is_ok());
        assert!(super::validate_output_dir(&user_movies).is_ok());

        for bad_video in [
            "/System/Library/sample.mp4",
            "/usr/local/sample.mp4",
            "/bin/sample.mp4",
            "/sbin/sample.mp4",
            "/Library/sample.mp4",
        ] {
            let err = super::validate_external_source_path(bad_video).unwrap_err();
            assert!(
                err.contains("macOS system directories"),
                "unexpected error for {bad_video}: {err}"
            );
        }
    }

    #[test]
    fn game_folder_name_strips_only_exe_or_app_suffix() {
        assert_eq!(super::game_folder_name("Godot 4.3"), Some("godot-4-3".into()));
        assert_eq!(super::game_folder_name("Minecraft.app"), Some("minecraft".into()));
        assert_eq!(super::game_folder_name("Minecraft.APP"), Some("minecraft".into()));
        assert_eq!(
            super::game_folder_name("VALORANT-Win64-Shipping.EXE"),
            Some("valorant-win64-shipping".into())
        );
        assert_eq!(super::game_folder_name("KAGE.app"), None);
    }

    #[test]
    fn privacy_gate_matches_finder_and_kage() {
        assert!(super::is_privacy_gated_exe("Finder"));
        assert!(super::is_privacy_gated_exe("finder"));
        assert!(super::is_privacy_gated_exe("KAGE"));
        assert!(super::is_privacy_gated_exe("kage.exe"));
        assert!(super::is_privacy_gated_exe("explorer.exe"));
        assert!(!super::is_privacy_gated_exe("Minecraft.app"));
        assert!(!super::is_privacy_gated_exe("cs2.exe"));
    }

    #[cfg(all(target_os = "macos", not(feature = "headless-sim")))]
    #[test]
    fn macos_clipboard_copies_existing_files_and_rejects_invalid_inputs() {
        let dir = std::env::temp_dir().join(format!("kage-mac-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(super::clipboard::copy_files(&[]).is_err());
        let missing = dir.join("missing.mp4");
        assert!(super::clipboard::copy_files(&[missing]).is_err());

        let clip = dir.join("sample.mp4");
        std::fs::write(&clip, b"mp4-placeholder").unwrap();
        super::clipboard::copy_files(std::slice::from_ref(&clip))
            .expect("NSPasteboard copy should succeed");

        let pasted = crate::media::macos_ffi::read_clipboard_file_urls();
        let expected_canon = std::fs::canonicalize(&clip).unwrap_or(clip);
        assert!(
            pasted.iter().any(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == expected_canon),
            "NSPasteboard should contain copied file URL; got {pasted:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_macos_permissions_returns_valid_statuses() {
        let status = super::get_macos_permissions()
            .expect("get_macos_permissions should return a status");
        assert!(matches!(
            status.screen_recording.as_str(),
            "granted" | "denied" | "not-determined"
        ));
        assert!(matches!(
            status.microphone.as_str(),
            "granted" | "denied" | "not-determined"
        ));

        let json = serde_json::to_value(&status).unwrap();
        assert!(json.get("screenRecording").is_some());
        assert!(json.get("microphone").is_some());
        assert!(json.get("screen_recording").is_none());
    }

    #[test]
    fn macos_permission_kind_validation_rejects_unknown_kinds() {
        assert!(super::open_macos_privacy_settings("invalid".into()).is_err());
    }

    #[cfg(any(not(target_os = "macos"), feature = "headless-sim"))]
    #[test]
    fn non_macos_and_headless_sim_permissions_default_to_granted() {
        let status = super::get_macos_permissions().unwrap();
        assert_eq!(status.screen_recording, "granted");
        assert_eq!(status.microphone, "granted");
        assert!(super::request_macos_permission_blocking("screen").unwrap());
        assert!(super::request_macos_permission_blocking("microphone").unwrap());
        assert!(super::open_macos_privacy_settings("screen".into()).is_ok());
        assert!(super::open_macos_privacy_settings("microphone".into()).is_ok());
    }
}
