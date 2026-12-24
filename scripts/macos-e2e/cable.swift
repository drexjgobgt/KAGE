// Independent CoreAudio tool for the macOS end-to-end audio check. It shares no code with KAGE,
// so a KAGE bug cannot hide itself in the measurement.
//
//   cable list
//   cable default <uid-or-name>
//   cable play <uid-or-name> <tone:hz|file:mono48k.f32> <amplitude> <seconds>   (files loop)
//   cable rec <seconds> <out-prefix> <uid-or-name>...      (writes <prefix><index>.f32 and .json)
//   cable capture <uid> <seconds>                         (AVCaptureSession buffer size and delay)
//   cable key <1|0|c>                                      (posts Option+key system-wide)
import AppKit
import AudioToolbox
import AVFoundation
import Carbon.HIToolbox
import CoreAudio
import Foundation

setvbuf(stdout, nil, _IONBF, 0)

func die(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}
func must(_ what: String, _ status: OSStatus) {
    if status != 0 { die("\(what) failed: OSStatus \(status)") }
}
let system = AudioObjectID(kAudioObjectSystemObject)
func addr(_ s: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: s, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
}
func devices() -> [AudioDeviceID] {
    var a = addr(kAudioHardwarePropertyDevices), size: UInt32 = 0
    AudioObjectGetPropertyDataSize(system, &a, 0, nil, &size)
    var ids = [AudioDeviceID](repeating: 0, count: Int(size) / 4)
    AudioObjectGetPropertyData(system, &a, 0, nil, &size, &ids)
    return ids
}
func str(_ d: AudioDeviceID, _ s: AudioObjectPropertySelector) -> String {
    var a = addr(s), v: Unmanaged<CFString>?, size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(d, &a, 0, nil, &size, &v) == 0, let v = v else { return "?" }
    return v.takeRetainedValue() as String
}
func rate(_ d: AudioDeviceID) -> Double {
    var a = addr(kAudioDevicePropertyNominalSampleRate), v = 0.0, size: UInt32 = 8
    AudioObjectGetPropertyData(d, &a, 0, nil, &size, &v)
    return v
}
func find(_ key: String) -> AudioDeviceID {
    for d in devices() where str(d, kAudioObjectPropertyName) == key || str(d, kAudioDevicePropertyDeviceUID) == key { return d }
    die("no audio device named \(key)")
}
func hostSeconds(_ t: UInt64) -> Double {
    var tb = mach_timebase_info_data_t()
    mach_timebase_info(&tb)
    return Double(t) * Double(tb.numer) / Double(tb.denom) / 1e9
}
/// Unix time of a host-clock timestamp.
func unix(_ host: UInt64) -> Double {
    Date().timeIntervalSince1970 - (hostSeconds(mach_absolute_time()) - hostSeconds(host))
}

final class Stream {
    var unit: AudioUnit!
    // play
    var phase = 0, hz = 0.0, amplitude: Float = 0, file: [Float] = []
    // rec
    var out: UnsafeMutablePointer<Float>!, capacity = 0, count = 0, firstHost: UInt64 = 0, status: OSStatus = 0
    let scratch = UnsafeMutablePointer<Float>.allocate(capacity: 32768)
}
func open(_ device: AudioDeviceID, input: Bool, _ stream: Stream, _ callback: @escaping AURenderCallback) {
    var d = AudioComponentDescription(
        componentType: kAudioUnitType_Output, componentSubType: kAudioUnitSubType_HALOutput,
        componentManufacturer: kAudioUnitManufacturer_Apple, componentFlags: 0, componentFlagsMask: 0)
    must("create unit", AudioComponentInstanceNew(AudioComponentFindNext(nil, &d)!, &stream.unit))
    let u = stream.unit!
    var on: UInt32 = input ? 1 : 0, off: UInt32 = input ? 0 : 1, dev = device
    var f = AudioStreamBasicDescription(
        mSampleRate: 48000, mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: 8, mFramesPerPacket: 1,
        mBytesPerFrame: 8, mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0)
    let fs = UInt32(MemoryLayout.size(ofValue: f))
    must("input io", AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &on, 4))
    must("output io", AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &off, 4))
    must("device", AudioUnitSetProperty(u, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &dev, 4))
    must("format", AudioUnitSetProperty(
        u, kAudioUnitProperty_StreamFormat, input ? kAudioUnitScope_Output : kAudioUnitScope_Input, input ? 1 : 0, &f, fs))
    var cb = AURenderCallbackStruct(inputProc: callback, inputProcRefCon: Unmanaged.passUnretained(stream).toOpaque())
    let cs = UInt32(MemoryLayout.size(ofValue: cb))
    must("callback", input
        ? AudioUnitSetProperty(u, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 0, &cb, cs)
        : AudioUnitSetProperty(u, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, cs))
    must("initialize", AudioUnitInitialize(u))
    must("start", AudioOutputUnitStart(u))
}

