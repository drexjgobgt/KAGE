import AVFoundation
import CoreAudio
import Foundation

private let kMicDeniedMessage =
    "Microphone permission denied. Grant Microphone access to KAGE in System Settings > Privacy & Security > Microphone."

/// What a live microphone needs besides the CoreAudio unit that Rust owns.
internal final class KageLiveMic {
    // Without this, App Nap throttles KAGE's audio loop while its window is hidden.
    private let activity = ProcessInfo.processInfo.beginActivity(
        options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical],
        reason: "Live microphone processing"
    )
    private var resampler: KagePcmResampler?
    private var converted: [Float] = []

    deinit {
        ProcessInfo.processInfo.endActivity(activity)
    }

    func resample(rate: Double, _ input: UnsafeBufferPointer<Float>, into out: UnsafeMutableBufferPointer<Float>) -> Int {
        if resampler?.inputRate != rate {
            resampler = KagePcmResampler(inputRate: rate)
        }
        converted.removeAll(keepingCapacity: true)
        resampler?.resample(stereoAtInRate: Array(input), out: &converted)
        let count = min(converted.count, out.count) & ~1
        for i in 0..<count {
            out[i] = converted[i]
        }
        return count
    }
}

private func audioDeviceId(uid: String) -> AudioDeviceID? {
    var address = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var cfUid = uid as CFString
    var device = AudioDeviceID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let status = withUnsafeMutablePointer(to: &cfUid) {
        AudioObjectGetPropertyData(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            UInt32(MemoryLayout<CFString>.size),
            $0,
            &size,
            &device
        )
    }
    return status == noErr && device != kAudioObjectUnknown ? device : nil
}

/// Checks permission and resolves the microphone the same way the device picker does.
@_cdecl("kage_mac_mic_open")
public func kage_mac_mic_open(
    _ deviceUtf8: UnsafePointer<CChar>?,
    _ blockedUidUtf8: UnsafePointer<CChar>?,
    _ outDevice: UnsafeMutablePointer<UInt32>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    func fail(_ message: String) -> UnsafeMutableRawPointer? {
        outErr?.pointee = strdup(message)
        return nil
    }

    switch AVCaptureDevice.authorizationStatus(for: .audio) {
    case .authorized:
        break
    case .notDetermined:
        // The caller retries, so show the system prompt and report instead of blocking on it.
        AVCaptureDevice.requestAccess(for: .audio) { _ in }
        return fail("Waiting for microphone permission. Choose Allow in the macOS prompt.")
    default:
        return fail(kMicDeniedMessage)
    }

    let requested = deviceUtf8.map { String(cString: $0) } ?? ""
    let blocked = blockedUidUtf8.map { String(cString: $0) }
    var uid: String?
    if !requested.isEmpty && requested != "default" && audioDeviceId(uid: requested) != nil {
        uid = requested
    }
    guard let micUid = uid ?? AVCaptureDevice.default(for: .audio)?.uniqueID,
          let device = audioDeviceId(uid: micUid) else {
        return fail("No microphone input device available.")
    }
    if micUid == blocked {
        return fail("The selected microphone is the virtual cable itself. Pick your real microphone.")
    }
    outDevice?.pointee = device
    return Unmanaged.passRetained(KageLiveMic()).toOpaque()
}

/// Converts interleaved stereo to 48 kHz. Returns how many samples were written.
@_cdecl("kage_mac_mic_resample")
public func kage_mac_mic_resample(
    _ handle: UnsafeMutableRawPointer?,
    _ inRate: Double,
    _ samples: UnsafePointer<Float>?,
    _ count: Int,
    _ out: UnsafeMutablePointer<Float>?,
    _ capacity: Int
) -> Int {
    guard let handle = handle, let samples = samples, let out = out else { return 0 }
    return Unmanaged<KageLiveMic>.fromOpaque(handle).takeUnretainedValue().resample(
        rate: inRate,
        UnsafeBufferPointer(start: samples, count: count),
        into: UnsafeMutableBufferPointer(start: out, count: capacity)
    )
}

@_cdecl("kage_mac_mic_close")
public func kage_mac_mic_close(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    Unmanaged<KageLiveMic>.fromOpaque(handle).release()
}
