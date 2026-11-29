import CoreGraphics
import CoreMedia
import CoreVideo
import Darwin
import Foundation
import ScreenCaptureKit
import VideoToolbox

public typealias KageVideoHeaderCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt32,
    UInt32,
    UInt32,
    UInt32,
    UInt32,
    UInt32,
    UInt8,
    Bool,
    UnsafePointer<UInt8>?,
    Int
) -> Void

public typealias KageVideoPacketCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<UInt8>?,
    Int,
    Int64,
    Int64,
    Bool,
    UInt64
) -> Void

public typealias KageVideoErrorCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?,
    Bool
) -> Void

/// Shared Swift-internal bridge so Task 5 audio capture can toggle `capturesAudio`
/// and receive `.audio` CMSampleBuffers from the active primary `SCStream`.
internal final class KageVideoAudioBridge {
    static let shared = KageVideoAudioBridge()

    private let lock = NSLock()
    private var wantsSystemAudio = false
    private var audioSampleHandler: ((CMSampleBuffer) -> Void)?
    private weak var activeSession: KageVideoSession?

    private init() {}

    func configureSystemAudio(enabled: Bool, handler: ((CMSampleBuffer) -> Void)?) {
        let session: KageVideoSession?
        lock.lock()
        wantsSystemAudio = enabled
        audioSampleHandler = handler
        session = activeSession
        lock.unlock()

        session?.setSystemAudioEnabled()
    }

    func attachSession(_ session: KageVideoSession, initialCapturesAudio: Bool) -> Bool {
        lock.lock()
        activeSession = session
        let enabled = initialCapturesAudio || wantsSystemAudio
        lock.unlock()
        return enabled
    }

    func detachSession(_ session: KageVideoSession) {
        lock.lock()
        if activeSession === session {
            activeSession = nil
        }
        lock.unlock()
    }

    func desiredSystemAudio() -> Bool {
        lock.lock()
        let enabled = wantsSystemAudio
        lock.unlock()
        return enabled
    }

    func deliverAudioSample(_ sampleBuffer: CMSampleBuffer) {
        lock.lock()
        let handler = audioSampleHandler
        lock.unlock()
        handler?(sampleBuffer)
    }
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

private func evenDimension(_ val: UInt32) -> UInt32 {
    return max(16, val & ~1)
}

private func resolveDisplayID(monitorIndex: UInt32) -> CGDirectDisplayID? {
    var count: UInt32 = 0
    guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else {
        return nil
    }
    var displays = [CGDirectDisplayID](repeating: 0, count: Int(count))
    guard CGGetActiveDisplayList(count, &displays, &count) == .success else {
        return nil
    }
    let idx = Int(monitorIndex)
    guard idx >= 0 && idx < Int(count) else {
        return nil
    }
    return displays[idx]
}

private func resolveCanvasDimensions(
    displayID: CGDirectDisplayID,
    reqWidth: UInt32,
    reqHeight: UInt32,
    maxHeight: UInt32
) -> (UInt32, UInt32) {
    if reqWidth > 0 && reqHeight > 0 {
        return (evenDimension(reqWidth), evenDimension(reqHeight))
    }

    let mode = CGDisplayCopyDisplayMode(displayID)
    let rawW = mode.map { UInt32(max(0, $0.pixelWidth)) } ?? UInt32(max(0, CGDisplayPixelsWide(displayID)))
    let rawH = mode.map { UInt32(max(0, $0.pixelHeight)) } ?? UInt32(max(0, CGDisplayPixelsHigh(displayID)))
    let baseW = rawW > 0 ? rawW : 1920
    let baseH = rawH > 0 ? rawH : 1080

    var dstW = evenDimension(reqWidth > 0 ? reqWidth : baseW)
    var dstH = evenDimension(reqHeight > 0 ? reqHeight : baseH)

    if maxHeight > 0 && maxHeight < dstH && reqWidth == 0 && reqHeight == 0 {
        let h = evenDimension(maxHeight)
        let scaledW = UInt32((UInt64(baseW) * UInt64(h) + UInt64(max(1, baseH)) / 2) / UInt64(max(1, baseH)))
        dstW = max(16, (scaledW + 1) & ~1)
        dstH = h
    }

    return (dstW, dstH)
}

private struct KageCaptureError: Error {
    let message: String
}

private func createCompressionSession(
    codec: UInt8,
    width: UInt32,
    height: UInt32,
    bitrateKbps: UInt32,
    fps: UInt32,
    performanceMode: Bool
) -> Result<(VTCompressionSession, Bool), KageCaptureError> {
    let codecType: CMVideoCodecType
    let profileLevel: CFString
    switch codec {
    case 0:
        codecType = kCMVideoCodecType_H264
        profileLevel = kVTProfileLevel_H264_High_AutoLevel
    case 1:
        codecType = kCMVideoCodecType_HEVC
        profileLevel = kVTProfileLevel_HEVC_Main_AutoLevel
    default:
        return .failure(KageCaptureError(message: "unsupported codec id \(codec)"))
    }

    let encoderSpec: CFDictionary = [
        kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: kCFBooleanTrue!
    ] as CFDictionary

    let imageAttrs: CFDictionary = [
        kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        kCVPixelBufferWidthKey: Int(width),
        kCVPixelBufferHeightKey: Int(height),
    ] as CFDictionary

    var sessionOut: VTCompressionSession?
    let createStatus = VTCompressionSessionCreate(
        allocator: nil,
        width: Int32(width),
        height: Int32(height),
        codecType: codecType,
        encoderSpecification: encoderSpec,
        imageBufferAttributes: imageAttrs,
        compressedDataAllocator: nil,
        outputCallback: nil,
        refcon: nil,
        compressionSessionOut: &sessionOut
    )
    guard createStatus == noErr, let session = sessionOut else {
        return .failure(KageCaptureError(message: "VTCompressionSessionCreate failed (OSStatus \(createStatus))"))
    }

    let safeFps = max(1, fps)
    let avgBitrate = Int64(max(100, bitrateKbps)) * 1000

    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: NSNumber(value: safeFps))
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, value: NSNumber(value: 1.0))
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: avgBitrate))
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: NSNumber(value: safeFps))
    _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ProfileLevel, value: profileLevel)

    if performanceMode {
        if #available(macOS 14.0, *) {
            _ = VTSessionSetProperty(
                session,
                key: kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
                value: kCFBooleanTrue
            )
        }
    }

    let prepStatus = VTCompressionSessionPrepareToEncodeFrames(session)
    guard prepStatus == noErr else {
        VTCompressionSessionInvalidate(session)
        return .failure(KageCaptureError(message: "VTCompressionSessionPrepareToEncodeFrames failed (OSStatus \(prepStatus))"))
    }

    var usingHwRef: CFBoolean?
    let hwStatus = VTSessionCopyProperty(
        session,
        key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
        allocator: nil,
        valueOut: &usingHwRef
    )
    let isHardware = (hwStatus == noErr) && (usingHwRef.map { CFBooleanGetValue($0) } ?? false)

    return .success((session, isHardware))
}

