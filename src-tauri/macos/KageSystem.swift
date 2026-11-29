import AppKit
import AVFoundation
import CoreGraphics
import Darwin
import Foundation
import IOKit.ps

private struct KageForegroundAppInfo: Codable {
    let exe: String
    let title: String
}

private let screenRequestLock = NSLock()
private var screenPermissionRequested = false

private func permissionCodeToStatus(_ code: UInt8) -> UInt8 {
    return code
}

private func currentScreenPermissionCode() -> UInt8 {
    if CGPreflightScreenCaptureAccess() {
        return 1
    }
    screenRequestLock.lock()
    let requested = screenPermissionRequested
    screenRequestLock.unlock()
    return requested ? 2 : 0
}

private func currentMicrophonePermissionCode() -> UInt8 {
    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized:
        return 1
    case .denied, .restricted:
        return 2
    case .notDetermined:
        return 0
    @unknown default:
        return 2
    }
}

@_cdecl("kage_mac_foreground_app_json")
public func kage_mac_foreground_app_json() -> UnsafeMutablePointer<CChar>? {
    guard let app = NSWorkspace.shared.frontmostApplication else {
        return nil
    }
    let urlExe = app.executableURL?.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
    let localized = app.localizedName?.trimmingCharacters(in: .whitespacesAndNewlines)
    let resolvedExe = (urlExe?.isEmpty == false ? urlExe : localized) ?? ""
    let exe = resolvedExe.lowercased()
    if exe.isEmpty {
        return nil
    }

    let title = localized ?? ""
    let payload = KageForegroundAppInfo(exe: exe, title: title)
    let encoder = JSONEncoder()
    guard let data = try? encoder.encode(payload),
          let json = String(data: data, encoding: .utf8) else {
        return nil
    }
    return strdup(json)
}

@_cdecl("kage_mac_power_state")
public func kage_mac_power_state(
    _ outOnBattery: UnsafeMutablePointer<Bool>?,
    _ outBatteryPercent: UnsafeMutablePointer<UInt8>?,
    _ outAvailableRamBytes: UnsafeMutablePointer<UInt64>?,
    _ outTotalRamBytes: UnsafeMutablePointer<UInt64>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    var totalRam: UInt64 = 0
    var memSizeLen = MemoryLayout<UInt64>.size
    if sysctlbyname("hw.memsize", &totalRam, &memSizeLen, nil, 0) != 0 || totalRam == 0 {
        totalRam = ProcessInfo.processInfo.physicalMemory
    }

    let host = mach_host_self()
    defer {
        mach_port_deallocate(mach_task_self_, host)
    }

    var pageSize: vm_size_t = 0
    if host_page_size(host, &pageSize) != KERN_SUCCESS || pageSize == 0 {
        pageSize = vm_size_t(vm_kernel_page_size)
    }

    var vmStats = vm_statistics64()
    var count = mach_msg_type_number_t(
        MemoryLayout<vm_statistics64>.stride / MemoryLayout<integer_t>.stride
    )
    let statsKr = withUnsafeMutablePointer(to: &vmStats) { statsPtr in
        host_statistics64(
            host,
            HOST_VM_INFO64,
            UnsafeMutableRawPointer(statsPtr).assumingMemoryBound(to: integer_t.self),
            &count
        )
    }
    guard statsKr == KERN_SUCCESS else {
        outErr?.pointee = strdup("host_statistics64 failed (kern_return_t \(statsKr))")
        return false
    }

    let reclaimablePages = UInt64(vmStats.free_count) &+ UInt64(vmStats.inactive_count)
    let (rawAvail, overflow) = reclaimablePages.multipliedReportingOverflow(by: UInt64(pageSize))
    let availRam = overflow ? totalRam : (totalRam > 0 ? min(rawAvail, totalRam) : rawAvail)

    var onBattery = false
    var batteryPercent: UInt8 = 100

    if let snapshot = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
       let list = IOPSCopyPowerSourcesList(snapshot)?.takeRetainedValue() as? [CFTypeRef] {
        var matchedDesc: [String: Any]?
        for ps in list {
            guard let desc = IOPSGetPowerSourceDescription(snapshot, ps)?.takeUnretainedValue() as? [String: Any] else {
                continue
            }
            if let isPresent = desc[kIOPSIsPresentKey] as? Bool, !isPresent {
                continue
            }
            let sourceType = desc[kIOPSTypeKey] as? String
            if sourceType == kIOPSInternalBatteryType {
                matchedDesc = desc
                break
            }
            if matchedDesc == nil && sourceType == kIOPSUPSType {
                matchedDesc = desc
            }
        }
        if let desc = matchedDesc {
            let state = desc[kIOPSPowerSourceStateKey] as? String
            onBattery = (state == kIOPSBatteryPowerValue)
            if let cur = desc[kIOPSCurrentCapacityKey] as? Int,
               let maxCap = desc[kIOPSMaxCapacityKey] as? Int,
               maxCap > 0 {
                let pct = Int((Double(cur) * 100.0 / Double(maxCap)).rounded())
                batteryPercent = UInt8(min(100, max(0, pct)))
            } else if let cur = desc[kIOPSCurrentCapacityKey] as? Int {
                batteryPercent = UInt8(min(100, max(0, cur)))
            }
        }
    }

    outOnBattery?.pointee = onBattery
    outBatteryPercent?.pointee = batteryPercent
    outAvailableRamBytes?.pointee = availRam
    outTotalRamBytes?.pointee = totalRam
    return true
}

@_cdecl("kage_mac_has_screen_capture_permission")
public func kage_mac_has_screen_capture_permission() -> Bool {
    return CGPreflightScreenCaptureAccess()
}

@_cdecl("kage_mac_permissions_status")
public func kage_mac_permissions_status(
    _ outScreen: UnsafeMutablePointer<UInt8>?,
    _ outMic: UnsafeMutablePointer<UInt8>?
) {
    outScreen?.pointee = permissionCodeToStatus(currentScreenPermissionCode())
    outMic?.pointee = permissionCodeToStatus(currentMicrophonePermissionCode())
}

@_cdecl("kage_mac_request_screen_permission")
public func kage_mac_request_screen_permission() -> Bool {
    let granted = CGRequestScreenCaptureAccess()
    screenRequestLock.lock()
    screenPermissionRequested = true
    screenRequestLock.unlock()
    return granted || CGPreflightScreenCaptureAccess()
}

@_cdecl("kage_mac_request_microphone_permission")
public func kage_mac_request_microphone_permission() -> Bool {
    let status = AVCaptureDevice.authorizationStatus(for: .audio)
    switch status {
    case .authorized:
        return true
    case .denied, .restricted:
        return false
    case .notDetermined:
        let sem = DispatchSemaphore(value: 0)
        var result = false
        AVCaptureDevice.requestAccess(for: .audio) { granted in
            result = granted
            sem.signal()
        }
        if sem.wait(timeout: .now() + 60.0) == .timedOut {
            return AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
        }
        return result
    @unknown default:
        return false
    }
}

@_cdecl("kage_mac_open_privacy_settings")
public func kage_mac_open_privacy_settings(
    _ kind: UInt8,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    let urlString: String
    switch kind {
    case 0:
        urlString = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    case 1:
        urlString = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
    default:
        outErr?.pointee = strdup("unknown macOS privacy settings pane")
        return false
    }
    guard let url = URL(string: urlString) else {
        outErr?.pointee = strdup("invalid System Settings URL")
        return false
    }
    if !NSWorkspace.shared.open(url) {
        outErr?.pointee = strdup("could not open macOS System Settings")
        return false
    }
    return true
}
