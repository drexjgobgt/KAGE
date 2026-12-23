import AppKit
import AudioToolbox
import AVFoundation
import CoreGraphics
import CoreMedia
import CoreVideo
import Darwin
import Foundation
import VideoToolbox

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

private func isSyncSampleBuffer(_ sampleBuffer: CMSampleBuffer) -> Bool {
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

private func splitAnnexBParameterSets(_ data: Data) -> [[UInt8]] {
    let bytes = [UInt8](data)
    var slices: [[UInt8]] = []
    var i = 0
    var start: Int?

    while i < bytes.count {
        var codeLen = 0
        if i + 4 <= bytes.count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 0 && bytes[i + 3] == 1 {
            codeLen = 4
        } else if i + 3 <= bytes.count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 1 {
            codeLen = 3
        }

        if codeLen > 0 {
            if let s = start, i > s {
                slices.append(Array(bytes[s..<i]))
            }
            i += codeLen
            start = i
        } else {
            i += 1
        }
    }

    if let s = start, s < bytes.count {
        slices.append(Array(bytes[s..<bytes.count]))
    }
    return slices
}

private func withPinnedParameterSets<R>(
    _ sets: [[UInt8]],
    index: Int,
    ptrs: inout [UnsafePointer<UInt8>],
    sizes: inout [Int],
    body: ([UnsafePointer<UInt8>], [Int]) -> R
) -> R {
    if index >= sets.count {
        return body(ptrs, sizes)
    }
    return sets[index].withUnsafeBufferPointer { buf in
        guard let base = buf.baseAddress else {
            return body([], [])
        }
        ptrs.append(base)
        sizes.append(buf.count)
        return withPinnedParameterSets(sets, index: index + 1, ptrs: &ptrs, sizes: &sizes, body: body)
    }
}

private func createVideoFormatDescription(codec: UInt8, sequenceHeader: Data) -> CMVideoFormatDescription? {
    let paramSets = splitAnnexBParameterSets(sequenceHeader)
    guard !paramSets.isEmpty else {
        return nil
    }

    var ptrs: [UnsafePointer<UInt8>] = []
    var sizes: [Int] = []
    ptrs.reserveCapacity(paramSets.count)
    sizes.reserveCapacity(paramSets.count)

    var descOut: CMVideoFormatDescription?
    let status: OSStatus = withPinnedParameterSets(paramSets, index: 0, ptrs: &ptrs, sizes: &sizes) { pinnedPtrs, pinnedSizes in
        guard pinnedPtrs.count == paramSets.count, !pinnedPtrs.isEmpty else {
            return -1
        }
        if codec == 0 {
            return pinnedPtrs.withUnsafeBufferPointer { pBuf in
                pinnedSizes.withUnsafeBufferPointer { sBuf in
                    CMVideoFormatDescriptionCreateFromH264ParameterSets(
                        allocator: kCFAllocatorDefault,
                        parameterSetCount: pinnedPtrs.count,
                        parameterSetPointers: pBuf.baseAddress!,
                        parameterSetSizes: sBuf.baseAddress!,
                        nalUnitHeaderLength: 4,
                        formatDescriptionOut: &descOut
                    )
                }
            }
        } else if codec == 1 {
            return pinnedPtrs.withUnsafeBufferPointer { pBuf in
                pinnedSizes.withUnsafeBufferPointer { sBuf in
                    CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                        allocator: kCFAllocatorDefault,
                        parameterSetCount: pinnedPtrs.count,
                        parameterSetPointers: pBuf.baseAddress!,
                        parameterSetSizes: sBuf.baseAddress!,
                        nalUnitHeaderLength: 4,
                        extensions: nil,
                        formatDescriptionOut: &descOut
                    )
                }
            }
        } else {
            return -1
        }
    }

    guard status == noErr else {
        return nil
    }
    return descOut
}

private func queryAacMagicCookie() -> Data? {
    var pcmDesc = AudioStreamBasicDescription(
        mSampleRate: 48_000.0,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 8,
        mFramesPerPacket: 1,
        mBytesPerFrame: 8,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 32,
        mReserved: 0
    )
    var aacDesc = AudioStreamBasicDescription(
        mSampleRate: 48_000.0,
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue),
        mBytesPerPacket: 0,
        mFramesPerPacket: 1024,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 0,
        mReserved: 0
    )

    var conv: AudioConverterRef?
    guard AudioConverterNew(&pcmDesc, &aacDesc, &conv) == noErr, let converter = conv else {
        return nil
    }
    defer { AudioConverterDispose(converter) }

    var bitrate: UInt32 = 192_000
    _ = AudioConverterSetProperty(
        converter,
        kAudioConverterEncodeBitRate,
        UInt32(MemoryLayout<UInt32>.size),
        &bitrate
    )

    var cookieSize: UInt32 = 0
    guard AudioConverterGetPropertyInfo(
        converter,
        kAudioConverterCompressionMagicCookie,
        &cookieSize,
        nil
    ) == noErr, cookieSize > 0 else {
        return nil
    }

    var cookie = [UInt8](repeating: 0, count: Int(cookieSize))
    let status = cookie.withUnsafeMutableBytes { raw -> OSStatus in
        guard let base = raw.baseAddress else { return -1 }
        return AudioConverterGetProperty(
            converter,
            kAudioConverterCompressionMagicCookie,
            &cookieSize,
            base
        )
    }
    guard status == noErr, cookieSize > 0 else {
        return nil
    }
    return Data(cookie.prefix(Int(cookieSize)))
}

private func createAacFormatDescription() -> CMAudioFormatDescription? {
    var aacDesc = AudioStreamBasicDescription(
        mSampleRate: 48_000.0,
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue),
        mBytesPerPacket: 0,
        mFramesPerPacket: 1024,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 0,
        mReserved: 0
    )
    var layout = AudioChannelLayout()
    layout.mChannelLayoutTag = kAudioChannelLayoutTag_Stereo
    let layoutSize = MemoryLayout<AudioChannelLayout>.size

    let cookie = queryAacMagicCookie()
    var descOut: CMAudioFormatDescription?
    let status: OSStatus
    if let cookie = cookie, !cookie.isEmpty {
        status = cookie.withUnsafeBytes { raw in
            CMAudioFormatDescriptionCreate(
                allocator: kCFAllocatorDefault,
                asbd: &aacDesc,
                layoutSize: layoutSize,
                layout: &layout,
                magicCookieSize: raw.count,
                magicCookie: raw.baseAddress,
                extensions: nil,
                formatDescriptionOut: &descOut
            )
        }
    } else {
        status = CMAudioFormatDescriptionCreate(
            allocator: kCFAllocatorDefault,
            asbd: &aacDesc,
            layoutSize: layoutSize,
            layout: &layout,
            magicCookieSize: 0,
            magicCookie: nil,
            extensions: nil,
            formatDescriptionOut: &descOut
        )
    }
    guard status == noErr else {
        return nil
    }
    return descOut
}

private func makeBlockBuffer(copying ptr: UnsafePointer<UInt8>, count: Int) -> CMBlockBuffer? {
    guard count > 0 else { return nil }
    var blockOut: CMBlockBuffer?
    let createStatus = CMBlockBufferCreateWithMemoryBlock(
        allocator: kCFAllocatorDefault,
        memoryBlock: nil,
        blockLength: count,
        blockAllocator: kCFAllocatorDefault,
        customBlockSource: nil,
        offsetToData: 0,
        dataLength: count,
        flags: 0,
        blockBufferOut: &blockOut
    )
    guard createStatus == kCMBlockBufferNoErr, let block = blockOut else {
        return nil
    }
    guard CMBlockBufferAssureBlockMemory(block) == kCMBlockBufferNoErr else {
        return nil
    }
    guard CMBlockBufferReplaceDataBytes(
        with: ptr,
        blockBuffer: block,
        offsetIntoDestination: 0,
        dataLength: count
    ) == kCMBlockBufferNoErr else {
        return nil
    }
    return block
}

