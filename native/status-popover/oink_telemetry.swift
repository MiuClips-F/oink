import Foundation
import Darwin
import CoreGraphics

// Native, read-only telemetry used by the detail pages. The popover's menu-bar
// snapshot comes from Oink's backend; this collector adds per-core scheduling
// data, memory breakdowns, process rankings and richer power/network metadata
// that Foundation exposes to the same unprivileged user.

struct CPUClusterReading: Identifiable, Equatable {
    let id: Int
    let name: String
    let coreCount: Int
    let usage: Double?
    let coreIds: Range<Int>
}

struct CPUTelemetry: Equatable {
    var total: Double
    var user: Double
    var system: Double
    var nice: Double
    var idle: Double
    var logicalCores: Int
    var clusters: [CPUClusterReading]
}

struct ProcessReading: Identifiable, Equatable {
    let name: String
    let path: String
    let cpuPercent: Double
    let memoryBytes: UInt64
    var id: String { name }
}

struct MemoryTelemetry: Equatable {
    var wiredBytes: UInt64?
    var compressedBytes: UInt64?
    var cachedBytes: UInt64?
    var appBytes: UInt64?
    var freeBytes: UInt64?
    var pressureLevel: String
    var freePercent: Int?
}

struct BatteryTelemetry: Equatable {
    var voltageVolts: Double?
    var currentAmps: Double?
    var watts: Double?
    var maximumCapacityPercent: Int?
    var cycleCount: Int?
    var condition: String?
    var designCapacityMah: Int?
    var fullChargeCapacityMah: Int?
}

struct NetworkTelemetry: Equatable {
    var service: String?
    var ipv4: String?
    var ipv6: String?
    var router: String?
    var dns: [String] = []
}

struct SystemTelemetry: Equatable {
    var cpu: CPUTelemetry? = nil
    var gpuName: String? = nil
    var gpuCores: Int? = nil
    var memory: MemoryTelemetry? = nil
    var battery: BatteryTelemetry? = nil
    var network: NetworkTelemetry? = nil
    var appsCPU: [ProcessReading] = []
    var appsMemory: [ProcessReading] = []
}

struct TelemetryUpdate {
    var cpu: CPUTelemetry? = nil
    var gpuName: String? = nil
    var gpuCores: Int? = nil
    var memory: MemoryTelemetry? = nil
    var battery: BatteryTelemetry? = nil
    var network: NetworkTelemetry? = nil
    var appsCPU: [ProcessReading]? = nil
    var appsMemory: [ProcessReading]? = nil
}

private enum CommandOutput {
    static func run(_ path: String, _ arguments: [String]) -> String? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do {
            try process.run()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { return nil }
            return String(data: data, encoding: .utf8)
        } catch {
            return nil
        }
    }
}

private func sysctlInteger(_ name: String) -> Int? {
    var value: Int32 = 0
    var size = MemoryLayout<Int32>.size
    guard sysctlbyname(name, &value, &size, nil, 0) == 0 else { return nil }
    return Int(value)
}

private func sysctlString(_ name: String) -> String? {
    var size = 0
    guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return nil }
    var buffer = [CChar](repeating: 0, count: size + 1)
    guard sysctlbyname(name, &buffer, &size, nil, 0) == 0 else { return nil }
    return String(cString: buffer)
}

/// Per-logical-CPU scheduler ticks from Mach, aggregated into the hardware
/// performance levels advertised by sysctl (Super / Performance / Efficiency).
final class CPUSampler {
    private struct Ticks {
        var user: UInt32
        var system: UInt32
        var idle: UInt32
        var nice: UInt32
    }

    private struct Topology {
        let name: String
        let count: Int
    }

    private let topology: [Topology]
    private var previous: [Ticks]? = nil
    let logicalCores: Int

    init() {
        var levels: [Topology] = []
        for index in 0..<8 {
            guard let raw = sysctlString("hw.perflevel\(index).name"),
                  let count = sysctlInteger("hw.perflevel\(index).logicalcpu"), count > 0 else { break }
            let key = raw.lowercased()
            let localized: String
            if key.contains("super") { localized = "超级核" }
            else if key.contains("performance") { localized = "性能核心" }
            else if key.contains("efficiency") { localized = "能效核心" }
            else { localized = raw }
            levels.append(Topology(name: localized, count: count))
        }
        topology = levels
        logicalCores = levels.reduce(0) { $0 + $1.count } > 0
            ? levels.reduce(0) { $0 + $1.count }
            : (sysctlInteger("hw.logicalcpu") ?? ProcessInfo.processInfo.processorCount)
    }

