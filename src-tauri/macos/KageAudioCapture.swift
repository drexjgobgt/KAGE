import AppKit
import AudioToolbox
import AVFoundation
import CoreAudio
import CoreGraphics
import CoreMedia
import Darwin
import Foundation
import ScreenCaptureKit

public typealias KageAudioPacketCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt8,
    UnsafePointer<UInt8>?,
    Int,
    Int64,
    Int64
) -> Void

/// Lets Rust process captured 48 kHz stereo PCM before mixing. `source` is 0 for system audio
/// and 1 for the microphone. A zero `count` means the source restarted. Returns samples written.
public typealias KageAudioPcmHook = @convention(c) (
    _ ctx: UnsafeMutableRawPointer?,
    _ source: UInt8,
    _ samples: UnsafePointer<Float>?,
    _ count: Int,
    _ out: UnsafeMutablePointer<Float>?,
    _ outCapacity: Int
) -> Int

public typealias KageAudioErrorCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?
) -> Void

public typealias KageAudioDriftCb = @convention(c) (
    UnsafeMutableRawPointer?,
    Int32
) -> Void

private let kTargetSampleRate: Double = 48_000.0
private let kTargetSampleRateU32: UInt32 = 48_000
private let kTargetChannels: UInt32 = 2
private let kAacBitrateBps: UInt32 = 192_000
private let kAacFrameSize: Int = 1024
private let kNoMoreInputStatus: OSStatus = -12345

private struct KageAudioDeviceInfo: Codable {
    let id: String
    let name: String
    let isDefault: Bool
}

private struct KageAudioSessionAppInfo: Codable {
    let pid: UInt32
    let exe: String
    let displayName: String
    let active: Bool
    let hasAudioSession: Bool
}

private func makeCString(_ text: String) -> UnsafeMutablePointer<CChar>? {
    return strdup(text)
}

private func allocateOwnedBytes(_ data: Data) -> (UnsafeMutablePointer<UInt8>?, Int) {
    if data.isEmpty {
        return (nil, 0)
    }
    guard let raw = malloc(data.count) else {
        return (nil, 0)
    }
    let ptr = raw.assumingMemoryBound(to: UInt8.self)
    data.copyBytes(to: ptr, count: data.count)
    return (ptr, data.count)
}

@inline(__always)
private func nowUptimeHns() -> Int64 {
    return Int64(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 100)
}

@inline(__always)
private func clampSample(_ x: Float) -> Float {
    return x.isFinite ? max(-1.0, min(1.0, x)) : 0.0
}

@inline(__always)
private func softClipSample(_ x: Float) -> Float {
    if !x.isFinite {
        return 0.0
    }
    return tanhf(x)
}

private func processExeName(pid: pid_t) -> String {
    var pathBuf = [CChar](repeating: 0, count: 4096)
    let len = proc_pidpath(pid, &pathBuf, UInt32(pathBuf.count))
    if len > 0 {
        let path = String(cString: pathBuf)
        let base = URL(fileURLWithPath: path).lastPathComponent.lowercased()
        if !base.isEmpty {
            return base
        }
    }
    if let app = NSRunningApplication(processIdentifier: pid),
       let exe = app.executableURL?.lastPathComponent.lowercased(),
       !exe.isEmpty {
        return exe
    }
    return ""
}

private func parentPid(of pid: pid_t) -> pid_t {
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.size
    var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
    if sysctl(&mib, 4, &info, &size, nil, 0) == 0,
       size == MemoryLayout<kinfo_proc>.size {
        return info.kp_eproc.e_ppid
    }
    return 0
}

private func processChainMatchesTargets(
    pid: pid_t,
    targets: Set<String>,
    bundleIdHint: String? = nil
) -> Bool {
    if targets.isEmpty || pid <= 0 {
        return false
    }
    if let bid = bundleIdHint?.lowercased(), !bid.isEmpty, targets.contains(bid) {
        return true
    }

    var cur = pid
    for _ in 0..<8 {
        if cur <= 1 {
            break
        }
        let exe = processExeName(pid: cur)
        if !exe.isEmpty && targets.contains(exe) {
            return true
        }
        if let app = NSRunningApplication(processIdentifier: cur) {
            if let bid = app.bundleIdentifier?.lowercased(), targets.contains(bid) {
                return true
            }
            if let loc = app.localizedName?.lowercased(), targets.contains(loc) {
                return true
            }
        }
        let ppid = parentPid(of: cur)
        if ppid <= 1 || ppid == cur {
            break
        }
        cur = ppid
    }
    return false
}

private func isNoiseMacProcess(exe: String, bundleId: String?) -> Bool {
    let lowerExe = exe.lowercased()
    if lowerExe == "kage" || lowerExe == "finder" || lowerExe == "loginwindow" || lowerExe == "dock"
        || lowerExe == "systemuiserver" || lowerExe == "windowmanager"
        || lowerExe == "controlcenter" || lowerExe == "notificationcenter"
        || lowerExe == "coreaudiod" || lowerExe == "audioaccessoryd" {
        return true
    }
    if let bid = bundleId?.lowercased() {
        if bid == "com.apple.finder" || bid == "com.apple.dock" || bid == "com.apple.loginwindow"
            || bid == "com.apple.controlcenter" || bid == "com.apple.notificationcenterui" {
            return true
        }
    }
    return false
}

private let kKnownAudioRouterBundleIds: Set<String> = [
    "com.vorssaint.utils",
    "com.bearisdriving.bgm.app",
    "com.rogueamoeba.soundsource",
    "com.rogueamoeba.loopback",
    "com.rogueamoeba.audiohijack",
    "com.bitgapp.eqmac",
    "com.staticz.soundcontrol",
    "com.globaldelight.boom3d",
    "com.globaldelight.boom2",
    "com.sonarworks.soundid.reference.systemwide",
    "com.gingeraudio.groundcontrol",
    "com.finetuneapp.finetune",
    "com.prosofteng.hear",
]

private let kKnownAudioRouterExes: Set<String> = [
    "vorssaint",
    "background music",
    "bgmapp",
    "soundsource",
    "loopback",
    "audio hijack",
    "eqmac",
    "soundcontrol",
    "boom 3d",
    "boom 2",
    "soundid reference",
    "groundcontrol",
    "finetune",
]

private func isKnownMacAudioRouter(bundleId: String?, exeName: String?) -> Bool {
    if let bid = bundleId?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
       !bid.isEmpty,
       kKnownAudioRouterBundleIds.contains(bid) {
        return true
    }
    if let exe = exeName?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
       !exe.isEmpty {
        let base = exe.hasSuffix(".app") ? String(exe.dropLast(4)) : exe
        if kKnownAudioRouterExes.contains(exe) || kKnownAudioRouterExes.contains(base) {
            return true
        }
    }
    return false
}

private func isDetectedMacAudioRouter(pid: pid_t, bundleId: String?, exeName: String?) -> Bool {
    if pid <= 0 || pid == getpid() {
        return false
    }
    let resolvedExe: String?
    if let exeName = exeName, !exeName.isEmpty {
        resolvedExe = exeName
    } else {
        let p = processExeName(pid: pid)
        resolvedExe = p.isEmpty ? nil : p
    }
    if isKnownMacAudioRouter(bundleId: bundleId, exeName: resolvedExe) {
        return true
    }
    // Generic check for macOS 14.2+ menu-bar process-tap mixers (LSUIElement + audio capture permission)
    guard let running = NSRunningApplication(processIdentifier: pid),
          running.activationPolicy != .regular,
          let bundleURL = running.bundleURL,
          let bundle = Bundle(url: bundleURL),
          let info = bundle.infoDictionary else {
        return false
    }
    let isUIElement: Bool
    if let flag = info["LSUIElement"] as? Bool {
        isUIElement = flag
    } else if let str = info["LSUIElement"] as? String {
        let lower = str.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        isUIElement = (lower == "1" || lower == "true" || lower == "yes")
    } else {
        isUIElement = false
    }
    guard isUIElement,
          let usageDesc = info["NSAudioCaptureUsageDescription"] as? String,
          !usageDesc.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
        return false
    }
    return true
}

private func detectRunningAudioRouterPids() -> Set<pid_t> {
    let ownPid = getpid()
    var detected = Set<pid_t>()

    for running in NSWorkspace.shared.runningApplications {
        let pid = running.processIdentifier
        if pid <= 0 || pid == ownPid {
            continue
        }
        let exe = running.executableURL?.lastPathComponent
        if isDetectedMacAudioRouter(pid: pid, bundleId: running.bundleIdentifier, exeName: exe) {
            detected.insert(pid)
        }
    }

    if #available(macOS 14.2, *) {
        for proc in queryCoreAudioProcesses() where proc.pid > 0 && proc.pid != ownPid {
            let exe = processExeName(pid: proc.pid)
            if isDetectedMacAudioRouter(
                pid: proc.pid,
                bundleId: proc.bundleId,
                exeName: exe.isEmpty ? nil : exe
            ) {
                detected.insert(proc.pid)
            }
        }
    }

    return detected
}

private func rootAppPid(for pid: pid_t) -> pid_t {
    var cur = pid
    for _ in 0..<8 {
        let ppid = parentPid(of: cur)
        if ppid <= 1 || ppid == cur {
            break
        }
        if NSRunningApplication(processIdentifier: ppid)?.activationPolicy == .regular {
            cur = ppid
        } else {
            break
        }
    }
    return cur
}

private struct CoreAudioProcessInfo {
    let objectID: AudioObjectID
    let pid: pid_t
    let bundleId: String?
    let isRunningOutput: Bool
}

@available(macOS 14.2, *)
private func queryCoreAudioProcesses() -> [CoreAudioProcessInfo] {
    var addr = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyProcessObjectList,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var dataSize: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &dataSize
    ) == noErr, dataSize >= MemoryLayout<AudioObjectID>.size else {
        return []
    }

    let count = Int(dataSize) / MemoryLayout<AudioObjectID>.size
    var objectIDs = [AudioObjectID](repeating: kAudioObjectUnknown, count: count)
    guard AudioObjectGetPropertyData(
        AudioObjectID(kAudioObjectSystemObject),
        &addr,
        0,
        nil,
        &dataSize,
        &objectIDs
    ) == noErr else {
        return []
    }

    var out: [CoreAudioProcessInfo] = []
    out.reserveCapacity(count)

    for objID in objectIDs where objID != kAudioObjectUnknown {
        var pid: pid_t = 0
        var pidSize = UInt32(MemoryLayout<pid_t>.size)
        var pidAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyPID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        guard AudioObjectGetPropertyData(objID, &pidAddr, 0, nil, &pidSize, &pid) == noErr,
              pid > 0 else {
            continue
        }

        var runningOut: UInt32 = 0
        var runSize = UInt32(MemoryLayout<UInt32>.size)
        var runAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyIsRunningOutput,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        _ = AudioObjectGetPropertyData(objID, &runAddr, 0, nil, &runSize, &runningOut)

        var bundleRef: Unmanaged<CFString>?
        var bundleSize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var bundleAddr = AudioObjectPropertyAddress(
            mSelector: kAudioProcessPropertyBundleID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var bundleId: String?
        if AudioObjectGetPropertyData(objID, &bundleAddr, 0, nil, &bundleSize, &bundleRef) == noErr,
           let cfStr = bundleRef?.takeRetainedValue() {
            bundleId = cfStr as String
        }

        out.append(CoreAudioProcessInfo(
            objectID: objID,
            pid: pid,
            bundleId: bundleId,
            isRunningOutput: runningOut != 0
        ))
    }

    return out
}

