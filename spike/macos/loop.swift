// Throwaway probe: play a tone into a virtual cable, record it back, check it.
import AppKit
import AVFoundation
import AudioToolbox
import Carbon.HIToolbox
import CoreAudio
import Foundation

setvbuf(stdout, nil, _IONBF, 0)

func addr(_ s: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: s, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}
func devices() -> [AudioDeviceID] {
    var a = addr(kAudioHardwarePropertyDevices), size: UInt32 = 0
    AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &size)
    var ids = [AudioDeviceID](repeating: 0, count: Int(size) / 4)
    AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &a, 0, nil, &size, &ids)
    return ids
}
func str(_ d: AudioDeviceID, _ s: AudioObjectPropertySelector) -> String {
    var a = addr(s), v: Unmanaged<CFString>?, size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(d, &a, 0, nil, &size, &v) == 0, let v else { return "?" }
    return v.takeRetainedValue() as String
}
func rate(_ d: AudioDeviceID) -> Double {
    var a = addr(kAudioDevicePropertyNominalSampleRate), v = 0.0, size: UInt32 = 8
    AudioObjectGetPropertyData(d, &a, 0, nil, &size, &v); return v
}
func channels(_ d: AudioDeviceID, _ scope: AudioObjectPropertyScope) -> Int {
    var a = addr(kAudioDevicePropertyStreamConfiguration, scope), size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(d, &a, 0, nil, &size) == 0, size > 0 else { return 0 }
    let p = UnsafeMutableRawPointer.allocate(byteCount: Int(size), alignment: 16); defer { p.deallocate() }
    guard AudioObjectGetPropertyData(d, &a, 0, nil, &size, p) == 0 else { return 0 }
    return UnsafeMutableAudioBufferListPointer(p.assumingMemoryBound(to: AudioBufferList.self)).reduce(0) { $0 + Int($1.mNumberChannels) }
}

final class St {
    var unit: AudioUnit?
    var phase = 0, toneOn = true, renders = 0, firstRender: UInt64 = 0
    var rec = [Float](repeating: 0, count: 48000 * 8), n = 0, inErr: OSStatus = 0, inCalls = 0
    var firstLoud: UInt64 = 0
    let buf = UnsafeMutablePointer<Float>.allocate(capacity: 16384)
}
func fmt() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription(mSampleRate: 48000, mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: 8, mFramesPerPacket: 1,
        mBytesPerFrame: 8, mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0)
}
func hal(_ dev: AudioDeviceID, input: Bool, _ st: St) -> OSStatus {
    var d = AudioComponentDescription(componentType: kAudioUnitType_Output, componentSubType: kAudioUnitSubType_HALOutput,
        componentManufacturer: kAudioUnitManufacturer_Apple, componentFlags: 0, componentFlagsMask: 0)
    guard let c = AudioComponentFindNext(nil, &d) else { return -1 }
    AudioComponentInstanceNew(c, &st.unit); let u = st.unit!
    var on: UInt32 = input ? 1 : 0, off: UInt32 = input ? 0 : 1, dv = dev, f = fmt()
    AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1, &on, 4)
    AudioUnitSetProperty(u, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0, &off, 4)
    var e = AudioUnitSetProperty(u, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0, &dv, 4)
    if e != 0 { return e }
    e = input
        ? AudioUnitSetProperty(u, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, 1, &f, UInt32(MemoryLayout.size(ofValue: f)))
        : AudioUnitSetProperty(u, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &f, UInt32(MemoryLayout.size(ofValue: f)))
    if e != 0 { return e }
    let ctx = Unmanaged.passUnretained(st).toOpaque()
    if input {
        var cb = AURenderCallbackStruct(inputProc: { ctx, fl, ts, _, n, _ in
            let s = Unmanaged<St>.fromOpaque(ctx).takeUnretainedValue()
            var bl = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(mNumberChannels: 2, mDataByteSize: n * 8, mData: s.buf))
            s.inCalls += 1
            let e = AudioUnitRender(s.unit!, fl, ts, 1, n, &bl)
            if e != 0 { s.inErr = e; return e }
            for i in 0..<Int(n) where s.n < s.rec.count {
                let v = s.buf[i * 2]; s.rec[s.n] = v; s.n += 1
                if s.firstLoud == 0 && abs(v) > 0.05 { s.firstLoud = mach_absolute_time() }
            }
            return 0
        }, inputProcRefCon: ctx)
        e = AudioUnitSetProperty(u, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, 0, &cb, UInt32(MemoryLayout.size(ofValue: cb)))
    } else {
        var cb = AURenderCallbackStruct(inputProc: { ctx, _, _, _, n, bl in
            let s = Unmanaged<St>.fromOpaque(ctx).takeUnretainedValue()
            if s.renders == 0 { s.firstRender = mach_absolute_time() }
            s.renders += 1
            let p = UnsafeMutableAudioBufferListPointer(bl!)[0].mData!.assumingMemoryBound(to: Float.self)
            for i in 0..<Int(n) {
                let v = s.toneOn ? Float(sin(2 * Double.pi * 1000 * Double(s.phase) / 48000)) * 0.5 : 0
                p[i * 2] = v; p[i * 2 + 1] = v; s.phase += 1
            }
            return 0
        }, inputProcRefCon: ctx)
        e = AudioUnitSetProperty(u, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, UInt32(MemoryLayout.size(ofValue: cb)))
    }
    if e != 0 { return e }
    e = AudioUnitInitialize(u); if e != 0 { return e }
    return AudioOutputUnitStart(u)
}
func goertzel(_ x: ArraySlice<Float>, _ f: Double) -> Double {
    let c = 2 * cos(2 * Double.pi * f / 48000); var a = 0.0, b = 0.0
    for v in x { let t = Double(v) + c * a - b; b = a; a = t }
    return sqrt(max(0, a * a + b * b - c * a * b)) * 2 / Double(x.count)
}
func ms(_ a: UInt64, _ b: UInt64) -> Double {
    var tb = mach_timebase_info_data_t(); mach_timebase_info(&tb)
    return (Double(b) - Double(a)) * Double(tb.numer) / Double(tb.denom) / 1e6
}
func loop(_ dev: AudioDeviceID, tone: Bool) {
    let i = St(), o = St(); o.toneOn = tone
    let ei = hal(dev, input: true, i); Thread.sleep(forTimeInterval: 0.5)
    let eo = hal(dev, input: false, o)
    Thread.sleep(forTimeInterval: 4)
    if let u = o.unit { AudioOutputUnitStop(u) }; if let u = i.unit { AudioOutputUnitStop(u) }
    let mid = i.n > 96000 ? i.rec[48000..<96000] : i.rec[0..<max(1, i.n)]
    let rms = sqrt(mid.reduce(0.0) { $0 + Double($1) * Double($1) } / Double(mid.count))
    print("LOOP tone=\(tone) startIn=\(ei) startOut=\(eo) inCalls=\(i.inCalls) inErr=\(i.inErr) frames=\(i.n) renders=\(o.renders) rms=\(rms) a1000=\(goertzel(mid, 1000)) a1700=\(goertzel(mid, 1700)) latencyMs=\(i.firstLoud > 0 ? ms(o.firstRender, i.firstLoud) : -1)")
}

