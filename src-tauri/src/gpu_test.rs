//! Tester build only: `KAGE.exe --gpu-test`.
//!
//! Compares no capture, encoding on the display GPU, and encoding on the other GPU while a game
//! runs, then writes a plain-text report. Nothing is sent anywhere, and the report holds no user
//! name, path or window title.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::media::recorder::{
    check_encoders, describe_encoders, enumerate_monitors, CaptureEngine, EncoderGpu, RecorderConfig,
};

type Averages = BTreeMap<String, f64>;

/// Keeps the engine's log in memory, so the report can say why a GPU was not used.
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogBuffer {
    fn start() -> Self {
        let buffer = Self::default();
        let _ = env_logger::Builder::new()
            .filter_level(log::LevelFilter::Info)
            .format(|out, record| std::io::Write::write_fmt(out, format_args!("{}\n", record.args())))
            .target(env_logger::Target::Pipe(Box::new(buffer.clone())))
            .try_init();
        buffer
    }

    /// Adds each distinct engine line, with how often it was logged.
    fn write_to(&self, out: &mut String) {
        let text = String::from_utf8_lossy(&self.0.lock()).into_owned();
        let mut counts: Vec<(&str, u32)> = Vec::new();
        for line in text.lines().filter(|l| l.starts_with("[kage]") && !l.contains(":\\")) {
            match counts.iter_mut().find(|c| c.0 == line) {
                Some(c) => c.1 += 1,
                None => counts.push((line, 1)),
            }
        }
        let _ = writeln!(out, "\n== Catatan mesin ==");
        for (line, n) in counts {
            let _ = writeln!(out, "{n}x {line}");
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Encode(EncoderGpu),
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Off => "KAGE mati",
            Mode::Encode(EncoderGpu::Auto) => "otomatis",
            Mode::Encode(EncoderGpu::Display) => "GPU layar",
            Mode::Encode(EncoderGpu::Discrete) => "GPU kedua",
            Mode::Encode(EncoderGpu::DisplayCopied) => "GPU layar + salin",
        }
    }
}

struct Timing {
    lead_in: Duration,
    settle: Duration,
    measure: Duration,
    rounds: usize,
}

struct Sample {
    mode: Mode,
    system_cpu: f64,
    kage_cpu: f64,
    cpu_speed: f64,
    fps: f64,
    dropped: u64,
    encode_ms: f32,
    submit_ms: f32,
    encoder: String,
    gpu: Averages,
    processes: Averages,
    threads: Averages,
}