private func extractAnnexBParameterSets(
    formatDesc: CMVideoFormatDescription,
    codec: UInt8
) -> Data? {
    var paramCount = 0
    var nalHeaderLen: Int32 = 0
    let countStatus: OSStatus
    if codec == 0 {
        countStatus = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            formatDesc,
            parameterSetIndex: 0,
            parameterSetPointerOut: nil,
            parameterSetSizeOut: nil,
            parameterSetCountOut: &paramCount,
            nalUnitHeaderLengthOut: &nalHeaderLen
        )
    } else {
        countStatus = CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
            formatDesc,
            parameterSetIndex: 0,
            parameterSetPointerOut: nil,
            parameterSetSizeOut: nil,
            parameterSetCountOut: &paramCount,
            nalUnitHeaderLengthOut: &nalHeaderLen
        )
    }
    guard countStatus == noErr, paramCount > 0 else {
        return nil
    }

    var out = Data()
    let startCode: [UInt8] = [0x00, 0x00, 0x00, 0x01]
    for idx in 0..<paramCount {
        var ptr: UnsafePointer<UInt8>?
        var size = 0
        let status: OSStatus
        if codec == 0 {
            status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                formatDesc,
                parameterSetIndex: idx,
                parameterSetPointerOut: &ptr,
                parameterSetSizeOut: &size,
                parameterSetCountOut: nil,
                nalUnitHeaderLengthOut: nil
            )
        } else {
            status = CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                formatDesc,
                parameterSetIndex: idx,
                parameterSetPointerOut: &ptr,
                parameterSetSizeOut: &size,
                parameterSetCountOut: nil,
                nalUnitHeaderLengthOut: nil
            )
        }
        guard status == noErr, let p = ptr, size > 0 else {
            return nil
        }
        out.append(contentsOf: startCode)
        out.append(p, count: size)
    }
    return out.isEmpty ? nil : out
}

private func isSampleKeyframe(_ sampleBuffer: CMSampleBuffer) -> Bool {
    guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false),
          CFArrayGetCount(attachments) > 0,
          let rawDict = CFArrayGetValueAtIndex(attachments, 0) else {
        return true
    }
    let dict = unsafeBitCast(rawDict, to: CFDictionary.self)
    guard let notSyncRaw = CFDictionaryGetValue(
        dict,
        Unmanaged.passUnretained(kCMSampleAttachmentKey_NotSync).toOpaque()
    ) else {
        return true
    }
    let notSync = unsafeBitCast(notSyncRaw, to: CFBoolean.self)
    return !CFBooleanGetValue(notSync)
}