private final class PcmFeedState {
    var basePtr: UnsafeMutablePointer<Float>?
    var totalFrames: Int = 0
    var offsetFrames: Int = 0
}

private let kResamplerInputProc: AudioConverterComplexInputDataProc = {
    _, ioNumberDataPackets, ioData, _, inUserData in
    guard let userData = inUserData else {
        ioNumberDataPackets.pointee = 0
        return kNoMoreInputStatus
    }
    let state = Unmanaged<PcmFeedState>.fromOpaque(userData).takeUnretainedValue()
    let remaining = state.totalFrames - state.offsetFrames
    guard remaining > 0, let base = state.basePtr else {
        ioNumberDataPackets.pointee = 0
        return kNoMoreInputStatus
    }
    let toProvide = min(Int(ioNumberDataPackets.pointee), remaining)
    ioNumberDataPackets.pointee = UInt32(toProvide)
    let startFloatIndex = state.offsetFrames * 2
    ioData.pointee.mNumberBuffers = 1
    ioData.pointee.mBuffers.mNumberChannels = 2
    ioData.pointee.mBuffers.mDataByteSize = UInt32(toProvide * 8)
    ioData.pointee.mBuffers.mData = UnsafeMutableRawPointer(base.advanced(by: startFloatIndex))
    state.offsetFrames += toProvide
    return noErr
}

internal final class KagePcmResampler {
    let inputRate: Double
    private var converter: AudioConverterRef?
    private let feed = PcmFeedState()
    private var scratchIn: [Float] = []
    private var scratchOut: [Float] = []

    init?(inputRate: Double) {
        self.inputRate = inputRate
        var srcDesc = AudioStreamBasicDescription(
            mSampleRate: inputRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        var dstDesc = srcDesc
        dstDesc.mSampleRate = kTargetSampleRate

        var conv: AudioConverterRef?
        let status = AudioConverterNew(&srcDesc, &dstDesc, &conv)
        guard status == noErr, let created = conv else {
            return nil
        }
        var complexity = kAudioConverterSampleRateConverterComplexity_Normal
        _ = AudioConverterSetProperty(
            created,
            kAudioConverterSampleRateConverterComplexity,
            UInt32(MemoryLayout<UInt32>.size),
            &complexity
        )
        self.converter = created
    }

    deinit {
        dispose()
    }

    func dispose() {
        if let conv = converter {
            AudioConverterDispose(conv)
            converter = nil
        }
    }

    func reset() {
        if let conv = converter {
            AudioConverterReset(conv)
        }
    }

    func resample(stereoAtInRate: [Float], out: inout [Float]) {
        guard let conv = converter, !stereoAtInRate.isEmpty else {
            return
        }
        let inFrames = stereoAtInRate.count / 2
        guard inFrames > 0 else { return }

        scratchIn.removeAll(keepingCapacity: true)
        scratchIn.append(contentsOf: stereoAtInRate)

        let chunkCap = max(2048, Int(ceil(Double(inFrames) * kTargetSampleRate / max(1000.0, inputRate))) + 256)
        if scratchOut.count < chunkCap * 2 {
            scratchOut = [Float](repeating: 0, count: chunkCap * 2)
        }

        let userData = Unmanaged.passUnretained(feed).toOpaque()
        scratchIn.withUnsafeMutableBufferPointer { inBuf in
            feed.basePtr = inBuf.baseAddress
            feed.totalFrames = inFrames
            feed.offsetFrames = 0
            defer {
                feed.basePtr = nil
                feed.totalFrames = 0
                feed.offsetFrames = 0
            }

            while feed.offsetFrames < inFrames {
                var outFrames = UInt32(chunkCap)
                let status = scratchOut.withUnsafeMutableBytes { raw -> OSStatus in
                    var abl = AudioBufferList(
                        mNumberBuffers: 1,
                        mBuffers: AudioBuffer(
                            mNumberChannels: 2,
                            mDataByteSize: UInt32(chunkCap * 8),
                            mData: raw.baseAddress
                        )
                    )
                    return AudioConverterFillComplexBuffer(
                        conv,
                        kResamplerInputProc,
                        userData,
                        &outFrames,
                        &abl,
                        nil
                    )
                }
                if outFrames > 0 {
                    out.append(contentsOf: scratchOut.prefix(Int(outFrames) * 2))
                }
                if status == kNoMoreInputStatus || outFrames == 0 || status != noErr {
                    break
                }
            }
        }
        scratchIn.removeAll(keepingCapacity: true)
    }
}

private final class KageAacEncoder {
    private var converter: AudioConverterRef?
    private let feed = PcmFeedState()
    private var inBuffer: [Float]
    private var outBuffer: [UInt8]
    private let maxPacketBytes: Int

    init?() {
        var pcmDesc = AudioStreamBasicDescription(
            mSampleRate: kTargetSampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: kTargetChannels,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        var aacDesc = AudioStreamBasicDescription(
            mSampleRate: kTargetSampleRate,
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue),
            mBytesPerPacket: 0,
            mFramesPerPacket: UInt32(kAacFrameSize),
            mBytesPerFrame: 0,
            mChannelsPerFrame: kTargetChannels,
            mBitsPerChannel: 0,
            mReserved: 0
        )

        var conv: AudioConverterRef?
        let status = AudioConverterNew(&pcmDesc, &aacDesc, &conv)
        guard status == noErr, let created = conv else {
            return nil
        }

        var bitrate = kAacBitrateBps
        _ = AudioConverterSetProperty(
            created,
            kAudioConverterEncodeBitRate,
            UInt32(MemoryLayout<UInt32>.size),
            &bitrate
        )

        var maxPkt: UInt32 = 0
        var propSize = UInt32(MemoryLayout<UInt32>.size)
        _ = AudioConverterGetProperty(
            created,
            kAudioConverterPropertyMaximumOutputPacketSize,
            &propSize,
            &maxPkt
        )
        let cap = max(Int(maxPkt), 2048)
        self.converter = created
        self.maxPacketBytes = cap
        self.inBuffer = [Float](repeating: 0, count: kAacFrameSize * Int(kTargetChannels))
        self.outBuffer = [UInt8](repeating: 0, count: cap)
    }

    deinit {
        dispose()
    }

    func dispose() {
        if let conv = converter {
            AudioConverterDispose(conv)
            converter = nil
        }
    }