    private static func readTicks() -> [Ticks]? {
        var processorCount: natural_t = 0
        var info: processor_info_array_t?
        var infoCount: mach_msg_type_number_t = 0
        let result = host_processor_info(
            mach_host_self(), PROCESSOR_CPU_LOAD_INFO, &processorCount, &info, &infoCount)
        guard result == KERN_SUCCESS, let info else { return nil }
        defer {
            let address = vm_address_t(UInt(bitPattern: info))
            let size = vm_size_t(infoCount) * vm_size_t(MemoryLayout<integer_t>.stride)
            vm_deallocate(mach_task_self_, address, size)
        }
        var readings: [Ticks] = []
        readings.reserveCapacity(Int(processorCount))
        for cpu in 0..<Int(processorCount) {
            let base = cpu * Int(CPU_STATE_MAX)
            guard base + 3 < Int(infoCount) else { break }
            readings.append(Ticks(
                user: UInt32(bitPattern: info[base + Int(CPU_STATE_USER)]),
                system: UInt32(bitPattern: info[base + Int(CPU_STATE_SYSTEM)]),
                idle: UInt32(bitPattern: info[base + Int(CPU_STATE_IDLE)]),
                nice: UInt32(bitPattern: info[base + Int(CPU_STATE_NICE)])))
        }
        return readings
    }

    func sample() -> CPUTelemetry? {
        guard let next = Self.readTicks() else { return nil }
        guard let before = previous, before.count == next.count else {
            previous = next
            return nil
        }
        previous = next
        func delta(_ now: UInt32, _ old: UInt32) -> Double { Double(now &- old) }
        var perCore: [(user: Double, system: Double, idle: Double, nice: Double)] = []
        var user = 0.0, system = 0.0, idle = 0.0, nice = 0.0
        for index in next.indices {
            let u = delta(next[index].user, before[index].user)
            let s = delta(next[index].system, before[index].system)
            let i = delta(next[index].idle, before[index].idle)
            let n = delta(next[index].nice, before[index].nice)
            perCore.append((u, s, i, n))
            user += u; system += s; idle += i; nice += n
        }
        let total = user + system + idle + nice
        guard total > 0 else { return nil }
        var offset = 0
        var clusters: [CPUClusterReading] = []
        for (index, level) in topology.enumerated() {
            let upper = min(next.count, offset + level.count)
            var cUser = 0.0, cSystem = 0.0, cIdle = 0.0, cNice = 0.0
            if offset < upper {
                for core in offset..<upper {
                    cUser += perCore[core].user; cSystem += perCore[core].system
                    cIdle += perCore[core].idle; cNice += perCore[core].nice
                }
            }
            let cTotal = cUser + cSystem + cIdle + cNice
            clusters.append(CPUClusterReading(
                id: index, name: level.name, coreCount: level.count,
                usage: cTotal > 0 ? (1.0 - cIdle / cTotal) * 100.0 : nil,
                coreIds: offset..<max(offset, upper)))
            offset = upper
        }
        return CPUTelemetry(
            total: (1.0 - idle / total) * 100.0,
            user: user / total * 100.0,
            system: system / total * 100.0,
            nice: nice / total * 100.0,
            idle: idle / total * 100.0,
            logicalCores: next.count,
            clusters: clusters)
    }
}

enum SystemTelemetryProbe {
    private static func dictionary(_ output: String) -> [String: Int] {
        var result: [String: Int] = [:]
        for line in output.split(separator: "\n") {
            let pieces = line.split(separator: ":", maxSplits: 1)
            guard pieces.count == 2 else { continue }
            let key = pieces[0].trimmingCharacters(in: CharacterSet(charactersIn: "\" "))
            let raw = pieces[1].trimmingCharacters(in: CharacterSet(charactersIn: " .\""))
            if let value = Int(raw) { result[key] = value }
        }
        return result
    }

    static func gpuInfo() -> (String?, Int?) {
        guard let text = CommandOutput.run("/usr/sbin/system_profiler", ["-json", "SPDisplaysDataType"]),
              let data = text.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let displays = root["SPDisplaysDataType"] as? [[String: Any]],
              let first = displays.first else { return (nil, nil) }
        let model = first["sppci_model"] as? String ?? first["_name"] as? String
        let cores = (first["sppci_cores"] as? String).flatMap(Int.init)
        return (model, cores)
    }

