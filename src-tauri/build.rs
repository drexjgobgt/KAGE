fn main() {
    // Emit the Windows manifest (DPI awareness + per-monitor v2) and generate
    // the Tauri codegen context.
    tauri_build::build();

    // Media Foundation + DXGI are delay-loaded so KAGE still launches on
    // Windows N/KN editions without the media feature pack.
    #[cfg(windows)]
    if std::env::var_os("CARGO_FEATURE_HEADLESS_SIM").is_none() {
        println!("cargo:rustc-link-arg=/DELAYLOAD:mf.dll");
        println!("cargo:rustc-link-arg=/DELAYLOAD:mfplat.dll");
        println!("cargo:rustc-link-arg=/DELAYLOAD:mfreadwrite.dll");
        println!("cargo:rustc-link-lib=dylib=delayimp");
    }

    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var_os("CARGO_FEATURE_HEADLESS_SIM").is_none()
    {
        build_macos_swift_bridge();
    }
}

#[cfg(target_os = "macos")]
fn build_macos_swift_bridge() {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let macos_dir = manifest_dir.join("macos");
    println!("cargo:rerun-if-changed={}", macos_dir.display());

    let mut swift_files: Vec<PathBuf> = std::fs::read_dir(&macos_dir)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", macos_dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().and_then(|s| s.to_str()) == Some("swift"))
        .collect();
    swift_files.sort();

    assert!(
        !swift_files.is_empty(),
        "no Swift source files found in {}",
        macos_dir.display()
    );
    for file in &swift_files {
        println!("cargo:rerun-if-changed={}", file.display());
    }

    let target_arch =
        std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".to_string());
    let swift_target = match target_arch.as_str() {
        "aarch64" => "arm64-apple-macosx13.0",
        "x86_64" => "x86_64-apple-macosx13.0",
        other => panic!("unsupported macOS target architecture for Swift bridge: {other}"),
    };

    let swiftc = run_xcrun(&["--find", "swiftc"]).unwrap_or_else(|| "swiftc".to_string());
    let sdk_path = run_xcrun(&["--show-sdk-path"]);

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let lib_path = out_dir.join("libkage_macos.a");

    let mut cmd = Command::new(&swiftc);
    cmd.arg("-target")
        .arg(swift_target)
        .arg("-emit-library")
        .arg("-static")
        .arg("-parse-as-library")
        .arg("-module-name")
        .arg("KageMacOS")
        .arg("-swift-version")
        .arg("5");

    if std::env::var("OPT_LEVEL").as_deref() != Ok("0") {
        cmd.arg("-O");
    }
    if let Some(sdk) = &sdk_path {
        cmd.arg("-sdk").arg(sdk);
    }

    cmd.arg("-o").arg(&lib_path);
    for file in &swift_files {
        cmd.arg(file);
    }

    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn swiftc ({swiftc}): {e}"));
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "swiftc failed with status {}:\nstdout:\n{}\nstderr:\n{}",
            output.status, stdout, stderr
        );
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=kage_macos");

    for framework in [
        "ScreenCaptureKit",
        "VideoToolbox",
        "AudioToolbox",
        "AVFoundation",
        "CoreMedia",
        "CoreVideo",
        "CoreAudio",
        "CoreGraphics",
        "AppKit",
        "IOKit",
        "Foundation",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }

    let mut swift_lib_dirs = BTreeSet::new();
    swift_lib_dirs.insert(PathBuf::from("/usr/lib/swift"));

    if let Some(swiftc_path) = Path::new(&swiftc).parent().and_then(|p| p.parent()) {
        swift_lib_dirs.insert(swiftc_path.join("lib/swift/macosx"));
    }
    if let Some(dev_dir) = run_xcode_select_print_path() {
        let dev = PathBuf::from(dev_dir);
        swift_lib_dirs.insert(dev.join("usr/lib/swift/macosx"));
        swift_lib_dirs.insert(
            dev.join("Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx"),
        );
    }
    if let Some(sdk) = &sdk_path {
        swift_lib_dirs.insert(PathBuf::from(sdk).join("usr/lib/swift"));
    }

    for dir in swift_lib_dirs {
        if dir.is_dir() {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }
}

#[cfg(target_os = "macos")]
fn run_xcrun(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("xcrun").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

#[cfg(target_os = "macos")]
fn run_xcode_select_print_path() -> Option<String> {
    let output = std::process::Command::new("xcode-select")
        .arg("-p")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}
