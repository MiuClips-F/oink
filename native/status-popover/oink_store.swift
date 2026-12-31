import AppKit
import SwiftUI
import Carbon
import Foundation

enum PopoverRoute: Equatable {
    case dashboard
    case cpu
    case gpu
    case memory
    case disk
    case network
    case fan
    case battery
    case vpn
    case inputSources
    case settings
    case about
}

struct MetricHistory: Codable, Equatable {
    var cpu: [Double] = []
    var gpu: [Double] = []
    var memory: [Double] = []
    var diskIO: [Double] = []
    var diskRead: [Double] = []
    var diskWrite: [Double] = []
    var networkDownload: [Double] = []
    var networkUpload: [Double] = []
    var fan: [Double] = []
    var battery: [Double] = []

    mutating func trim(_ maximum: Int) {
        func keepLast(_ values: inout [Double]) {
            if values.count > maximum { values.removeFirst(values.count - maximum) }
        }
        keepLast(&cpu); keepLast(&gpu); keepLast(&memory); keepLast(&diskIO)
        keepLast(&diskRead); keepLast(&diskWrite); keepLast(&networkDownload)
        keepLast(&networkUpload); keepLast(&fan); keepLast(&battery)
    }
}

/// UI state plus user-triggered controls. All privileged changes go through
/// Oink's existing helpers; this process never silently changes system state.
final class Store: ObservableObject {
    @Published var snapshot = Snapshot()
    @Published var route: PopoverRoute = .dashboard
    @Published var outputVolume: Double = 50
    @Published var inputVolume: Double = 50
    @Published var brightness: Double = 50
    @Published var inputMuted = false
    @Published var bluetoothPowered: Bool = true
    @Published var bluetoothDevices: [BluetoothDeviceReading] = []
    @Published var bluetoothActivity: [String: BluetoothDeviceActivity] = [:]
    @Published var bluetoothTransitioning = false
    @Published var toast: String? = nil
    @Published var batteryExpanded = false
    @Published var inputMethodName: String = InputMethod.currentName()
    @Published var inputMethodID: String = InputMethod.currentID()
    @Published var inputSources: [InputSourceOption] = []
    @Published var telemetry = SystemTelemetry()
    @Published var processesExpanded = false

    @Published var temperatureFull: Bool {
        didSet { defaults.set(temperatureFull, forKey: "oink.popover.temperatureFull") }
    }
    @Published var topAppsEnabled: Bool {
        didSet { defaults.set(topAppsEnabled, forKey: "oink.popover.topAppsEnabled") }
    }
    @Published var keepHistory: Bool {
        didSet {
            defaults.set(keepHistory, forKey: "oink.popover.keepHistory")
            if keepHistory { persistHistory(force: true) } else {
                try? FileManager.default.removeItem(at: historyFileURL)
            }
        }
    }
    @Published var historyMinutes: Int {
        didSet {
            defaults.set(historyMinutes, forKey: "oink.popover.historyMinutes")
            trimHistory()
            persistHistory(force: true)
        }
    }
    @Published var history = MetricHistory()
    @Published var sessionDownloadBytes: UInt64 = 0
    @Published var sessionUploadBytes: UInt64 = 0

    var requestClose: (() -> Void)? = nil
    var requestResize: (() -> Void)? = nil
    private let defaults = UserDefaults.standard
    private let telemetryCollector = TelemetryCollector()
    private var telemetryTimer: Timer? = nil
    private var lastIngest: Date? = nil
    private var lastHistoryWrite = Date.distantPast
    private var lastOutputEdit = Date.distantPast
    private var lastInputEdit = Date.distantPast
    private var lastBrightnessEdit = Date.distantPast
    private var pendingOutput: DispatchWorkItem? = nil
    private var pendingInput: DispatchWorkItem? = nil
    private var pendingBrightness: DispatchWorkItem? = nil
    private var caffeinateProcess: Process? = nil
    private var keepAwakeOverride: Bool? = nil
    private var keepAwakeOverrideUntil = Date.distantPast
    private var bluetoothRefreshInFlight = false
    private var bluetoothOverride: Bool? = nil
    private var bluetoothOverrideUntil = Date.distantPast
    private var pollTicks = 0