private func retimeSampleBuffer(_ sampleBuffer: CMSampleBuffer, subtract basePts: CMTime, clampNonNegative: Bool) -> CMSampleBuffer? {
    var count: CMItemCount = 0
    guard CMSampleBufferGetSampleTimingInfoArray(
        sampleBuffer,
        entryCount: 0,
        arrayToFill: nil,
        entriesNeededOut: &count
    ) == noErr, count > 0 else {
        return nil
    }

    var timings = [CMSampleTimingInfo](repeating: CMSampleTimingInfo(), count: count)
    guard CMSampleBufferGetSampleTimingInfoArray(
        sampleBuffer,
        entryCount: count,
        arrayToFill: &timings,
        entriesNeededOut: &count
    ) == noErr else {
        return nil
    }

    for i in 0..<timings.count {
        var pts = CMTimeSubtract(timings[i].presentationTimeStamp, basePts)
        if clampNonNegative && CMTimeCompare(pts, .zero) < 0 {
            pts = .zero
        }
        timings[i].presentationTimeStamp = pts
        if timings[i].decodeTimeStamp.isValid && timings[i].decodeTimeStamp.isNumeric {
            var dts = CMTimeSubtract(timings[i].decodeTimeStamp, basePts)
            if clampNonNegative && CMTimeCompare(dts, .zero) < 0 {
                dts = .zero
            }
            timings[i].decodeTimeStamp = dts
        }
    }

    var copyOut: CMSampleBuffer?
    let status = CMSampleBufferCreateCopyWithNewTiming(
        allocator: kCFAllocatorDefault,
        sampleBuffer: sampleBuffer,
        sampleTimingEntryCount: timings.count,
        sampleTimingArray: &timings,
        sampleBufferOut: &copyOut
    )
    guard status == noErr else {
        return nil
    }
    return copyOut
}

private func waitUntilReady(_ input: AVAssetWriterInput, writer: AVAssetWriter, timeoutSeconds: Double = 10.0) -> Bool {
    if input.isReadyForMoreMediaData {
        return writer.status == .writing
    }
    let deadline = CFAbsoluteTimeGetCurrent() + timeoutSeconds
    while !input.isReadyForMoreMediaData {
        if writer.status != .writing || CFAbsoluteTimeGetCurrent() >= deadline {
            return false
        }
        Thread.sleep(forTimeInterval: 0.002)
    }
    return writer.status == .writing
}

private func runAsyncSync<T>(_ block: @escaping () async throws -> T) throws -> T {
    let sem = DispatchSemaphore(value: 0)
    var outcome: Result<T, Error>?
    Task {
        do {
            outcome = .success(try await block())
        } catch {
            outcome = .failure(error)
        }
        sem.signal()
    }
    sem.wait()
    return try outcome!.get()
}

private final class KageMp4Writer {
    private let destURL: URL
    private let writer: AVAssetWriter
    private let videoInput: AVAssetWriterInput
    private let audioInput: AVAssetWriterInput?
    private let audioMicInput: AVAssetWriterInput?
    private let videoFmtDesc: CMVideoFormatDescription
    private let audioFmtDesc: CMAudioFormatDescription?

    private var lastVideoPtsHns: Int64 = -1
    private var lastAudioEndSamples: Int64 = 0
    private var lastMicEndSamples: Int64 = 0
    private var finished = false

    init(
        path: String,
        codec: UInt8,
        sequenceHeader: Data,
        includeAudio: Bool,
        includeAudioMic: Bool,
        live: Bool
    ) throws {
        guard let vDesc = createVideoFormatDescription(codec: codec, sequenceHeader: sequenceHeader) else {
            throw NSError(
                domain: "KageMediaMux",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "invalid video sequence header for AVAssetWriter"]
            )
        }

        var aDesc: CMAudioFormatDescription?
        if includeAudio || includeAudioMic {
            guard let createdAudio = createAacFormatDescription() else {
                throw NSError(
                    domain: "KageMediaMux",
                    code: -2,
                    userInfo: [NSLocalizedDescriptionKey: "failed to create AAC CMAudioFormatDescription"]
                )
            }
            aDesc = createdAudio
        }

        let url = URL(fileURLWithPath: path)
        try? FileManager.default.removeItem(at: url)

        let assetWriter = try AVAssetWriter(outputURL: url, fileType: .mp4)
        assetWriter.shouldOptimizeForNetworkUse = false

        let vIn = AVAssetWriterInput(mediaType: .video, outputSettings: nil, sourceFormatHint: vDesc)
        // Without this the writer refuses sound until the next video frame, and a still screen sends none.
        vIn.expectsMediaDataInRealTime = live
        guard assetWriter.canAdd(vIn) else {
            throw NSError(
                domain: "KageMediaMux",
                code: -3,
                userInfo: [NSLocalizedDescriptionKey: "AVAssetWriter cannot add passthrough video input"]
            )
        }
        assetWriter.add(vIn)