final class CaptureProbe: NSObject, AVCaptureAudioDataOutputSampleBufferDelegate {
    var frames: [Int] = [], late: [Double] = []
    func captureOutput(_ o: AVCaptureOutput, didOutput b: CMSampleBuffer, from c: AVCaptureConnection) {
        frames.append(CMSampleBufferGetNumSamples(b))
        let end = CMTimeAdd(CMSampleBufferGetPresentationTimeStamp(b), CMSampleBufferGetDuration(b))
        late.append(CMTimeGetSeconds(CMTimeSubtract(CMClockGetTime(CMClockGetHostTimeClock()), end)) * 1000)
    }
}

let args = Array(CommandLine.arguments.dropFirst())
switch args.first {
case "list":
    print("macOS \(ProcessInfo.processInfo.operatingSystemVersionString)")
    for d in devices() {
        print("\(d)\t\(str(d, kAudioObjectPropertyName))\t\(str(d, kAudioDevicePropertyDeviceUID))\t\(rate(d)) Hz")
    }

case "default" where args.count == 2:
    var a = addr(kAudioHardwarePropertyDefaultOutputDevice), d = find(args[1])
    must("set default output", AudioObjectSetPropertyData(system, &a, 0, nil, 4, &d))

case "play" where args.count == 5:
    let s = Stream()
    let source = String(args[2].dropFirst(5))
    if args[2].hasPrefix("tone:") {
        s.hz = Double(source)!
    } else {
        let data = try! Data(contentsOf: URL(fileURLWithPath: source))
        s.file = data.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
    }
    s.amplitude = Float(args[3])!
    open(find(args[1]), input: false, s) { ctx, _, ts, _, n, list in
        let s = Unmanaged<Stream>.fromOpaque(ctx).takeUnretainedValue()
        if s.firstHost == 0 { s.firstHost = ts.pointee.mHostTime }
        let p = UnsafeMutableAudioBufferListPointer(list!)[0].mData!.assumingMemoryBound(to: Float.self)
        for i in 0..<Int(n) {
            let v: Float
            if s.hz > 0 {
                v = Float(sin(2 * Double.pi * s.hz * Double(s.phase) / 48000)) * s.amplitude
            } else {
                v = s.file[s.phase % s.file.count] * s.amplitude
            }
            p[i * 2] = v
            p[i * 2 + 1] = v
            s.phase += 1
        }
        return 0
    }
    Thread.sleep(forTimeInterval: Double(args[4])!)
    AudioOutputUnitStop(s.unit)
    print("FIRST \(unix(s.firstHost))")

case "rec" where args.count >= 4:
    let seconds = Double(args[1])!
    var streams: [Stream] = []
    for key in args[3...] {
        let s = Stream()
        s.capacity = Int(seconds * 48000)
        s.out = .allocate(capacity: s.capacity)
        open(find(key), input: true, s) { ctx, flags, ts, _, n, _ in
            let s = Unmanaged<Stream>.fromOpaque(ctx).takeUnretainedValue()
            var list = AudioBufferList(
                mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: 2, mDataByteSize: n * 8, mData: s.scratch))
            s.status = AudioUnitRender(s.unit, flags, ts, 1, n, &list)
            if s.status != 0 { return s.status }
            if s.firstHost == 0 { s.firstHost = ts.pointee.mHostTime }
            for i in 0..<Int(n) where s.count < s.capacity {
                s.out[s.count] = s.scratch[i * 2]
                s.count += 1
            }
            return 0
        }
        streams.append(s)
    }
    print("READY")
    Thread.sleep(forTimeInterval: seconds + 0.2)
    for (i, s) in streams.enumerated() {
        AudioOutputUnitStop(s.unit)
        let data = Data(bytes: s.out, count: s.count * 4)
        try! data.write(to: URL(fileURLWithPath: "\(args[2])\(i).f32"))
        let info = "{\"start\":\(unix(s.firstHost)),\"frames\":\(s.count),\"status\":\(s.status)}"
        try! info.write(toFile: "\(args[2])\(i).json", atomically: true, encoding: .utf8)
    }

case "capture" where args.count == 3:
    guard let device = AVCaptureDevice(uniqueID: args[1]) else { die("no capture device") }
    let session = AVCaptureSession(), output = AVCaptureAudioDataOutput(), probe = CaptureProbe()
    session.addInput(try! AVCaptureDeviceInput(device: device))
    output.setSampleBufferDelegate(probe, queue: DispatchQueue(label: "probe"))
    session.addOutput(output)
    session.startRunning()
    Thread.sleep(forTimeInterval: Double(args[2])!)
    session.stopRunning()
    let late = probe.late.sorted()
    if late.isEmpty { die("no buffers") }
    print("AVCaptureSession: \(probe.frames.count) buffers, frames \(probe.frames.min()!)-\(probe.frames.max()!), delay after last sample ms median \(late[late.count / 2]) max \(late.last!)")

case "key" where args.count == 2:
    guard let code = ["1": kVK_ANSI_1, "0": kVK_ANSI_0, "c": kVK_ANSI_C][args[1]] else { die("unknown key") }
    print(Date().timeIntervalSince1970)
    for down in [true, false] {
        let e = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(code), keyDown: down)
        e?.flags = .maskAlternate
        e?.post(tap: .cghidEventTap)
        usleep(40_000)
    }

default:
    die("usage: cable list | default <dev> | play <dev> <tone:hz|file:path> <amp> <s> | rec <s> <prefix> <dev>... | capture <uid> <s> | key <1|0|c>")
}