    var outputMuted: Bool { snapshot.audio_muted == true }

    init() {
        temperatureFull = defaults.object(forKey: "oink.popover.temperatureFull") as? Bool ?? false
        topAppsEnabled = defaults.object(forKey: "oink.popover.topAppsEnabled") as? Bool ?? true
        keepHistory = defaults.object(forKey: "oink.popover.keepHistory") as? Bool ?? false
        let storedMinutes = defaults.object(forKey: "oink.popover.historyMinutes") as? Int ?? 5
        historyMinutes = [1, 5, 15, 30].contains(storedMinutes) ? storedMinutes : 5
        if keepHistory { loadHistory() }
        collectTelemetry()
        refreshBluetooth()
        telemetryTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            guard let self else { return }
            self.collectTelemetry()
            self.pollTicks += 1
            // IOBluetooth pairing state changes rarely. The explicit refresh
            // button and connect/disconnect actions still refresh immediately;
            // periodic background scanning must not run every five seconds.
            if self.pollTicks % 10 == 0 { self.refreshBluetooth() }
        }
    }

    deinit { telemetryTimer?.invalidate() }

    // MARK: Navigation and passive detail telemetry

    func navigate(_ destination: PopoverRoute) {
        withAnimation(.easeInOut(duration: 0.14)) { route = destination }
        if destination == .cpu || destination == .memory { collectTelemetry() }
        requestResize?()
    }

    func back() {
        if route == .dashboard { requestClose?() } else { navigate(.dashboard) }
    }

    func collectTelemetry() {
        let service = snapshot.network_service
        let ip = snapshot.network_ip
        // `ps` rankings are only visible on these two detail pages. Sampling
        // them while the dashboard is open wastes CPU on every popup refresh.
        let needsAppRanking = topAppsEnabled && (route == .cpu || route == .memory)
        telemetryCollector.start(
            includeApps: needsAppRanking, service: service, ip: ip) { [weak self] patch in
                guard let self else { return }
                var next = self.telemetry
                if let value = patch.cpu { next.cpu = value }
                if let value = patch.gpuName { next.gpuName = value }
                if let value = patch.gpuCores { next.gpuCores = value }
                if let value = patch.memory { next.memory = value }
                if let value = patch.battery { next.battery = value }
                if let value = patch.network { next.network = value }
                if let value = patch.appsCPU { next.appsCPU = value }
                if let value = patch.appsMemory { next.appsMemory = value }
                self.telemetry = next
            }
    }

    func refreshNow() {
        collectTelemetry()
        refreshBluetooth()
        showToast("正在刷新系统状态")
    }

    // MARK: Snapshot ingestion, rolling history and session totals

    func ingest(_ incoming: Snapshot) {
        let now = Date()
        let elapsed = max(0.0, min(10.0, now.timeIntervalSince(lastIngest ?? now)))
        if elapsed > 0 {
            if let rate = incoming.network_download_rate {
                let (value, overflow) = sessionDownloadBytes.addingReportingOverflow(UInt64(Double(rate) * elapsed))
                if !overflow { sessionDownloadBytes = value }
            }
            if let rate = incoming.network_upload_rate {
                let (value, overflow) = sessionUploadBytes.addingReportingOverflow(UInt64(Double(rate) * elapsed))
                if !overflow { sessionUploadBytes = value }
            }
        }
        lastIngest = now
        snapshot = incoming
        if let override = keepAwakeOverride, now < keepAwakeOverrideUntil {
            snapshot.screen_keep_awake = override
        } else {
            keepAwakeOverride = nil
        }
        if let override = bluetoothOverride, now < bluetoothOverrideUntil {
            snapshot.bluetooth_powered = override
        } else if let powered = incoming.bluetooth_powered, !bluetoothTransitioning {
            bluetoothOverride = nil
            bluetoothPowered = powered
        }
        if now.timeIntervalSince(lastOutputEdit) > 8, let value = incoming.audio_output_volume {
            outputVolume = Double(min(100, max(0, value)))
        }
        if now.timeIntervalSince(lastInputEdit) > 8, let value = incoming.audio_input_volume {
            inputVolume = Double(min(100, max(0, value)))
        }
        if now.timeIntervalSince(lastBrightnessEdit) > 8, let value = incoming.display_brightness {
            brightness = min(100, max(0, value * 100.0))
        }
        record(incoming)
    }

    private func append(_ values: inout [Double], _ value: Double?, limit: Int) {
        guard let value, value.isFinite else { return }
        values.append(max(0, value))
        if values.count > limit { values.removeFirst(values.count - limit) }
    }

    private func record(_ value: Snapshot) {
        let limit = max(60, historyMinutes * 30)
        var next = history
        append(&next.cpu, value.cpu_percent.map(Double.init), limit: limit)
        append(&next.gpu, value.gpu_usage_percent, limit: limit)
        append(&next.memory, value.ram_percent.map(Double.init), limit: limit)
        append(&next.fan, value.fan_rpm, limit: limit)
        append(&next.battery, value.battery_percent.map(Double.init), limit: limit)
        append(&next.networkDownload, value.network_download_rate.map(Double.init), limit: limit)
        append(&next.networkUpload, value.network_upload_rate.map(Double.init), limit: limit)
        if value.disk_read_bytes_per_second != nil || value.disk_write_bytes_per_second != nil {
            let read = value.disk_read_bytes_per_second ?? 0
            let write = value.disk_write_bytes_per_second ?? 0
            append(&next.diskRead, Double(read), limit: limit)
            append(&next.diskWrite, Double(write), limit: limit)
            append(&next.diskIO, Double(read &+ write), limit: limit)
        }
        history = next
        persistHistory(force: false)
    }

    func trimHistory() {
        let limit = max(60, historyMinutes * 30)
        var next = history
        next.trim(limit)
        history = next
    }

    var historyFileURL: URL {
        let directory = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Oink", isDirectory: true)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory.appendingPathComponent("status-popover-trends.json")
    }

    private func loadHistory() {
        guard let data = try? Data(contentsOf: historyFileURL),
              let stored = try? JSONDecoder().decode(MetricHistory.self, from: data) else { return }
        history = stored
        trimHistory()
    }

    func persistHistory(force: Bool) {
        guard keepHistory else { return }
        let now = Date()
        guard force || now.timeIntervalSince(lastHistoryWrite) >= 5 else { return }
        lastHistoryWrite = now
        guard let data = try? JSONEncoder().encode(history) else { return }
        try? data.write(to: historyFileURL, options: .atomic)
    }

    func flushHistory() { persistHistory(force: true) }

    // MARK: Direct controls

    func toggleBatteryExpanded() { batteryExpanded.toggle() }

    func setOutput(_ value: Double) {
        outputVolume = min(100, max(0, value.rounded()))
        lastOutputEdit = Date()
        pendingOutput?.cancel()
        let item = DispatchWorkItem { [weak self] in
            Shell.runAsync("/usr/bin/osascript", ["-e", "set volume output volume \(Int(self?.outputVolume.rounded() ?? value))"])
        }
        pendingOutput = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: item)
    }

    func setInput(_ value: Double) {
        inputVolume = min(100, max(0, value.rounded()))
        lastInputEdit = Date()
        pendingInput?.cancel()
        let item = DispatchWorkItem { [weak self] in
            Shell.runAsync("/usr/bin/osascript", ["-e", "set volume input volume \(Int(self?.inputVolume.rounded() ?? value))"])
        }
        pendingInput = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: item)
    }

    func setBrightness(_ value: Double) {
        brightness = min(100, max(0, value))
        lastBrightnessEdit = Date()
        pendingBrightness?.cancel()
        let target = brightness
        let item = DispatchWorkItem {
            DispatchQueue.global(qos: .userInitiated).async { DisplayServices.setBrightness(target / 100.0) }
        }
        pendingBrightness = item
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.045, execute: item)
    }

    func toggleOutputMute() {
        let target = !(snapshot.audio_muted ?? false)
        Shell.runAsync("/usr/bin/osascript", ["-e", "set volume output muted \(target ? "true" : "false")"]) { [weak self] status in
            guard let self else { return }
            if status == 0 {
                var next = self.snapshot
                next.audio_muted = target
                self.snapshot = next
                self.showToast(target ? "已静音" : "已取消静音")
            } else { self.showToast("未能切换静音状态") }
        }
    }

    func toggleInputMute() {
        let target = !inputMuted
        Shell.runAsync("/usr/bin/osascript", ["-e", "set volume input muted \(target ? "true" : "false")"]) { [weak self] status in
            guard let self else { return }
            if status == 0 {
                self.inputMuted = target
                self.showToast(target ? "麦克风已静音" : "已取消麦克风静音")
            } else { self.showToast("未能切换输入静音状态") }
        }
    }

    private var pidFile: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Oink/status-keep-awake.pid")
    }

    func toggleKeepAwake() {
        if snapshot.screen_keep_awake == true || caffeinateProcess?.isRunning == true {
            if let process = caffeinateProcess, process.isRunning { process.terminate() }
            else if let text = try? String(contentsOf: pidFile, encoding: .utf8),
                    let pid = Int32(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 1 { kill(pid, SIGTERM) }
            try? FileManager.default.removeItem(at: pidFile)
            caffeinateProcess = nil
            keepAwakeOverride = false
            keepAwakeOverrideUntil = Date().addingTimeInterval(8)
            snapshot.screen_keep_awake = false
            return
        }
        do {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/caffeinate")
            process.arguments = ["-d", "-i", "-t", "0"]
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            try process.run()
            caffeinateProcess = process
            try? "\(process.processIdentifier)\n".write(to: pidFile, atomically: true, encoding: .utf8)
            keepAwakeOverride = true
            keepAwakeOverrideUntil = Date().addingTimeInterval(8)
            snapshot.screen_keep_awake = true
        } catch { showToast("无法开启屏幕常亮") }
    }

    private func helper(_ name: String) -> URL? {
        guard let executable = Bundle.main.executableURL else { return nil }
        let url = executable.deletingLastPathComponent().appendingPathComponent(name)
        return FileManager.default.isExecutableFile(atPath: url.path) ? url : nil
    }

    private func privilegedPowerCommand(_ verb: String, _ enabled: Bool, completion: @escaping (Bool) -> Void) {
        guard let helper = helper("oink-power-helper") else { completion(false); return }
        let command = "\(Shell.quote(helper.path)) \(verb) \(enabled ? "1" : "0")"
        let script = "on run argv\n do shell script (item 1 of argv) with administrator privileges with prompt \"Oink 需要管理员授权来更改 macOS 电源设置。\"\nend run"
        Shell.runAsync("/usr/bin/osascript", ["-e", script, command]) { status in completion(status == 0) }
    }

    func toggleLidSleep() {
        let target = !(snapshot.system_sleep_disabled ?? false)
        privilegedPowerCommand("set-sleep-disabled", target) { [weak self] success in
            guard let self else { return }
            if success {
                var next = self.snapshot
                next.system_sleep_disabled = target
                self.snapshot = next
                self.showToast(target ? "已开启合盖不睡" : "已恢复合盖睡眠")
            } else { self.showToast("未更改睡眠设置") }
        }
    }

    func setLowPower(_ enabled: Bool) {
        privilegedPowerCommand("set-low-power", enabled) { [weak self] success in
            guard let self else { return }
            if success {
                var next = self.snapshot
                next.low_power = enabled
                self.snapshot = next
                self.showToast(enabled ? "已开启低电量模式" : "已关闭低电量模式")
            } else { self.showToast("未更改低电量模式") }
        }
    }

    func setHighPower(_ enabled: Bool) {
        guard snapshot.high_power != nil else { showToast("此 Mac 不支持高性能模式"); return }
        privilegedPowerCommand("set-high-power", enabled) { [weak self] success in
            guard let self else { return }
            if success {
                var next = self.snapshot
                next.high_power = enabled
                self.snapshot = next
                self.showToast(enabled ? "已开启高性能模式" : "已关闭高性能模式")
            } else { self.showToast("未更改高性能模式") }
        }
    }

    func chargeToFull() {
        guard let helper = helper("oink-powerui-helper") else {
            showToast("缺少 Oink 充电助手")
            return
        }
        Shell.runAsync(helper.path, ["charge-to-full"]) { [weak self] status in
            self?.showToast(status == 0 ? "已请求立即充满电" : "当前无法立即充满电")
        }
    }

    func toggleWiFi() {
        guard let interface = snapshot.wifi_interface, !interface.isEmpty else {
            showToast("未检测到 Wi‑Fi 接口")
            return
        }
        let target = !(snapshot.wifi_power ?? false)
        Shell.runAsync("/usr/sbin/networksetup", ["-setairportpower", interface, target ? "on" : "off"]) { [weak self] status in
            guard let self else { return }
            if status == 0 {
                var next = self.snapshot
                next.wifi_power = target
                self.snapshot = next
                self.showToast(target ? "Wi‑Fi 已开启" : "Wi‑Fi 已关闭")
            } else { self.showToast("未能更改 Wi‑Fi 电源") }
        }
    }

    // MARK: Bluetooth power and paired-device connections

    /// IOBluetooth calls are synchronous and connection attempts may wait for
    /// the remote radio, so all of them run off the main thread.
    func refreshBluetooth(showFeedback: Bool = false) {
        guard !bluetoothRefreshInFlight else {
            if showFeedback { showToast("正在刷新蓝牙状态…") }
            return
        }
        bluetoothRefreshInFlight = true
        DispatchQueue.global(qos: .utility).async { [weak self] in
            guard let self else { return }
            let powered = BluetoothBridge.powerState()
            let devices: [BluetoothDeviceReading]? = powered == true ? BluetoothBridge.pairedDevices() : (powered == false ? [] : nil)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.bluetoothRefreshInFlight = false
                // A device-level connect/disconnect owns the row state until
                // it finishes. Do not let an older periodic refresh replace
                // the connecting indicator (or its result) with stale data.
                if self.bluetoothTransitioning || !self.bluetoothActivity.isEmpty { return }
                if let powered {
                    let now = Date()
                    if self.bluetoothOverride == nil || now >= self.bluetoothOverrideUntil {
                        self.bluetoothOverride = nil
                        self.bluetoothOverrideUntil = .distantPast
                        self.bluetoothPowered = powered
                        self.snapshot.bluetooth_powered = powered
                    }
                    if powered == false { self.bluetoothActivity.removeAll() }
                }
                if let devices { self.bluetoothDevices = devices }
                if showFeedback {
                    if powered == nil { self.showToast("无法读取蓝牙电源状态") }
                    else if powered == true && devices == nil { self.showToast("无法读取已配对设备，请检查蓝牙权限") }
                    else { self.showToast("已刷新蓝牙状态") }
                }
            }
        }
    }

    func toggleBluetooth() {
        guard !bluetoothTransitioning else { return }
        let target = !bluetoothPowered
        let previous = bluetoothPowered
        bluetoothTransitioning = true
        bluetoothPowered = target
        snapshot.bluetooth_powered = target
        bluetoothOverride = target
        bluetoothOverrideUntil = Date().addingTimeInterval(12)
        showToast(target ? "正在开启蓝牙…" : "正在关闭蓝牙…")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let accepted = BluetoothBridge.setPower(target)
            var actual = BluetoothBridge.powerState()
            // The controller update can arrive shortly after the preference
            // call returns. Poll briefly rather than reporting a false failure.
            var attempts = 0
            while accepted, actual != target, attempts < 10 {
                Thread.sleep(forTimeInterval: 0.25)
                actual = BluetoothBridge.powerState()
                attempts += 1
            }
            let devices: [BluetoothDeviceReading]? = actual == true ? BluetoothBridge.pairedDevices() : (actual == false ? [] : nil)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.bluetoothTransitioning = false
                self.bluetoothActivity.removeAll()
                if let actual {
                    self.bluetoothPowered = actual
                    self.snapshot.bluetooth_powered = actual
                    self.bluetoothOverride = actual
                    self.bluetoothOverrideUntil = Date().addingTimeInterval(10)
                } else {
                    self.bluetoothPowered = previous
                    self.snapshot.bluetooth_powered = previous
                    self.bluetoothOverride = nil
                    self.bluetoothOverrideUntil = .distantPast
                }
                if let devices { self.bluetoothDevices = devices }
                if let actual, actual == target {
                    self.showToast(target ? "蓝牙已开启" : "蓝牙已关闭")
                } else {
                    self.showToast("蓝牙状态未发生变化")
                }
            }
        }
    }

    func toggleBluetoothDevice(_ device: BluetoothDeviceReading) {
        guard bluetoothPowered, bluetoothActivity[device.id] == nil else { return }
        let target = !device.connected
        bluetoothActivity[device.id] = target ? .connecting : .disconnecting
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let result = BluetoothBridge.setConnection(address: device.id, connect: target)
            let refreshed = BluetoothBridge.pairedDevices()
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.bluetoothActivity.removeValue(forKey: device.id)
                if let refreshed {
                    self.bluetoothDevices = refreshed
                } else if let index = self.bluetoothDevices.firstIndex(where: { $0.id == device.id }) {
                    self.bluetoothDevices[index].connected = result.connected
                }
                if result.connected == target {
                    self.showToast(target ? "已连接 \(device.name)" : "已断开 \(device.name)")
                } else {
                    self.showToast(target ? "连接失败，请确认设备已开机并在范围内" : "断开失败")
                }
            }
        }
    }

    // MARK: Keyboard input-source chooser

    func openInputSources() {
        inputSources = InputMethod.enabledOptions()
        let current = InputMethod.current()
        inputMethodID = current.id
        inputMethodName = current.name
        navigate(.inputSources)
    }

    func selectInputMethod(_ id: String) {
        guard let selected = InputMethod.select(id: id) else {
            showToast("切换输入法失败")
            inputSources = InputMethod.enabledOptions()
            return
        }
        inputMethodID = id
        inputMethodName = selected
        // Re-read public TIS state after the system commits the selection so
        // the checkmark always reflects the actually active keyboard source.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12) { [weak self] in
            guard let self else { return }
            let actual = InputMethod.current()
            self.inputMethodID = actual.id
            self.inputMethodName = actual.name
            self.inputSources = InputMethod.enabledOptions()
        }
    }

    // MARK: Navigation to real system settings and Oink

    func openSettings() { navigate(.settings) }

    func openSystemSettings(_ identifier: String) {
        guard let url = URL(string: "x-apple.systempreferences:\(identifier)") else { return }
        if NSWorkspace.shared.open(url) {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) { [weak self] in self?.requestClose?() }
        } else { showToast("无法打开系统设置") }
    }

    func openOinkApp() {
        guard let executable = Bundle.main.executableURL else { return }
        let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(at: app, configuration: configuration) { [weak self] _, _ in
            DispatchQueue.main.async { self?.requestClose?() }
        }
    }

    func openActivityMonitor() {
        let url = URL(fileURLWithPath: "/System/Applications/Utilities/Activity Monitor.app")
        guard FileManager.default.fileExists(atPath: url.path) else {
            showToast("未找到活动监视器")
            return
        }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(at: url, configuration: configuration) { [weak self] _, error in
            DispatchQueue.main.async {
                if error != nil { self?.showToast("无法打开活动监视器") }
                else { self?.requestClose?() }
            }
        }
    }

    func restoreDefaults() {
        temperatureFull = false
        topAppsEnabled = true
        keepHistory = false
        historyMinutes = 5
        history = MetricHistory()
        sessionDownloadBytes = 0
        sessionUploadBytes = 0
        showToast("已恢复默认设置")
    }

    func showToast(_ message: String) {
        toast = message
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.4) { [weak self] in
            if self?.toast == message { self?.toast = nil }
        }
    }
}