/// Runs the test when the command line asks for it. Returns false otherwise.
pub fn run_if_requested(gpu_note: &str) -> bool {
    let args: Vec<String> = std::env::args().collect();
    let quick = args.iter().any(|a| a == "--gpu-test=quick");
    if !quick && !args.iter().any(|a| a == "--gpu-test") {
        return false;
    }
    let result = run(quick, gpu_note);
    if let Err(e) = &result {
        eprintln!("gpu test: {e}");
        if !quick {
            ask(
                &format!("Tes gagal: {e}\n\nTetap kirim file hasil-tes-gpu.txt, isinya menjelaskan penyebabnya."),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    true
}

fn ask(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Tes GPU KAGE"),
            style | MB_TOPMOST | MB_SETFOREGROUND,
        )
    }
}

fn run(quick: bool, gpu_note: &str) -> Result<(), String> {
    let timing = if quick {
        Timing {
            lead_in: Duration::ZERO,
            settle: Duration::from_secs(2),
            measure: Duration::from_secs(5),
            rounds: 2,
        }
    } else {
        Timing {
            lead_in: Duration::from_secs(20),
            settle: Duration::from_secs(4),
            measure: Duration::from_secs(12),
            rounds: 5,
        }
    };

    if !quick {
        while other_kage_running() {
            let text = "KAGE masih menyala.\n\nTutup dulu lewat ikon KAGE di dekat jam (klik kanan, Quit), lalu tekan OK.";
            if ask(text, MB_OKCANCEL | MB_ICONWARNING) != IDOK {
                return Ok(());
            }
        }
        let text = "Tes ini membandingkan CPU dan GPU saat KAGE merekam. Lamanya sekitar 4,5 menit.\n\n1. Buka game dan masuk ke pertandingan atau mode latihan.\n2. Kembali ke sini dan tekan OK.\n3. Balik ke game dalam 20 detik, lalu main seperti biasa sampai muncul pesan selesai.\n\nLayar direkam sebentar untuk tes, lalu rekamannya dihapus. Tidak ada yang dikirim ke internet.";
        if ask(text, MB_OKCANCEL | MB_ICONINFORMATION) != IDOK {
            return Ok(());
        }
    }
    std::thread::sleep(timing.lead_in);

    let log = LogBuffer::start();
    let mut out = String::new();
    describe_machine(&mut out);
    let _ = writeln!(out, "Pilihan GPU Windows: {gpu_note}");

    let _ = writeln!(out, "\n== Uji encoder ==\n{}", check_encoders());

    let engine = CaptureEngine::new();
    let clips = std::env::temp_dir().join("kage-gpu-test");
    let other = if quick { EncoderGpu::DisplayCopied } else { EncoderGpu::Discrete };
    let modes = [Mode::Off, Mode::Encode(EncoderGpu::Display), Mode::Encode(other)];

    let mut samples = Vec::new();
    let mut clip_lines = Vec::new();
    for round in 0..timing.rounds {
        // Each mode takes every position in turn, so a slow drift in the game hits all of them.
        for step in 0..modes.len() {
            let mode = modes[(round + step) % modes.len()];
            match measure(&engine, mode, &timing, &clips) {
                Ok(sample) => samples.push(sample),
                Err(e) => {
                    let _ = writeln!(out, "\nGAGAL pada {}: {e}", mode.label());
                    log.write_to(&mut out);
                    let _ = std::fs::write(report_path(), &out);
                    return Err(e);
                }
            }
            if round == 0 && mode != Mode::Off {
                clip_lines.push(match engine.flush_to_disk(Some(4.0)) {
                    Ok(c) => {
                        if !quick {
                            let _ = std::fs::remove_file(&c.path);
                        }
                        format!(
                            "{}: tersimpan, {:.1} detik, {} KB, {}x{}",
                            mode.label(),
                            c.duration_seconds,
                            c.size_bytes / 1024,
                            c.width,
                            c.height
                        )
                    }
                    Err(e) => format!("{}: GAGAL, {e}", mode.label()),
                });
            }
            engine.stop();
        }
    }

    write_results(&mut out, &modes, &samples, &clip_lines);
    log.write_to(&mut out);
    let path = report_path();
    std::fs::write(&path, &out).map_err(|e| format!("laporan tidak bisa disimpan: {e}"))?;
    if quick {
        println!("{out}");
        return Ok(());
    }
    let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
    ask(
        "Selesai. Laporannya sudah terbuka di Notepad.\n\nKirim file hasil-tes-gpu.txt. Letaknya di folder yang sama dengan file tes ini.",
        MB_OK | MB_ICONINFORMATION,
    );
    Ok(())
}

fn report_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(std::env::temp_dir)
        .join("hasil-tes-gpu.txt")
}

