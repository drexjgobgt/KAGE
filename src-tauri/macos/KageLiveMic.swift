import AVFoundation
import CoreMedia
import Foundation

public typealias KageMicPcmCb = @convention(c) (
    _ ctx: UnsafeMutableRawPointer?,
    _ samples: UnsafePointer<Float>?,
    _ count: Int
) -> Void

private let kMicDeniedMessage =
    "Microphone permission denied. Grant Microphone access to KAGE in System Settings > Privacy & Security > Microphone."

/// Microphone feed for live monitoring and the Virtual Mic: 48 kHz stereo floats per buffer.
internal final class KageLiveMic: NSObject, AVCaptureAudioDataOutputSampleBufferDelegate {
    private let session = AVCaptureSession()
    private let output = AVCaptureAudioDataOutput()
    private let queue = DispatchQueue(label: "com.kage.audio.livemic", qos: .userInteractive)
    private let ctx: UnsafeMutableRawPointer?
    private let onPcm: KageMicPcmCb
    // Without this, App Nap throttles KAGE's audio loop while its window is hidden.
    private var activity: NSObjectProtocol?

    // Owned by `queue`.
    private var resampler: KagePcmResampler?
    private var scratch: [Float] = []

    init(ctx: UnsafeMutableRawPointer?, onPcm: @escaping KageMicPcmCb) {
        self.ctx = ctx
        self.onPcm = onPcm
        super.init()
    }

    func start(device: AVCaptureDevice) -> String? {
        do {
            let input = try AVCaptureDeviceInput(device: device)
            session.beginConfiguration()
            defer { session.commitConfiguration() }
            guard session.canAddInput(input), session.canAddOutput(output) else {
                return "Unable to use microphone '\(device.localizedName)'."
            }
            session.addInput(input)
            output.setSampleBufferDelegate(self, queue: queue)
            session.addOutput(output)
        } catch {
            return "Microphone open failed: \(error.localizedDescription)"
        }
        session.startRunning()
        guard session.isRunning else {
            stop()
            return "Microphone capture failed to start."
        }
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical],
            reason: "Live microphone processing"
        )
        return nil
    }

    /// Returns only after the last callback has finished.
    func stop() {
        output.setSampleBufferDelegate(nil, queue: nil)
        if session.isRunning {
            session.stopRunning()
        }
        queue.sync {
            resampler?.dispose()
            resampler = nil
        }
        if let activity = activity {
            ProcessInfo.processInfo.endActivity(activity)
            self.activity = nil
        }
    }

    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        guard let samples = extractSampleBufferTo48kStereo(
            sampleBuffer,
            resampler: &resampler,
            scratchStereo: &scratch
        ) else { return }
        samples.withUnsafeBufferPointer { onPcm(ctx, $0.baseAddress, $0.count) }
    }
}

@_cdecl("kage_mac_mic_open")
public func kage_mac_mic_open(
    _ deviceUtf8: UnsafePointer<CChar>?,
    _ blockedUidUtf8: UnsafePointer<CChar>?,
    _ ctx: UnsafeMutableRawPointer?,
    _ onPcm: KageMicPcmCb?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    func fail(_ message: String) -> UnsafeMutableRawPointer? {
        outErr?.pointee = strdup(message)
        return nil
    }
    guard let onPcm = onPcm else { return fail("Missing microphone callback.") }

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
    var device: AVCaptureDevice?
    if !requested.isEmpty && requested != "default" {
        device = AVCaptureDevice(uniqueID: requested)
    }
    guard let mic = device ?? AVCaptureDevice.default(for: .audio) else {
        return fail("No microphone input device available.")
    }
    if let blocked = blocked, mic.uniqueID == blocked {
        return fail("The selected microphone is the virtual cable itself. Pick your real microphone.")
    }

    let live = KageLiveMic(ctx: ctx, onPcm: onPcm)
    if let message = live.start(device: mic) {
        return fail(message)
    }
    return Unmanaged.passRetained(live).toOpaque()
}

@_cdecl("kage_mac_mic_close")
public func kage_mac_mic_close(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    Unmanaged<KageLiveMic>.fromOpaque(handle).takeRetainedValue().stop()
}