    func encode1024Frames(_ samples: ArraySlice<Float>) -> Data? {
        guard let conv = converter, samples.count == kAacFrameSize * 2 else {
            return nil
        }
        for (idx, val) in samples.enumerated() {
            inBuffer[idx] = val
        }

        var outPackets: UInt32 = 1
        var pktDesc = AudioStreamPacketDescription()
        let userData = Unmanaged.passUnretained(feed).toOpaque()

        let status = inBuffer.withUnsafeMutableBufferPointer { inBuf -> OSStatus in
            feed.basePtr = inBuf.baseAddress
            feed.totalFrames = kAacFrameSize
            feed.offsetFrames = 0
            defer {
                feed.basePtr = nil
                feed.totalFrames = 0
                feed.offsetFrames = 0
            }

            return outBuffer.withUnsafeMutableBytes { raw -> OSStatus in
                var abl = AudioBufferList(
                    mNumberBuffers: 1,
                    mBuffers: AudioBuffer(
                        mNumberChannels: kTargetChannels,
                        mDataByteSize: UInt32(maxPacketBytes),
                        mData: raw.baseAddress
                    )
                )
                return AudioConverterFillComplexBuffer(
                    conv,
                    kResamplerInputProc,
                    userData,
                    &outPackets,
                    &abl,
                    &pktDesc
                )
            }
        }

        guard status == noErr, outPackets > 0, pktDesc.mDataByteSize > 0 else {
            return nil
        }
        let start = Int(pktDesc.mStartOffset)
        let len = Int(pktDesc.mDataByteSize)
        guard start >= 0, start + len <= outBuffer.count else {
            return nil
        }
        return Data(outBuffer[start..<(start + len)])
    }
}

private func normalizeInterleavedToStereoFloat32(
    src: UnsafeRawPointer,
    byteCount: Int,
    channels: Int,
    bitsPerChannel: Int,
    isFloat: Bool,
    isSignedInt: Bool,
    frameCount: Int,
    out: inout [Float]
) {
    guard channels > 0, frameCount > 0 else { return }

    @inline(__always)
    func readSample(_ sampleIndex: Int) -> Float {
        if isFloat && bitsPerChannel == 32 {
            let off = sampleIndex * 4
            guard off + 4 <= byteCount else { return 0.0 }
            let v = src.loadUnaligned(fromByteOffset: off, as: Float.self)
            return v.isFinite ? v : 0.0
        }
        if isFloat && bitsPerChannel == 64 {
            let off = sampleIndex * 8
            guard off + 8 <= byteCount else { return 0.0 }
            let v = Float(src.loadUnaligned(fromByteOffset: off, as: Double.self))
            return v.isFinite ? v : 0.0
        }
        if isSignedInt && bitsPerChannel == 16 {
            let off = sampleIndex * 2
            guard off + 2 <= byteCount else { return 0.0 }
            return Float(src.loadUnaligned(fromByteOffset: off, as: Int16.self)) / 32768.0
        }
        if isSignedInt && bitsPerChannel == 32 {
            let off = sampleIndex * 4
            guard off + 4 <= byteCount else { return 0.0 }
            return Float(src.loadUnaligned(fromByteOffset: off, as: Int32.self)) / 2_147_483_648.0
        }
        return 0.0
    }

    out.reserveCapacity(out.count + frameCount * 2)
    switch channels {
    case 1:
        for f in 0..<frameCount {
            let s = readSample(f)
            out.append(s)
            out.append(s)
        }
    case 2:
        for f in 0..<frameCount {
            let base = f * 2
            out.append(readSample(base))
            out.append(readSample(base + 1))
        }
    default:
        for f in 0..<frameCount {
            let base = f * channels
            let c = channels > 2 ? readSample(base + 2) * 0.707 : 0.0
            let ls = channels > 4 ? readSample(base + 4) * 0.707 : 0.0
            let rs = channels > 5 ? readSample(base + 5) * 0.707 : 0.0
            let l = max(-1.0, min(1.0, readSample(base) + c + ls))
            let r = max(-1.0, min(1.0, readSample(base + 1) + c + rs))
            out.append(l)
            out.append(r)
        }
    }
}

private func normalizeNonInterleavedToStereoFloat32(
    buffers: UnsafeMutableAudioBufferListPointer,
    bitsPerChannel: Int,
    isFloat: Bool,
    isSignedInt: Bool,
    frameCount: Int,
    out: inout [Float]
) {
    guard !buffers.isEmpty, frameCount > 0 else { return }

    @inline(__always)
    func readPlanar(_ buf: AudioBuffer, frame: Int) -> Float {
        guard let data = buf.mData else { return 0.0 }
        let raw = UnsafeRawPointer(data)
        let bytes = Int(buf.mDataByteSize)
        if isFloat && bitsPerChannel == 32 {
            let off = frame * 4
            guard off + 4 <= bytes else { return 0.0 }
            let v = raw.loadUnaligned(fromByteOffset: off, as: Float.self)
            return v.isFinite ? v : 0.0
        }
        if isFloat && bitsPerChannel == 64 {
            let off = frame * 8
            guard off + 8 <= bytes else { return 0.0 }
            let v = Float(raw.loadUnaligned(fromByteOffset: off, as: Double.self))
            return v.isFinite ? v : 0.0
        }
        if isSignedInt && bitsPerChannel == 16 {
            let off = frame * 2
            guard off + 2 <= bytes else { return 0.0 }
            return Float(raw.loadUnaligned(fromByteOffset: off, as: Int16.self)) / 32768.0
        }
        if isSignedInt && bitsPerChannel == 32 {
            let off = frame * 4
            guard off + 4 <= bytes else { return 0.0 }
            return Float(raw.loadUnaligned(fromByteOffset: off, as: Int32.self)) / 2_147_483_648.0
        }
        return 0.0
    }

    out.reserveCapacity(out.count + frameCount * 2)
    if buffers.count == 1 {
        let b0 = buffers[0]
        for f in 0..<frameCount {
            let s = readPlanar(b0, frame: f)
            out.append(s)
            out.append(s)
        }
    } else {
        let b0 = buffers[0]
        let b1 = buffers[1]
        for f in 0..<frameCount {
            out.append(readPlanar(b0, frame: f))
            out.append(readPlanar(b1, frame: f))
        }
    }
}

private func extractAndResampleAudioBufferList(
    ablPtr: UnsafeMutablePointer<AudioBufferList>,
    asbd: AudioStreamBasicDescription,
    frameCount: Int,
    resampler: inout KagePcmResampler?,
    scratchStereo: inout [Float],
    out48k: inout [Float]
) {
    guard frameCount > 0 else { return }
    let inRate = asbd.mSampleRate > 0 ? asbd.mSampleRate : kTargetSampleRate
    let channels = Int(asbd.mChannelsPerFrame)
    let bits = Int(asbd.mBitsPerChannel)
    let isFloat = (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0
    let isSignedInt = (asbd.mFormatFlags & kAudioFormatFlagIsSignedInteger) != 0
    let isNonInterleaved = (asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0
    let needsResample = Int(inRate.rounded()) != Int(kTargetSampleRate)

    let buffers = UnsafeMutableAudioBufferListPointer(ablPtr)
    guard !buffers.isEmpty else { return }

    if !needsResample {
        if isNonInterleaved || buffers.count > 1 {
            normalizeNonInterleavedToStereoFloat32(
                buffers: buffers,
                bitsPerChannel: bits,
                isFloat: isFloat,
                isSignedInt: isSignedInt,
                frameCount: frameCount,
                out: &out48k
            )
        } else if let rawData = buffers[0].mData {
            normalizeInterleavedToStereoFloat32(
                src: UnsafeRawPointer(rawData),
                byteCount: Int(buffers[0].mDataByteSize),
                channels: channels,
                bitsPerChannel: bits,
                isFloat: isFloat,
                isSignedInt: isSignedInt,
                frameCount: frameCount,
                out: &out48k
            )
        }
        return
    }

    scratchStereo.removeAll(keepingCapacity: true)
    if isNonInterleaved || buffers.count > 1 {
        normalizeNonInterleavedToStereoFloat32(
            buffers: buffers,
            bitsPerChannel: bits,
            isFloat: isFloat,
            isSignedInt: isSignedInt,
            frameCount: frameCount,
            out: &scratchStereo
        )
    } else if let rawData = buffers[0].mData {
        normalizeInterleavedToStereoFloat32(
            src: UnsafeRawPointer(rawData),
            byteCount: Int(buffers[0].mDataByteSize),
            channels: channels,
            bitsPerChannel: bits,
            isFloat: isFloat,
            isSignedInt: isSignedInt,
            frameCount: frameCount,
            out: &scratchStereo
        )
    }

    if resampler == nil || abs((resampler?.inputRate ?? 0) - inRate) > 0.5 {
        resampler?.dispose()
        resampler = KagePcmResampler(inputRate: inRate)
    }
    resampler?.resample(stereoAtInRate: scratchStereo, out: &out48k)
}

private func extractSampleBufferTo48kStereo(
    _ sampleBuffer: CMSampleBuffer,
    resampler: inout KagePcmResampler?,
    scratchStereo: inout [Float]
) -> [Float]? {
    guard CMSampleBufferDataIsReady(sampleBuffer),
          let fmtDesc = CMSampleBufferGetFormatDescription(sampleBuffer),
          let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(fmtDesc) else {
        return nil
    }
    let asbd = asbdPtr.pointee
    let frameCount = CMSampleBufferGetNumSamples(sampleBuffer)
    guard frameCount > 0 else { return nil }

    var neededSize = 0
    let probeStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sampleBuffer,
        bufferListSizeNeededOut: &neededSize,
        bufferListOut: nil,
        bufferListSize: 0,
        blockBufferAllocator: nil,
        blockBufferMemoryAllocator: nil,
        flags: 0,
        blockBufferOut: nil
    )
    guard probeStatus == noErr, neededSize >= MemoryLayout<AudioBufferList>.size else {
        return nil
    }

    let rawAbl = UnsafeMutableRawPointer.allocate(
        byteCount: neededSize,
        alignment: MemoryLayout<AudioBufferList>.alignment
    )
    defer { rawAbl.deallocate() }
    let ablPtr = rawAbl.assumingMemoryBound(to: AudioBufferList.self)

    var blockBuffer: CMBlockBuffer?
    let listStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sampleBuffer,
        bufferListSizeNeededOut: nil,
        bufferListOut: ablPtr,
        bufferListSize: neededSize,
        blockBufferAllocator: nil,
        blockBufferMemoryAllocator: nil,
        flags: UInt32(kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment),
        blockBufferOut: &blockBuffer
    )
    guard listStatus == noErr else { return nil }

    var out: [Float] = []
    out.reserveCapacity(frameCount * 2)
    withExtendedLifetime(blockBuffer) {
        extractAndResampleAudioBufferList(
            ablPtr: ablPtr,
            asbd: asbd,
            frameCount: frameCount,
            resampler: &resampler,
            scratchStereo: &scratchStereo,
            out48k: &out
        )
    }
    return out.isEmpty ? nil : out
}

internal final class KageAudioSession: NSObject,
    AVCaptureAudioDataOutputSampleBufferDelegate,
    SCStreamOutput,
    SCStreamDelegate {

    private let systemEnabled: Bool
    private let micEnabled: Bool
    private let splitTracks: Bool
    private let performanceMode: Bool

    private let callbackLock = NSLock()
    private var ctx: UnsafeMutableRawPointer?
    private var onPacket: KageAudioPacketCb?
    private let pcmHook: KageAudioPcmHook?
    private var onError: KageAudioErrorCb?
    private var onDrift: KageAudioDriftCb?
    private var stopped = false
    private var systemSourceGen: UInt64 = 0
    private var auxGenByStream: [ObjectIdentifier: UInt64] = [:]

    private let controlQueue: DispatchQueue
    // The microphone has its own queue, and starts first: while macOS asks for permission to
    // record system audio, coreaudiod holds every new audio call from this process.
    private let micControlQueue: DispatchQueue
    private let systemQueue: DispatchQueue
    private let tapQueue: DispatchQueue
    private let micQueue: DispatchQueue
    private let mixerQueue: DispatchQueue

    // Owned by controlQueue
    private var isolationEnabled: Bool
    private var isolationMode: UInt8
    private var isolationTargets: [String]
    private var desiredMicDeviceId: String?
    private var micSession: AVCaptureSession?
    private var micOutput: AVCaptureAudioDataOutput?
    private var systemMonitorTimer: DispatchSourceTimer?
    private var systemMonitorIntervalSec: Int = 0
    private var usingPrimaryBridge = false

    // CoreAudio Process Tap state (macOS 14.2+, owned by controlQueue)
    private var activeTapID: AudioObjectID = kAudioObjectUnknown
    private var activeAggregateID: AudioObjectID = kAudioObjectUnknown
    private var activeIOProcID: AudioDeviceIOProcID?
    private var tapResampler: KagePcmResampler?
    private var tapScratch: [Float] = []
    private var activeTapProcessIDs: [AudioObjectID] = []
    private var activeTapMode: UInt8 = 255
    private var processTapBlocked = false
    private var reportedIsolationError = false
    // Guarded by callbackLock.
    private var tapStartPending = false
    // Owned by mixerQueue: when system audio last arrived, and when silence last replaced it.
    private var systemArrivedHns: Int64 = 0
    private var silenceFedHns: Int64 = 0

    // Auxiliary 2x2 1fps SCStream state (macOS 13.0-14.1 or router-exclusion, owned by controlQueue)
    private var auxStream: SCStream?
    private var activeAuxPids: [pid_t] = []
    private var activeAuxExtraPids: Set<pid_t> = []
    private var activeAuxMode: UInt8 = 255

    // Owned by systemQueue / micQueue respectively
    private var sysResampler: KagePcmResampler?
    private var sysScratch: [Float] = []
    private var micResampler: KagePcmResampler?
    private var micScratch: [Float] = []

    // Owned by mixerQueue
    private var gameGain: Float
    private var micGain: Float
    private var sysPending: [Float] = []
    private var micPending: [Float] = []
    private var mixedPending: [Float] = []
    private var encodeScratch: [Float] = [Float](repeating: 0, count: kAacFrameSize * Int(kTargetChannels))
    private var sysLive = false
    private var micLive = false
    private var mainEncoder: KageAacEncoder?
    private var micEncoder: KageAacEncoder?
    private var mainPtsAnchorHns: Int64 = 0
    private var mainEmittedFrames: Int64 = 0
    private var micPtsAnchorHns: Int64 = 0
    private var micEmittedFrames: Int64 = 0
    private var driftTick: UInt32 = 0
    private var smoothedDriftTenthsMs: Double = 0.0
    private var mixerTimer: DispatchSourceTimer?

    init?(
        system: Bool,
        mic: Bool,
        separateTracks: Bool,
        gameGain: UInt32,
        micGain: UInt32,
        micDeviceId: String?,
        isolationEnabled: Bool,
        isolationMode: UInt8,
        isolationTargets: [String],
        performanceMode: Bool,
        ctx: UnsafeMutableRawPointer?,
        onPacket: KageAudioPacketCb?,
        pcmHook: KageAudioPcmHook?,
        onError: KageAudioErrorCb?,
        onDrift: KageAudioDriftCb?,
        outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
    ) {
        guard let mainEnc = KageAacEncoder() else {
            outErr?.pointee = makeCString("AudioToolbox AAC encoder unavailable")
            return nil
        }
        let split = separateTracks && system && mic
        let secondaryEnc: KageAacEncoder?
        if split {
            guard let enc = KageAacEncoder() else {
                mainEnc.dispose()
                outErr?.pointee = makeCString("AudioToolbox secondary AAC encoder unavailable")
                return nil
            }
            secondaryEnc = enc
        } else {
            secondaryEnc = nil
        }

        let audioQos: DispatchQoS = performanceMode ? .default : .userInitiated
        self.systemEnabled = system
        self.micEnabled = mic
        self.splitTracks = split
        self.performanceMode = performanceMode
        self.ctx = ctx
        self.onPacket = onPacket
        self.pcmHook = pcmHook
        self.onError = onError
        self.onDrift = onDrift

        self.controlQueue = DispatchQueue(label: "com.kage.audio.control", qos: .utility)
        self.micControlQueue = DispatchQueue(label: "com.kage.audio.mic-control", qos: .utility)
        self.systemQueue = DispatchQueue(label: "com.kage.audio.system", qos: audioQos)
        self.tapQueue = DispatchQueue(label: "com.kage.audio.tap", qos: audioQos)
        self.micQueue = DispatchQueue(label: "com.kage.audio.mic", qos: audioQos)
        self.mixerQueue = DispatchQueue(label: "com.kage.audio.mixer", qos: audioQos)

        self.isolationEnabled = isolationEnabled
        self.isolationMode = isolationMode
        self.isolationTargets = isolationTargets
        self.desiredMicDeviceId = micDeviceId
        self.gameGain = Float(min(1000, gameGain)) * 0.001
        self.micGain = Float(min(1000, micGain)) * 0.001
        self.mainEncoder = mainEnc
        self.micEncoder = secondaryEnc
        let now = nowUptimeHns()
        self.mainPtsAnchorHns = now
        self.micPtsAnchorHns = now

        super.init()
    }

    func start() {
        let timer = DispatchSource.makeTimerSource(queue: mixerQueue)
        timer.schedule(deadline: .now() + .milliseconds(20), repeating: .milliseconds(20))
        timer.setEventHandler { [weak self] in
            self?.drainMixer()
        }
        mixerQueue.async { [weak self] in
            self?.mixerTimer = timer
            timer.resume()
        }

        let micStart = DispatchGroup()
        micControlQueue.async(group: micStart) { [weak self] in
            guard let self = self, !self.isStopped(), self.micEnabled else { return }
            self.startMicrophoneCaptureLocked()
        }
        controlQueue.async { [weak self] in
            _ = micStart.wait(timeout: .now() + 3)
            guard let self = self, !self.isStopped(), self.systemEnabled else { return }
            self.applySystemCaptureStateLocked(forceRebuild: true)
            self.startSystemMonitorTimerIfNeeded()
        }
    }

    func updateGains(gameGain: UInt32, micGain: UInt32) {
        let gg = Float(min(1000, gameGain)) * 0.001
        let mg = Float(min(1000, micGain)) * 0.001
        mixerQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.gameGain = gg
            self.micGain = mg
        }
    }