        var aIn: AVAssetWriterInput?
        if includeAudio, let ad = aDesc {
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: nil, sourceFormatHint: ad)
            input.expectsMediaDataInRealTime = live
            guard assetWriter.canAdd(input) else {
                throw NSError(
                    domain: "KageMediaMux",
                    code: -4,
                    userInfo: [NSLocalizedDescriptionKey: "AVAssetWriter cannot add passthrough audio input"]
                )
            }
            assetWriter.add(input)
            aIn = input
        }

        var mIn: AVAssetWriterInput?
        if includeAudioMic, let ad = aDesc {
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: nil, sourceFormatHint: ad)
            input.expectsMediaDataInRealTime = live
            guard assetWriter.canAdd(input) else {
                throw NSError(
                    domain: "KageMediaMux",
                    code: -5,
                    userInfo: [NSLocalizedDescriptionKey: "AVAssetWriter cannot add passthrough mic audio input"]
                )
            }
            assetWriter.add(input)
            mIn = input
        }

        guard assetWriter.startWriting() else {
            let msg = assetWriter.error?.localizedDescription ?? "AVAssetWriter.startWriting failed"
            throw NSError(
                domain: "KageMediaMux",
                code: -6,
                userInfo: [NSLocalizedDescriptionKey: msg]
            )
        }
        assetWriter.startSession(atSourceTime: .zero)

        self.destURL = url
        self.writer = assetWriter
        self.videoInput = vIn
        self.audioInput = aIn
        self.audioMicInput = mIn
        self.videoFmtDesc = vDesc
        self.audioFmtDesc = aDesc
    }

    private func input(for track: UInt8) -> AVAssetWriterInput? {
        switch track {
        case 0: return videoInput
        case 1: return audioInput
        case 2: return audioMicInput
        default: return nil
        }
    }

    func isReady(track: UInt8) -> Bool {
        guard !finished, writer.status == .writing else {
            return false
        }
        return input(for: track)?.isReadyForMoreMediaData ?? false
    }

    /// The writer holds back the other tracks while it waits for this one, so it must know that
    /// nothing more is coming.
    func endTrack(_ track: UInt8) {
        guard !finished, writer.status == .writing else {
            return
        }
        input(for: track)?.markAsFinished()
    }

    func append(
        track: UInt8,
        dataPtr: UnsafePointer<UInt8>,
        dataLen: Int,
        ptsHns: Int64,
        durationHns: Int64,
        keyframe: Bool
    ) throws {
        guard !finished else {
            throw NSError(
                domain: "KageMediaMux",
                code: -7,
                userInfo: [NSLocalizedDescriptionKey: "writer already finished"]
            )
        }
        guard dataLen > 0 else {
            return
        }

        if track == 0 {
            guard waitUntilReady(videoInput, writer: writer) else {
                let msg = writer.error?.localizedDescription ?? "AVAssetWriter video input not ready"
                throw NSError(domain: "KageMediaMux", code: -8, userInfo: [NSLocalizedDescriptionKey: msg])
            }
            var adjustedPts = max(0, ptsHns)
            if lastVideoPtsHns >= 0 && adjustedPts <= lastVideoPtsHns {
                adjustedPts = lastVideoPtsHns + 1
            }
            lastVideoPtsHns = adjustedPts

            guard let block = makeBlockBuffer(copying: dataPtr, count: dataLen) else {
                throw NSError(domain: "KageMediaMux", code: -9, userInfo: [NSLocalizedDescriptionKey: "CMBlockBuffer creation failed"])
            }
            var timing = CMSampleTimingInfo(
                duration: CMTime(value: max(1, durationHns), timescale: 10_000_000),
                presentationTimeStamp: CMTime(value: adjustedPts, timescale: 10_000_000),
                decodeTimeStamp: .invalid
            )
            var sampleSize = dataLen
            var sbOut: CMSampleBuffer?
            let status = CMSampleBufferCreateReady(
                allocator: kCFAllocatorDefault,
                dataBuffer: block,
                formatDescription: videoFmtDesc,
                sampleCount: 1,
                sampleTimingEntryCount: 1,
                sampleTimingArray: &timing,
                sampleSizeEntryCount: 1,
                sampleSizeArray: &sampleSize,
                sampleBufferOut: &sbOut
            )
            guard status == noErr, let sb = sbOut else {
                throw NSError(domain: "KageMediaMux", code: Int(status), userInfo: [NSLocalizedDescriptionKey: "CMSampleBufferCreateReady failed (\(status))"])
            }
            if let attachments = CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: true),
               CFArrayGetCount(attachments) > 0,
               let rawDict = CFArrayGetValueAtIndex(attachments, 0) {
                let dict = unsafeBitCast(rawDict, to: CFMutableDictionary.self)
                CFDictionarySetValue(
                    dict,
                    Unmanaged.passUnretained(kCMSampleAttachmentKey_NotSync).toOpaque(),
                    Unmanaged.passUnretained(keyframe ? kCFBooleanFalse : kCFBooleanTrue).toOpaque()
                )
            }
            if !videoInput.append(sb) {
                let msg = writer.error?.localizedDescription ?? "AVAssetWriter failed appending video sample"
                throw NSError(domain: "KageMediaMux", code: -10, userInfo: [NSLocalizedDescriptionKey: msg])
            }
            return
        }

        let targetInput: AVAssetWriterInput? = (track == 2) ? audioMicInput : audioInput
        guard let aIn = targetInput, let aFmt = audioFmtDesc else {
            return
        }
        guard waitUntilReady(aIn, writer: writer) else {
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter audio input not ready"
            throw NSError(domain: "KageMediaMux", code: -11, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        let converted = CMTimeConvertScale(
            CMTime(value: max(0, ptsHns), timescale: 10_000_000),
            timescale: 48_000,
            method: .roundHalfAwayFromZero
        )
        var ptsSamples = max(0, converted.value)
        if track == 2 {
            if ptsSamples < lastMicEndSamples {
                ptsSamples = lastMicEndSamples
            }
            lastMicEndSamples = ptsSamples + 1024
        } else {
            if ptsSamples < lastAudioEndSamples {
                ptsSamples = lastAudioEndSamples
            }
            lastAudioEndSamples = ptsSamples + 1024
        }

        guard let block = makeBlockBuffer(copying: dataPtr, count: dataLen) else {
            throw NSError(domain: "KageMediaMux", code: -12, userInfo: [NSLocalizedDescriptionKey: "CMBlockBuffer audio creation failed"])
        }
        var pktDesc = AudioStreamPacketDescription(
            mStartOffset: 0,
            mVariableFramesInPacket: 0,
            mDataByteSize: UInt32(dataLen)
        )
        var sbOut: CMSampleBuffer?
        let status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            allocator: kCFAllocatorDefault,
            dataBuffer: block,
            formatDescription: aFmt,
            sampleCount: 1,
            presentationTimeStamp: CMTime(value: ptsSamples, timescale: 48_000),
            packetDescriptions: &pktDesc,
            sampleBufferOut: &sbOut
        )
        guard status == noErr, let sb = sbOut else {
            throw NSError(domain: "KageMediaMux", code: Int(status), userInfo: [NSLocalizedDescriptionKey: "CMAudioSampleBufferCreateReadyWithPacketDescriptions failed (\(status))"])
        }
        if !aIn.append(sb) {
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter failed appending audio sample"
            throw NSError(domain: "KageMediaMux", code: -13, userInfo: [NSLocalizedDescriptionKey: msg])
        }
    }

    func finish(cancel: Bool) throws {
        if finished {
            return
        }
        finished = true

        if cancel {
            writer.cancelWriting()
            try? FileManager.default.removeItem(at: destURL)
            return
        }

        if writer.status != .writing {
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter failed before finalize"
            throw NSError(domain: "KageMediaMux", code: -14, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        videoInput.markAsFinished()
        audioInput?.markAsFinished()
        audioMicInput?.markAsFinished()

        let sem = DispatchSemaphore(value: 0)
        writer.finishWriting {
            sem.signal()
        }
        sem.wait()

        if writer.status != .completed {
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter.finishWriting failed"
            throw NSError(domain: "KageMediaMux", code: -15, userInfo: [NSLocalizedDescriptionKey: msg])
        }
    }
}

@_cdecl("kage_mac_mp4_writer_open")
public func kage_mac_mp4_writer_open(
    _ pathUtf8: UnsafePointer<CChar>?,
    _ codec: UInt8,
    _ width: UInt32,
    _ height: UInt32,
    _ seqPtr: UnsafePointer<UInt8>?,
    _ seqLen: Int,
    _ includeAudio: Bool,
    _ includeAudioMic: Bool,
    _ live: Bool,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    let _ = (width, height)
    guard let pathUtf8 = pathUtf8 else {
        outErr?.pointee = makeCString("output path is null")
        return nil
    }
    let path = String(cString: pathUtf8)
    guard let seqPtr = seqPtr, seqLen > 0 else {
        outErr?.pointee = makeCString("empty video sequence header")
        return nil
    }
    let seqData = Data(bytes: seqPtr, count: seqLen)
    do {
        let writer = try KageMp4Writer(
            path: path,
            codec: codec,
            sequenceHeader: seqData,
            includeAudio: includeAudio,
            includeAudioMic: includeAudioMic,
            live: live
        )
        return Unmanaged.passRetained(writer).toOpaque()
    } catch {
        outErr?.pointee = makeCString(error.localizedDescription)
        return nil
    }
}

@_cdecl("kage_mac_mp4_writer_is_ready")
public func kage_mac_mp4_writer_is_ready(
    _ handle: UnsafeMutableRawPointer?,
    _ track: UInt8
) -> Bool {
    guard let handle = handle else {
        return false
    }
    let writer = Unmanaged<KageMp4Writer>.fromOpaque(handle).takeUnretainedValue()
    return writer.isReady(track: track)
}

@_cdecl("kage_mac_mp4_writer_end_track")
public func kage_mac_mp4_writer_end_track(_ handle: UnsafeMutableRawPointer?, _ track: UInt8) {
    guard let handle = handle else {
        return
    }
    Unmanaged<KageMp4Writer>.fromOpaque(handle).takeUnretainedValue().endTrack(track)
}

@_cdecl("kage_mac_mp4_writer_append")
public func kage_mac_mp4_writer_append(
    _ handle: UnsafeMutableRawPointer?,
    _ track: UInt8,
    _ dataPtr: UnsafePointer<UInt8>?,
    _ dataLen: Int,
    _ ptsHns: Int64,
    _ durationHns: Int64,
    _ keyframe: Bool,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle = handle else {
        outErr?.pointee = makeCString("writer handle is null")
        return false
    }
    guard let dataPtr = dataPtr, dataLen > 0 else {
        return true
    }
    let writer = Unmanaged<KageMp4Writer>.fromOpaque(handle).takeUnretainedValue()
    do {
        try writer.append(
            track: track,
            dataPtr: dataPtr,
            dataLen: dataLen,
            ptsHns: ptsHns,
            durationHns: durationHns,
            keyframe: keyframe
        )
        return true
    } catch {
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

@_cdecl("kage_mac_mp4_writer_finish")
public func kage_mac_mp4_writer_finish(
    _ handle: UnsafeMutableRawPointer?,
    _ cancel: Bool,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle = handle else {
        return true
    }
    let writer = Unmanaged<KageMp4Writer>.fromOpaque(handle).takeRetainedValue()
    do {
        try writer.finish(cancel: cancel)
        return true
    } catch {
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

@_cdecl("kage_mac_probe_mp4")
public func kage_mac_probe_mp4(
    _ pathUtf8: UnsafePointer<CChar>?,
    _ outDurationSeconds: UnsafeMutablePointer<Float>?,
    _ outWidth: UnsafeMutablePointer<UInt32>?,
    _ outHeight: UnsafeMutablePointer<UInt32>?,
    _ outFps: UnsafeMutablePointer<UInt32>?,
    _ outHasAudio: UnsafeMutablePointer<Bool>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let pathUtf8 = pathUtf8 else {
        outErr?.pointee = makeCString("probe path is null")
        return false
    }
    let path = String(cString: pathUtf8)
    let url = URL(fileURLWithPath: path)
    let asset = AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])

    do {
        let info: (Float, UInt32, UInt32, UInt32, Bool) = try runAsyncSync {
            let isReadable = try await asset.load(.isReadable)
            let duration = try await asset.load(.duration)
            let videoTracks = try await asset.loadTracks(withMediaType: .video)
            let audioTracks = try await asset.loadTracks(withMediaType: .audio)

            guard isReadable, let vTrack = videoTracks.first else {
                throw NSError(
                    domain: "KageMediaMux",
                    code: -20,
                    userInfo: [NSLocalizedDescriptionKey: "no readable video track in \(path)"]
                )
            }

            let naturalSize = try await vTrack.load(.naturalSize)
            let transform = try await vTrack.load(.preferredTransform)
            let nominalFps = try await vTrack.load(.nominalFrameRate)
            let minFrameDur = try await vTrack.load(.minFrameDuration)
            let trackRange = try await vTrack.load(.timeRange)

            let transformed = naturalSize.applying(transform)
            let width = UInt32(max(0, Int(abs(transformed.width).rounded())))
            let height = UInt32(max(0, Int(abs(transformed.height).rounded())))

            var durSec = CMTimeGetSeconds(duration)
            if !durSec.isFinite || durSec <= 0 {
                let trSec = CMTimeGetSeconds(trackRange.duration)
                durSec = trSec.isFinite && trSec > 0 ? trSec : 0
            }

            let fps: UInt32
            if nominalFps.isFinite && nominalFps > 0 {
                fps = UInt32(nominalFps.rounded())
            } else if minFrameDur.isValid && minFrameDur.isNumeric {
                let fd = CMTimeGetSeconds(minFrameDur)
                fps = fd > 0 ? UInt32((1.0 / fd).rounded()) : 0
            } else {
                fps = 0
            }

            return (Float(max(0.0, durSec)), width, height, fps, !audioTracks.isEmpty)
        }

        outDurationSeconds?.pointee = info.0
        outWidth?.pointee = info.1
        outHeight?.pointee = info.2
        outFps?.pointee = info.3
        outHasAudio?.pointee = info.4
        return true
    } catch {
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

@_cdecl("kage_mac_extract_frame")
public func kage_mac_extract_frame(
    _ pathUtf8: UnsafePointer<CChar>?,
    _ atSeconds: Float,
    _ maxWidth: UInt32,
    _ format: UInt8,
    _ outPtr: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outLen: UnsafeMutablePointer<Int>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let pathUtf8 = pathUtf8 else {
        outErr?.pointee = makeCString("extract frame path is null")
        return false
    }
    let path = String(cString: pathUtf8)
    let url = URL(fileURLWithPath: path)
    let asset = AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])

    do {
        let (duration, srcW, srcH): (CMTime, CGFloat, CGFloat) = try runAsyncSync {
            let dur = try await asset.load(.duration)
            let videoTracks = try await asset.loadTracks(withMediaType: .video)
            guard let vTrack = videoTracks.first else {
                throw NSError(
                    domain: "KageMediaMux",
                    code: -30,
                    userInfo: [NSLocalizedDescriptionKey: "no video track for frame extraction"]
                )
            }
            let naturalSize = try await vTrack.load(.naturalSize)
            let transform = try await vTrack.load(.preferredTransform)
            let displaySize = naturalSize.applying(transform)
            return (dur, abs(displaySize.width), abs(displaySize.height))
        }

        let durSec = CMTimeGetSeconds(duration)
        let safeDur = durSec.isFinite && durSec > 0 ? durSec : 0.0
        let rawTarget = atSeconds.isFinite ? max(0.0, Double(atSeconds)) : 0.0
        let seekSec: Double
        if safeDur > 0.02 {
            seekSec = min(rawTarget, max(0.0, safeDur - 0.02))
        } else {
            seekSec = 0.0
        }

        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero

        if maxWidth > 0 && srcW > Double(maxWidth) && srcW > 0 && srcH > 0 {
            let targetW = Double(maxWidth)
            let targetH = max(1.0, (targetW * srcH / srcW).rounded())
            generator.maximumSize = CGSize(width: targetW, height: targetH)
        }

        let reqTime = CMTime(seconds: seekSec, preferredTimescale: 600)
        let cgImg: CGImage
        if let exact = try? generator.copyCGImage(at: reqTime, actualTime: nil) {
            cgImg = exact
        } else {
            generator.requestedTimeToleranceBefore = CMTime(seconds: 0.5, preferredTimescale: 600)
            generator.requestedTimeToleranceAfter = CMTime(seconds: 0.5, preferredTimescale: 600)
            if let relaxed = try? generator.copyCGImage(at: reqTime, actualTime: nil) {
                cgImg = relaxed
            } else {
                cgImg = try generator.copyCGImage(at: .zero, actualTime: nil)
            }
        }

        let rep = NSBitmapImageRep(cgImage: cgImg)
        let imgData: Data?
        if format == 0 {
            imgData = rep.representation(using: .jpeg, properties: [.compressionFactor: 0.82])
        } else {
            imgData = rep.representation(using: .png, properties: [:])
        }
        guard let encoded = imgData, !encoded.isEmpty else {
            throw NSError(
                domain: "KageMediaMux",
                code: -31,
                userInfo: [NSLocalizedDescriptionKey: "failed to encode extracted frame"]
            )
        }

        let (ptr, len) = allocateOwnedBytes(encoded)
        guard let ptr = ptr, len > 0 else {
            outErr?.pointee = makeCString("failed to allocate frame output buffer")
            return false
        }
        outPtr?.pointee = ptr
        outLen?.pointee = len
        return true
    } catch {
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

private func sliceSampleBufferToWindow(
    _ sampleBuffer: CMSampleBuffer,
    basePts: CMTime,
    endTime: CMTime
) -> CMSampleBuffer? {
    let numSamples = CMSampleBufferGetNumSamples(sampleBuffer)
    guard numSamples > 0 else {
        return nil
    }

    let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
    let dur = CMSampleBufferGetDuration(sampleBuffer)
    let sampleEnd = (dur.isValid && dur.isNumeric && dur.value > 0) ? CMTimeAdd(pts, dur) : pts
    if CMTimeCompare(sampleEnd, basePts) <= 0 || CMTimeCompare(pts, endTime) >= 0 {
        return nil
    }

    if numSamples == 1 {
        return CMTimeCompare(pts, basePts) >= 0 ? sampleBuffer : nil
    }

    var timingCount: CMItemCount = 0
    guard CMSampleBufferGetSampleTimingInfoArray(
        sampleBuffer,
        entryCount: 0,
        arrayToFill: nil,
        entriesNeededOut: &timingCount
    ) == noErr, timingCount > 0 else {
        return CMTimeCompare(pts, basePts) >= 0 ? sampleBuffer : nil
    }

    var timings = [CMSampleTimingInfo](repeating: CMSampleTimingInfo(), count: timingCount)
    guard CMSampleBufferGetSampleTimingInfoArray(
        sampleBuffer,
        entryCount: timingCount,
        arrayToFill: &timings,
        entriesNeededOut: &timingCount
    ) == noErr else {
        return CMTimeCompare(pts, basePts) >= 0 ? sampleBuffer : nil
    }

    func samplePtsAt(_ idx: Int) -> CMTime {
        if timings.count >= numSamples {
            return timings[idx].presentationTimeStamp
        }
        let step = timings[0].duration
        if step.isValid && step.isNumeric && step.value > 0 {
            return CMTimeAdd(timings[0].presentationTimeStamp, CMTimeMultiply(step, multiplier: Int32(idx)))
        }
        if dur.isValid && dur.isNumeric && dur.value > 0 {
            let perSample = CMTimeMultiplyByRatio(dur, multiplier: 1, divisor: Int32(numSamples))
            return CMTimeAdd(timings[0].presentationTimeStamp, CMTimeMultiply(perSample, multiplier: Int32(idx)))
        }
        return timings[0].presentationTimeStamp
    }

    var firstIdx = 0
    while firstIdx < numSamples && CMTimeCompare(samplePtsAt(firstIdx), basePts) < 0 {
        firstIdx += 1
    }
    if firstIdx >= numSamples {
        return nil
    }

    var endIdx = firstIdx
    while endIdx < numSamples && CMTimeCompare(samplePtsAt(endIdx), endTime) < 0 {
        endIdx += 1
    }
    let keepCount = endIdx - firstIdx
    if keepCount <= 0 {
        return nil
    }
    if firstIdx == 0 && keepCount == numSamples {
        return sampleBuffer
    }

    var sliced: CMSampleBuffer?
    let range = CFRange(location: firstIdx, length: keepCount)
    let status = CMSampleBufferCopySampleBufferForRange(
        allocator: kCFAllocatorDefault,
        sampleBuffer: sampleBuffer,
        sampleRange: range,
        sampleBufferOut: &sliced
    )
    guard status == noErr else {
        return nil
    }
    return sliced
}

private func runPassthroughTrimPass(
    asset: AVURLAsset,
    destURL: URL,
    startSeconds: Double,
    endSeconds: Double,
    scanStartSeconds: Double,
    vTrack: AVAssetTrack,
    vFmtDesc: CMFormatDescription,
    preferredTransform: CGAffineTransform,
    audioTracks: [(AVAssetTrack, CMFormatDescription)]
) throws -> (didFindPrecedingSync: Bool, durationSeconds: Float, snappedStartSeconds: Float) {
    try? FileManager.default.removeItem(at: destURL)

    let reader = try AVAssetReader(asset: asset)
    let scanStart = CMTime(seconds: scanStartSeconds, preferredTimescale: 600)
    let endTime = CMTime(seconds: endSeconds, preferredTimescale: 600)
    reader.timeRange = CMTimeRange(start: scanStart, end: endTime)

    let vOut = AVAssetReaderTrackOutput(track: vTrack, outputSettings: nil)
    vOut.alwaysCopiesSampleData = false
    guard reader.canAdd(vOut) else {
        throw NSError(domain: "KageMediaMux", code: -40, userInfo: [NSLocalizedDescriptionKey: "cannot add video reader output"])
    }
    reader.add(vOut)

    var aOuts: [AVAssetReaderTrackOutput] = []
    for (aTrack, _) in audioTracks {
        let aOut = AVAssetReaderTrackOutput(track: aTrack, outputSettings: nil)
        aOut.alwaysCopiesSampleData = false
        if reader.canAdd(aOut) {
            reader.add(aOut)
            aOuts.append(aOut)
        }
    }

    guard reader.startReading() else {
        let msg = reader.error?.localizedDescription ?? "AVAssetReader.startReading failed"
        throw NSError(domain: "KageMediaMux", code: -41, userInfo: [NSLocalizedDescriptionKey: msg])
    }

    var pendingGop: [CMSampleBuffer] = []
    var snappedSyncPts: CMTime?
    var firstPostStartSample: CMSampleBuffer?

    while let sb = vOut.copyNextSampleBuffer() {
        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
        let ptsSec = CMTimeGetSeconds(pts)
        let sync = isSyncSampleBuffer(sb)

        if ptsSec <= startSeconds {
            if sync {
                pendingGop.removeAll(keepingCapacity: true)
                snappedSyncPts = pts
            }
            if snappedSyncPts != nil {
                pendingGop.append(sb)
            }
        } else {
            if snappedSyncPts != nil {
                firstPostStartSample = sb
                break
            }
            if scanStartSeconds > 0.001 {
                reader.cancelReading()
                return (false, 0, 0)
            }
            if sync {
                snappedSyncPts = pts
                pendingGop.append(sb)
                break
            }
        }
    }

    guard let basePts = snappedSyncPts, !pendingGop.isEmpty else {
        reader.cancelReading()
        if scanStartSeconds > 0.001 {
            return (false, 0, 0)
        }
        throw NSError(
            domain: "KageMediaMux",
            code: -42,
            userInfo: [NSLocalizedDescriptionKey: "no sync video frames found in selected trim range"]
        )
    }

    let writer = try AVAssetWriter(outputURL: destURL, fileType: .mp4)
    writer.shouldOptimizeForNetworkUse = false

    let vIn = AVAssetWriterInput(mediaType: .video, outputSettings: nil, sourceFormatHint: vFmtDesc)
    vIn.expectsMediaDataInRealTime = false
    vIn.transform = preferredTransform
    guard writer.canAdd(vIn) else {
        reader.cancelReading()
        throw NSError(domain: "KageMediaMux", code: -43, userInfo: [NSLocalizedDescriptionKey: "cannot add video writer input for trim"])
    }
    writer.add(vIn)

    var activeAudio: [(AVAssetReaderTrackOutput, AVAssetWriterInput, CMTime)] = []
    for (idx, aOut) in aOuts.enumerated() {
        let aFmt = audioTracks[idx].1
        let aIn = AVAssetWriterInput(mediaType: .audio, outputSettings: nil, sourceFormatHint: aFmt)
        aIn.expectsMediaDataInRealTime = false
        if writer.canAdd(aIn) {
            writer.add(aIn)
            activeAudio.append((aOut, aIn, .zero))
        }
    }

    guard writer.startWriting() else {
        reader.cancelReading()
        let msg = writer.error?.localizedDescription ?? "AVAssetWriter.startWriting failed for trim"
        throw NSError(domain: "KageMediaMux", code: -44, userInfo: [NSLocalizedDescriptionKey: msg])
    }
    writer.startSession(atSourceTime: .zero)

    var lastEndPts = basePts

    func writeRetimedVideo(_ sb: CMSampleBuffer) throws {
        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
        let dur = CMSampleBufferGetDuration(sb)
        let sampleEnd = (dur.isValid && dur.isNumeric && dur.value > 0) ? CMTimeAdd(pts, dur) : pts
        if CMTimeCompare(sampleEnd, lastEndPts) > 0 {
            lastEndPts = sampleEnd
        }
        guard let retimed = retimeSampleBuffer(sb, subtract: basePts, clampNonNegative: true) else {
            throw NSError(domain: "KageMediaMux", code: -45, userInfo: [NSLocalizedDescriptionKey: "failed to retime trimmed video sample"])
        }
        guard waitUntilReady(vIn, writer: writer) else {
            let msg = writer.error?.localizedDescription ?? "trim video writer input failed"
            throw NSError(domain: "KageMediaMux", code: -46, userInfo: [NSLocalizedDescriptionKey: msg])
        }
        if !vIn.append(retimed) {
            let msg = writer.error?.localizedDescription ?? "failed appending trimmed video sample"
            throw NSError(domain: "KageMediaMux", code: -47, userInfo: [NSLocalizedDescriptionKey: msg])
        }
    }

    for sb in pendingGop {
        try writeRetimedVideo(sb)
    }

    var nextVideo: CMSampleBuffer? = firstPostStartSample ?? vOut.copyNextSampleBuffer()
    var nextAudio: [CMSampleBuffer?] = Array(repeating: nil, count: activeAudio.count)

    func pullNextAudio(index: Int) -> CMSampleBuffer? {
        let aOut = activeAudio[index].0
        while let sb = aOut.copyNextSampleBuffer() {
            let pts = CMSampleBufferGetPresentationTimeStamp(sb)
            if CMTimeCompare(pts, endTime) >= 0 {
                return nil
            }
            if let sliced = sliceSampleBufferToWindow(sb, basePts: basePts, endTime: endTime) {
                return sliced
            }
        }
        return nil
    }

    for idx in 0..<activeAudio.count {
        nextAudio[idx] = pullNextAudio(index: idx)
    }

    while true {
        if let vSb = nextVideo {
            let vPts = CMSampleBufferGetPresentationTimeStamp(vSb)
            if CMTimeCompare(vPts, endTime) >= 0 {
                nextVideo = nil
            }
        }

        var pickKind = -1
        var pickPts = CMTime.positiveInfinity
        let readyDeadline = CFAbsoluteTimeGetCurrent() + 10.0

        while true {
            var anyPending = false
            var bestAnyKind = -1
            var bestAnyPts = CMTime.positiveInfinity

            if let vSb = nextVideo {
                anyPending = true
                let vPts = CMSampleBufferGetPresentationTimeStamp(vSb)
                if CMTimeCompare(vPts, bestAnyPts) < 0 {
                    bestAnyKind = 0
                    bestAnyPts = vPts
                }
                if vIn.isReadyForMoreMediaData && CMTimeCompare(vPts, pickPts) < 0 {
                    pickKind = 0
                    pickPts = vPts
                }
            }
            for idx in 0..<activeAudio.count {
                if let aSb = nextAudio[idx] {
                    anyPending = true
                    let aPts = CMSampleBufferGetPresentationTimeStamp(aSb)
                    if CMTimeCompare(aPts, bestAnyPts) < 0 {
                        bestAnyKind = idx + 1
                        bestAnyPts = aPts
                    }
                    if activeAudio[idx].1.isReadyForMoreMediaData && CMTimeCompare(aPts, pickPts) < 0 {
                        pickKind = idx + 1
                        pickPts = aPts
                    }
                }
            }

            if !anyPending || pickKind >= 0 {
                break
            }
            if writer.status != .writing || CFAbsoluteTimeGetCurrent() >= readyDeadline {
                pickKind = bestAnyKind
                break
            }
            Thread.sleep(forTimeInterval: 0.002)
        }

        if pickKind < 0 {
            break
        }

        if pickKind == 0, let vSb = nextVideo {
            try writeRetimedVideo(vSb)
            nextVideo = vOut.copyNextSampleBuffer()
        } else {
            let idx = pickKind - 1
            if let aSb = nextAudio[idx] {
                let aIn = activeAudio[idx].1
                if var retimed = retimeSampleBuffer(aSb, subtract: basePts, clampNonNegative: true) {
                    let rawPts = CMSampleBufferGetPresentationTimeStamp(aSb)
                    let minAllowed = activeAudio[idx].2
                    if CMTimeCompare(CMTimeSubtract(rawPts, basePts), minAllowed) < 0 {
                        let targetSub = CMTimeSubtract(rawPts, minAllowed)
                        if let shifted = retimeSampleBuffer(aSb, subtract: targetSub, clampNonNegative: true) {
                            retimed = shifted
                        }
                    }
                    let finalPts = CMSampleBufferGetPresentationTimeStamp(retimed)
                    let finalDur = CMSampleBufferGetDuration(retimed)
                    let nextMin = (finalDur.isValid && finalDur.isNumeric && finalDur.value > 0)
                        ? CMTimeAdd(finalPts, finalDur)
                        : CMTimeAdd(finalPts, CMTime(value: 1, timescale: 48_000))
                    activeAudio[idx].2 = nextMin

                    guard waitUntilReady(aIn, writer: writer) else {
                        let msg = writer.error?.localizedDescription ?? "trim audio writer input failed"
                        reader.cancelReading()
                        writer.cancelWriting()
                        throw NSError(domain: "KageMediaMux", code: -52, userInfo: [NSLocalizedDescriptionKey: msg])
                    }
                    if !aIn.append(retimed) {
                        let msg = writer.error?.localizedDescription ?? "failed appending trimmed audio sample"
                        reader.cancelReading()
                        writer.cancelWriting()
                        throw NSError(domain: "KageMediaMux", code: -53, userInfo: [NSLocalizedDescriptionKey: msg])
                    }
                }
                nextAudio[idx] = pullNextAudio(index: idx)
            }
        }
    }

    if reader.status == .failed {
        let msg = reader.error?.localizedDescription ?? "AVAssetReader failed during trim"
        writer.cancelWriting()
        throw NSError(domain: "KageMediaMux", code: -48, userInfo: [NSLocalizedDescriptionKey: msg])
    }

    vIn.markAsFinished()
    for (_, aIn, _) in activeAudio {
        aIn.markAsFinished()
    }

    let sem = DispatchSemaphore(value: 0)
    writer.finishWriting {
        sem.signal()
    }
    sem.wait()

    if writer.status != .completed {
        let msg = writer.error?.localizedDescription ?? "AVAssetWriter failed finalizing trim"
        throw NSError(domain: "KageMediaMux", code: -49, userInfo: [NSLocalizedDescriptionKey: msg])
    }

    let durOut = Float(max(0.0, CMTimeGetSeconds(CMTimeSubtract(lastEndPts, basePts))))
    let snappedOut = Float(max(0.0, CMTimeGetSeconds(basePts)))
    return (true, durOut, snappedOut)
}

@_cdecl("kage_mac_trim_stream_copy")
public func kage_mac_trim_stream_copy(
    _ sourcePathUtf8: UnsafePointer<CChar>?,
    _ destPathUtf8: UnsafePointer<CChar>?,
    _ startSeconds: Float,
    _ endSeconds: Float,
    _ outDurationSeconds: UnsafeMutablePointer<Float>?,
    _ outSnappedStartSeconds: UnsafeMutablePointer<Float>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let sourcePathUtf8 = sourcePathUtf8, let destPathUtf8 = destPathUtf8 else {
        outErr?.pointee = makeCString("source or destination path is null")
        return false
    }
    let sourceURL = URL(fileURLWithPath: String(cString: sourcePathUtf8))
    let destURL = URL(fileURLWithPath: String(cString: destPathUtf8))
    let asset = AVURLAsset(url: sourceURL, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])

    do {
        let (duration, vTrack, vFmt, transform, audioTracks): (
            CMTime,
            AVAssetTrack,
            CMFormatDescription,
            CGAffineTransform,
            [(AVAssetTrack, CMFormatDescription)]
        ) = try runAsyncSync {
            let dur = try await asset.load(.duration)
            let videoTracks = try await asset.loadTracks(withMediaType: .video)
            let rawAudioTracks = try await asset.loadTracks(withMediaType: .audio)

            guard let vt = videoTracks.first else {
                throw NSError(domain: "KageMediaMux", code: -50, userInfo: [NSLocalizedDescriptionKey: "no video track in source clip"])
            }
            let vDescs = try await vt.load(.formatDescriptions)
            guard let vf = vDescs.first else {
                throw NSError(domain: "KageMediaMux", code: -51, userInfo: [NSLocalizedDescriptionKey: "missing video format description"])
            }
            let xf = try await vt.load(.preferredTransform)

            var aTracks: [(AVAssetTrack, CMFormatDescription)] = []
            for aTrack in rawAudioTracks.prefix(2) {
                let aDescs = try await aTrack.load(.formatDescriptions)
                if let aFmt = aDescs.first {
                    aTracks.append((aTrack, aFmt))
                }
            }
            return (dur, vt, vf, xf, aTracks)
        }

        let durSec = CMTimeGetSeconds(duration)
        let safeStart = startSeconds.isFinite ? max(0.0, Double(startSeconds)) : 0.0
        let rawEnd = endSeconds.isFinite ? max(safeStart + 0.01, Double(endSeconds)) : (safeStart + 1.0)
        let safeEnd = (durSec.isFinite && durSec > 0) ? min(rawEnd, durSec + 0.05) : rawEnd

        let initialScan = max(0.0, safeStart - 15.0)
        let pass1 = try runPassthroughTrimPass(
            asset: asset,
            destURL: destURL,
            startSeconds: safeStart,
            endSeconds: safeEnd,
            scanStartSeconds: initialScan,
            vTrack: vTrack,
            vFmtDesc: vFmt,
            preferredTransform: transform,
            audioTracks: audioTracks
        )
        let result: (Float, Float)
        if pass1.didFindPrecedingSync {
            result = (pass1.durationSeconds, pass1.snappedStartSeconds)
        } else {
            let pass2 = try runPassthroughTrimPass(
                asset: asset,
                destURL: destURL,
                startSeconds: safeStart,
                endSeconds: safeEnd,
                scanStartSeconds: 0.0,
                vTrack: vTrack,
                vFmtDesc: vFmt,
                preferredTransform: transform,
                audioTracks: audioTracks
            )
            result = (pass2.durationSeconds, pass2.snappedStartSeconds)
        }

        outDurationSeconds?.pointee = result.0
        outSnappedStartSeconds?.pointee = result.1
        return true
    } catch {
        try? FileManager.default.removeItem(at: destURL)
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

@_cdecl("kage_mac_export_fit_to_size")
public func kage_mac_export_fit_to_size(
    _ sourcePathUtf8: UnsafePointer<CChar>?,
    _ destPathUtf8: UnsafePointer<CChar>?,
    _ startSeconds: Float,
    _ endSeconds: Float,
    _ outWidth: UInt32,
    _ outHeight: UInt32,
    _ videoBitrateBps: UInt32,
    _ audioBitrateBps: UInt32,
    _ outDurationSeconds: UnsafeMutablePointer<Float>?,
    _ outActualWidth: UnsafeMutablePointer<UInt32>?,
    _ outActualHeight: UnsafeMutablePointer<UInt32>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let sourcePathUtf8 = sourcePathUtf8, let destPathUtf8 = destPathUtf8 else {
        outErr?.pointee = makeCString("source or destination path is null")
        return false
    }
    let sourceURL = URL(fileURLWithPath: String(cString: sourcePathUtf8))
    let destURL = URL(fileURLWithPath: String(cString: destPathUtf8))
    let asset = AVURLAsset(url: sourceURL, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])

    do {
        try? FileManager.default.removeItem(at: destURL)

        let (duration, vTrack, audioTracks, transform, fps): (
            CMTime,
            AVAssetTrack,
            [AVAssetTrack],
            CGAffineTransform,
            Int
        ) = try runAsyncSync {
            let dur = try await asset.load(.duration)
            let videoTracks = try await asset.loadTracks(withMediaType: .video)
            let aTracks = try await asset.loadTracks(withMediaType: .audio)

            guard let vt = videoTracks.first else {
                throw NSError(domain: "KageMediaMux", code: -60, userInfo: [NSLocalizedDescriptionKey: "no video track in source clip"])
            }
            let xf = try await vt.load(.preferredTransform)
            let nominalFps = try await vt.load(.nominalFrameRate)
            let resolvedFps = (nominalFps.isFinite && nominalFps > 0) ? max(1, Int(nominalFps.rounded())) : 30
            return (dur, vt, aTracks, xf, resolvedFps)
        }

        let durSec = CMTimeGetSeconds(duration)
        let safeStart = startSeconds.isFinite ? max(0.0, Double(startSeconds)) : 0.0
        let rawEnd = endSeconds.isFinite ? max(safeStart + 0.05, Double(endSeconds)) : (safeStart + 1.0)
        let safeEnd = (durSec.isFinite && durSec > 0) ? min(rawEnd, durSec + 0.05) : rawEnd

        let finalOutW = max(16, outWidth & ~1)
        let finalOutH = max(16, outHeight & ~1)
        let rotated = abs(transform.b) > 0.5
        let encW = rotated ? finalOutH : finalOutW
        let encH = rotated ? finalOutW : finalOutH

        let reader = try AVAssetReader(asset: asset)
        reader.timeRange = CMTimeRange(
            start: CMTime(seconds: safeStart, preferredTimescale: 600),
            end: CMTime(seconds: safeEnd, preferredTimescale: 600)
        )

        let vReadSettings: [String: Any] = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        let vOut = AVAssetReaderTrackOutput(track: vTrack, outputSettings: vReadSettings)
        vOut.alwaysCopiesSampleData = false
        guard reader.canAdd(vOut) else {
            throw NSError(domain: "KageMediaMux", code: -61, userInfo: [NSLocalizedDescriptionKey: "cannot add decoded video reader output"])
        }
        reader.add(vOut)

        var aOut: AVAssetReaderAudioMixOutput?
        if audioBitrateBps > 0 && !audioTracks.isEmpty {
            let pcmReadSettings: [String: Any] = [
                AVFormatIDKey: kAudioFormatLinearPCM,
                AVSampleRateKey: 48_000,
                AVNumberOfChannelsKey: 2,
                AVLinearPCMBitDepthKey: 16,
                AVLinearPCMIsFloatKey: false,
                AVLinearPCMIsBigEndianKey: false,
                AVLinearPCMIsNonInterleaved: false,
            ]
            let mixOut = AVAssetReaderAudioMixOutput(audioTracks: audioTracks, audioSettings: pcmReadSettings)
            mixOut.alwaysCopiesSampleData = false
            if reader.canAdd(mixOut) {
                reader.add(mixOut)
                aOut = mixOut
            }
        }

        let writer = try AVAssetWriter(outputURL: destURL, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = false

        let vWriteSettings: [String: Any] = [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: Int(encW),
            AVVideoHeightKey: Int(encH),
            AVVideoScalingModeKey: AVVideoScalingModeResizeAspect,
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: Int(max(100_000, videoBitrateBps)),
                AVVideoMaxKeyFrameIntervalKey: fps,
                AVVideoExpectedSourceFrameRateKey: fps,
                AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
                AVVideoAllowFrameReorderingKey: false,
            ],
        ]
        let vIn = AVAssetWriterInput(mediaType: .video, outputSettings: vWriteSettings)
        vIn.expectsMediaDataInRealTime = false
        vIn.transform = transform
        guard writer.canAdd(vIn) else {
            throw NSError(domain: "KageMediaMux", code: -62, userInfo: [NSLocalizedDescriptionKey: "cannot add H.264 video writer input"])
        }
        writer.add(vIn)

        var aIn: AVAssetWriterInput?
        if aOut != nil {
            let aWriteSettings: [String: Any] = [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 48_000,
                AVNumberOfChannelsKey: 2,
                AVEncoderBitRateKey: Int(max(48_000, audioBitrateBps)),
            ]
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: aWriteSettings)
            input.expectsMediaDataInRealTime = false
            if writer.canAdd(input) {
                writer.add(input)
                aIn = input
            } else {
                aOut = nil
            }
        }

        guard reader.startReading() else {
            let msg = reader.error?.localizedDescription ?? "AVAssetReader.startReading failed for export"
            throw NSError(domain: "KageMediaMux", code: -63, userInfo: [NSLocalizedDescriptionKey: msg])
        }
        guard writer.startWriting() else {
            reader.cancelReading()
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter.startWriting failed for export"
            throw NSError(domain: "KageMediaMux", code: -64, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        guard let firstVideo = vOut.copyNextSampleBuffer() else {
            reader.cancelReading()
            writer.cancelWriting()
            throw NSError(domain: "KageMediaMux", code: -65, userInfo: [NSLocalizedDescriptionKey: "no video frames found in the selected range"])
        }
        let basePts = CMSampleBufferGetPresentationTimeStamp(firstVideo)
        writer.startSession(atSourceTime: .zero)

        let firstDur = CMSampleBufferGetDuration(firstVideo)
        var lastVideoEndPts = (firstDur.isValid && firstDur.isNumeric && firstDur.value > 0)
            ? CMTimeAdd(basePts, firstDur)
            : basePts

        guard let firstRetimed = retimeSampleBuffer(firstVideo, subtract: basePts, clampNonNegative: true) else {
            reader.cancelReading()
            writer.cancelWriting()
            throw NSError(domain: "KageMediaMux", code: -66, userInfo: [NSLocalizedDescriptionKey: "failed to retime initial video frame"])
        }
        guard waitUntilReady(vIn, writer: writer), vIn.append(firstRetimed) else {
            let msg = writer.error?.localizedDescription ?? "failed appending initial export video frame"
            reader.cancelReading()
            writer.cancelWriting()
            throw NSError(domain: "KageMediaMux", code: -67, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        let stateLock = NSLock()
        var writeError: String?
        var abortCleanups: [() -> Void] = []
        let group = DispatchGroup()

        func isAborted() -> Bool {
            stateLock.lock()
            let failed = writeError != nil
            stateLock.unlock()
            return failed || writer.status != .writing
        }

        func registerAbortCleanup(_ cleanup: @escaping () -> Void) {
            stateLock.lock()
            abortCleanups.append(cleanup)
            stateLock.unlock()
        }

        func recordFailure(_ message: String) {
            var shouldCancel = false
            var cleanups: [() -> Void] = []
            stateLock.lock()
            if writeError == nil {
                writeError = message
                shouldCancel = true
                cleanups = abortCleanups
            }
            stateLock.unlock()
            if shouldCancel {
                reader.cancelReading()
                writer.cancelWriting()
                for cleanup in cleanups {
                    cleanup()
                }
            }
        }

        let videoQueue = DispatchQueue(label: "kage.export.video")
        group.enter()
        var videoFinished = false
        func finishVideo() {
            if !videoFinished {
                videoFinished = true
                if !isAborted() && writer.status == .writing {
                    vIn.markAsFinished()
                }
                group.leave()
            }
        }
        registerAbortCleanup {
            videoQueue.async {
                finishVideo()
            }
        }
        vIn.requestMediaDataWhenReady(on: videoQueue) {
            if isAborted() {
                finishVideo()
                return
            }
            while vIn.isReadyForMoreMediaData {
                if isAborted() {
                    finishVideo()
                    return
                }
                if let sb = vOut.copyNextSampleBuffer() {
                    let pts = CMSampleBufferGetPresentationTimeStamp(sb)
                    let dur = CMSampleBufferGetDuration(sb)
                    let sampleEnd = (dur.isValid && dur.isNumeric && dur.value > 0) ? CMTimeAdd(pts, dur) : pts
                    stateLock.lock()
                    if CMTimeCompare(sampleEnd, lastVideoEndPts) > 0 {
                        lastVideoEndPts = sampleEnd
                    }
                    stateLock.unlock()

                    if let retimed = retimeSampleBuffer(sb, subtract: basePts, clampNonNegative: true) {
                        if !vIn.append(retimed) {
                            recordFailure(writer.error?.localizedDescription ?? "failed appending export video frame")
                            finishVideo()
                            return
                        }
                    }
                } else {
                    if reader.status == .failed {
                        recordFailure(reader.error?.localizedDescription ?? "AVAssetReader failed reading video")
                    }
                    finishVideo()
                    return
                }
            }
        }
        if isAborted() {
            videoQueue.async {
                finishVideo()
            }
        }

        if let mixOut = aOut, let audioInput = aIn {
            let audioQueue = DispatchQueue(label: "kage.export.audio")
            group.enter()
            var audioFinished = false
            var nextAudioMinPts = CMTime.zero
            func finishAudio() {
                if !audioFinished {
                    audioFinished = true
                    if !isAborted() && writer.status == .writing {
                        audioInput.markAsFinished()
                    }
                    group.leave()
                }
            }
            registerAbortCleanup {
                audioQueue.async {
                    finishAudio()
                }
            }
            audioInput.requestMediaDataWhenReady(on: audioQueue) {
                if isAborted() {
                    finishAudio()
                    return
                }
                while audioInput.isReadyForMoreMediaData {
                    if isAborted() {
                        finishAudio()
                        return
                    }
                    if let sb = mixOut.copyNextSampleBuffer() {
                        let pts = CMSampleBufferGetPresentationTimeStamp(sb)
                        let dur = CMSampleBufferGetDuration(sb)
                        let sampleEnd = (dur.isValid && dur.isNumeric && dur.value > 0) ? CMTimeAdd(pts, dur) : pts
                        if CMTimeCompare(sampleEnd, basePts) <= 0 {
                            continue
                        }
                        if var retimed = retimeSampleBuffer(sb, subtract: basePts, clampNonNegative: true) {
                            let rawPts = CMSampleBufferGetPresentationTimeStamp(sb)
                            if CMTimeCompare(CMTimeSubtract(rawPts, basePts), nextAudioMinPts) < 0 {
                                let targetSub = CMTimeSubtract(rawPts, nextAudioMinPts)
                                if let shifted = retimeSampleBuffer(sb, subtract: targetSub, clampNonNegative: true) {
                                    retimed = shifted
                                }
                            }
                            let fPts = CMSampleBufferGetPresentationTimeStamp(retimed)
                            let fDur = CMSampleBufferGetDuration(retimed)
                            if fDur.isValid && fDur.isNumeric && fDur.value > 0 {
                                nextAudioMinPts = CMTimeAdd(fPts, fDur)
                            }
                            if !audioInput.append(retimed) {
                                recordFailure(writer.error?.localizedDescription ?? "failed appending export audio sample")
                                finishAudio()
                                return
                            }
                        }
                    } else {
                        if reader.status == .failed {
                            recordFailure(reader.error?.localizedDescription ?? "AVAssetReader failed reading audio")
                        }
                        finishAudio()
                        return
                    }
                }
            }
            if isAborted() {
                audioQueue.async {
                    finishAudio()
                }
            }
        }

        group.wait()

        if let errMsg = writeError {
            reader.cancelReading()
            writer.cancelWriting()
            throw NSError(domain: "KageMediaMux", code: -68, userInfo: [NSLocalizedDescriptionKey: errMsg])
        }
        if reader.status == .failed {
            let msg = reader.error?.localizedDescription ?? "AVAssetReader failed during export"
            writer.cancelWriting()
            throw NSError(domain: "KageMediaMux", code: -69, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        let finSem = DispatchSemaphore(value: 0)
        writer.finishWriting {
            finSem.signal()
        }
        finSem.wait()

        if writer.status != .completed {
            let msg = writer.error?.localizedDescription ?? "AVAssetWriter failed finalizing export"
            throw NSError(domain: "KageMediaMux", code: -70, userInfo: [NSLocalizedDescriptionKey: msg])
        }

        let finalDur = Float(max(0.0, CMTimeGetSeconds(CMTimeSubtract(lastVideoEndPts, basePts))))
        let result = (finalDur, finalOutW, finalOutH)

        outDurationSeconds?.pointee = result.0
        outActualWidth?.pointee = result.1
        outActualHeight?.pointee = result.2
        return true
    } catch {
        try? FileManager.default.removeItem(at: destURL)
        outErr?.pointee = makeCString(error.localizedDescription)
        return false
    }
}

@_cdecl("kage_mac_copy_files_to_clipboard")
public func kage_mac_copy_files_to_clipboard(
    _ pathsJsonUtf8: UnsafePointer<CChar>?,
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let pathsJsonUtf8 = pathsJsonUtf8,
          let data = String(cString: pathsJsonUtf8).data(using: .utf8),
          let paths = try? JSONDecoder().decode([String].self, from: data),
          !paths.isEmpty else {
        outErr?.pointee = makeCString("no valid file paths provided for clipboard")
        return false
    }

    let urls = paths.map { NSURL(fileURLWithPath: $0) }
    let pasteboard = NSPasteboard.general
    pasteboard.clearContents()
    guard pasteboard.writeObjects(urls) else {
        outErr?.pointee = makeCString("NSPasteboard writeObjects failed")
        return false
    }
    return true
}

@_cdecl("kage_mac_read_clipboard_file_urls_json")
public func kage_mac_read_clipboard_file_urls_json() -> UnsafeMutablePointer<CChar>? {
    let pasteboard = NSPasteboard.general
    let objs = pasteboard.readObjects(
        forClasses: [NSURL.self],
        options: [.urlReadingFileURLsOnly: true]
    ) as? [URL] ?? []
    let paths = objs.map { $0.path }
    guard let data = try? JSONEncoder().encode(paths),
          let json = String(data: data, encoding: .utf8) else {
        return strdup("[]")
    }
    return strdup(json)
}

@_cdecl("kage_mac_test_slice_multisample_aac")
public func kage_mac_test_slice_multisample_aac(
    _ outErr: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let aacFmt = createAacFormatDescription() else {
        outErr?.pointee = makeCString("failed to create AAC format description")
        return false
    }

    let packetBytes = [UInt8](repeating: 0x21, count: 4 * 16)
    let blockOpt: CMBlockBuffer? = packetBytes.withUnsafeBufferPointer { buf in
        guard let base = buf.baseAddress else { return nil }
        return makeBlockBuffer(copying: base, count: buf.count)
    }
    guard let block = blockOpt else {
        outErr?.pointee = makeCString("failed to create CMBlockBuffer for multi-sample test")
        return false
    }

    var descs = (0..<4).map { idx in
        AudioStreamPacketDescription(
            mStartOffset: Int64(idx * 16),
            mVariableFramesInPacket: 0,
            mDataByteSize: 16
        )
    }

    var multiSbOpt: CMSampleBuffer?
    let createStatus = descs.withUnsafeMutableBufferPointer { descBuf in
        CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            allocator: kCFAllocatorDefault,
            dataBuffer: block,
            formatDescription: aacFmt,
            sampleCount: 4,
            presentationTimeStamp: .zero,
            packetDescriptions: descBuf.baseAddress,
            sampleBufferOut: &multiSbOpt
        )
    }
    guard createStatus == noErr, let multiSb = multiSbOpt else {
        outErr?.pointee = makeCString("CMAudioSampleBufferCreateReadyWithPacketDescriptions failed (\(createStatus))")
        return false
    }

    let t1 = CMTime(value: 1024, timescale: 48_000)
    let t2 = CMTime(value: 2048, timescale: 48_000)
    let t3 = CMTime(value: 3072, timescale: 48_000)
    let t4 = CMTime(value: 4096, timescale: 48_000)

    guard let s1 = sliceSampleBufferToWindow(multiSb, basePts: t1, endTime: t4) else {
        outErr?.pointee = makeCString("sliceSampleBufferToWindow returned nil for [1024..4096)")
        return false
    }
    if CMSampleBufferGetNumSamples(s1) != 3 || CMTimeCompare(CMSampleBufferGetPresentationTimeStamp(s1), t1) != 0 {
        outErr?.pointee = makeCString("unexpected count/PTS for [1024..4096): count=\(CMSampleBufferGetNumSamples(s1))")
        return false
    }

    guard let s2 = sliceSampleBufferToWindow(multiSb, basePts: t2, endTime: t3) else {
        outErr?.pointee = makeCString("sliceSampleBufferToWindow returned nil for [2048..3072)")
        return false
    }
    if CMSampleBufferGetNumSamples(s2) != 1 || CMTimeCompare(CMSampleBufferGetPresentationTimeStamp(s2), t2) != 0 {
        outErr?.pointee = makeCString("unexpected count/PTS for [2048..3072): count=\(CMSampleBufferGetNumSamples(s2))")
        return false
    }

    if sliceSampleBufferToWindow(multiSb, basePts: t4, endTime: CMTime(value: 5120, timescale: 48_000)) != nil {
        outErr?.pointee = makeCString("expected nil for pre-window buffer")
        return false
    }

    return true
}