fn measure(
    engine: &CaptureEngine,
    mode: Mode,
    timing: &Timing,
    clips: &std::path::Path,
) -> Result<Sample, String> {
    if let Mode::Encode(encoder_gpu) = mode {
        let cfg = RecorderConfig {
            buffer_seconds: 30,
            encoder_gpu,
            output_dir: clips.to_path_buf(),
            ..RecorderConfig::default()
        };
        engine.start(cfg).map_err(|e| e.to_string())?;
    }
    std::thread::sleep(timing.settle);

    let counters = Counters::open();
    let started = Instant::now();
    let cpu_before = process_cpu();
    let threads_before = thread_cpu();
    let dropped_before = engine.stats().dropped_frames;
    let (mut system, mut speed, mut fps, mut ticks) = (0.0, 0.0, 0.0, 0.0f64);
    let mut gpu = Averages::new();
    let mut processes = Averages::new();
    while started.elapsed() < timing.measure {
        std::thread::sleep(Duration::from_secs(1));
        counters.collect();
        system += counters.total("_Total", counters.cpu);
        speed += counters.total("_Total", counters.speed);
        add_all(&mut gpu, gpu_engines(&counters.read(counters.gpu)));
        add_all(&mut processes, process_shares(&counters.read(counters.process)));
        fps += f64::from(engine.stats().capture_fps);
        ticks += 1.0;
    }
    let elapsed = started.elapsed().as_secs_f64();
    let share = 100.0 / elapsed / cores();
    for v in gpu.values_mut().chain(processes.values_mut()) {
        *v /= ticks;
    }
    let mut threads = Averages::new();
    for (tid, (name, cpu)) in thread_cpu() {
        let before = threads_before.get(&tid).map_or(0.0, |t| t.1);
        *threads.entry(name).or_default() += (cpu - before).max(0.0) * share;
    }
    let stats = engine.stats();
    Ok(Sample {
        mode,
        system_cpu: system / ticks,
        kage_cpu: (process_cpu() - cpu_before) * share,
        cpu_speed: speed / ticks,
        fps: if mode == Mode::Off { 0.0 } else { fps / ticks },
        dropped: stats.dropped_frames.saturating_sub(dropped_before),
        encode_ms: stats.encode_ms_avg,
        submit_ms: stats.gpu_submit_ms_avg,
        encoder: format!(
            "{} di {}{}",
            stats.encoder.friendly_name,
            stats.encoder.adapter_name,
            if stats.encoder.hardware { "" } else { " (CPU)" }
        ),
        gpu,
        processes,
        threads,
    })
}

fn add_all(into: &mut Averages, from: Averages) {
    for (k, v) in from {
        *into.entry(k).or_default() += v;
    }
}

fn cores() -> f64 {
    std::thread::available_parallelism().map_or(1.0, |n| n.get() as f64)
}

/// Busiest engine of each type per GPU, as Task Manager shows it, plus this process's own part.
fn gpu_engines(rows: &[(String, f64)]) -> Averages {
    let own = format!("pid_{}_", std::process::id());
    let mut engines: BTreeMap<(String, bool), f64> = BTreeMap::new();
    for (name, value) in rows {
        let Some(at) = name.find("luid_") else { continue };
        let engine = &name[at..];
        *engines.entry((engine.to_string(), false)).or_default() += value;
        if name.starts_with(&own) {
            *engines.entry((engine.to_string(), true)).or_default() += value;
        }
    }
    let mut out = Averages::new();
    for ((engine, is_own), value) in engines {
        let luid = engine.split("_phys").next().unwrap_or_default();
        let kind = engine.split("engtype_").nth(1).unwrap_or("?");
        let who = if is_own { " (KAGE)" } else { "" };
        let slot = out.entry(format!("{luid} {kind}{who}")).or_default();
        *slot = slot.max(value);
    }
    out
}

fn process_shares(rows: &[(String, f64)]) -> Averages {
    let mut out = Averages::new();
    for (name, value) in rows {
        let base = name.split('#').next().unwrap_or(name);
        if base != "_Total" && base != "Idle" {
            *out.entry(base.to_string()).or_default() += value / cores();
        }
    }
    out
}

fn mean_range(values: &[f64]) -> String {
    let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    format!("{mean:.2} ({min:.2}-{max:.2})")
}