    func updateMicDevice(_ deviceId: String?) {
        micControlQueue.async { [weak self] in
            guard let self = self, !self.isStopped(), self.micEnabled else { return }
            if self.desiredMicDeviceId == deviceId && self.micSession != nil {
                return
            }
            self.desiredMicDeviceId = deviceId
            self.stopMicrophoneCaptureLocked()
            self.micQueue.async { [weak self] in
                self?.micResampler?.reset()
                _ = self?.runPcmHook(source: 1, [])
            }
            self.mixerQueue.async { [weak self] in
                self?.micPending.removeAll(keepingCapacity: true)
            }
            self.startMicrophoneCaptureLocked()
        }
    }

    func updateIsolation(enabled: Bool, mode: UInt8, targets: [String]) {
        controlQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.isolationEnabled = enabled
            self.isolationMode = mode
            self.isolationTargets = targets
            self.reportedIsolationError = false
            self.mixerQueue.async { [weak self] in
                self?.sysPending.removeAll(keepingCapacity: true)
            }
            if !self.systemEnabled {
                return
            }
            self.startSystemMonitorTimerIfNeeded()
            self.applySystemCaptureStateLocked(forceRebuild: true)
        }
    }

    func stop() {
        callbackLock.lock()
        let wasStopped = stopped
        stopped = true
        systemSourceGen &+= 1
        auxGenByStream.removeAll()
        callbackLock.unlock()
        if wasStopped {
            return
        }

        KageVideoAudioBridge.shared.configureSystemAudio(enabled: false, handler: nil)

        micControlQueue.sync {
            self.stopMicrophoneCaptureLocked()
        }
        // Bounded: a tap start still waiting on its permission dialog would hold this queue until
        // the user answers. The teardown stays queued and runs once that call returns.
        let systemTeardown = DispatchGroup()
        controlQueue.async(group: systemTeardown) {
            self.systemMonitorTimer?.cancel()
            self.systemMonitorTimer = nil
            self.systemMonitorIntervalSec = 0
            self.usingPrimaryBridge = false
            self.stopCoreAudioTapLocked()
            self.stopAuxiliaryStreamLocked()
        }
        if systemTeardown.wait(timeout: .now() + 2) == .success {
            // A start that was already running may have switched the bridge back on.
            KageVideoAudioBridge.shared.configureSystemAudio(enabled: false, handler: nil)
        }

        systemQueue.sync {
            self.sysResampler?.dispose()
            self.sysResampler = nil
            self.sysScratch.removeAll()
        }
        tapQueue.sync {
            self.tapResampler?.dispose()
            self.tapResampler = nil
            self.tapScratch.removeAll()
        }
        micQueue.sync {
            self.micResampler?.dispose()
            self.micResampler = nil
            self.micScratch.removeAll()
        }
        mixerQueue.sync {
            self.mixerTimer?.cancel()
            self.mixerTimer = nil
            self.mainEncoder?.dispose()
            self.mainEncoder = nil
            self.micEncoder?.dispose()
            self.micEncoder = nil
            self.sysPending.removeAll()
            self.micPending.removeAll()
            self.mixedPending.removeAll()
        }

        callbackLock.lock()
        ctx = nil
        onPacket = nil
        onError = nil
        onDrift = nil
        callbackLock.unlock()
    }

    private func isStopped() -> Bool {
        callbackLock.lock()
        let s = stopped
        callbackLock.unlock()
        return s
    }

    private func bumpSystemSourceGen() -> UInt64 {
        callbackLock.lock()
        systemSourceGen &+= 1
        let gen = systemSourceGen
        callbackLock.unlock()
        return gen
    }

    private func currentSystemSourceGen() -> UInt64 {
        callbackLock.lock()
        let gen = systemSourceGen
        callbackLock.unlock()
        return gen
    }

    private func registerAuxStream(_ stream: SCStream, gen: UInt64) {
        callbackLock.lock()
        auxGenByStream[ObjectIdentifier(stream)] = gen
        callbackLock.unlock()
    }

    private func unregisterAuxStream(_ stream: SCStream) {
        callbackLock.lock()
        auxGenByStream.removeValue(forKey: ObjectIdentifier(stream))
        callbackLock.unlock()
    }

    private func auxStreamGeneration(for stream: SCStream) -> UInt64? {
        callbackLock.lock()
        let gen = auxGenByStream[ObjectIdentifier(stream)]
        callbackLock.unlock()
        return gen
    }

    private func emitPacket(track: UInt8, data: Data, ptsHns: Int64, durationHns: Int64) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onPacket else { return }
        data.withUnsafeBytes { rawBuf in
            let ptr = rawBuf.bindMemory(to: UInt8.self).baseAddress
            cb(ctx, track, ptr, data.count, ptsHns, durationHns)
        }
    }

    private func emitError(_ message: String) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onError else { return }
        message.withCString { cStr in
            cb(ctx, cStr)
        }
    }

    /// Creating or starting a tap returns only after the user answers the permission dialog.
    private func setTapStartPending(_ pending: Bool) {
        callbackLock.lock()
        tapStartPending = pending
        callbackLock.unlock()
        guard pending else { return }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 2) { [weak self] in
            guard let self = self else { return }
            self.callbackLock.lock()
            let waiting = self.tapStartPending
            self.callbackLock.unlock()
            if waiting {
                self.emitError("Waiting for permission: allow KAGE to record system audio in the macOS dialog, or in System Settings > Privacy & Security > Screen & System Audio Recording. Until then clips have no app audio.")
                self.controlQueue.async { [weak self] in self?.emitError("") }
            }
        }
    }

    private func emitDrift(_ driftTenthsMs: Int32) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onDrift else { return }
        cb(ctx, driftTenthsMs)
    }

    // MARK: - System Audio & Per-App Isolation (controlQueue)

    private func startSystemMonitorTimerIfNeeded() {
        guard systemEnabled else {
            systemMonitorTimer?.cancel()
            systemMonitorTimer = nil
            systemMonitorIntervalSec = 0
            return
        }
        let wantSec = isolationEnabled ? 2 : 3
        if systemMonitorTimer != nil && systemMonitorIntervalSec == wantSec {
            return
        }
        systemMonitorTimer?.cancel()
        systemMonitorTimer = nil

        let timer = DispatchSource.makeTimerSource(queue: controlQueue)
        timer.schedule(deadline: .now() + .seconds(wantSec), repeating: .seconds(wantSec))
        timer.setEventHandler { [weak self] in
            guard let self = self, !self.isStopped(), self.systemEnabled else {
                return
            }
            self.applySystemCaptureStateLocked(forceRebuild: false)
        }
        systemMonitorIntervalSec = wantSec
        systemMonitorTimer = timer
        timer.resume()
    }

    private func applySystemCaptureStateLocked(forceRebuild: Bool) {
        if !systemEnabled || isStopped() {
            usingPrimaryBridge = false
            _ = bumpSystemSourceGen()
            KageVideoAudioBridge.shared.configureSystemAudio(enabled: false, handler: nil)
            stopCoreAudioTapLocked()
            stopAuxiliaryStreamLocked()
            setSystemLive(false)
            return
        }

        let routerPids = detectRunningAudioRouterPids()

        if !isolationEnabled {
            if routerPids.isEmpty {
                if !forceRebuild && usingPrimaryBridge
                    && activeTapID == kAudioObjectUnknown && auxStream == nil {
                    setSystemLive(true)
                    return
                }
                stopCoreAudioTapLocked()
                stopAuxiliaryStreamLocked()
                if isStopped() { return }
                let gen = bumpSystemSourceGen()
                usingPrimaryBridge = true
                KageVideoAudioBridge.shared.configureSystemAudio(enabled: true) { [weak self] sb in
                    self?.handlePrimarySystemSampleBuffer(sb, sourceGen: gen)
                }
                setSystemLive(true)
                return
            }

            // An active macOS process-tap or virtual audio router (e.g. Vorssaint, SoundSource,
            // eqMac) was detected: exclude its re-emitted output from audio capture so SCStream
            // does not double-record app audio while keeping the primary video SCStream unfiltered.
            usingPrimaryBridge = false
            KageVideoAudioBridge.shared.configureSystemAudio(enabled: false, handler: nil)

            if configureAuxiliarySCStreamLocked(
                forceRebuild: forceRebuild,
                effectiveMode: 1,
                extraExcludedPids: routerPids,
                requireAllExtraMatched: true
            ) {
                stopCoreAudioTapLocked()
                return
            }

            stopAuxiliaryStreamLocked()
            if #available(macOS 14.2, *), !processTapBlocked {
                if configureCoreAudioProcessTapLocked(
                    forceRebuild: forceRebuild,
                    effectiveMode: 1,
                    extraExcludedPids: routerPids
                ) {
                    return
                }
            }

            stopCoreAudioTapLocked()
            _ = configureAuxiliarySCStreamLocked(
                forceRebuild: forceRebuild,
                effectiveMode: 1,
                extraExcludedPids: routerPids,
                requireAllExtraMatched: false
            )
            return
        }

        // Per-app isolation active: keep primary video SCStream visually unfiltered and silent.
        usingPrimaryBridge = false
        KageVideoAudioBridge.shared.configureSystemAudio(enabled: false, handler: nil)
        let extraExcludes: Set<pid_t> = (isolationMode == 1) ? routerPids : []

        if #available(macOS 14.2, *), !processTapBlocked {
            stopAuxiliaryStreamLocked()
            if configureCoreAudioProcessTapLocked(
                forceRebuild: forceRebuild,
                effectiveMode: isolationMode,
                extraExcludedPids: extraExcludes
            ) {
                return
            }
        }

        stopCoreAudioTapLocked()
        _ = configureAuxiliarySCStreamLocked(
            forceRebuild: forceRebuild,
            effectiveMode: isolationMode,
            extraExcludedPids: extraExcludes,
            requireAllExtraMatched: false
        )
    }

    @available(macOS 14.2, *)
    private func configureCoreAudioProcessTapLocked(
        forceRebuild: Bool,
        effectiveMode: UInt8,
        extraExcludedPids: Set<pid_t>
    ) -> Bool {
        let caProcs = queryCoreAudioProcesses()
        let targetsSet = isolationEnabled ? Set(isolationTargets) : Set<String>()
        let ownPid = getpid()

        var matchedObjIDs: [AudioObjectID] = []
        var ownObjID: AudioObjectID?
        for proc in caProcs {
            if proc.pid == ownPid {
                ownObjID = proc.objectID
                continue
            }
            let targetMatch = !targetsSet.isEmpty
                && processChainMatchesTargets(pid: proc.pid, targets: targetsSet, bundleIdHint: proc.bundleId)
            let extraExcludeMatch = effectiveMode == 1 && extraExcludedPids.contains(proc.pid)
            if targetMatch || extraExcludeMatch {
                matchedObjIDs.append(proc.objectID)
            }
        }
        matchedObjIDs.sort()

        if effectiveMode == 0 && matchedObjIDs.isEmpty {
            // Include mode with 0 matching target audio processes: keep system audio silent.
            _ = bumpSystemSourceGen()
            stopCoreAudioTapLocked()
            activeTapProcessIDs = []
            activeTapMode = effectiveMode
            setSystemLive(false)
            return true
        }

        let tapObjIDs: [AudioObjectID]
        if effectiveMode == 0 {
            tapObjIDs = matchedObjIDs
        } else {
            var excludes = matchedObjIDs
            if let own = ownObjID, !excludes.contains(own) {
                excludes.append(own)
            }
            excludes.sort()
            tapObjIDs = excludes
        }

        if !forceRebuild && activeTapID != kAudioObjectUnknown
            && activeTapMode == effectiveMode
            && activeTapProcessIDs == tapObjIDs {
            setSystemLive(true)
            return true
        }

        stopCoreAudioTapLocked()

        let desc: CATapDescription
        if effectiveMode == 0 {
            desc = CATapDescription(stereoMixdownOfProcesses: tapObjIDs)
        } else {
            desc = CATapDescription(stereoGlobalTapButExcludeProcesses: tapObjIDs)
        }
        desc.name = "KAGE Isolated Audio Tap"
        desc.isPrivate = true
        desc.muteBehavior = .unmuted

        var tapID: AudioObjectID = kAudioObjectUnknown
        let tapStatus = AudioHardwareCreateProcessTap(desc, &tapID)
        guard tapStatus == noErr, tapID != kAudioObjectUnknown else {
            processTapBlocked = true
            return false
        }

        var tapUIDString = desc.uuid.uuidString
        var uidRef: Unmanaged<CFString>?
        var uidSize = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        var uidAddr = AudioObjectPropertyAddress(
            mSelector: kAudioTapPropertyUID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        if AudioObjectGetPropertyData(tapID, &uidAddr, 0, nil, &uidSize, &uidRef) == noErr,
           let cfUid = uidRef?.takeRetainedValue() {
            tapUIDString = cfUid as String
        }

        var tapAsbd = AudioStreamBasicDescription()
        var fmtSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        var fmtAddr = AudioObjectPropertyAddress(
            mSelector: kAudioTapPropertyFormat,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        _ = AudioObjectGetPropertyData(tapID, &fmtAddr, 0, nil, &fmtSize, &tapAsbd)

        let aggDict: [String: Any] = [
            kAudioAggregateDeviceNameKey: "KAGE Isolated Audio Aggregate",
            kAudioAggregateDeviceUIDKey: UUID().uuidString,
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceIsStackedKey: false,
            kAudioAggregateDeviceTapAutoStartKey: true,
            kAudioAggregateDeviceTapListKey: [[
                kAudioSubTapUIDKey: tapUIDString,
                kAudioSubTapDriftCompensationKey: true
            ]]
        ]

        var aggID: AudioObjectID = kAudioObjectUnknown
        let aggStatus = AudioHardwareCreateAggregateDevice(aggDict as CFDictionary, &aggID)
        guard aggStatus == noErr, aggID != kAudioObjectUnknown else {
            AudioHardwareDestroyProcessTap(tapID)
            processTapBlocked = true
            return false
        }

        var streamAsbd = tapAsbd
        var streamFmtSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        var streamFmtAddr = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyStreamFormat,
            mScope: kAudioObjectPropertyScopeInput,
            mElement: kAudioObjectPropertyElementMain
        )
        _ = AudioObjectGetPropertyData(aggID, &streamFmtAddr, 0, nil, &streamFmtSize, &streamAsbd)
        if streamAsbd.mSampleRate <= 0 {
            streamAsbd = AudioStreamBasicDescription(
                mSampleRate: kTargetSampleRate,
                mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
                mBytesPerPacket: 8,
                mFramesPerPacket: 1,
                mBytesPerFrame: 8,
                mChannelsPerFrame: 2,
                mBitsPerChannel: 32,
                mReserved: 0
            )
        }
        setTapStartPending(true)
        defer { setTapStartPending(false) }
        let tapGen = bumpSystemSourceGen()
        var ioProcID: AudioDeviceIOProcID?
        let ioStatus = AudioDeviceCreateIOProcIDWithBlock(&ioProcID, aggID, tapQueue) {
            [weak self, fmt = streamAsbd] _, inInputData, _, _, _ in
            guard let self = self,
                  !self.isStopped(),
                  tapGen == self.currentSystemSourceGen() else {
                return
            }
            let ablMutable = UnsafeMutablePointer(mutating: inInputData)
            let buffers = UnsafeMutableAudioBufferListPointer(ablMutable)
            guard let first = buffers.first, first.mDataByteSize > 0 else { return }
            let bytesPerFrame = Int(fmt.mBytesPerFrame)
            let frameCount = bytesPerFrame > 0
                ? Int(first.mDataByteSize) / bytesPerFrame
                : Int(first.mDataByteSize) / max(4, Int(fmt.mChannelsPerFrame) * 4)
            guard frameCount > 0 else { return }

            var out48k: [Float] = []
            out48k.reserveCapacity(frameCount * 2)
            extractAndResampleAudioBufferList(
                ablPtr: ablMutable,
                asbd: fmt,
                frameCount: frameCount,
                resampler: &self.tapResampler,
                scratchStereo: &self.tapScratch,
                out48k: &out48k
            )
            if !out48k.isEmpty {
                self.enqueueSystem48kSamples(out48k, sourceGen: tapGen)
            }
        }

        guard ioStatus == noErr, let procID = ioProcID else {
            AudioHardwareDestroyAggregateDevice(aggID)
            AudioHardwareDestroyProcessTap(tapID)
            processTapBlocked = true
            return false
        }

        let startStatus = AudioDeviceStart(aggID, procID)
        guard startStatus == noErr else {
            AudioDeviceDestroyIOProcID(aggID, procID)
            AudioHardwareDestroyAggregateDevice(aggID)
            AudioHardwareDestroyProcessTap(tapID)
            processTapBlocked = true
            return false
        }

        activeTapID = tapID
        activeAggregateID = aggID
        activeIOProcID = procID
        activeTapProcessIDs = tapObjIDs
        activeTapMode = effectiveMode
        reportedIsolationError = false
        setSystemLive(true)
        return true
    }

    private func stopCoreAudioTapLocked() {
        let procID = activeIOProcID
        let aggID = activeAggregateID
        let tapID = activeTapID
        activeIOProcID = nil
        activeAggregateID = kAudioObjectUnknown
        activeTapID = kAudioObjectUnknown
        activeTapProcessIDs = []

        if aggID != kAudioObjectUnknown, let procID = procID {
            _ = AudioDeviceStop(aggID, procID)
            _ = AudioDeviceDestroyIOProcID(aggID, procID)
        }
        if aggID != kAudioObjectUnknown {
            _ = AudioHardwareDestroyAggregateDevice(aggID)
        }
        if tapID != kAudioObjectUnknown {
            if #available(macOS 14.2, *) {
                _ = AudioHardwareDestroyProcessTap(tapID)
            }
        }
    }

    @discardableResult
    private func configureAuxiliarySCStreamLocked(
        forceRebuild: Bool,
        effectiveMode: UInt8,
        extraExcludedPids: Set<pid_t>,
        requireAllExtraMatched: Bool
    ) -> Bool {
        if !forceRebuild && !isolationEnabled && auxStream != nil
            && activeAuxMode == effectiveMode && !extraExcludedPids.isEmpty
            && activeAuxExtraPids == extraExcludedPids {
            setSystemLive(true)
            return true
        }

        guard CGPreflightScreenCaptureAccess() else {
            stopAuxiliaryStreamLocked()
            if isolationEnabled && !reportedIsolationError {
                reportedIsolationError = true
                emitError("Per-app audio isolation requires Screen Recording or System Audio Recording permission.")
            }
            setSystemLive(false)
            return false
        }

        let contentSem = DispatchSemaphore(value: 0)
        var shareable: SCShareableContent?
        var contentErr: Error?
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) { content, err in
            shareable = content
            contentErr = err
            contentSem.signal()
        }
        if contentSem.wait(timeout: .now() + 3.0) == .timedOut || contentErr != nil {
            stopAuxiliaryStreamLocked()
            if isolationEnabled, let err = contentErr {
                emitError("Per-app audio stream unavailable: \(err.localizedDescription)")
            }
            setSystemLive(false)
            return false
        }
        guard let content = shareable,
              let scDisplay = content.displays.first(where: { $0.displayID == CGMainDisplayID() }) ?? content.displays.first else {
            stopAuxiliaryStreamLocked()
            setSystemLive(false)
            return false
        }

        let targetsSet = isolationEnabled ? Set(isolationTargets) : Set<String>()
        let ownPid = getpid()
        let matchedApps = content.applications.filter { app in
            if app.processID == ownPid {
                return false
            }
            if effectiveMode == 1 && extraExcludedPids.contains(app.processID) {
                return true
            }
            guard !targetsSet.isEmpty else {
                return false
            }
            return processChainMatchesTargets(
                pid: app.processID,
                targets: targetsSet,
                bundleIdHint: app.bundleIdentifier
            )
        }
        let matchedPids = matchedApps.map { $0.processID }.sorted()

        if requireAllExtraMatched && !extraExcludedPids.isEmpty {
            let matchedSet = Set(matchedPids)
            if !extraExcludedPids.isSubset(of: matchedSet) {
                return false
            }
        }

        if effectiveMode == 0 && matchedApps.isEmpty {
            _ = bumpSystemSourceGen()
            stopAuxiliaryStreamLocked()
            activeAuxPids = []
            activeAuxExtraPids = []
            activeAuxMode = effectiveMode
            setSystemLive(false)
            return true
        }

        if !forceRebuild && auxStream != nil && activeAuxMode == effectiveMode && activeAuxPids == matchedPids {
            activeAuxExtraPids = extraExcludedPids
            setSystemLive(true)
            return true
        }

        let filter: SCContentFilter
        if effectiveMode == 0 {
            filter = SCContentFilter(display: scDisplay, including: matchedApps, exceptingWindows: [])
        } else {
            filter = SCContentFilter(display: scDisplay, excludingApplications: matchedApps, exceptingWindows: [])
        }

        if let existing = auxStream {
            if #available(macOS 14.0, *) {
                let updSem = DispatchSemaphore(value: 0)
                var updErr: Error?
                existing.updateContentFilter(filter) { err in
                    updErr = err
                    updSem.signal()
                }
                if updSem.wait(timeout: .now() + 2.0) != .timedOut && updErr == nil {
                    activeAuxPids = matchedPids
                    activeAuxExtraPids = extraExcludedPids
                    activeAuxMode = effectiveMode
                    setSystemLive(true)
                    return true
                }
            }
            stopAuxiliaryStreamLocked()
        }

        let config = SCStreamConfiguration()
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.queueDepth = 2
        config.showsCursor = false
        config.capturesAudio = true
        config.excludesCurrentProcessAudio = true
        config.sampleRate = Int(kTargetSampleRateU32)
        config.channelCount = Int(kTargetChannels)

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        let streamGen = bumpSystemSourceGen()
        registerAuxStream(stream, gen: streamGen)
        do {
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: systemQueue)
            try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: systemQueue)
        } catch {
            unregisterAuxStream(stream)
            try? stream.removeStreamOutput(self, type: .screen)
            try? stream.removeStreamOutput(self, type: .audio)
            emitError("Failed to attach isolated audio stream: \(error.localizedDescription)")
            setSystemLive(false)
            return false
        }

        let startSem = DispatchSemaphore(value: 0)
        var startErr: Error?
        stream.startCapture { err in
            startErr = err
            startSem.signal()
        }
        if startSem.wait(timeout: .now() + 4.0) == .timedOut || startErr != nil {
            unregisterAuxStream(stream)
            try? stream.removeStreamOutput(self, type: .screen)
            try? stream.removeStreamOutput(self, type: .audio)
            if let err = startErr {
                emitError("Isolated audio stream start failed: \(err.localizedDescription)")
            }
            setSystemLive(false)
            return false
        }

        auxStream = stream
        activeAuxPids = matchedPids
        activeAuxExtraPids = extraExcludedPids
        activeAuxMode = effectiveMode
        setSystemLive(true)
        return true
    }

    private func stopAuxiliaryStreamLocked() {
        guard let stream = auxStream else { return }
        auxStream = nil
        activeAuxPids = []
        activeAuxExtraPids = []
        unregisterAuxStream(stream)

        let stopSem = DispatchSemaphore(value: 0)
        stream.stopCapture { _ in
            stopSem.signal()
        }
        _ = stopSem.wait(timeout: .now() + 2.0)
        try? stream.removeStreamOutput(self, type: .screen)
        try? stream.removeStreamOutput(self, type: .audio)
    }

    // MARK: - Microphone Capture (micControlQueue)

    private func startMicrophoneCaptureLocked() {
        if isStopped() || !micEnabled {
            return
        }
        let status = AVCaptureDevice.authorizationStatus(for: .audio)
        switch status {
        case .authorized:
            setupAndStartAvCaptureMicLocked()
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
                guard let self = self else { return }
                self.micControlQueue.async { [weak self] in
                    guard let self = self, !self.isStopped(), self.micEnabled else { return }
                    if granted {
                        self.setupAndStartAvCaptureMicLocked()
                    } else {
                        self.setMicLive(false)
                        self.emitError("Microphone permission denied. Grant Microphone access to KAGE in System Settings > Privacy & Security > Microphone.")
                    }
                }
            }
        case .denied, .restricted:
            setMicLive(false)
            emitError("Microphone permission denied. Grant Microphone access to KAGE in System Settings > Privacy & Security > Microphone.")
        @unknown default:
            setMicLive(false)
            emitError("Microphone permission unavailable.")
        }
    }

    private func resolveMicDeviceLocked() -> AVCaptureDevice? {
        if let req = desiredMicDeviceId, !req.isEmpty, req != "default" {
            if let exact = AVCaptureDevice(uniqueID: req), exact.hasMediaType(.audio) {
                return exact
            }
        }
        return AVCaptureDevice.default(for: .audio)
    }

    private func setupAndStartAvCaptureMicLocked() {
        stopMicrophoneCaptureLocked()
        guard let device = resolveMicDeviceLocked() else {
            setMicLive(false)
            emitError("No microphone input device available.")
            return
        }

        let session = AVCaptureSession()
        session.beginConfiguration()
        do {
            let input = try AVCaptureDeviceInput(device: device)
            guard session.canAddInput(input) else {
                session.commitConfiguration()
                setMicLive(false)
                emitError("Unable to add microphone input '\(device.localizedName)'.")
                return
            }
            session.addInput(input)
        } catch {
            session.commitConfiguration()
            setMicLive(false)
            emitError("Microphone open failed: \(error.localizedDescription)")
            return
        }

        let output = AVCaptureAudioDataOutput()
        output.setSampleBufferDelegate(self, queue: micQueue)
        guard session.canAddOutput(output) else {
            session.commitConfiguration()
            setMicLive(false)
            emitError("Unable to configure microphone audio output.")
            return
        }
        session.addOutput(output)
        session.commitConfiguration()

        session.startRunning()
        if !session.isRunning {
            setMicLive(false)
            emitError("Microphone capture session failed to start.")
            return
        }

        micSession = session
        micOutput = output
        setMicLive(true)
    }

    private func stopMicrophoneCaptureLocked() {
        micOutput?.setSampleBufferDelegate(nil, queue: nil)
        micOutput = nil
        if let session = micSession {
            if session.isRunning {
                session.stopRunning()
            }
            micSession = nil
        }
        setMicLive(false)
    }

    // MARK: - Incoming Sample Buffers

    private func handlePrimarySystemSampleBuffer(_ sampleBuffer: CMSampleBuffer, sourceGen: UInt64) {
        if isStopped() || sourceGen != currentSystemSourceGen() { return }
        systemQueue.async { [weak self] in
            guard let self = self,
                  !self.isStopped(),
                  sourceGen == self.currentSystemSourceGen() else {
                return
            }
            if let samples = extractSampleBufferTo48kStereo(
                sampleBuffer,
                resampler: &self.sysResampler,
                scratchStereo: &self.sysScratch
            ) {
                self.enqueueSystem48kSamples(samples, sourceGen: sourceGen)
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio, !isStopped() else { return }
        guard let sourceGen = auxStreamGeneration(for: stream),
              sourceGen == currentSystemSourceGen() else {
            return
        }
        if let samples = extractSampleBufferTo48kStereo(
            sampleBuffer,
            resampler: &sysResampler,
            scratchStereo: &sysScratch
        ) {
            enqueueSystem48kSamples(samples, sourceGen: sourceGen)
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        if isStopped() { return }
        if isolationEnabled {
            emitError("Isolated audio stream stopped: \(error.localizedDescription)")
        }
        controlQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.stopAuxiliaryStreamLocked()
            self.setSystemLive(false)
        }
    }

    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        if isStopped() { return }
        if let samples = extractSampleBufferTo48kStereo(
            sampleBuffer,
            resampler: &micResampler,
            scratchStereo: &micScratch
        ) {
            enqueueMic48kSamples(samples)
        }
    }

    // MARK: - Mixer & AAC Encoding (mixerQueue)

    private func setSystemLive(_ live: Bool) {
        mixerQueue.async { [weak self] in
            self?.sysLive = live
        }
    }

    private func setMicLive(_ live: Bool) {
        mixerQueue.async { [weak self] in
            self?.micLive = live
        }
    }

    /// Runs on the capture queue that produced `samples`. `stop()` drains those queues before
    /// `ctx` is released, so calling out without `callbackLock` is safe.
    private func runPcmHook(source: UInt8, _ samples: [Float]) -> [Float] {
        guard let hook = pcmHook else { return samples }
        callbackLock.lock()
        let ctx = stopped ? nil : self.ctx
        callbackLock.unlock()
        guard let ctx = ctx else { return [] }
        // The denoiser works in 10 ms blocks, so it can return one leftover block extra.
        let capacity = samples.count + 1920
        return [Float](unsafeUninitializedCapacity: capacity) { out, written in
            written = samples.withUnsafeBufferPointer {
                min(capacity, hook(ctx, source, $0.baseAddress, $0.count, out.baseAddress, capacity))
            }
        }
    }

    private func enqueueSystem48kSamples(_ captured: [Float], sourceGen: UInt64) {
        let samples = runPcmHook(source: 0, captured)
        mixerQueue.async { [weak self] in
            guard let self = self,
                  !self.isStopped(),
                  sourceGen == self.currentSystemSourceGen() else {
                return
            }
            self.systemArrivedHns = nowUptimeHns()
            self.sysPending.append(contentsOf: samples)
            self.drainMixer()
        }
    }

    private func enqueueMic48kSamples(_ captured: [Float]) {
        let samples = runPcmHook(source: 1, captured)
        mixerQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.micPending.append(contentsOf: samples)
            self.drainMixer()
        }
    }

    private func ptsForEmittedFrames(anchorHns: Int64, frameIndex: Int64) -> Int64 {
        return anchorHns + (frameIndex * Int64(kAacFrameSize) * 10_000_000) / Int64(kTargetSampleRateU32)
    }

    private func syncStreamClock(
        pending: inout [Float],
        anchorHns: inout Int64,
        emittedFrames: inout Int64,
        frameSamples: Int,
        frameDurationHns: Int64,
        padSilence: Bool
    ) {
        let nowHns = nowUptimeHns()
        let pendingSamples = Int64(pending.count / Int(kTargetChannels))
        let pendingHns = (pendingSamples * 10_000_000) / Int64(kTargetSampleRateU32)
        var virtualPts = ptsForEmittedFrames(anchorHns: anchorHns, frameIndex: emittedFrames) + pendingHns
        let silenceGraceHns = frameDurationHns * 4

        if nowHns > virtualPts + silenceGraceHns {
            if nowHns - virtualPts > 20_000_000 {
                anchorHns = nowHns
                emittedFrames = 0
                pending.removeAll(keepingCapacity: true)
            } else if padSilence {
                while nowHns > virtualPts + frameDurationHns && pending.count < frameSamples * 4 {
                    pending.append(contentsOf: repeatElement(Float(0.0), count: frameSamples))
                    virtualPts += frameDurationHns
                }
            }
        }

        let maxCap = frameSamples * 32
        if pending.count > maxCap {
            pending.removeFirst(pending.count - maxCap)
        }
    }

    /// Sounds KAGE plays enter a clip through the system audio hook. A process tap delivers
    /// nothing until another app makes a sound, or while its permission dialog is open, so feed
    /// silence through the hook in real time and those sounds are still recorded.
    private func feedSilenceWithoutSystemAudio() {
        let now = nowUptimeHns()
        guard systemEnabled, now - systemArrivedHns > 1_000_000 else {
            silenceFedHns = 0
            return
        }
        let elapsed = now - silenceFedHns
        if silenceFedHns == 0 || elapsed > 5_000_000 {
            silenceFedHns = now
            return
        }
        let frames = elapsed * Int64(kTargetSampleRateU32) / 10_000_000
        guard frames >= 480 else { return }
        silenceFedHns += frames * 10_000_000 / Int64(kTargetSampleRateU32)
        sysPending.append(contentsOf: runPcmHook(source: 0, [Float](repeating: 0, count: Int(frames) * 2)))
    }

    private func drainMixer() {
        if isStopped() { return }
        feedSilenceWithoutSystemAudio()
        let frameSamples = kAacFrameSize * Int(kTargetChannels)
        let frameDurationHns = (Int64(kAacFrameSize) * 10_000_000) / Int64(kTargetSampleRateU32)

        if splitTracks {
            var emittedMainDrift = false
            if let enc = mainEncoder {
                let gg = gameGain
                syncStreamClock(
                    pending: &sysPending,
                    anchorHns: &mainPtsAnchorHns,
                    emittedFrames: &mainEmittedFrames,
                    frameSamples: frameSamples,
                    frameDurationHns: frameDurationHns,
                    padSilence: true
                )
                while sysPending.count >= frameSamples {
                    for i in 0..<frameSamples {
                        encodeScratch[i] = max(-1.0, min(1.0, sysPending[i] * gg))
                    }
                    sysPending.removeFirst(frameSamples)
                    let pts = ptsForEmittedFrames(anchorHns: mainPtsAnchorHns, frameIndex: mainEmittedFrames)
                    mainEmittedFrames += 1
                    updateAndMaybeEmitDrift(emittedEndPtsHns: pts + frameDurationHns)
                    emittedMainDrift = true
                    if let pkt = enc.encode1024Frames(encodeScratch[0..<frameSamples]) {
                        emitPacket(track: 0, data: pkt, ptsHns: pts, durationHns: frameDurationHns)
                    }
                }
            }

            if let mEnc = micEncoder {
                let mg = micGain
                syncStreamClock(
                    pending: &micPending,
                    anchorHns: &micPtsAnchorHns,
                    emittedFrames: &micEmittedFrames,
                    frameSamples: frameSamples,
                    frameDurationHns: frameDurationHns,
                    padSilence: true
                )
                while micPending.count >= frameSamples {
                    for i in 0..<frameSamples {
                        encodeScratch[i] = max(-1.0, min(1.0, micPending[i] * mg))
                    }
                    micPending.removeFirst(frameSamples)
                    let pts = ptsForEmittedFrames(anchorHns: micPtsAnchorHns, frameIndex: micEmittedFrames)
                    micEmittedFrames += 1
                    if mainEncoder == nil && !emittedMainDrift {
                        updateAndMaybeEmitDrift(emittedEndPtsHns: pts + frameDurationHns)
                    }
                    if let pkt = mEnc.encode1024Frames(encodeScratch[0..<frameSamples]) {
                        emitPacket(track: 1, data: pkt, ptsHns: pts, durationHns: frameDurationHns)
                    }
                }
            }
            return
        }

        // Single-track mix path (TrackKind::Audio)
        let gg = gameGain
        let mg = micGain
        // Same formula as the Windows mixer in audio.rs: -3 dB while both sources are live.
        let bothActive = sysLive && gg > 0 && micLive && mg > 0
        let mixGain: Float = bothActive ? 0.707 : 1.0

        if systemEnabled && micEnabled {
            let common = min(sysPending.count, micPending.count)
            if common > 0 {
                mixedPending.reserveCapacity(mixedPending.count + common)
                for i in 0..<common {
                    mixedPending.append(clampSample((sysPending[i] * gg + micPending[i] * mg) * mixGain))
                }
                sysPending.removeFirst(common)
                micPending.removeFirst(common)
            }

            if sysPending.isEmpty {
                // System audio, or silence in its place, always flows, so give it time to arrive.
                if micPending.count >= frameSamples * 3 {
                    let take = ((micPending.count - frameSamples) / frameSamples) * frameSamples
                    if take > 0 {
                        mixedPending.reserveCapacity(mixedPending.count + take)
                        for i in 0..<take {
                            mixedPending.append(clampSample(micPending[i] * mg * mixGain))
                        }
                        micPending.removeFirst(take)
                    }
                }
            }

            if micPending.isEmpty {
                let threshold = micLive ? frameSamples * 3 : frameSamples
                if sysPending.count >= threshold {
                    let take = micLive
                        ? ((sysPending.count - frameSamples) / frameSamples) * frameSamples
                        : (sysPending.count / frameSamples) * frameSamples
                    if take > 0 {
                        mixedPending.reserveCapacity(mixedPending.count + take)
                        for i in 0..<take {
                            mixedPending.append(clampSample(sysPending[i] * gg * mixGain))
                        }
                        sysPending.removeFirst(take)
                    }
                }
            }
        } else if systemEnabled {
            if !sysPending.isEmpty {
                mixedPending.reserveCapacity(mixedPending.count + sysPending.count)
                for s in sysPending {
                    mixedPending.append(clampSample(s * gg))
                }
                sysPending.removeAll(keepingCapacity: true)
            }
        } else if micEnabled {
            if !micPending.isEmpty {
                mixedPending.reserveCapacity(mixedPending.count + micPending.count)
                for s in micPending {
                    mixedPending.append(clampSample(s * mg))
                }
                micPending.removeAll(keepingCapacity: true)
            }
        }

        if !systemEnabled && !micEnabled {
            return
        }

        syncStreamClock(
            pending: &mixedPending,
            anchorHns: &mainPtsAnchorHns,
            emittedFrames: &mainEmittedFrames,
            frameSamples: frameSamples,
            frameDurationHns: frameDurationHns,
            padSilence: true
        )

        if sysPending.count > frameSamples * 16 {
            sysPending.removeFirst(sysPending.count - frameSamples * 16)
        }
        if micPending.count > frameSamples * 16 {
            micPending.removeFirst(micPending.count - frameSamples * 16)
        }

        guard let enc = mainEncoder else { return }
        while mixedPending.count >= frameSamples {
            for i in 0..<frameSamples {
                encodeScratch[i] = mixedPending[i]
            }
            mixedPending.removeFirst(frameSamples)

            let pts = ptsForEmittedFrames(anchorHns: mainPtsAnchorHns, frameIndex: mainEmittedFrames)
            mainEmittedFrames += 1
            updateAndMaybeEmitDrift(emittedEndPtsHns: pts + frameDurationHns)

            if let pkt = enc.encode1024Frames(encodeScratch[0..<frameSamples]) {
                emitPacket(track: 0, data: pkt, ptsHns: pts, durationHns: frameDurationHns)
            }
        }
    }

    private func updateAndMaybeEmitDrift(emittedEndPtsHns: Int64) {
        driftTick = driftTick &+ 1
        guard driftTick % 20 == 0 else { return }
        let instantTenths = Double(nowUptimeHns() - emittedEndPtsHns) / 1000.0
        if driftTick == 20 {
            smoothedDriftTenthsMs = instantTenths
        } else {
            smoothedDriftTenthsMs = smoothedDriftTenthsMs * 0.8 + instantTenths * 0.2
        }
        let clamped = max(Double(Int32.min), min(Double(Int32.max), smoothedDriftTenthsMs.rounded()))
        emitDrift(Int32(clamped))
    }
}