private func copyBlockBufferBytes(_ blockBuffer: CMBlockBuffer) -> Data? {
    let totalLen = CMBlockBufferGetDataLength(blockBuffer)
    guard totalLen > 0 else {
        return nil
    }

    var lengthAtOffset = 0
    var totalOut = 0
    var ptr: UnsafeMutablePointer<CChar>?
    let ptrStatus = CMBlockBufferGetDataPointer(
        blockBuffer,
        atOffset: 0,
        lengthAtOffsetOut: &lengthAtOffset,
        totalLengthOut: &totalOut,
        dataPointerOut: &ptr
    )
    if ptrStatus == kCMBlockBufferNoErr, lengthAtOffset == totalLen, let p = ptr {
        return p.withMemoryRebound(to: UInt8.self, capacity: totalLen) { u8Ptr in
            Data(bytes: u8Ptr, count: totalLen)
        }
    }

    var bytes = [UInt8](repeating: 0, count: totalLen)
    let copyStatus = bytes.withUnsafeMutableBytes { buf -> OSStatus in
        guard let base = buf.baseAddress else { return -1 }
        return CMBlockBufferCopyDataBytes(
            blockBuffer,
            atOffset: 0,
            dataLength: totalLen,
            destination: base
        )
    }
    guard copyStatus == kCMBlockBufferNoErr else {
        return nil
    }
    return Data(bytes)
}

