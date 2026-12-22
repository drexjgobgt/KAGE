//! Pure soundboard hotkey modifier and conflict rules.

use crate::hotkeys::{combos_equal, parse};
use crate::settings::Settings;

#[cfg(not(target_os = "macos"))]
pub const SHIFT_ONLY_ERROR: &str =
    "Add Alt, Ctrl or Win to this hotkey (Shift alone is used for walking in games).";
#[cfg(target_os = "macos")]
pub const SHIFT_ONLY_ERROR: &str =
    "Add Option, Ctrl or Cmd to this hotkey (Shift alone is used for walking in games).";

#[cfg(not(target_os = "macos"))]
const MODIFIER_ERROR: &str = "Add Alt, Ctrl or Win to this hotkey.";
#[cfg(target_os = "macos")]
const MODIFIER_ERROR: &str = "Add Option, Ctrl or Cmd to this hotkey.";

pub const STOP_ALL_SLOT_ID: &str = "__stop_all__";

pub fn validate_soundboard_hotkey(accel: &str) -> Result<(), String> {
    parse(accel)?;

    let mut has_required_modifier = false;
    let mut has_shift = false;
    for part in accel.split('+') {
        match part.trim().to_ascii_lowercase().as_str() {
            "alt" | "ctrl" | "control" | "super" | "win" | "meta" => {
                has_required_modifier = true;
            }
            "shift" => {
                has_shift = true;
            }
            _ => {}
        }
    }

    if !has_required_modifier {
        if has_shift {
            return Err(SHIFT_ONLY_ERROR.to_string());
        }
        return Err(MODIFIER_ERROR.to_string());
    }

    Ok(())
}

/// Owner label of the first binding equal to `accel`, skipping `self_slot_id`.
/// Labels: "Save replay", "Arm/disarm buffer", "Start/stop recording", "Stop all sounds", or the slot's name.
pub fn find_conflict(
    settings: &Settings,
    accel: &str,
    self_slot_id: Option<&str>,
) -> Option<String> {
    if accel.trim().is_empty() {
        return None;
    }

    for (label, binding) in [
        ("Save replay", settings.hotkey_save.as_str()),
        ("Arm/disarm buffer", settings.hotkey_toggle.as_str()),
        ("Start/stop recording", settings.hotkey_record.as_str()),
    ] {
        if !binding.trim().is_empty() && combos_equal(binding, accel) {
            return Some(label.to_string());
        }
    }

    if self_slot_id != Some(STOP_ALL_SLOT_ID)
        && !settings.soundboard_stop_all_hotkey.trim().is_empty()
        && combos_equal(&settings.soundboard_stop_all_hotkey, accel)
    {
        return Some("Stop all sounds".to_string());
    }

    for slot in &settings.soundboard_slots {
        if self_slot_id == Some(slot.id.as_str()) {
            continue;
        }
        if let Some(hk) = slot.hotkey.as_deref() {
            if !hk.trim().is_empty() && combos_equal(hk, accel) {
                return Some(slot.name.clone());
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SoundSlot;

    #[test]
    fn accepts_alt_ctrl_win() {
        assert!(validate_soundboard_hotkey("Alt+1").is_ok());
        assert!(validate_soundboard_hotkey("Ctrl+Shift+F5").is_ok());
        assert!(validate_soundboard_hotkey("Super+K").is_ok());
    }

    #[test]
    fn rejects_shift_only_and_bare() {
        assert_eq!(
            validate_soundboard_hotkey("Shift+1").unwrap_err(),
            SHIFT_ONLY_ERROR
        );
        assert!(validate_soundboard_hotkey("1").is_err());
        assert!(validate_soundboard_hotkey("Alt+").is_err());
    }

    #[test]
    fn conflict_with_kage_hotkey() {
        let s = Settings::default();
        assert_eq!(
            find_conflict(&s, "alt+c", None),
            Some("Save replay".to_string())
        );
    }

    #[test]
    fn conflict_with_other_slot_but_not_self() {
        let mut s = Settings::default();
        s.soundboard_slots.push(SoundSlot {
            id: "a".into(),
            name: "Airhorn".into(),
            file: "airhorn.wav".into(),
            hotkey: Some("Alt+1".into()),
            volume: 100,
            trim_start_ms: 0,
            trim_end_ms: None,
            duration_ms: None,
        });
        assert_eq!(
            find_conflict(&s, "Alt+1", None),
            Some("Airhorn".to_string())
        );
        assert_eq!(find_conflict(&s, "Alt+1", Some("a")), None);
    }

    #[test]
    fn conflict_with_stop_all() {
        let s = Settings::default();
        assert_eq!(
            find_conflict(&s, "Alt+0", None),
            Some("Stop all sounds".to_string())
        );
        assert_eq!(find_conflict(&s, "Alt+0", Some("__stop_all__")), None);
    }
}