// MARK: - @_cdecl FFI Exports

@_cdecl("kage_mac_enumerate_audio_devices_json")
public func kage_mac_enumerate_audio_devices_json() -> UnsafeMutablePointer<CChar>? {
    let deviceTypes: [AVCaptureDevice.DeviceType]
    if #available(macOS 14.0, *) {
        deviceTypes = [.microphone, .external]
    } else {
        deviceTypes = [.builtInMicrophone, .externalUnknown]
    }

    let discovery = AVCaptureDevice.DiscoverySession(
        deviceTypes: deviceTypes,
        mediaType: .audio,
        position: .unspecified
    )
    let defaultId = AVCaptureDevice.default(for: .audio)?.uniqueID
    var seenIds = Set<String>()
    var out: [KageAudioDeviceInfo] = []

    for dev in discovery.devices {
        if seenIds.insert(dev.uniqueID).inserted {
            out.append(KageAudioDeviceInfo(
                id: dev.uniqueID,
                name: dev.localizedName,
                isDefault: dev.uniqueID == defaultId
            ))
        }
    }
    if let defDev = AVCaptureDevice.default(for: .audio),
       seenIds.insert(defDev.uniqueID).inserted {
        out.insert(KageAudioDeviceInfo(
            id: defDev.uniqueID,
            name: defDev.localizedName,
            isDefault: true
        ), at: 0)
    }

    guard let data = try? JSONEncoder().encode(out),
          let json = String(data: data, encoding: .utf8) else {
        return strdup("[]")
    }
    return strdup(json)
}