private func probeInitialSequenceHeader(
    codec: UInt8,
    width: UInt32,
    height: UInt32,
    bitrateKbps: UInt32,
    fps: UInt32,
    performanceMode: Bool
) -> Data? {
    guard case let .success((session, _)) = createCompressionSession(
        codec: codec,
        width: width,
        height: height,
        bitrateKbps: bitrateKbps,
        fps: fps,
        performanceMode: performanceMode
    ) else {
        return nil
    }
    defer { VTCompressionSessionInvalidate(session) }

    var pixelBufferOut: CVPixelBuffer?
    let attrs: CFDictionary = [kCVPixelBufferIOSurfacePropertiesKey: [:]] as CFDictionary
    guard CVPixelBufferCreate(
        nil,
        Int(width),
        Int(height),
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        attrs,
        &pixelBufferOut
    ) == kCVReturnSuccess,
          let pb = pixelBufferOut else {
        return nil
    }

    var headerData: Data?
    let frameProps: CFDictionary = [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary
    let safeFps = Int32(max(1, fps))
    let status = VTCompressionSessionEncodeFrame(
        session,
        imageBuffer: pb,
        presentationTimeStamp: CMTime(value: 0, timescale: safeFps),
        duration: CMTime(value: 1, timescale: safeFps),
        frameProperties: frameProps,
        infoFlagsOut: nil
    ) { encodeStatus, flags, sampleBuffer in
        guard encodeStatus == noErr,
              !flags.contains(.frameDropped),
              let sb = sampleBuffer,
              let fmtDesc = CMSampleBufferGetFormatDescription(sb) else {
            return
        }
        headerData = extractAnnexBParameterSets(formatDesc: fmtDesc, codec: codec)
    }
    guard status == noErr else {
        return nil
    }
    _ = VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
    return headerData
}

private func isTccOrPermanentError(_ error: Error) -> Bool {
    let nsErr = error as NSError
    if nsErr.domain == SCStreamErrorDomain {
        // -3801: userDeclined, -3817: userStopped
        if nsErr.code == SCStreamError.userDeclined.rawValue
            || nsErr.code == SCStreamError.userStopped.rawValue {
            return true
        }
    }
    let desc = nsErr.localizedDescription.lowercased()
    return desc.contains("declined") || desc.contains("permission") || desc.contains("denied")
}

internal final class KageVideoSession: NSObject, SCStreamOutput, SCStreamDelegate {
    private let canvasWidth: UInt32
    private let canvasHeight: UInt32
    private let targetFps: UInt32
    private let bitrateKbps: UInt32
    private let codec: UInt8
    private let performanceMode: Bool
    private let isHardware: Bool

    private var activeStream: SCStream?
    private let streamConfig: SCStreamConfiguration
    private let compressionSession: VTCompressionSession

    private let encodeQueue = DispatchQueue(label: "com.kage.video.encode", qos: .userInteractive)
    private let audioQueue = DispatchQueue(label: "com.kage.video.audio", qos: .userInteractive)
    private let callbackLock = NSLock()

    private var ctx: UnsafeMutableRawPointer?
    private var onHeader: KageVideoHeaderCb?
    private var onPacket: KageVideoPacketCb?
    private var onError: KageVideoErrorCb?

    private var stopped = false
    private var privacyPaused = false
    private var encodeSawPrivacyPause = false
    private var forceNextKeyframe = true
    private var lastPixelBuffer: CVPixelBuffer?
    private var lastSubmittedFrameNs: UInt64 = 0
    private var lastSubmittedPtsHns: Int64 = -1
    private var consecutiveEncodeErrors: UInt32 = 0
    private var lastSequenceHeader: Data?
    private var audioOutputAdded = false
    private var captureStarted = false
    private var pendingAudioSync = false

    init?(
        monitorIndex: UInt32,
        reqWidth: UInt32,
        reqHeight: UInt32,
        maxHeight: UInt32,
        targetFps: UInt32,
        bitrateKbps: UInt32,
        codec: UInt8,
        performanceMode: Bool,
        initialCapturesAudio: Bool,
        ctx: UnsafeMutableRawPointer?,
        onHeader: KageVideoHeaderCb?,
        onPacket: KageVideoPacketCb?,
        onError: KageVideoErrorCb?,
        outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
    ) {
        guard let displayID = resolveDisplayID(monitorIndex: monitorIndex) else {
            outErr?.pointee = makeCString("monitor index \(monitorIndex) does not exist")
            return nil
        }

        let (dstW, dstH) = resolveCanvasDimensions(
            displayID: displayID,
            reqWidth: reqWidth,
            reqHeight: reqHeight,
            maxHeight: maxHeight
        )
        let safeFps = max(1, targetFps)

        let sessionResult = createCompressionSession(
            codec: codec,
            width: dstW,
            height: dstH,
            bitrateKbps: bitrateKbps,
            fps: safeFps,
            performanceMode: performanceMode
        )
        let vtSession: VTCompressionSession
        let hardware: Bool
        switch sessionResult {
        case let .success(pair):
            vtSession = pair.0
            hardware = pair.1
        case let .failure(err):
            outErr?.pointee = makeCString(err.message)
            return nil
        }

        let contentSem = DispatchSemaphore(value: 0)
        var foundContent: SCShareableContent?
        var contentErr: Error?
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: true) { content, err in
            foundContent = content
            contentErr = err
            contentSem.signal()
        }
        if contentSem.wait(timeout: .now() + 5.0) == .timedOut {
            VTCompressionSessionInvalidate(vtSession)
            outErr?.pointee = makeCString("timed out querying ScreenCaptureKit shareable content")
            return nil
        }
        if let err = contentErr {
            VTCompressionSessionInvalidate(vtSession)
            let prefix = isTccOrPermanentError(err)
                ? "Screen Recording permission denied"
                : "ScreenCaptureKit unavailable"
            outErr?.pointee = makeCString("\(prefix): \(err.localizedDescription)")
            return nil
        }
        guard let scDisplay = foundContent?.displays.first(where: { $0.displayID == displayID }) else {
            VTCompressionSessionInvalidate(vtSession)
            outErr?.pointee = makeCString("monitor index \(monitorIndex) not found in ScreenCaptureKit")
            return nil
        }

        let filter = SCContentFilter(display: scDisplay, excludingWindows: [])
        let config = SCStreamConfiguration()
        config.width = Int(dstW)
        config.height = Int(dstH)
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(safeFps))
        config.queueDepth = 6
        config.showsCursor = true
        config.scalesToFit = false
        config.excludesCurrentProcessAudio = true

        self.canvasWidth = dstW
        self.canvasHeight = dstH
        self.targetFps = safeFps
        self.bitrateKbps = bitrateKbps
        self.codec = codec
        self.performanceMode = performanceMode
        self.isHardware = hardware
        self.streamConfig = config
        self.compressionSession = vtSession
        self.ctx = ctx
        self.onHeader = onHeader
        self.onPacket = onPacket
        self.onError = onError
        self.activeStream = nil

        super.init()

        let effectiveAudio = KageVideoAudioBridge.shared.attachSession(
            self,
            initialCapturesAudio: initialCapturesAudio
        )
        config.capturesAudio = effectiveAudio
        if effectiveAudio {
            config.sampleRate = 48_000
            config.channelCount = 2
        }

        let realStream = SCStream(filter: filter, configuration: config, delegate: self)
        do {
            try realStream.addStreamOutput(self, type: .screen, sampleHandlerQueue: encodeQueue)
            if effectiveAudio {
                try realStream.addStreamOutput(self, type: .audio, sampleHandlerQueue: audioQueue)
                self.audioOutputAdded = true
            }
        } catch {
            KageVideoAudioBridge.shared.detachSession(self)
            try? realStream.removeStreamOutput(self, type: .screen)
            if self.audioOutputAdded {
                try? realStream.removeStreamOutput(self, type: .audio)
                self.audioOutputAdded = false
            }
            callbackLock.lock()
            self.stopped = true
            self.ctx = nil
            self.onHeader = nil
            self.onPacket = nil
            self.onError = nil
            callbackLock.unlock()
            VTCompressionSessionInvalidate(vtSession)
            outErr?.pointee = makeCString("failed to attach SCStream output: \(error.localizedDescription)")
            return nil
        }

        self.activeStream = realStream
    }

    func start(outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?) -> Bool {
        guard let scStream = activeStream else {
            outErr?.pointee = makeCString("missing SCStream instance")
            return false
        }

        let startSem = DispatchSemaphore(value: 0)
        var startErr: Error?
        scStream.startCapture { err in
            startErr = err
            startSem.signal()
        }
        if startSem.wait(timeout: .now() + 5.0) == .timedOut {
            stopInternal(attemptStopCapture: true)
            outErr?.pointee = makeCString("timed out starting ScreenCaptureKit capture")
            return false
        }
        if let err = startErr {
            stopInternal(attemptStopCapture: false)
            let prefix = isTccOrPermanentError(err)
                ? "Screen Recording permission denied"
                : "SCStream startCapture failed"
            outErr?.pointee = makeCString("\(prefix): \(err.localizedDescription)")
            return false
        }

        encodeQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.captureStarted = true
            let wantsAudio = KageVideoAudioBridge.shared.desiredSystemAudio()
            if self.pendingAudioSync || wantsAudio != self.streamConfig.capturesAudio {
                self.pendingAudioSync = false
                self.applySystemAudioConfigOnEncodeQueue()
            }
        }

        // Probe parameter sets after a brief grace window if SCStream has not yet
        // delivered frame 0 (e.g. privacy gate active on startup).
        encodeQueue.asyncAfter(deadline: .now() + 0.25) { [weak self] in
            guard let self = self else { return }
            self.callbackLock.lock()
            let alreadyStopped = self.stopped
            let hasHeader = self.lastSequenceHeader != nil
            self.callbackLock.unlock()
            if !alreadyStopped && !hasHeader {
                if let seq = probeInitialSequenceHeader(
                    codec: self.codec,
                    width: self.canvasWidth,
                    height: self.canvasHeight,
                    bitrateKbps: self.bitrateKbps,
                    fps: self.targetFps,
                    performanceMode: self.performanceMode
                ) {
                    self.emitHeaderIfNeeded(seqData: seq)
                }
            }
        }

        return true
    }

    func requestKeyframe() {
        encodeQueue.async { [weak self] in
            guard let self = self else { return }
            self.forceNextKeyframe = true
            guard !self.isPrivacyPaused(), !self.isStopped(), let pb = self.lastPixelBuffer else {
                return
            }
            let nowNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
            let minGapNs: UInt64 = 12_000_000
            if nowNs &- self.lastSubmittedFrameNs >= minGapNs {
                let ptsHns = Int64(nowNs / 100)
                self.submitPixelBuffer(pb, ptsHns: ptsHns)
            } else {
                self.encodeQueue.asyncAfter(deadline: .now() + .milliseconds(35)) { [weak self] in
                    guard let self = self,
                          self.forceNextKeyframe,
                          !self.isPrivacyPaused(),
                          !self.isStopped(),
                          let pendingPb = self.lastPixelBuffer else {
                        return
                    }
                    let laterNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
                    self.submitPixelBuffer(pendingPb, ptsHns: Int64(laterNs / 100))
                }
            }
        }
    }

    func setPrivacy(_ paused: Bool) {
        callbackLock.lock()
        privacyPaused = paused
        callbackLock.unlock()

        encodeQueue.async { [weak self] in
            guard let self = self else { return }
            if paused {
                self.lastPixelBuffer = nil
                self.encodeSawPrivacyPause = true
            } else if self.encodeSawPrivacyPause {
                self.encodeSawPrivacyPause = false
                self.forceNextKeyframe = true
            }
        }
    }

    func setSystemAudioEnabled() {
        encodeQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else {
                return
            }
            if !self.captureStarted {
                self.pendingAudioSync = true
                return
            }
            self.applySystemAudioConfigOnEncodeQueue()
        }
    }

    private func applySystemAudioConfigOnEncodeQueue() {
        guard !isStopped(), let scStream = activeStream else {
            return
        }
        let enabled = KageVideoAudioBridge.shared.desiredSystemAudio()
        if enabled && !audioOutputAdded {
            do {
                try scStream.addStreamOutput(self, type: .audio, sampleHandlerQueue: audioQueue)
                audioOutputAdded = true
            } catch {
                emitError("failed to add SCStream audio output: \(error.localizedDescription)", fatal: false)
                return
            }
        }
        if streamConfig.capturesAudio == enabled && (!enabled || audioOutputAdded) {
            return
        }
        streamConfig.capturesAudio = enabled
        streamConfig.excludesCurrentProcessAudio = true
        streamConfig.sampleRate = 48_000
        streamConfig.channelCount = 2
        scStream.updateConfiguration(streamConfig) { [weak self] err in
            if let err = err {
                self?.emitError("SCStream audio configuration update failed: \(err.localizedDescription)", fatal: false)
            }
        }
    }

    func stop() {
        stopInternal(attemptStopCapture: true)
    }

    private func stopInternal(attemptStopCapture: Bool) {
        KageVideoAudioBridge.shared.detachSession(self)

        callbackLock.lock()
        let wasStopped = stopped
        stopped = true
        callbackLock.unlock()
        if wasStopped {
            return
        }

        if attemptStopCapture, let scStream = activeStream {
            let stopSem = DispatchSemaphore(value: 0)
            scStream.stopCapture { _ in
                stopSem.signal()
            }
            _ = stopSem.wait(timeout: .now() + 2.0)
        }

        var shouldRemoveAudioOutput = false
        encodeQueue.sync {
            self.lastPixelBuffer = nil
            shouldRemoveAudioOutput = self.audioOutputAdded
            self.audioOutputAdded = false
        }

        if let scStream = activeStream {
            try? scStream.removeStreamOutput(self, type: .screen)
            if shouldRemoveAudioOutput {
                try? scStream.removeStreamOutput(self, type: .audio)
            }
            activeStream = nil
        }

        _ = VTCompressionSessionCompleteFrames(compressionSession, untilPresentationTimeStamp: .invalid)
        VTCompressionSessionInvalidate(compressionSession)

        callbackLock.lock()
        ctx = nil
        onHeader = nil
        onPacket = nil
        onError = nil
        callbackLock.unlock()
    }

    private func isStopped() -> Bool {
        callbackLock.lock()
        let s = stopped
        callbackLock.unlock()
        return s
    }

    private func isPrivacyPaused() -> Bool {
        callbackLock.lock()
        let p = privacyPaused
        callbackLock.unlock()
        return p
    }

    private func emitHeaderIfNeeded(seqData: Data) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onHeader else { return }
        if lastSequenceHeader == seqData {
            return
        }
        lastSequenceHeader = seqData
        let profile: UInt32 = codec == 0 ? 100 : 1
        seqData.withUnsafeBytes { rawBuf in
            let ptr = rawBuf.bindMemory(to: UInt8.self).baseAddress
            cb(
                ctx,
                canvasWidth,
                canvasHeight,
                targetFps,
                1,
                bitrateKbps * 1000,
                profile,
                codec,
                isHardware,
                ptr,
                seqData.count
            )
        }
    }

    private func emitPacket(data: Data, ptsHns: Int64, durationHns: Int64, keyframe: Bool, encodeNs: UInt64) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onPacket else { return }
        data.withUnsafeBytes { rawBuf in
            let ptr = rawBuf.bindMemory(to: UInt8.self).baseAddress
            cb(ctx, ptr, data.count, ptsHns, durationHns, keyframe, encodeNs)
        }
    }

    private func emitError(_ message: String, fatal: Bool) {
        callbackLock.lock()
        defer { callbackLock.unlock() }
        guard !stopped, let cb = onError else { return }
        message.withCString { cStr in
            cb(ctx, cStr, fatal)
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        if isStopped() {
            return
        }

        if type == .audio {
            if !isPrivacyPaused() {
                KageVideoAudioBridge.shared.deliverAudioSample(sampleBuffer)
            }
            return
        }
        guard type == .screen else {
            return
        }

        if isPrivacyPaused() {
            lastPixelBuffer = nil
            return
        }

        var frameStatus: SCFrameStatus = .complete
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false),
           CFArrayGetCount(attachments) > 0,
           let rawDict = CFArrayGetValueAtIndex(attachments, 0) {
            let dict = unsafeBitCast(rawDict, to: NSDictionary.self)
            if let statusNum = dict[SCStreamFrameInfo.status] as? Int,
               let parsed = SCFrameStatus(rawValue: statusNum) {
                frameStatus = parsed
            }
        }

        let rawPts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let ptsHns: Int64
        if rawPts.isValid && rawPts.isNumeric {
            ptsHns = CMTimeConvertScale(rawPts, timescale: 10_000_000, method: .default).value
        } else {
            ptsHns = Int64(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 100)
        }

        switch frameStatus {
        case .complete:
            guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else {
                return
            }
            lastPixelBuffer = pixelBuffer
            submitPixelBuffer(pixelBuffer, ptsHns: ptsHns)
        case .idle:
            if forceNextKeyframe, let pb = lastPixelBuffer {
                submitPixelBuffer(pb, ptsHns: ptsHns)
            }
        default:
            break
        }
    }

    private func submitPixelBuffer(_ pixelBuffer: CVPixelBuffer, ptsHns: Int64) {
        if isStopped() || isPrivacyPaused() {
            return
        }

        let monotonicPtsHns: Int64
        if lastSubmittedPtsHns >= 0 && ptsHns <= lastSubmittedPtsHns {
            monotonicPtsHns = lastSubmittedPtsHns + 1
        } else {
            monotonicPtsHns = max(0, ptsHns)
        }

        let wantKey = forceNextKeyframe
        let frameProps: CFDictionary? = wantKey
            ? ([kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary)
            : nil

        let frameDurationHns = Int64(10_000_000 / max(1, targetFps))
        let ptsTime = CMTime(value: monotonicPtsHns, timescale: 10_000_000)
        let durTime = CMTime(value: frameDurationHns, timescale: 10_000_000)
        let encodeStartNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        lastSubmittedFrameNs = encodeStartNs

        let status = VTCompressionSessionEncodeFrame(
            compressionSession,
            imageBuffer: pixelBuffer,
            presentationTimeStamp: ptsTime,
            duration: durTime,
            frameProperties: frameProps,
            infoFlagsOut: nil
        ) { [weak self] encodeStatus, infoFlags, sampleBuffer in
            guard let self = self else { return }
            if self.isStopped() {
                return
            }
            guard encodeStatus == noErr else {
                self.recordEncodeFailure("VTCompressionSession encode error (OSStatus \(encodeStatus))")
                return
            }
            if infoFlags.contains(.frameDropped) {
                return
            }
            guard let sb = sampleBuffer, CMSampleBufferDataIsReady(sb) else {
                return
            }
            self.resetEncodeFailures()

            if let fmtDesc = CMSampleBufferGetFormatDescription(sb),
               let seq = extractAnnexBParameterSets(formatDesc: fmtDesc, codec: self.codec) {
                self.emitHeaderIfNeeded(seqData: seq)
            }

            guard let block = CMSampleBufferGetDataBuffer(sb),
                  let pktData = copyBlockBufferBytes(block) else {
                return
            }

            let outPts = CMSampleBufferGetPresentationTimeStamp(sb)
            let outPtsHns = (outPts.isValid && outPts.isNumeric)
                ? CMTimeConvertScale(outPts, timescale: 10_000_000, method: .default).value
                : monotonicPtsHns

            let outDur = CMSampleBufferGetDuration(sb)
            let outDurHns = (outDur.isValid && outDur.isNumeric && outDur.value > 0)
                ? CMTimeConvertScale(outDur, timescale: 10_000_000, method: .default).value
                : frameDurationHns

            let keyframe = isSampleKeyframe(sb)
            let encodeNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) &- encodeStartNs

            self.emitPacket(
                data: pktData,
                ptsHns: outPtsHns,
                durationHns: outDurHns,
                keyframe: keyframe,
                encodeNs: encodeNs
            )
        }

        if status == noErr {
            lastSubmittedPtsHns = monotonicPtsHns
            if wantKey {
                forceNextKeyframe = false
            }
        } else {
            recordEncodeFailure("VTCompressionSessionEncodeFrame submit error (OSStatus \(status))")
        }
    }

    private func resetEncodeFailures() {
        encodeQueue.async { [weak self] in
            self?.consecutiveEncodeErrors = 0
        }
    }

    private func recordEncodeFailure(_ message: String) {
        encodeQueue.async { [weak self] in
            guard let self = self, !self.isStopped() else { return }
            self.consecutiveEncodeErrors = self.consecutiveEncodeErrors &+ 1
            if self.consecutiveEncodeErrors >= 30 {
                self.consecutiveEncodeErrors = 0
                self.emitError("\(message) (exceeded retry threshold)", fatal: true)
            } else {
                self.emitError(message, fatal: false)
            }
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        if isStopped() {
            return
        }
        let prefix = isTccOrPermanentError(error)
            ? "Screen Recording permission denied or stopped"
            : "ScreenCaptureKit stream stopped"
        emitError("\(prefix): \(error.localizedDescription)", fatal: true)
    }
}