    static func memory() -> MemoryTelemetry? {
        guard let text = CommandOutput.run("/usr/bin/vm_stat", []) else { return nil }
        let values = dictionary(text)
        let pageSize = values["page size of anon"] == nil
            ? memoryPageSize(from: text)
            : UInt64(values["page size of anon"] ?? 0)
        func bytes(_ key: String) -> UInt64? { values[key].map { UInt64(max(0, $0)) * pageSize } }
        var level = "正常"
        if let value = sysctlInteger("kern.memorystatus_vm_pressure_level") {
            if value >= 4 { level = "严重" } else if value >= 2 { level = "警告" }
        }
        var freePercent: Int? = nil
        if let pressure = CommandOutput.run("/usr/bin/memory_pressure", ["-Q"]),
           let range = pressure.range(of: "free percentage:") {
            let tail = pressure[range.upperBound...]
            let digits = tail.trimmingCharacters(in: .whitespacesAndNewlines).prefix { $0.isNumber }
            freePercent = Int(digits)
        }
        let free = (bytes("Pages free") ?? 0) + (bytes("Pages speculative") ?? 0)
        return MemoryTelemetry(
            wiredBytes: bytes("Pages wired down"),
            compressedBytes: bytes("Pages occupied by compressor"),
            cachedBytes: bytes("File-backed pages"),
            appBytes: bytes("Anonymous pages"),
            freeBytes: free > 0 ? free : nil,
            pressureLevel: level,
            freePercent: freePercent)
    }

    private static func memoryPageSize(from text: String) -> UInt64 {
        guard let range = text.range(of: "page size of ") else { return 16384 }
        let digits = text[range.upperBound...].prefix { $0.isNumber }
        return UInt64(digits) ?? 16384
    }

    private static func displayName(for path: String) -> String {
        if path.contains("/DeepSeek Harness") { return "DeepSeek Harness" }
        if path.contains("Oink-smooth.app") { return "Oink" }
        if let range = path.range(of: ".app/Contents/") {
            return String(path[..<range.lowerBound]).components(separatedBy: "/").last ?? path
        }
        if let range = path.range(of: ".app/") {
            return String(path[..<range.lowerBound]).components(separatedBy: "/").last ?? path
        }
        return path.components(separatedBy: "/").last ?? path
    }

    static func processes() -> ([ProcessReading], [ProcessReading])? {
        guard let text = CommandOutput.run("/bin/ps", ["-axo", "pid=,%cpu=,rss=,comm="]) else { return nil }
        struct Aggregate { var cpu: Double; var memory: UInt64; var path: String }
        var grouped: [String: Aggregate] = [:]
        for line in text.split(separator: "\n") {
            let fields = line.split(separator: " ", maxSplits: 3, omittingEmptySubsequences: true)
            guard fields.count == 4, let cpu = Double(fields[1]), let rssKiB = UInt64(fields[2]) else { continue }
            let path = String(fields[3])
            let name = displayName(for: path)
            let memory = rssKiB * 1024
            if var current = grouped[name] {
                current.cpu += cpu
                current.memory = current.memory &+ memory
                // Prefer a stable .app path for the icon when available.
                if !current.path.contains(".app/") && path.contains(".app/") { current.path = path }
                grouped[name] = current
            } else {
                grouped[name] = Aggregate(cpu: cpu, memory: memory, path: path)
            }
        }
        let all = grouped.map { name, value in
            ProcessReading(name: name, path: value.path, cpuPercent: value.cpu, memoryBytes: value.memory)
        }
        let cpu = all.filter { $0.cpuPercent >= 0.05 }
            .sorted { $0.cpuPercent == $1.cpuPercent ? $0.memoryBytes > $1.memoryBytes : $0.cpuPercent > $1.cpuPercent }
            .prefix(8).map { $0 }
        let memory = all.filter { $0.memoryBytes > 0 }
            .sorted { $0.memoryBytes == $1.memoryBytes ? $0.cpuPercent > $1.cpuPercent : $0.memoryBytes > $1.memoryBytes }
            .prefix(8).map { $0 }
        return (cpu, memory)
    }

    private static func integer(_ key: String, in text: String) -> Int? {
        guard let expression = try? NSRegularExpression(pattern: "\"\(NSRegularExpression.escapedPattern(for: key))\"\\s*=\\s*([0-9]+)") else { return nil }
        let range = NSRange(text.startIndex..<text.endIndex, in: text)
        guard let match = expression.firstMatch(in: text, range: range),
              let valueRange = Range(match.range(at: 1), in: text) else { return nil }
        return Int(text[valueRange])
    }

    private static func unsignedInteger(_ key: String, in text: String) -> UInt64? {
        guard let expression = try? NSRegularExpression(pattern: "\"\(NSRegularExpression.escapedPattern(for: key))\"\\s*=\\s*([0-9]+)") else { return nil }
        let range = NSRange(text.startIndex..<text.endIndex, in: text)
        guard let match = expression.firstMatch(in: text, range: range),
              let valueRange = Range(match.range(at: 1), in: text) else { return nil }
        return UInt64(text[valueRange])
    }