@_cdecl("kage_mac_enumerate_audio_sessions_json")
public func kage_mac_enumerate_audio_sessions_json() -> UnsafeMutablePointer<CChar>? {
    let ownPid = getpid()
    var activeByRootPid: [pid_t: (active: Bool, hasSession: Bool)] = [:]

    if #available(macOS 14.2, *) {
        for proc in queryCoreAudioProcesses() where proc.pid != ownPid {
            let root = rootAppPid(for: proc.pid)
            let prev = activeByRootPid[root] ?? (false, false)
            activeByRootPid[root] = (prev.active || proc.isRunningOutput, true)
        }
    }

    var byExe: [String: KageAudioSessionAppInfo] = [:]

    func upsertApp(pid: pid_t, exeRaw: String, displayRaw: String) {
        guard pid > 0, pid != ownPid else { return }
        let exe = exeRaw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let display = displayRaw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !exe.isEmpty, !display.isEmpty else { return }
        let running = NSRunningApplication(processIdentifier: pid)
        if isNoiseMacProcess(exe: exe, bundleId: running?.bundleIdentifier) {
            return
        }
        let status = activeByRootPid[pid] ?? (false, false)
        if let existing = byExe[exe] {
            let mergedActive = existing.active || status.active
            let mergedSession = existing.hasAudioSession || status.hasSession
            let mergedPid = (status.active && !existing.active) ? UInt32(pid) : existing.pid
            byExe[exe] = KageAudioSessionAppInfo(
                pid: mergedPid,
                exe: exe,
                displayName: existing.displayName,
                active: mergedActive,
                hasAudioSession: mergedSession
            )
        } else {
            byExe[exe] = KageAudioSessionAppInfo(
                pid: UInt32(pid),
                exe: exe,
                displayName: display,
                active: status.active,
                hasAudioSession: status.hasSession
            )
        }
    }

    if CGPreflightScreenCaptureAccess() {
        let sem = DispatchSemaphore(value: 0)
        var found: SCShareableContent?
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) { content, _ in
            found = content
            sem.signal()
        }
        if sem.wait(timeout: .now() + 2.0) != .timedOut, let apps = found?.applications {
            for app in apps where app.processID != ownPid {
                let running = NSRunningApplication(processIdentifier: app.processID)
                let exe = running?.executableURL?.lastPathComponent ?? app.bundleIdentifier
                let display = running?.localizedName ?? app.applicationName
                upsertApp(pid: app.processID, exeRaw: exe, displayRaw: display)
            }
        }
    }

    for running in NSWorkspace.shared.runningApplications {
        let pid = running.processIdentifier
        if pid <= 0 || pid == ownPid { continue }
        let hasAudio = activeByRootPid[pid]?.hasSession ?? false
        if running.activationPolicy != .regular && !hasAudio {
            continue
        }
        let exe = running.executableURL?.lastPathComponent ?? running.bundleIdentifier ?? ""
        let display = running.localizedName ?? exe
        upsertApp(pid: pid, exeRaw: exe, displayRaw: display)
    }

    var sorted = Array(byExe.values)
    sorted.sort { a, b in
        if a.active != b.active {
            return a.active && !b.active
        }
        if a.hasAudioSession != b.hasAudioSession {
            return a.hasAudioSession && !b.hasAudioSession
        }
        return a.displayName.lowercased() < b.displayName.lowercased()
    }

    guard let data = try? JSONEncoder().encode(sorted),
          let json = String(data: data, encoding: .utf8) else {
        return strdup("[]")
    }
    return strdup(json)
}

