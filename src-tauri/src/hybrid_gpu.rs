//! Laptops with two GPUs: makes Windows run KAGE on the GPU that drives the display.
//!
//! Desktop Duplication refuses with DXGI_ERROR_UNSUPPORTED when Windows assigns the process to the
//! other GPU. Windows reads that choice once, at the first DXGI call. So a short-lived child
//! process tries the capture first, and a choice that works is stored before KAGE touches DXGI.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const PROBE_ARG: &str = "--probe-capture";
const PREFERENCES: PCWSTR = w!("Software\\Microsoft\\DirectX\\UserGpuPreferences");
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Call before anything uses DXGI. Exits the process when it is the probe itself. Returns what
/// was found, for the log.
pub fn prepare() -> String {
    if std::env::args().any(|a| a == PROBE_ARG) {
        std::process::exit(crate::media::recorder::count_refused_displays() as i32);
    }
    let Ok(exe) = std::env::current_exe() else {
        return "GPU choice not checked: unknown program path".into();
    };
    let name = HSTRING::from(exe.as_os_str());
    let original = read(&name);
    let outcome = choose(original.as_deref(), |value| {
        if let Some(value) = value {
            write(&name, Some(value));
        }
        probe(&exe)
    });
    match outcome {
        Outcome::AlreadyFine => "capture works with the current Windows GPU choice".into(),
        Outcome::Changed(value) => {
            format!("Windows had KAGE on the wrong GPU; the GPU choice is now {value}")
        }
        Outcome::NothingWorks => {
            write(&name, original.as_deref());
            "Windows refuses screen capture with every GPU choice".into()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    AlreadyFine,
    Changed(String),
    NothingWorks,
}

/// `refused` applies a stored value (`None`: leave it as it is) and counts the displays that
/// refuse capture.
fn choose(original: Option<&str>, mut refused: impl FnMut(Option<&str>) -> u32) -> Outcome {
    if refused(None) == 0 {
        return Outcome::AlreadyFine;
    }
    // 1 is Windows' "Power saving", usually the GPU that drives a laptop display. 2 is "High
    // performance".
    for preference in [1, 2] {
        let value = with_preference(original, preference);
        if refused(Some(&value)) == 0 {
            return Outcome::Changed(value);
        }
    }
    Outcome::NothingWorks
}

/// Keeps the other per-app graphics options that Windows stores in the same value.
fn with_preference(original: Option<&str>, preference: u32) -> String {
    let mut value: String = original
        .unwrap_or_default()
        .split(';')
        .filter(|part| !part.is_empty() && !part.starts_with("GpuPreference="))
        .map(|part| format!("{part};"))
        .collect();
    value.push_str(&format!("GpuPreference={preference};"));
    value
}

/// Displays that refuse capture in a fresh process. A probe that cannot answer changes nothing.
fn probe(exe: &std::path::Path) -> u32 {
    let child = Command::new(exe)
        .arg(PROBE_ARG)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let Ok(mut child) = child else { return 0 };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // A crash shows up as a large or negative code, not as a number of displays.
                return status.code().and_then(|c| u32::try_from(c).ok()).filter(|c| *c <= 64).unwrap_or(0);
            }
            Ok(None) if started.elapsed() < PROBE_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return 0;
            }
        }
    }
}

fn read(name: &HSTRING) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PREFERENCES,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    (status == ERROR_SUCCESS).then(|| {
        let chars = bytes as usize / 2;
        String::from_utf16_lossy(&buffer[..chars]).trim_end_matches('\0').to_string()
    })
}

fn write(name: &HSTRING, value: Option<&str>) {
    let status = unsafe {
        match value {
            Some(value) => {
                let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PREFERENCES,
                    name,
                    REG_SZ.0,
                    Some(wide.as_ptr().cast()),
                    (wide.len() * 2) as u32,
                )
            }
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, PREFERENCES, name),
        }
    };
    if status != ERROR_SUCCESS {
        log::warn!("[kage] could not store the GPU choice: {status:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_working_choice_is_left_alone() {
        let mut tried = Vec::new();
        let outcome = choose(Some("GpuPreference=2;"), |v| {
            tried.push(v.map(str::to_string));
            0
        });
        assert_eq!(outcome, Outcome::AlreadyFine);
        assert_eq!(tried, [None]);
    }

    #[test]
    fn a_refused_display_moves_kage_to_the_power_saving_gpu() {
        let outcome = choose(Some("GpuPreference=2;"), |v| u32::from(v != Some("GpuPreference=1;")));
        assert_eq!(outcome, Outcome::Changed("GpuPreference=1;".into()));
    }

    #[test]
    fn a_display_on_the_fast_gpu_gets_that_one() {
        let outcome = choose(None, |v| u32::from(v != Some("GpuPreference=2;")));
        assert_eq!(outcome, Outcome::Changed("GpuPreference=2;".into()));
    }

    #[test]
    fn when_nothing_works_nothing_is_chosen() {
        assert_eq!(choose(None, |_| 1), Outcome::NothingWorks);
    }

    #[test]
    fn other_graphics_options_survive() {
        assert_eq!(
            with_preference(Some("SwapEffectUpgradeEnable=1;GpuPreference=2;"), 1),
            "SwapEffectUpgradeEnable=1;GpuPreference=1;"
        );
        assert_eq!(with_preference(Some(";AppStatus=4096;"), 1), "AppStatus=4096;GpuPreference=1;");
    }

    #[test]
    fn the_choice_is_stored_and_removed_in_the_registry() {
        let name = HSTRING::from(r"C:\kage-test\does-not-exist.exe");
        assert_eq!(read(&name), None);
        write(&name, Some("GpuPreference=1;"));
        assert_eq!(read(&name).as_deref(), Some("GpuPreference=1;"));
        write(&name, None);
        assert_eq!(read(&name), None);
    }
}