fn write_results(out: &mut String, modes: &[Mode], samples: &[Sample], clips: &[String]) {
    let _ = writeln!(out, "\n== Hasil: rata-rata (terkecil-terbesar) ==");
    for &mode in modes {
        let rows: Vec<&Sample> = samples.iter().filter(|s| s.mode == mode).collect();
        let stat = |f: &dyn Fn(&Sample) -> f64| {
            mean_range(&rows.iter().map(|s| f(s)).collect::<Vec<_>>())
        };
        let _ = writeln!(out, "\n[{}] {} putaran", mode.label(), rows.len());
        let _ = writeln!(out, "  CPU seluruh laptop %    {}", stat(&|s| s.system_cpu));
        let _ = writeln!(out, "  Kecepatan CPU %         {}", stat(&|s| s.cpu_speed));
        if mode != Mode::Off {
            let mut encoders: Vec<&str> = rows.iter().map(|s| s.encoder.as_str()).collect();
            encoders.dedup();
            let _ = writeln!(out, "  Encoder                 {}", encoders.join(" / "));
            let _ = writeln!(out, "  CPU KAGE %              {}", stat(&|s| s.kage_cpu));
            let _ = writeln!(out, "  FPS rekaman             {}", stat(&|s| s.fps));
            let _ = writeln!(out, "  Frame hilang            {}", stat(&|s| s.dropped as f64));
            let _ = writeln!(out, "  Waktu tangkap ms        {}", stat(&|s| f64::from(s.submit_ms)));
            let _ = writeln!(out, "  Waktu encode ms         {}", stat(&|s| f64::from(s.encode_ms)));
            top(out, "thread KAGE", 5, 0.02, &rows, |s| &s.threads);
        }
        top(out, "GPU", 14, 0.5, &rows, |s| &s.gpu);
        top(out, "program", 6, 0.5, &rows, |s| &s.processes);
    }
    let _ = writeln!(out, "\n== Klip uji ==");
    for line in clips {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(
        out,
        "\nCatatan: semua % CPU dihitung dari seluruh core. Jendela KAGE dan mikrofon tidak ikut diukur."
    );
}

fn top(
    out: &mut String,
    title: &str,
    count: usize,
    floor: f64,
    rows: &[&Sample],
    pick: impl Fn(&Sample) -> &Averages,
) {
    let mut sums = Averages::new();
    for s in rows {
        add_all(&mut sums, pick(s).clone());
    }
    let mut list: Vec<(String, f64)> = sums
        .into_iter()
        .map(|(k, v)| (k, v / rows.len() as f64))
        .filter(|(_, v)| *v >= floor)
        .collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (name, value) in list.into_iter().take(count) {
        let _ = writeln!(out, "  {title}: {name} {value:.2}%");
    }
}

fn describe_machine(out: &mut String) {
    let _ = writeln!(out, "Tes GPU KAGE {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "CPU: {} ({} thread)", cpu_name(), cores());
    if let Ok(p) = crate::power::read_power_state() {
        let _ = writeln!(
            out,
            "Daya: {}, RAM bebas {:.1} dari {:.1} GB",
            if p.on_battery { "BATERAI" } else { "charger" },
            p.available_ram_bytes as f64 / 1e9,
            p.total_ram_bytes as f64 / 1e9
        );
    }
    for m in enumerate_monitors() {
        let _ = writeln!(
            out,
            "Layar {}: {}x{} tersambung ke {}",
            m.index, m.width, m.height, m.adapter
        );
    }
    let _ = writeln!(out, "\n== GPU dan encoder ==\n{}", describe_encoders());
}

fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            #[allow(unused_unsafe)]
            let r = unsafe { __cpuid(leaf) };
            for reg in [r.eax, r.ebx, r.ecx, r.edx] {
                bytes.extend_from_slice(&reg.to_le_bytes());
            }
        }
        String::from_utf8_lossy(&bytes).trim_end_matches('\0').trim().to_string()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        "?".into()
    }
}

fn seconds(kernel: FILETIME, user: FILETIME) -> f64 {
    let hns = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    (hns(kernel) + hns(user)) as f64 / 1e7
}

fn process_cpu() -> f64 {
    let (mut c, mut e, mut k, mut u) = Default::default();
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
    }
    seconds(k, u)
}