@_cdecl("kage_mac_audio_start")
public func kage_mac_audio_start(
    _ system: Bool,
    _ mic: Bool,
    _ separateTracks: Bool,
    _ gameGain: UInt32,
    _ micGain: UInt32,
    _ micDeviceUtf8: UnsafePointer<CChar>?,
    _ isolationEnabled: Bool,
    _ isolationMode: UInt8,
    _ isolationTargetsJsonUtf8: UnsafePointer<CChar>?,
    _ performanceMode: Bool,
    _ ctx: UnsafeMutableRawPointer?,
    _ onPacket: KageAudioPacketCb?,
    _ pcmHook: KageAudioPcmHook?,
    _ onError: KageAudioErrorCb?,
    _ onDrift: KageAudioDriftCb?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    let micDev: String? = micDeviceUtf8.map { String(cString: $0) }
    var targets: [String] = []
    if let jsonPtr = isolationTargetsJsonUtf8,
       let jsonData = String(cString: jsonPtr).data(using: .utf8),
       let decoded = try? JSONDecoder().decode([String].self, from: jsonData) {
        targets = decoded
    }

    guard let session = KageAudioSession(
        system: system,
        mic: mic,
        separateTracks: separateTracks,
        gameGain: gameGain,
        micGain: micGain,
        micDeviceId: micDev,
        isolationEnabled: isolationEnabled,
        isolationMode: isolationMode,
        isolationTargets: targets,
        performanceMode: performanceMode,
        ctx: ctx,
        onPacket: onPacket,
        pcmHook: pcmHook,
        onError: onError,
        onDrift: onDrift,
        outErr: outErr
    ) else {
        return nil
    }

    session.start()
    return Unmanaged.passRetained(session).toOpaque()
}