@_cdecl("kage_mac_free_bytes")
public func kage_mac_free_bytes(_ ptr: UnsafeMutablePointer<UInt8>?) {
    guard let ptr = ptr else { return }
    free(ptr)
}

@_cdecl("kage_mac_vt_test_encode_nv12")
public func kage_mac_vt_test_encode_nv12(
    _ codec: UInt8,
    _ width: UInt32,
    _ height: UInt32,
    _ bitrateKbps: UInt32,
    _ fps: UInt32,
    _ forceKey: Bool,
    _ outHeaderPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outHeaderLen: UnsafeMutablePointer<Int>?,
    _ outPktPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outPktLen: UnsafeMutablePointer<Int>?,
    _ outIsKey: UnsafeMutablePointer<Bool>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    let dstW = evenDimension(width)
    let dstH = evenDimension(height)

    let sessionResult = createCompressionSession(
        codec: codec,
        width: dstW,
        height: dstH,
        bitrateKbps: bitrateKbps,
        fps: fps,
        performanceMode: false
    )
    let session: VTCompressionSession
    switch sessionResult {
    case let .success(pair):
        session = pair.0
    case let .failure(err):
        outErr?.pointee = makeCString(err.message)
        return false
    }
    defer { VTCompressionSessionInvalidate(session) }

    var pixelBufferOut: CVPixelBuffer?
    let attrs: CFDictionary = [kCVPixelBufferIOSurfacePropertiesKey: [:]] as CFDictionary
    let pbStatus = CVPixelBufferCreate(
        nil,
        Int(dstW),
        Int(dstH),
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        attrs,
        &pixelBufferOut
    )
    guard pbStatus == kCVReturnSuccess, let pb = pixelBufferOut else {
        outErr?.pointee = makeCString("CVPixelBufferCreate failed (\(pbStatus))")
        return false
    }

    CVPixelBufferLockBaseAddress(pb, [])
    if let yBase = CVPixelBufferGetBaseAddressOfPlane(pb, 0)?.assumingMemoryBound(to: UInt8.self) {
        let yStride = CVPixelBufferGetBytesPerRowOfPlane(pb, 0)
        for row in 0..<Int(dstH) {
            let rowPtr = yBase.advanced(by: row * yStride)
            for col in 0..<Int(dstW) {
                rowPtr[col] = UInt8(16 + ((row + col) % 200))
            }
        }
    }
    if let uvBase = CVPixelBufferGetBaseAddressOfPlane(pb, 1)?.assumingMemoryBound(to: UInt8.self) {
        let uvStride = CVPixelBufferGetBytesPerRowOfPlane(pb, 1)
        for row in 0..<Int(dstH / 2) {
            memset(uvBase.advanced(by: row * uvStride), 128, Int(dstW))
        }
    }
    CVPixelBufferUnlockBaseAddress(pb, [])

    var capturedHeader: Data?
    var capturedPkt: Data?
    var capturedKey = false
    var callbackErr: String?

    let frameProps: CFDictionary? = forceKey
        ? ([kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary)
        : nil
    let safeFps = Int32(max(1, fps))

    let encodeStatus = VTCompressionSessionEncodeFrame(
        session,
        imageBuffer: pb,
        presentationTimeStamp: CMTime(value: 0, timescale: safeFps),
        duration: CMTime(value: 1, timescale: safeFps),
        frameProperties: frameProps,
        infoFlagsOut: nil
    ) { status, flags, sampleBuffer in
        guard status == noErr else {
            callbackErr = "VTCompressionSession output failed (OSStatus \(status))"
            return
        }
        if flags.contains(.frameDropped) {
            callbackErr = "VTCompressionSession dropped synthetic test frame"
            return
        }
        guard let sb = sampleBuffer, CMSampleBufferDataIsReady(sb) else {
            callbackErr = "CMSampleBuffer not ready"
            return
        }
        guard let fmtDesc = CMSampleBufferGetFormatDescription(sb),
              let hdr = extractAnnexBParameterSets(formatDesc: fmtDesc, codec: codec) else {
            callbackErr = "failed to extract Annex-B parameter sets from CMVideoFormatDescription"
            return
        }
        guard let block = CMSampleBufferGetDataBuffer(sb),
              let pkt = copyBlockBufferBytes(block) else {
            callbackErr = "failed to copy CMBlockBuffer bytes"
            return
        }
        capturedHeader = hdr
        capturedPkt = pkt
        capturedKey = isSampleKeyframe(sb)
    }

    guard encodeStatus == noErr else {
        outErr?.pointee = makeCString("VTCompressionSessionEncodeFrame failed (OSStatus \(encodeStatus))")
        return false
    }

    let completeStatus = VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
    guard completeStatus == noErr else {
        outErr?.pointee = makeCString("VTCompressionSessionCompleteFrames failed (OSStatus \(completeStatus))")
        return false
    }

    if let err = callbackErr {
        outErr?.pointee = makeCString(err)
        return false
    }
    guard let hdr = capturedHeader, let pkt = capturedPkt else {
        outErr?.pointee = makeCString("VideoToolbox produced no output sample")
        return false
    }

    let (hdrPtr, hdrLen) = allocateOwnedBytes(hdr)
    let (pktPtr, pktLen) = allocateOwnedBytes(pkt)
    if hdrLen == 0 || pktLen == 0 || hdrPtr == nil || pktPtr == nil {
        free(hdrPtr)
        free(pktPtr)
        outErr?.pointee = makeCString("failed to allocate output buffer")
        return false
    }

    outHeaderPtr?.pointee = hdrPtr
    outHeaderLen?.pointee = hdrLen
    outPktPtr?.pointee = pktPtr
    outPktLen?.pointee = pktLen
    outIsKey?.pointee = capturedKey
    return true
}

@_cdecl("kage_mac_video_start")
public func kage_mac_video_start(
    _ monitorIndex: UInt32,
    _ width: UInt32,
    _ height: UInt32,
    _ maxHeight: UInt32,
    _ targetFps: UInt32,
    _ bitrateKbps: UInt32,
    _ codec: UInt8,
    _ performanceMode: Bool,
    _ capturesAudio: Bool,
    _ ctx: UnsafeMutableRawPointer?,
    _ onHeader: KageVideoHeaderCb?,
    _ onPacket: KageVideoPacketCb?,
    _ onError: KageVideoErrorCb?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard let session = KageVideoSession(
        monitorIndex: monitorIndex,
        reqWidth: width,
        reqHeight: height,
        maxHeight: maxHeight,
        targetFps: targetFps,
        bitrateKbps: bitrateKbps,
        codec: codec,
        performanceMode: performanceMode,
        initialCapturesAudio: capturesAudio,
        ctx: ctx,
        onHeader: onHeader,
        onPacket: onPacket,
        onError: onError,
        outErr: outErr
    ) else {
        return nil
    }

    guard session.start(outErr: outErr) else {
        return nil
    }

    return Unmanaged.passRetained(session).toOpaque()
}

@_cdecl("kage_mac_video_request_keyframe")
public func kage_mac_video_request_keyframe(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageVideoSession>.fromOpaque(handle).takeUnretainedValue()
    session.requestKeyframe()
}

@_cdecl("kage_mac_video_set_privacy")
public func kage_mac_video_set_privacy(_ handle: UnsafeMutableRawPointer?, _ paused: Bool) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageVideoSession>.fromOpaque(handle).takeUnretainedValue()
    session.setPrivacy(paused)
}

@_cdecl("kage_mac_video_stop")
public func kage_mac_video_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle = handle else { return }
    let session = Unmanaged<KageVideoSession>.fromOpaque(handle).takeRetainedValue()
    session.stop()
}