/// CPU seconds of each thread of this process, with its name.
fn thread_cpu() -> BTreeMap<u32, (String, f64)> {
    let mut out = BTreeMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return out };
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snap, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == std::process::id() {
                if let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID) {
                    let (mut c, mut e, mut k, mut u) = Default::default();
                    if GetThreadTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                        out.insert(entry.th32ThreadID, (thread_name(h), seconds(k, u)));
                    }
                    let _ = CloseHandle(h);
                }
            }
            more = Thread32Next(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

unsafe fn thread_name(h: HANDLE) -> String {
    let name = GetThreadDescription(h).unwrap_or(PWSTR::null());
    let text = if name.is_null() { String::new() } else { name.to_string().unwrap_or_default() };
    if text.is_empty() {
        "tanpa nama (driver/Windows)".into()
    } else {
        text
    }
}

fn other_kage_running() -> bool {
    // The tester itself can also run as the normal app, under this file's own name.
    let own = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut more = Process32FirstW(snap, &mut entry).is_ok();
        while more {
            let name = String::from_utf16_lossy(&entry.szExeFile);
            let name = name.trim_end_matches('\0');
            found |= (name.eq_ignore_ascii_case("kage.exe") || name.eq_ignore_ascii_case(&own))
                && entry.th32ProcessID != std::process::id();
            more = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Windows performance counters. They need no handle to other programs, so anti-cheat has nothing
/// to object to.
struct Counters {
    query: isize,
    cpu: isize,
    speed: isize,
    process: isize,
    gpu: isize,
}

impl Counters {
    fn open() -> Self {
        unsafe {
            let mut query = 0isize;
            PdhOpenQueryW(None, 0, &mut query);
            let add = |path| {
                let mut counter = 0isize;
                PdhAddEnglishCounterW(query, path, 0, &mut counter);
                counter
            };
            let counters = Self {
                query,
                cpu: add(w!("\\Processor(*)\\% Processor Time")),
                speed: add(w!("\\Processor Information(*)\\% Processor Performance")),
                process: add(w!("\\Process(*)\\% Processor Time")),
                gpu: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
            };
            counters.collect();
            counters
        }
    }

    fn collect(&self) {
        unsafe {
            PdhCollectQueryData(self.query);
        }
    }

    fn total(&self, instance: &str, counter: isize) -> f64 {
        self.read(counter)
            .iter()
            .find(|(n, _)| n == instance)
            .map_or(0.0, |(_, v)| *v)
    }

    fn read(&self, counter: isize) -> Vec<(String, f64)> {
        // 0x8000 is PDH_FMT_NOCAP100: a program can use more than one core.
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
        let (mut bytes, mut count) = (0u32, 0u32);
        unsafe {
            if PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, None)
                != PDH_MORE_DATA
            {
                return Vec::new();
            }
            let item = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> =
                vec![Default::default(); (bytes as usize).div_ceil(item)];
            if PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut bytes,
                &mut count,
                Some(buffer.as_mut_ptr()),
            ) != 0
            {
                return Vec::new();
            }
            buffer[..count as usize]
                .iter()
                .filter(|i| i.FmtValue.CStatus <= 1)
                .map(|i| {
                    let name = i.szName.to_string().unwrap_or_default();
                    (name, i.FmtValue.Anonymous.doubleValue)
                })
                .collect()
        }
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_engines_sum_programs_and_take_the_busiest_engine() {
        let me = std::process::id();
        let rows = vec![
            (format!("pid_{me}_luid_0x0_0x1_phys_0_eng_0_engtype_3D"), 5.0),
            ("pid_0_luid_0x0_0x1_phys_0_eng_0_engtype_3D".into(), 20.0),
            ("pid_0_luid_0x0_0x1_phys_0_eng_9_engtype_3D".into(), 7.0),
            ("pid_0_luid_0x0_0x2_phys_0_eng_0_engtype_3D".into(), 90.0),
        ];
        let out = gpu_engines(&rows);
        assert_eq!(out["luid_0x0_0x1 3D"], 25.0);
        assert_eq!(out["luid_0x0_0x1 3D (KAGE)"], 5.0);
        assert_eq!(out["luid_0x0_0x2 3D"], 90.0);
    }
}