@_cdecl("kage_mac_audio_update_gains")
public func kage_mac_audio_update_gains(
    _ handle: UnsafeMutableRawPointer?,
    _ gameGain: UInt32,
    _ micGain: UInt32
) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageAudioSession>.fromOpaque(handle).takeUnretainedValue()
    session.updateGains(gameGain: gameGain, micGain: micGain)
}

@_cdecl("kage_mac_audio_set_mic_device")
public func kage_mac_audio_set_mic_device(
    _ handle: UnsafeMutableRawPointer?,
    _ micDeviceUtf8: UnsafePointer<CChar>?
) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageAudioSession>.fromOpaque(handle).takeUnretainedValue()
    let devId = micDeviceUtf8.map { String(cString: $0) }
    session.updateMicDevice(devId)
}

@_cdecl("kage_mac_audio_update_isolation")
public func kage_mac_audio_update_isolation(
    _ handle: UnsafeMutableRawPointer?,
    _ enabled: Bool,
    _ mode: UInt8,
    _ targetsJsonUtf8: UnsafePointer<CChar>?
) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageAudioSession>.fromOpaque(handle).takeUnretainedValue()
    var targets: [String] = []
    if let jsonPtr = targetsJsonUtf8,
       let jsonData = String(cString: jsonPtr).data(using: .utf8),
       let decoded = try? JSONDecoder().decode([String].self, from: jsonData) {
        targets = decoded
    }
    session.updateIsolation(enabled: enabled, mode: mode, targets: targets)
}

@_cdecl("kage_mac_audio_stop")
public func kage_mac_audio_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageAudioSession>.fromOpaque(handle).takeRetainedValue()
    session.stop()
}

@_cdecl("kage_mac_audio_test_mix_and_aac")
public func kage_mac_audio_test_mix_and_aac(
    _ inRate: UInt32,
    _ inChannels: UInt32,
    _ sysAmp: Float,
    _ micAmp: Float,
    _ packetCount: UInt32,
    _ outPcmBytesPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outPcmBytesLen: UnsafeMutablePointer<Int>?,
    _ outAacBufPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outAacBufLen: UnsafeMutablePointer<Int>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    let rate = max(8_000, inRate)
    let channels = max(1, Int(inChannels))
    let targetPackets = max(1, Int(packetCount))
    let neededOutFrames = targetPackets * kAacFrameSize

    let inFrames = Int(ceil(Double(neededOutFrames + 256) * Double(rate) / kTargetSampleRate))
    var rawInSamples = [Float](repeating: 0, count: inFrames * channels)
    let twoPi = Float.pi * 2.0
    for f in 0..<inFrames {
        let phase = twoPi * 440.0 * Float(f) / Float(rate)
        let s = sinf(phase) * micAmp
        for ch in 0..<channels {
            rawInSamples[f * channels + ch] = s
        }
    }

    var mic48k: [Float] = []
    mic48k.reserveCapacity(neededOutFrames * 2 + 512)
    var scratch: [Float] = []
    var resampler: KagePcmResampler?
    defer { resampler?.dispose() }

    let byteCount = rawInSamples.count * MemoryLayout<Float>.size
    let asbd = AudioStreamBasicDescription(
        mSampleRate: Double(rate),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: UInt32(channels * 4),
        mFramesPerPacket: 1,
        mBytesPerFrame: UInt32(channels * 4),
        mChannelsPerFrame: UInt32(channels),
        mBitsPerChannel: 32,
        mReserved: 0
    )
    rawInSamples.withUnsafeMutableBytes { rawBuf in
        var abl = AudioBufferList(
            mNumberBuffers: 1,
            mBuffers: AudioBuffer(
                mNumberChannels: asbd.mChannelsPerFrame,
                mDataByteSize: UInt32(byteCount),
                mData: rawBuf.baseAddress
            )
        )
        extractAndResampleAudioBufferList(
            ablPtr: &abl,
            asbd: asbd,
            frameCount: inFrames,
            resampler: &resampler,
            scratchStereo: &scratch,
            out48k: &mic48k
        )
    }

    if mic48k.count < neededOutFrames * 2 {
        outErr?.pointee = makeCString("AudioConverter resampler produced insufficient frames (\(mic48k.count / 2) < \(neededOutFrames))")
        return false
    }

    var mixed = [Float]()
    mixed.reserveCapacity(neededOutFrames * 2)
    for f in 0..<neededOutFrames {
        let sysPhase = twoPi * 220.0 * Float(f) / Float(kTargetSampleRate)
        let sysVal = sinf(sysPhase) * sysAmp
        let l = softClipSample(sysVal + mic48k[f * 2])
        let r = softClipSample(sysVal + mic48k[f * 2 + 1])
        mixed.append(l)
        mixed.append(r)
    }

    guard let encoder = KageAacEncoder() else {
        outErr?.pointee = makeCString("AudioToolbox AAC encoder creation failed")
        return false
    }
    defer { encoder.dispose() }

    var packedAac = Data()
    let frameSamples = kAacFrameSize * 2
    for p in 0..<targetPackets {
        let start = p * frameSamples
        let end = start + frameSamples
        guard let pkt = encoder.encode1024Frames(mixed[start..<end]) else {
            outErr?.pointee = makeCString("AudioToolbox AAC encoding failed at packet \(p)")
            return false
        }
        var lenU32 = UInt32(pkt.count)
        withUnsafeBytes(of: &lenU32) { rawLen in
            packedAac.append(contentsOf: rawLen)
        }
        packedAac.append(pkt)
    }

    let pcmData = mixed.withUnsafeBytes { Data($0) }
    let (pcmPtr, pcmLen) = allocateOwnedBytes(pcmData)
    let (aacPtr, aacLen) = allocateOwnedBytes(packedAac)
    if pcmPtr == nil || pcmLen == 0 || aacPtr == nil || aacLen == 0 {
        free(pcmPtr)
        free(aacPtr)
        outErr?.pointee = makeCString("failed to allocate test audio output buffers")
        return false
    }

    outPcmBytesPtr?.pointee = pcmPtr
    outPcmBytesLen?.pointee = pcmLen
    outAacBufPtr?.pointee = aacPtr
    outAacBufLen?.pointee = aacLen
    return true
}

@_cdecl("kage_mac_audio_test_is_known_router")
public func kage_mac_audio_test_is_known_router(
    _ bundleIdUtf8: UnsafePointer<CChar>?,
    _ exeNameUtf8: UnsafePointer<CChar>?
) -> Bool {
    let bid = bundleIdUtf8.map { String(cString: $0) }
    let exe = exeNameUtf8.map { String(cString: $0) }
    return isKnownMacAudioRouter(bundleId: bid, exeName: exe)
}