    static func battery() -> BatteryTelemetry? {
        guard let text = CommandOutput.run("/usr/sbin/ioreg", ["-rn", "AppleSmartBattery", "-d", "1", "-w0"]),
              !text.isEmpty else { return nil }
        var voltage: Double? = nil
        var current: Double? = nil
        var watts: Double? = nil
        if let mv = integer("Voltage", in: text), mv > 0 {
            voltage = Double(mv) / 1000.0
            if let raw = unsignedInteger("Amperage", in: text) {
                // Discharging current is stored as a packed two's-complement
                // value. Reading it as positive-only drops the reading.
                let signed = Int64(bitPattern: raw)
                let amps = Double(signed) / 1000.0
                current = amps
                watts = abs(amps * Double(mv) / 1000.0)
            }
        }
        let design = integer("DesignCapacity", in: text)
        let full = integer("AppleRawMaxCapacity", in: text) ?? integer("FullChargeCapacity", in: text)
        var health: Int? = nil
        var condition: String? = nil
        if let design, design > 0, let full {
            let percentage = min(120, Int((Double(full) / Double(design) * 100.0).rounded()))
            health = percentage
            condition = percentage >= 80 ? "正常" : "建议维修"
        }
        return BatteryTelemetry(
            voltageVolts: voltage, currentAmps: current, watts: watts,
            maximumCapacityPercent: health,
            cycleCount: integer("CycleCount", in: text),
            condition: condition, designCapacityMah: design, fullChargeCapacityMah: full)
    }

    static func network(service: String?, fallbackIP: String?) -> NetworkTelemetry? {
        guard let service, !service.isEmpty else {
            return fallbackIP.map { NetworkTelemetry(service: nil, ipv4: $0, ipv6: nil, router: nil, dns: []) }
        }
        let info = CommandOutput.run("/usr/sbin/networksetup", ["-getinfo", service]) ?? ""
        var fields: [String: String] = [:]
        for line in info.split(separator: "\n") {
            let pieces = line.split(separator: ":", maxSplits: 1)
            guard pieces.count == 2 else { continue }
            fields[pieces[0].trimmingCharacters(in: .whitespaces)] =
                pieces[1].trimmingCharacters(in: .whitespaces)
        }
        var ipv6 = fields["IPv6 IP address"]
        if ipv6 == "none" || ipv6?.isEmpty == true { ipv6 = nil }
        var dns: [String] = []
        let dnsOutput = CommandOutput.run("/usr/sbin/networksetup", ["-getdnsservers", service]) ?? ""
        if dnsOutput.contains("aren't any") || dnsOutput.contains("not set") {
            if let scutil = CommandOutput.run("/usr/sbin/scutil", ["--dns"]),
               let regex = try? NSRegularExpression(pattern: "nameserver\\[0\\]\\s*:\\s*([0-9a-fA-F:.]+)") {
                let range = NSRange(scutil.startIndex..<scutil.endIndex, in: scutil)
                if let match = regex.firstMatch(in: scutil, range: range),
                   let valueRange = Range(match.range(at: 1), in: scutil) {
                    dns = [String(scutil[valueRange])]
                }
            }
        } else {
            dns = dnsOutput.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        }
        return NetworkTelemetry(
            service: service,
            ipv4: fields["IP address"] ?? fallbackIP,
            ipv6: ipv6,
            router: fields["Router"],
            dns: dns)
    }
}

final class TelemetryCollector {
    private let queue = DispatchQueue(label: "com.hachiwii.oink.status-popover.telemetry", qos: .utility)
    private let cpu = CPUSampler()
    private var tick = 0
    private var loadedGPU = false
    private var gpuName: String? = nil
    private var gpuCores: Int? = nil

    func start(includeApps: Bool, service: String?, ip: String?, update: @escaping (TelemetryUpdate) -> Void) {
        queue.async { [self] in
            tick += 1
            var patch = TelemetryUpdate()
            if let reading = cpu.sample() { patch.cpu = reading }
            if tick == 1 || tick % 3 == 0 { patch.memory = SystemTelemetryProbe.memory() }
            if includeApps && (tick == 1 || tick % 2 == 0), let rankings = SystemTelemetryProbe.processes() {
                patch.appsCPU = rankings.0
                patch.appsMemory = rankings.1
            }
            if tick == 1 || tick % 5 == 0 {
                patch.battery = SystemTelemetryProbe.battery()
                patch.network = SystemTelemetryProbe.network(service: service, fallbackIP: ip)
            }
            if !loadedGPU {
                loadedGPU = true
                let info = SystemTelemetryProbe.gpuInfo()
                gpuName = info.0
                gpuCores = info.1
            }
            if loadedGPU, gpuName != nil || gpuCores != nil {
                patch.gpuName = gpuName
                patch.gpuCores = gpuCores
            }
            DispatchQueue.main.async { update(patch) }
        }
    }
}
