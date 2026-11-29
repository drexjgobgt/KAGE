import CoreGraphics
import Darwin
import Foundation
import IOKit

private struct KageMonitorInfo: Codable {
    let index: UInt32
    let name: String
    let width: UInt32
    let height: UInt32
    let refresh_hz: UInt32
    let primary: Bool
    let adapter: String
}

private func queryGpuAdapterName() -> String {
    let matching = IOServiceMatching("IOAccelerator")
    let service = IOServiceGetMatchingService(kIOMainPortDefault, matching)
    if service != 0 {
        defer { IOObjectRelease(service) }
        if let prop = IORegistryEntryCreateCFProperty(
            service,
            "model" as CFString,
            kCFAllocatorDefault,
            0
        )?.takeRetainedValue() {
            if let str = prop as? String {
                let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty {
                    return trimmed
                }
            } else if let data = prop as? Data {
                let raw = String(decoding: data, as: UTF8.self)
                    .trimmingCharacters(
                        in: CharacterSet(charactersIn: "\0").union(.whitespacesAndNewlines)
                    )
                if !raw.isEmpty {
                    return raw
                }
            }
        }
    }

    var size: size_t = 0
    if sysctlbyname("machdep.cpu.brand_string", nil, &size, nil, 0) == 0, size > 0 {
        var buf = [CChar](repeating: 0, count: Int(size))
        if sysctlbyname("machdep.cpu.brand_string", &buf, &size, nil, 0) == 0 {
            let brand = String(cString: buf).trimmingCharacters(in: .whitespacesAndNewlines)
            if !brand.isEmpty {
                return brand
            }
        }
    }

    return "Apple GPU"
}

@_cdecl("kage_mac_bridge_version")
public func kage_mac_bridge_version() -> UInt32 {
    return 1
}

@_cdecl("kage_mac_uptime_hns")
public func kage_mac_uptime_hns() -> Int64 {
    let ns = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
    return Int64(ns / 100)
}

@_cdecl("kage_mac_free_disk_bytes")
public func kage_mac_free_disk_bytes(_ pathUtf8: UnsafePointer<CChar>?) -> Int64 {
    guard let pathUtf8 = pathUtf8 else { return -1 }
    let rawPath = String(cString: pathUtf8)
    if rawPath.isEmpty { return -1 }

    var url = URL(fileURLWithPath: rawPath)
    let fm = FileManager.default
    while !fm.fileExists(atPath: url.path) {
        let parent = url.deletingLastPathComponent()
        if parent.path == url.path { break }
        url = parent
    }

    var stat = statvfs()
    if statvfs(url.path, &stat) != 0 {
        return -1
    }

    let blockSize = UInt64(stat.f_frsize != 0 ? stat.f_frsize : stat.f_bsize)
    let availBlocks = UInt64(stat.f_bavail)
    let (bytes, overflow) = availBlocks.multipliedReportingOverflow(by: blockSize)
    if overflow || bytes > UInt64(Int64.max) {
        return Int64.max
    }
    return Int64(bytes)
}

@_cdecl("kage_mac_process_rss_bytes")
public func kage_mac_process_rss_bytes() -> UInt64 {
    let byteCount = MemoryLayout<rusage_info_v2>.stride
    let raw = UnsafeMutableRawPointer.allocate(
        byteCount: byteCount,
        alignment: MemoryLayout<rusage_info_v2>.alignment
    )
    defer { raw.deallocate() }
    memset(raw, 0, byteCount)

    let rusagePtr = raw.bindMemory(to: rusage_info_t?.self, capacity: 1)
    guard proc_pid_rusage(getpid(), RUSAGE_INFO_V2, rusagePtr) == 0 else {
        return 0
    }

    let info = raw.bindMemory(to: rusage_info_v2.self, capacity: 1).pointee
    return info.ri_resident_size > 0 ? info.ri_resident_size : info.ri_phys_footprint
}

@_cdecl("kage_mac_enumerate_monitors_json")
public func kage_mac_enumerate_monitors_json() -> UnsafeMutablePointer<CChar>? {
    var count: UInt32 = 0
    guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else {
        return strdup("[]")
    }

    var displays = [CGDirectDisplayID](repeating: 0, count: Int(count))
    guard CGGetActiveDisplayList(count, &displays, &count) == .success else {
        return strdup("[]")
    }

    let adapterName = queryGpuAdapterName()
    var result: [KageMonitorInfo] = []
    result.reserveCapacity(Int(count))

    for idx in 0..<Int(count) {
        let displayID = displays[idx]
        let mode = CGDisplayCopyDisplayMode(displayID)
        let pixelW: UInt32
        let pixelH: UInt32
        let refreshHz: UInt32

        if let mode = mode {
            pixelW = UInt32(max(0, mode.pixelWidth))
            pixelH = UInt32(max(0, mode.pixelHeight))
            let rate = mode.refreshRate
            refreshHz = rate > 0.0 ? UInt32(rate.rounded()) : 0
        } else {
            pixelW = UInt32(CGDisplayPixelsWide(displayID))
            pixelH = UInt32(CGDisplayPixelsHigh(displayID))
            refreshHz = 0
        }

        let isPrimary = CGDisplayIsMain(displayID) != 0
        let isBuiltin = CGDisplayIsBuiltin(displayID) != 0
        let isRetina = mode.map { $0.pixelWidth > $0.width } ?? false

        let name: String
        if isBuiltin {
            name = isRetina ? "Built-in Retina Display" : "Built-in Display"
        } else {
            name = "External Display \(idx + 1)"
        }

        result.append(KageMonitorInfo(
            index: UInt32(idx),
            name: name,
            width: pixelW,
            height: pixelH,
            refresh_hz: refreshHz,
            primary: isPrimary,
            adapter: adapterName
        ))
    }

    let encoder = JSONEncoder()
    guard let data = try? encoder.encode(result),
          let json = String(data: data, encoding: .utf8) else {
        return strdup("[]")
    }
    return strdup(json)
}

@_cdecl("kage_mac_free_cstring")
public func kage_mac_free_cstring(_ ptr: UnsafeMutablePointer<CChar>?) {
    guard let ptr = ptr else { return }
    free(ptr)
}