print("OS", ProcessInfo.processInfo.operatingSystemVersionString)
print("MIC_TCC", AVCaptureDevice.authorizationStatus(for: .audio).rawValue, "(0=notDetermined 2=denied 3=authorized)")
for d in devices() {
    print("DEV id=\(d) name=\(str(d, kAudioObjectPropertyName)) uid=\(str(d, kAudioDevicePropertyDeviceUID)) in=\(channels(d, kAudioObjectPropertyScopeInput)) out=\(channels(d, kAudioObjectPropertyScopeOutput)) rate=\(rate(d))")
}
for d in devices() where str(d, kAudioObjectPropertyName).contains("BlackHole") || str(d, kAudioObjectPropertyName).contains("VB-Cable") || str(d, kAudioObjectPropertyName).contains("CABLE") {
    print("== \(str(d, kAudioObjectPropertyName))")
    loop(d, tone: false)
    loop(d, tone: true)
}

// Hotkeys: does Carbon accept Option-only combos, and do they fire?
var fired: [UInt32: Int] = [:]
var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
InstallEventHandler(GetApplicationEventTarget(), { _, ev, _ in
    var h = EventHotKeyID()
    GetEventParameter(ev, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID), nil, MemoryLayout<EventHotKeyID>.size, nil, &h)
    fired[h.id, default: 0] += 1; return 0
}, 1, &spec, nil, nil)
for (id, key) in [(UInt32(1), kVK_ANSI_1), (UInt32(2), kVK_ANSI_0)] {
    var r: EventHotKeyRef?
    print("HOTKEY register id=\(id) status=\(RegisterEventHotKey(UInt32(key), UInt32(optionKey), EventHotKeyID(signature: 1, id: id), GetApplicationEventTarget(), 0, &r))")
}
print("AXPost", CGPreflightPostEventAccess())
DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
    for key in [kVK_ANSI_1, kVK_ANSI_0] {
        for down in [true, false] {
            let e = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(key), keyDown: down); e?.flags = .maskAlternate
            e?.post(tap: .cghidEventTap); usleep(50000)
        }
    }
}
DispatchQueue.main.asyncAfter(deadline: .now() + 3) { print("HOTKEY fired", fired); exit(0) }
NSApplication.shared.setActivationPolicy(.accessory)
NSApplication.shared.run()
