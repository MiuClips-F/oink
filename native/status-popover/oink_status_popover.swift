import AppKit
import SwiftUI
import CoreGraphics
import Carbon
import Darwin

// Oink's own Status Trio-style menu-bar dashboard. The backend owns the single
// NSStatusItem and streams its public status snapshot over stdin, one JSON
// object per line. This process only renders the popover and performs the
// control the user explicitly clicked; it does not read Status Trio's files.

struct Snapshot: Decodable, Equatable {
    var cpu_percent: Int? = nil
    var cpu_temperature_c: Double? = nil
    var cpu_temperature_max_c: Double? = nil
    var gpu_usage_percent: Double? = nil
    var gpu_temperature_c: Double? = nil
    var gpu_temperature_max_c: Double? = nil
    var gpu_memory_used_bytes: UInt64? = nil
    var ram_percent: Int? = nil
    var ram_used_bytes: UInt64? = nil
    var ram_total_bytes: UInt64? = nil
    var swap_used_bytes: UInt64? = nil
    var swap_total_bytes: UInt64? = nil
    var disk_percent: Int? = nil
    var disk_used_bytes: UInt64? = nil
    var disk_total_bytes: UInt64? = nil
    var disk_read_bytes_per_second: UInt64? = nil
    var disk_write_bytes_per_second: UInt64? = nil
    var fan_count: Int? = nil
    var fan_rpm: Double? = nil
    var fan_rpms: [Double]? = nil
    var fan_average_rpm: Double? = nil
    var fan_limit_rpm: Double? = nil
    var fan_rpm_limits: [Double]? = nil
    var battery_percent: Int? = nil
    var battery_temperature_c: Double? = nil
    var battery_charging: Bool? = nil
    var battery_power_source: String? = nil
    var battery_time_remaining: String? = nil
    var input_power_watts: Double? = nil
    var system_power_watts: Double? = nil
    var battery_power_watts: Double? = nil
    var adapter_watts: Double? = nil
    var low_power: Bool? = nil
    var high_power: Bool? = nil
    var wifi_interface: String? = nil
    var wifi_ssid: String? = nil
    var wifi_associated: Bool? = nil
    var wifi_ip: String? = nil
    var wifi_power: Bool? = nil
    var network_download_rate: UInt64? = nil
    var network_upload_rate: UInt64? = nil
    var network_interface: String? = nil
    var network_service: String? = nil
    var network_ip: String? = nil
    var vpn_connected: Bool? = nil
    var vpn_name: String? = nil
    var bluetooth_powered: Bool? = nil
    var bluetooth_count: Int? = nil
    var bluetooth_names: [String]? = nil
    var bluetooth_paired_names: [String]? = nil
    var audio_output: String? = nil
    var audio_output_volume: Int? = nil
    var audio_input_volume: Int? = nil
    var audio_muted: Bool? = nil
    var audio_input: String? = nil
    var thermal: String? = nil
    var screen_keep_awake: Bool? = nil
    var screen_locked: Bool? = nil
    var display_brightness: Double? = nil
    var display_count: Int? = nil
    var system_sleep_disabled: Bool? = nil
}

// MARK: - Small system control helpers

enum Shell {
    static func quote(_ value: String) -> String {
        "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    @discardableResult
    static func run(_ path: String, _ args: [String]) -> Int32 {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = args
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            process.waitUntilExit()
            return process.terminationStatus
        } catch {
            return -1
        }
    }

    static func runAsync(_ path: String, _ args: [String], completion: @escaping (Int32) -> Void = { _ in }) {
        DispatchQueue.global(qos: .userInitiated).async {
            let status = run(path, args)
            DispatchQueue.main.async { completion(status) }
        }
    }
}

enum DisplayServices {
    private static let handle: UnsafeMutableRawPointer? = dlopen(
        "/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices", RTLD_LAZY)

    static func setBrightness(_ fraction: Double) {
        let clamped = Float(min(1.0, max(0.0, fraction)))
        if let handle, let symbol = dlsym(handle, "DisplayServicesSetBrightness") {
            typealias Setter = @convention(c) (UInt32, Float) -> Int32
            let setter = unsafeBitCast(symbol, to: Setter.self)
            if setter(CGMainDisplayID(), clamped) == 0 { return }
        }
        // Fallback for machines without DisplayServices: use the same public
        // brightness-key route as the in-app status panel.
        Shell.run("/usr/bin/osascript", ["-e", "tell application \"System Events\" to key code \(clamped > 0.5 ? 145 : 144)"])
    }
}

// MARK: - Observable state

struct InputSourceOption: Identifiable, Equatable {
    let id: String
    let name: String

    var glyph: String {
        if id == "com.apple.keylayout.ABC" { return "A" }
        if id == "com.apple.inputmethod.SCIM.ITABC" { return "拼" }
        if id.lowercased().contains("sogou") { return "S" }
        return String(name.prefix(1)).uppercased()
    }
}

enum InputMethod {
    /// Public TIS metadata only: Oink never reads typed text or keystrokes.
    private static func property(_ source: TISInputSource, _ key: CFString) -> String? {
        guard let raw = TISGetInputSourceProperty(source, key) else { return nil }
        return Unmanaged<CFTypeRef>.fromOpaque(raw).takeUnretainedValue() as? String
    }

    private static func flag(_ source: TISInputSource, _ key: CFString) -> Bool {
        guard let raw = TISGetInputSourceProperty(source, key) else { return false }
        return CFBooleanGetValue(Unmanaged<CFBoolean>.fromOpaque(raw).takeUnretainedValue())
    }

    private static func displayName(id: String, localized: String) -> String {
        // Use the short names shown by macOS' own input menu instead of the
        // verbose internal TIS name ("Pinyin – Simplified").
        switch id {
        case "com.apple.inputmethod.SCIM.ITABC": return "简体拼音"
        case "com.apple.keylayout.ABC": return "ABC"
        case "com.apple.keylayout.US": return "ABC"
        default: return localized
        }
    }

    static func current() -> InputSourceOption {
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue() else {
            return InputSourceOption(id: "", name: "输入法")
        }
        let id = property(source, kTISPropertyInputSourceID) ?? ""
        let localized = property(source, kTISPropertyLocalizedName) ?? "输入法"
        return InputSourceOption(id: id, name: displayName(id: id, localized: localized))
    }

    static func currentName() -> String { current().name }
    static func currentID() -> String { current().id }

    private static func enabledSources() -> [TISInputSource] {
        let raw = TISCreateInputSourceList(nil, false)?.takeRetainedValue() as? [TISInputSource] ?? []
        return raw.filter { source in
            let id = property(source, kTISPropertyInputSourceID) ?? ""
            // Emoji & Symbols is a character palette, not a keyboard layout.
            if id == "com.apple.CharacterPaletteIM" { return false }
            return flag(source, kTISPropertyInputSourceIsEnabled) && flag(source, kTISPropertyInputSourceIsSelectCapable)
        }
    }

    static func enabledOptions() -> [InputSourceOption] {
        var seen = Set<String>()
        var result: [InputSourceOption] = []
        for source in enabledSources() {
            guard let id = property(source, kTISPropertyInputSourceID), !id.isEmpty else { continue }
            let localized = property(source, kTISPropertyLocalizedName) ?? "输入法"
            let option = InputSourceOption(id: id, name: displayName(id: id, localized: localized))
            if seen.insert(id).inserted { result.append(option) }
        }
        return result
    }

    /// Returns the selected source's display name on success, nil on failure.
    static func select(id: String) -> String? {
        guard let source = enabledSources().first(where: { property($0, kTISPropertyInputSourceID) == id }),
              TISSelectInputSource(source) == noErr else { return nil }
        let localized = property(source, kTISPropertyLocalizedName) ?? "输入法"
        return displayName(id: id, localized: localized)
    }
}

// MARK: - Formatting

private func clampPercent(_ value: Double?) -> Double {
    guard let value, value.isFinite else { return 0 }
    return min(100, max(0, value))
}

private func formatRate(_ value: UInt64?) -> String {
    guard let value else { return "—" }
    let units = ["B/s", "KB/s", "MB/s", "GB/s"]
    var amount = Double(value)
    var unit = 0
    while amount >= 1024 && unit < units.count - 1 { amount /= 1024; unit += 1 }
    if amount >= 100 || unit <= 1 { return "\(Int(amount.rounded())) \(units[unit])" }
    return String(format: "%.1f %@", amount, units[unit])
}

private func formatGB(_ bytes: UInt64?) -> String {
    guard let bytes else { return "—" }
    let gb = Double(bytes) / 1_073_741_824.0
    if gb >= 1 { return "\(Int(gb.rounded()))" }
    return String(format: "%.1f", gb)
}

private func formatTemperature(_ value: Double?, full: Bool = false) -> String {
    guard let value, value.isFinite else { return "—" }
    return "\(Int(value.rounded()))°\(full ? "C" : "")"
}

private func formatWatts(_ value: Double?) -> String {
    guard let value, value.isFinite else { return "—" }
    return String(format: "%.1f", abs(value))
}

private func formatDuration(_ minutes: Int) -> String {
    if minutes < 60 { return "\(minutes) 分钟" }
    let hours = minutes / 60
    let rest = minutes % 60
    return rest == 0 ? "\(hours) 小时" : "\(hours) 小时 \(rest) 分钟"
}

private func parsePmsetMinutes(_ text: String?) -> Int? {
    guard let text else { return nil }
    let pieces = text.split(separator: ":")
    guard pieces.count == 2, let hours = Int(pieces[0]), let minutes = Int(pieces[1]), hours >= 0, minutes >= 0 else { return nil }
    let total = hours * 60 + minutes
    return total > 0 ? total : nil
}

private func batterySubtitle(_ snapshot: Snapshot) -> String {
    let charging = snapshot.battery_charging == true
    let source = snapshot.battery_power_source?.lowercased() ?? ""
    if charging {
        if let minutes = parsePmsetMinutes(snapshot.battery_time_remaining) {
            return "预计 \(formatDuration(minutes))充满"
        }
        return "正在充电"
    }
    if let minutes = parsePmsetMinutes(snapshot.battery_time_remaining) {
        return "预计 \(formatDuration(minutes))可用"
    }
    if (snapshot.battery_power_watts ?? 0) < -0.2 { return "电池放电" }
    if source.contains("ac") { return "已连接电源" }
    return "电池供电"
}

// MARK: - Views

private struct GlassBackground: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .popover
        view.blendingMode = .behindWindow
        view.state = .active
        view.isEmphasized = true
        return view
    }
    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}

/// One round-capped segment of the gauge. The original draws two separate
/// 85-degree arcs (left and right) rather than a continuous 270-degree ring;
/// the top opening holds the percentage and the wider bottom opening holds
/// the metric label. Angles use SwiftUI's screen coordinate system: 0° is
/// right, 90° is down, and increasing angles travel clockwise on screen.
private struct GaugeArc: View {
    let start: Double
    let sweep: Double
    let color: Color

    var body: some View {
        if sweep > 0.01 {
            Circle()
                .trim(from: 0, to: sweep / 360.0)
                .stroke(color, style: StrokeStyle(lineWidth: 5.0, lineCap: .round))
                .rotationEffect(.degrees(start))
        }
    }
}

private struct GaugeCard: View {
    let percent: Int?
    let value: String
    let unit: String?
    let title: String
    let color: Color
    @Environment(\.colorScheme) private var scheme

    private var fraction: Double { clampPercent(Double(percent ?? 0)) / 100.0 }
    private var isCompactReading: Bool { unit != nil }
    private var ink: Color { scheme == .dark ? .white : .black }
    private var track: Color { Color.primary.opacity(scheme == .dark ? 0.21 : 0.27) }

    var body: some View {
        ZStack {
            // Strokes extend half a line-width beyond the path on each side.
            // A 52 pt path plus the 5 pt stroke stays at 57 pt outer diameter
            // inside the 71.75 pt card. Progress traverses the left arc from
            // bottom-left to top-left, then resumes at the top of the right
            // arc; the two intentional openings keep readings clear of ink.
            ZStack {
                GaugeArc(start: 150, sweep: 85, color: track)
                GaugeArc(start: 307, sweep: 85, color: track)
                let completed = 170.0 * fraction
                GaugeArc(start: 150, sweep: min(85.0, completed), color: color)
                if completed > 85.0 {
                    GaugeArc(start: 307, sweep: min(85.0, completed - 85.0), color: color)
                }
            }
            .frame(width: 52, height: 52)
            HStack(alignment: .firstTextBaseline, spacing: 1) {
                Text(value)
                    .font(.system(size: isCompactReading ? (value.count >= 3 ? 12.5 : 15.4) : 21.5,
                                  weight: isCompactReading ? .regular : .semibold))
                    .foregroundStyle(ink)
                    .monospacedDigit()
                if let unit {
                    Text(unit)
                        .font(.system(size: isCompactReading ? 9.5 : 11.6, weight: isCompactReading ? .medium : .semibold))
                        .foregroundStyle(ink)
                }
            }
            .lineLimit(1)
            .minimumScaleFactor(0.70)
            .frame(width: 66)
            .offset(y: isCompactReading ? 1.5 : -0.3)
            .scaleEffect(
                x: isCompactReading ? (value.count >= 3 ? 0.92 : 1.02) : 0.74,
                y: isCompactReading ? 0.86 : 1,
                anchor: .center
            )
            Text(percent.map { "\(max(0, $0))%" } ?? "—")
                .font(.system(size: 10.2, weight: .semibold))
                .foregroundStyle(ink)
                .monospacedDigit()
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .padding(.top, 6)
            Text(title)
                .font(.system(size: 9.8, weight: .medium))
                .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.50 : 0.46))
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
                .padding(.bottom, 10.5)
        }
        .frame(width: 71.75, height: 72)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(scheme == .dark ? Color.white.opacity(0.065) : Color.white.opacity(0.46))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(scheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.13), lineWidth: 0.65)
        )
    }
}

private struct ActivityValue: View {
    let symbol: String
    let value: String
    var emphasized: Bool = false
    var showsToolbar: Bool = false

    var body: some View {
        let pieces = value.split(separator: " ", maxSplits: 1).map(String.init)
        HStack(spacing: showsToolbar ? 2 : 4.5) {
            Image(systemName: symbol)
                .font(.system(size: 10.3, weight: .regular))
                .foregroundStyle(Color.primary.opacity(0.43))
            HStack(alignment: .firstTextBaseline, spacing: 2.5) {
                Text(pieces.first ?? value)
                    .font(.system(size: 10.7, weight: emphasized ? .bold : .medium, design: .rounded))
                    .foregroundStyle(Color.primary.opacity(emphasized ? 0.82 : 0.54))
                    .monospacedDigit()
                if pieces.count > 1 {
                    Text(pieces[1])
                        .font(.system(size: 10.2, weight: .regular))
                        .foregroundStyle(Color.primary.opacity(0.38))
                }
            }
            .lineLimit(1)
            .minimumScaleFactor(0.70)
        }
        .frame(maxWidth: .infinity)
    }
}

/// Bluetooth's angular B rune. macOS does not ship an SF Symbol named
/// `bluetooth`, so draw the rune explicitly to keep the header visible on
/// every supported macOS version.
private struct BluetoothGlyph: Shape {
    func path(in rect: CGRect) -> Path {
        let points: [(CGFloat, CGFloat)] = [
            (0.20, 0.29), (0.80, 0.72), (0.50, 0.96),
            (0.50, 0.04), (0.80, 0.28), (0.20, 0.71)
        ]
        var path = Path()
        for (index, point) in points.enumerated() {
            let location = CGPoint(x: rect.minX + point.0 * rect.width, y: rect.minY + point.1 * rect.height)
            if index == 0 { path.move(to: location) } else { path.addLine(to: location) }
        }
        return path
    }
}

private struct LightningShape: Shape {
    func path(in rect: CGRect) -> Path {
        let points: [(CGFloat, CGFloat)] = [
            (0.62, 0.02), (0.17, 0.56), (0.46, 0.56),
            (0.31, 0.98), (0.86, 0.40), (0.55, 0.40), (0.72, 0.02)
        ]
        var path = Path()
        for (index, point) in points.enumerated() {
            let location = CGPoint(x: rect.minX + point.0 * rect.width, y: rect.minY + point.1 * rect.height)
            if index == 0 { path.move(to: location) } else { path.addLine(to: location) }
        }
        path.closeSubpath()
        return path
    }
}

private struct BatteryGlyph: View {
    let color: Color
    var body: some View {
        GeometryReader { geometry in
            let width = geometry.size.width
            let height = geometry.size.height
            let bodyWidth = width - height * 0.17
            ZStack(alignment: .topLeading) {
                RoundedRectangle(cornerRadius: height * 0.29, style: .continuous)
                    .fill(color)
                    .frame(width: bodyWidth, height: height)
                RoundedRectangle(cornerRadius: height * 0.11, style: .continuous)
                    .fill(color)
                    .frame(width: height * 0.15, height: height * 0.38)
                    .offset(x: bodyWidth + height * 0.012, y: height * 0.31)
                LightningShape()
                    .fill(Color.white.opacity(0.97))
                    .frame(width: height * 0.60, height: height * 0.78)
                    .offset(x: bodyWidth * 0.5 - height * 0.30, y: height * 0.11)
            }
        }
    }
}

private struct PowerCard: View {
    let watts: Double?
    let label: String
    let symbol: String
    let tint: Color
    let background: Color?
    var iconColor: Color? = nil
    var darkIcon: Bool = true
    var batteryGlyph: Bool = false
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(spacing: 6) {
            Group {
                if batteryGlyph {
                    BatteryGlyph(color: iconColor ?? tint).frame(width: 21, height: 11.5)
                } else {
                    Image(systemName: symbol)
                        .font(.system(size: 15, weight: .bold))
                        .foregroundStyle(iconColor ?? (darkIcon ? (scheme == .dark ? Color.white : Color.black) : tint))
                }
            }
            .frame(width: 20)
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 2) {
                    Text(formatWatts(watts))
                        .font(.system(size: 13.2, weight: .semibold))
                        .foregroundStyle(scheme == .dark ? .white : .black)
                        .monospacedDigit()
                        .lineLimit(1)
                        .minimumScaleFactor(0.74)
                    if watts != nil {
                        Text("W")
                            .font(.system(size: 10.1, weight: .semibold))
                            .foregroundStyle(scheme == .dark ? .white : .black)
                    }
                }
                Text(label)
                    .font(.system(size: 9.3, weight: .regular))
                    .foregroundStyle(tint.opacity(0.80))
                    .lineLimit(1)
                    .minimumScaleFactor(0.78)
            }
            Spacer(minLength: 0)
        }
        .padding(.leading, 11)
        .padding(.trailing, 6)
        .frame(maxWidth: .infinity)
        .frame(height: 44)
        .background(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(background ?? (scheme == .dark ? Color.white.opacity(0.07) : Color.white.opacity(0.62)))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .stroke(
                    background == nil
                        ? (scheme == .dark ? Color.white.opacity(0.12) : Color.black.opacity(0.20))
                        : Color.white.opacity(0.22),
                    lineWidth: 0.70)
        )
    }
}

private struct StatusTile: View {
    let symbol: String
    let title: String
    let subtitle: String
    let active: Bool
    let action: () -> Void
    @Environment(\.colorScheme) private var scheme

    private let accent = Color(red: 0.16, green: 0.55, blue: 0.96)

    var body: some View {
        Button(action: action) {
            VStack(spacing: 1) {
                Image(systemName: symbol)
                    .font(.system(size: 18.5, weight: .medium))
                    .foregroundStyle(active ? accent : Color.primary.opacity(scheme == .dark ? 0.52 : 0.47))
                    .frame(height: 20)
                Text(title)
                    .font(.system(size: 11.7, weight: .semibold))
                    .foregroundStyle(active ? Color.primary.opacity(0.92) : Color.primary.opacity(scheme == .dark ? 0.48 : 0.44))
                Text(subtitle)
                    .font(.system(size: 9.7, weight: .regular))
                    .foregroundStyle(active ? Color.primary.opacity(0.62) : Color.primary.opacity(scheme == .dark ? 0.38 : 0.36))
            }
            .frame(maxWidth: .infinity)
            .frame(height: 63)
            .background(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(active ? Color(red: 0.76, green: 0.88, blue: 1.0).opacity(0.62) : Color.white.opacity(scheme == .dark ? 0.055 : 0.30))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(active ? accent.opacity(0.45) : Color.black.opacity(scheme == .dark ? 0.10 : 0.12), lineWidth: active ? 1.0 : 0.65)
            )
        }
        .buttonStyle(.plain)
        .overlay(alignment: .topTrailing) {
            Image(systemName: "ellipsis")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Color.primary.opacity(0.34))
                .padding(.top, 7)
                .padding(.trailing, 9)
        }
    }
}

private struct CleanSlider: View {
    @Binding var value: Double
    var range: ClosedRange<Double> = 0...100
    var fillLabel: String? = nil
    var label: String = ""
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        GeometryReader { geometry in
            let span = range.upperBound - range.lowerBound
            let fraction = span > 0 ? CGFloat(min(1, max(0, (value - range.lowerBound) / span))) : 0
            let width = geometry.size.width
            let fill = max(8, width * fraction)
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.primary.opacity(scheme == .dark ? 0.22 : 0.11))
                    .frame(height: 4)
                if let fillLabel {
                    let tag = min(width, max(fill, 82))
                    Capsule()
                        .fill(scheme == .dark ? Color.white.opacity(0.92) : Color.black.opacity(0.91))
                        .frame(width: tag, height: 13.5)
                    Text(fillLabel)
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(scheme == .dark ? Color.black.opacity(0.86) : Color.white.opacity(0.96))
                        .lineLimit(1)
                        .minimumScaleFactor(0.78)
                        .frame(width: max(0, tag - 5), height: 13.5)
                        .offset(x: 2.5)
                } else {
                    Capsule()
                        .fill(Color.primary.opacity(scheme == .dark ? 0.90 : 0.91))
                        .frame(width: fill, height: 4)
                }
            }
            .frame(height: 24)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { gesture in
                        let x = min(width, max(0, gesture.location.x))
                        value = range.lowerBound + Double(x / max(1, width)) * span
                    }
            )
            .accessibilityRepresentation {
                Slider(value: $value, in: range)
                    .accessibilityLabel(Text(label))
                    .accessibilityValue("\(value.rounded())%")
            }
        }
        .frame(height: 24)
    }
}

private struct IconButton: View {
    let symbol: String
    var tint: Color = .secondary
    var size: CGFloat = 13
    var accessibility: String? = nil
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size, weight: .medium))
                .foregroundStyle(tint)
                .frame(width: 24, height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibility ?? symbol)
    }
}

private struct SliderRow: View {
    let symbol: String
    let label: String
    @Binding var value: Double
    let percentage: String
    var fillLabel: String? = nil
    var leadingSymbol: String? = nil
    var onLeading: (() -> Void)? = nil
    var gearLabel: String = "打开设置"
    let gear: () -> Void
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(spacing: 13) {
            if let leadingSymbol, let onLeading {
                Button(action: onLeading) {
                    Image(systemName: leadingSymbol)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.55 : 0.42))
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel({
                    switch leadingSymbol {
                    case "speaker.fill": return "静音"
                    case "speaker.slash.fill": return "取消静音"
                    case "mic.fill": return "麦克风静音"
                    default: return "取消麦克风静音"
                    }
                }())
            } else {
                Image(systemName: symbol)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.55 : 0.42))
                    .frame(width: 24)
            }
            CleanSlider(value: $value, fillLabel: fillLabel, label: label)
                .offset(x: -3)
            Text(percentage)
                .font(.system(size: 9.8, weight: .regular))
                .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.55 : 0.42))
                .monospacedDigit()
                .frame(width: 28, alignment: .trailing)
            Button(action: gear) {
                Image(systemName: "gearshape")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Color.secondary)
                    .frame(width: 24, height: 24)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(gearLabel)
        }
        .frame(height: 54)
        .padding(.trailing, 3)
    }
}

struct PopoverView: View {
    @ObservedObject var store: Store
    let version: String
    let popupHeight: CGFloat
    @Environment(\.colorScheme) private var scheme

    private let blue = Color(red: 0.25, green: 0.57, blue: 1.0)
    private let green = Color(red: 0.24, green: 0.77, blue: 0.34)
    private let purple = Color(red: 0.62, green: 0.48, blue: 0.95)
    private let grayArc = Color(red: 0.66, green: 0.67, blue: 0.70)

    private var snapshot: Snapshot { store.snapshot }
    private var presentedHeight: CGFloat { store.route == .inputSources ? 190 : popupHeight }

    private var diskRate: UInt64? {
        guard snapshot.disk_read_bytes_per_second != nil || snapshot.disk_write_bytes_per_second != nil else { return nil }
        return (snapshot.disk_read_bytes_per_second ?? 0).addingReportingOverflow(snapshot.disk_write_bytes_per_second ?? 0).partialValue
    }

    private var batteryCharging: Bool { snapshot.battery_charging == true }
    private var batteryDischarging: Bool {
        !batteryCharging && (snapshot.battery_power_watts ?? 0) < -0.2
    }
    private var batteryOnExternalPower: Bool {
        batteryCharging || snapshot.battery_power_source?.lowercased().contains("ac") == true
    }

    private var batteryPowerBackground: Color {
        if batteryCharging || (snapshot.battery_power_watts ?? 0) > 0.2 {
            return Color(red: 0.79, green: 0.94, blue: 0.84).opacity(0.88)
        }
        if batteryDischarging {
            return scheme == .dark
                ? Color(red: 0.96, green: 0.56, blue: 0.15).opacity(0.20)
                : Color(red: 1.0, green: 0.90, blue: 0.78).opacity(0.92)
        }
        return scheme == .dark ? Color.white.opacity(0.15) : Color(red: 0.80, green: 0.80, blue: 0.82)
    }

    private var batteryPowerTint: Color {
        if batteryCharging || (snapshot.battery_power_watts ?? 0) > 0.2 { return Color(red: 0.09, green: 0.41, blue: 0.17) }
        if batteryDischarging {
            return scheme == .dark
                ? Color(red: 1.0, green: 0.68, blue: 0.32)
                : Color(red: 0.72, green: 0.36, blue: 0.04)
        }
        return .primary.opacity(0.82)
    }

    private var bluetoothSubtitle: String {
        if store.bluetoothTransitioning { return "正在切换…" }
        guard store.bluetoothPowered else { return "已关闭" }
        let connected = store.bluetoothDevices.filter(\.connected).map(\.name)
        return connected.isEmpty ? "没有已连接设备" : connected.joined(separator: "、")
    }

    private var networkTitle: String {
        if let service = snapshot.network_service, !service.isEmpty { return service }
        if snapshot.wifi_associated == true, let ssid = snapshot.wifi_ssid, !ssid.isEmpty { return ssid }
        if let interface = snapshot.network_interface, !interface.isEmpty { return interface }
        return "网络"
    }

    private var networkDetail: String {
        let ip = snapshot.network_ip ?? ""
        let interface = snapshot.network_interface ?? ""
        let values = [ip, interface].filter { !$0.isEmpty }
        return values.isEmpty ? "不可用" : values.joined(separator: " · ")
    }

    private var outputIcon: String {
        if snapshot.audio_muted == true { return "speaker.slash.fill" }
        return store.outputVolume < 1 ? "speaker.fill" : "speaker.wave.2.fill"
    }

    @ViewBuilder private var routedContent: some View {
        switch store.route {
        case .dashboard: dashboard
        case .cpu: CPUDetailView(store: store)
        case .gpu: GPUDetailView(store: store)
        case .memory: MemoryDetailView(store: store)
        case .disk: DiskDetailView(store: store)
        case .network: NetworkDetailView(store: store)
        case .fan: FanDetailView(store: store)
        case .battery: BatteryDetailView(store: store)
        case .vpn: VPNDetailView(store: store)
        case .inputSources: InputSourcePicker(store: store)
        case .settings: StatusSettingsView(store: store)
        case .about: StatusAboutView(store: store, version: version)
        }
    }

    var body: some View {
        routedContent
            .frame(width: 330, height: presentedHeight)
            .background(
                ZStack {
                    GlassBackground()
                    (scheme == .dark ? Color.black.opacity(0.22) : Color.white.opacity(0.48))
                }
            )
            .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 28, style: .continuous)
                    .stroke(scheme == .dark ? Color.white.opacity(0.16) : Color.white.opacity(0.78), lineWidth: 0.8)
            )
            .overlay(alignment: .bottom) {
                if let toast = store.toast {
                    Text(toast)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .background(Capsule().fill(Color.black.opacity(0.78)))
                        .padding(.bottom, 52)
                        .transition(.opacity.combined(with: .scale(scale: 0.96)))
                }
            }
    }

    private var dashboard: some View {
        VStack(spacing: 0) {
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 0) {
                    gauges
                    activity.padding(.top, 7)
                    sectionRule.padding(.top, 14)
                    batterySection.padding(.top, 12)
                    sectionRule.padding(.top, 12)
                    statusTiles.padding(.top, 12)
                    sectionRule.padding(.top, 13)
                    networkRow.frame(height: 55)
                    sectionRule
                    vpnRow.frame(height: 55)
                    sectionRule
                    bluetoothSection.frame(height: 113)
                    sectionRule
                    outputAudioRow.frame(height: 54)
                    sectionRule
                    inputAudioSection.frame(height: 91)
                    sectionRule
                    brightnessRow.frame(height: 54)
                    sectionRule
                    inputMethodRow.frame(height: 46)
                }
                .padding(.horizontal, 14)
                .padding(.top, 14)
            }
            footer
        }
    }

    private var gauges: some View {
        HStack(spacing: 5) {
            Button { store.navigate(.cpu) } label: {
                GaugeCard(percent: snapshot.cpu_percent, value: formatTemperature(snapshot.cpu_temperature_c, full: store.temperatureFull), unit: nil, title: "CPU", color: green)
            }.buttonStyle(.plain).accessibilityLabel("CPU 详情")
            Button { store.navigate(.gpu) } label: {
                GaugeCard(percent: snapshot.gpu_usage_percent.map { Int($0.rounded()) }, value: formatTemperature(snapshot.gpu_temperature_c, full: store.temperatureFull), unit: nil, title: "GPU", color: blue)
            }.buttonStyle(.plain).accessibilityLabel("GPU 详情")
            Button { store.navigate(.memory) } label: {
                GaugeCard(percent: snapshot.ram_percent, value: formatGB(snapshot.ram_used_bytes), unit: "GB", title: "RAM", color: purple)
            }.buttonStyle(.plain).accessibilityLabel("内存详情")
            Button { store.navigate(.disk) } label: {
                GaugeCard(percent: snapshot.disk_percent, value: formatGB(snapshot.disk_used_bytes), unit: "GB", title: "SSD", color: grayArc)
            }.buttonStyle(.plain).accessibilityLabel("磁盘详情")
        }
    }

    private var activity: some View {
        HStack(spacing: 0) {
            Button { store.navigate(.network) } label: {
                ActivityValue(symbol: "arrow.down", value: formatRate(snapshot.network_download_rate))
            }.buttonStyle(.plain).frame(maxWidth: .infinity).accessibilityLabel("网络详情")
            Rectangle().fill(Color.primary.opacity(0.10)).frame(width: 1, height: 14)
            HStack(spacing: 1) {
                Button { store.navigate(.network) } label: {
                    ActivityValue(symbol: "arrow.up", value: formatRate(snapshot.network_upload_rate), showsToolbar: true)
                }.buttonStyle(.plain).frame(maxWidth: .infinity).accessibilityLabel("网络详情")
                Button(action: { store.toggleOutputMute() }) {
                    Image(systemName: store.outputMuted ? "speaker.slash.fill" : "speaker.wave.1.fill")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(Color.primary.opacity(store.outputMuted ? 0.74 : 0.44))
                        .frame(width: 17, height: 24)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(store.outputMuted ? "取消静音" : "静音")
            }.frame(maxWidth: .infinity)
            Rectangle().fill(Color.primary.opacity(0.10)).frame(width: 1, height: 14)
            Button { store.navigate(.fan) } label: {
                ActivityValue(symbol: "fanblades", value: "\(Int((snapshot.fan_rpm ?? 0).rounded())) RPM", emphasized: true)
            }.buttonStyle(.plain).frame(maxWidth: .infinity).accessibilityLabel("风扇详情")
            Rectangle().fill(Color.primary.opacity(0.10)).frame(width: 1, height: 14)
            Button { store.navigate(.disk) } label: {
                ActivityValue(symbol: "internaldrive", value: formatRate(diskRate))
            }.buttonStyle(.plain).frame(maxWidth: .infinity).accessibilityLabel("磁盘详情")
        }
        .frame(height: 26)
        .background(
            RoundedRectangle(cornerRadius: 9.5, style: .continuous)
                .fill(Color.white.opacity(scheme == .dark ? 0.06 : 0.34))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9.5, style: .continuous)
                .stroke(scheme == .dark ? Color.white.opacity(0.08) : Color.white.opacity(0.42), lineWidth: 0.6)
        )
    }

    private var sectionRule: some View {
        Rectangle()
            .fill(Color.primary.opacity(scheme == .dark ? 0.14 : 0.09))
            .frame(height: 1)
    }

    @ViewBuilder private var batterySection: some View {
        if snapshot.battery_percent != nil {
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Button(action: { store.navigate(.battery) }) {
                        HStack(spacing: 9) {
                        Group {
                            if batteryOnExternalPower {
                                BatteryGlyph(color: green).frame(width: 24, height: 13)
                            } else {
                                Image(systemName: "battery.75")
                                    .font(.system(size: 22, weight: .medium))
                                    .foregroundStyle(Color.primary.opacity(0.55))
                            }
                        }
                        .frame(width: 24, height: 24)
                        VStack(alignment: .leading, spacing: 1) {
                            Text("电池 · \(snapshot.battery_percent ?? 0)%")
                                .font(.system(size: 12.5, weight: .bold))
                                .foregroundStyle(scheme == .dark ? .white : .black)
                            Text(batterySubtitle(snapshot))
                                .font(.system(size: 9.8, weight: .regular))
                                .foregroundStyle(.secondary)
                        }
                        Spacer(minLength: 0)
                        }
                        .frame(height: 36)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("电池 · \(snapshot.battery_percent ?? 0)%")
                    IconButton(symbol: "chevron.right", size: 12, accessibility: "电池详情") {
                        store.navigate(.battery)
                    }
                    IconButton(symbol: "gearshape", size: 13, accessibility: "打开系统电源设置") {
                        store.openSystemSettings("com.apple.Battery-Settings.extension")
                    }
                }

                HStack(spacing: 7) {
                    Button { store.navigate(.battery) } label: {
                        PowerCard(
                            watts: snapshot.input_power_watts,
                            label: "充电器输入",
                            symbol: "powerplug.fill",
                            tint: .primary.opacity(0.90),
                            background: nil)
                    }.buttonStyle(.plain)
                    Button { store.navigate(.battery) } label: {
                        PowerCard(
                            watts: snapshot.battery_power_watts,
                            label: batteryCharging || (snapshot.battery_power_watts ?? 0) > 0.2
                                ? "电池充电"
                                : (batteryDischarging ? "电池放电" : "未在充电"),
                            symbol: batteryDischarging ? "battery.75" : "bolt.fill",
                            tint: batteryPowerTint,
                            background: batteryPowerBackground,
                            iconColor: batteryCharging || (snapshot.battery_power_watts ?? 0) > 0.2
                                ? green
                                : (batteryDischarging ? Color(red: 1.0, green: 0.52, blue: 0.04) : Color.primary.opacity(0.50)),
                            darkIcon: false,
                            batteryGlyph: batteryCharging || (snapshot.battery_power_watts ?? 0) > 0.2)
                    }.buttonStyle(.plain)
                    Button { store.navigate(.battery) } label: {
                        PowerCard(
                            watts: snapshot.system_power_watts,
                            label: "整机功耗",
                            symbol: "laptopcomputer",
                            tint: Color(red: 0.10, green: 0.36, blue: 0.68),
                            background: Color(red: 0.76, green: 0.88, blue: 1.0).opacity(0.72),
                            iconColor: blue,
                            darkIcon: false)
                    }.buttonStyle(.plain)
                }
                .padding(.top, 3)
            }
        }
    }

    private var batteryDetails: some View {
        VStack(spacing: 0) {
            detailRow("适配器额定", snapshot.adapter_watts.map { String(format: "%.0f W", $0) } ?? "—")
            detailRow("电池温度", formatTemperature(snapshot.battery_temperature_c))
            detailRow("低电量模式", snapshot.low_power.map { $0 ? "开启" : "关闭" } ?? "—")
            detailRow("高性能模式", snapshot.high_power.map { $0 ? "开启" : "不支持" } ?? "不可用")
            Button(action: { store.chargeToFull() }) {
                HStack(spacing: 6) {
                    Image(systemName: "bolt.fill")
                    Text("立即充满电")
                }
                .font(.system(size: 12.5, weight: .semibold))
                .frame(maxWidth: .infinity, minHeight: 34)
                .background(RoundedRectangle(cornerRadius: 11, style: .continuous).fill(Color.primary.opacity(0.07)))
            }
            .buttonStyle(.plain)
            .padding(.top, 5)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(Color.primary.opacity(0.045)))
    }

    private func detailRow(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label).font(.system(size: 11.5)).foregroundStyle(.secondary)
            Spacer()
            Text(value).font(.system(size: 11.5, weight: .medium)).foregroundStyle(.primary).monospacedDigit()
        }
        .frame(height: 23)
    }

private var statusTiles: some View {
        HStack(spacing: 8) {
            StatusTile(
                symbol: "lightbulb",
                title: "屏幕常亮",
                subtitle: snapshot.screen_keep_awake == true ? "已开启" : "已关闭",
                active: snapshot.screen_keep_awake == true,
                action: { store.toggleKeepAwake() })
            StatusTile(
                symbol: "moon.zzz.fill",
                title: "合盖不睡",
                subtitle: snapshot.system_sleep_disabled == true ? "已开启" : "已关闭",
                active: snapshot.system_sleep_disabled == true,
                action: { store.toggleLidSleep() })
        }
    }

    private var networkRow: some View {
        HStack(spacing: 10) {
            Image(systemName: "cable.connector")
                .font(.system(size: 16, weight: .bold))
                .foregroundStyle(scheme == .dark ? .white : .black)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 1) {
                Text(networkTitle)
                    .font(.system(size: 12.1, weight: .bold))
                    .foregroundStyle(scheme == .dark ? .white : .black)
                Text(networkDetail)
                    .font(.system(size: 10.6))
                    .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.54 : 0.42))
                    .monospacedDigit()
            }
            Spacer(minLength: 0)
            IconButton(symbol: "chevron.right", size: 12, accessibility: "网络详情") { store.navigate(.network) }
            IconButton(symbol: "gearshape", size: 14, accessibility: "打开网络设置") {
                store.openSystemSettings("com.apple.Network-Settings.extension")
            }
        }
        .frame(height: 55)
    }

    private var vpnRow: some View {
        HStack(spacing: 10) {
            Image(systemName: "lock.shield")
                .font(.system(size: 16, weight: .regular))
                .foregroundStyle(Color.primary.opacity(0.40))
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 1) {
                Text("VPN")
                    .font(.system(size: 12.1, weight: .bold))
                    .foregroundStyle(scheme == .dark ? .white : .black)
                Text(snapshot.vpn_connected == true ? (snapshot.vpn_name ?? "已连接") : "未连接")
                    .font(.system(size: 10.6))
                    .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.54 : 0.42))
            }
            Spacer(minLength: 0)
            IconButton(symbol: "chevron.right", size: 12, accessibility: "VPN 详情") { store.navigate(.vpn) }
        }
        .frame(height: 55)
    }

    private var bluetoothSection: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                BluetoothGlyph()
                    .stroke(scheme == .dark ? Color.white : Color.black,
                            style: StrokeStyle(lineWidth: 1.65, lineCap: .round, lineJoin: .round))
                    .frame(width: 11.5, height: 17)
                    .frame(width: 24, height: 26)
                VStack(alignment: .leading, spacing: 1) {
                    Text("蓝牙")
                        .font(.system(size: 12.1, weight: .bold))
                        .foregroundStyle(scheme == .dark ? .white : .black)
                    Text(bluetoothSubtitle)
                        .font(.system(size: 10.6))
                        .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.54 : 0.42))
                }
                Spacer(minLength: 0)
                IconButton(symbol: "power", tint: store.bluetoothTransitioning ? .secondary : (store.bluetoothPowered ? blue : .secondary), size: 15, accessibility: store.bluetoothPowered ? "关闭蓝牙" : "开启蓝牙") {
                    store.toggleBluetooth()
                }
                .accessibilityValue(store.bluetoothPowered ? "开启" : "关闭")
                IconButton(symbol: "arrow.clockwise", size: 14, accessibility: "刷新蓝牙设备") {
                    store.refreshBluetooth(showFeedback: true)
                }
                IconButton(symbol: "gearshape", size: 14, accessibility: "打开蓝牙设置") {
                    // macOS 15+ exposes this pane as BluetoothSettings; the
                    // older Bluetooth-Settings.extension id lands on General.
                    store.openSystemSettings("com.apple.BluetoothSettings")
                }
            }
            .frame(height: 55)

            if store.bluetoothPowered && !store.bluetoothDevices.isEmpty {
                VStack(spacing: 0) {
                    ForEach(store.bluetoothDevices.prefix(2)) { device in
                        let activity = store.bluetoothActivity[device.id]
                        let statusText = activity == .connecting ? "连接中…" : (activity == .disconnecting ? "断开中…" : (device.connected ? "已连接" : "未连接"))
                        Button(action: { store.toggleBluetoothDevice(device) }) {
                            HStack(spacing: 10) {
                                ZStack {
                                    Circle().fill(Color.primary.opacity(0.095)).frame(width: 29, height: 29)
                                    Image(systemName: deviceSymbol(for: device.name))
                                        .font(.system(size: 12.5, weight: .medium))
                                        .foregroundStyle(Color.primary.opacity(0.48))
                                }
                                Text(device.name)
                                    .font(.system(size: 11.2, weight: .regular))
                                    .foregroundStyle(scheme == .dark ? .white : .black)
                                    .lineLimit(1)
                                Spacer(minLength: 0)
                                Text(statusText)
                                    .font(.system(size: 9.9, weight: device.connected ? .medium : .regular))
                                    .foregroundStyle(device.connected && activity == nil ? blue.opacity(0.90) : Color.primary.opacity(0.40))
                                    .monospacedDigit()
                                Image(systemName: device.connected ? "link.circle.fill" : "link.circle")
                                    .font(.system(size: 15, weight: .medium))
                                    .foregroundStyle(device.connected ? blue : Color.primary.opacity(0.34))
                            }
                            .frame(height: 29)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("\(device.name)，\(statusText)")
                        .accessibilityHint(device.connected ? "断开蓝牙连接" : "连接蓝牙设备")
                    }
                }
            }
        }
    }

    private func deviceSymbol(for name: String) -> String {
        let lower = name.lowercased()
        if lower.contains("iphone") || lower.contains("phone") || lower.contains("miu") { return "iphone" }
        if lower.contains("ipad") { return "ipad" }
        if lower.contains("watch") { return "applewatch" }
        return "display"
    }

    private var outputAudioRow: some View {
        SliderRow(
            symbol: store.outputMuted ? "speaker.slash.fill" : "speaker.fill",
            label: "输出音量",
            value: Binding(get: { store.outputVolume }, set: { store.setOutput($0) }),
            percentage: "\(Int(store.outputVolume.rounded()))%",
            leadingSymbol: store.outputMuted ? "speaker.slash.fill" : "speaker.fill",
            onLeading: { store.toggleOutputMute() },
            gearLabel: "打开声音设置",
            gear: { store.openSystemSettings("com.apple.Sound-Settings.extension?output") })
    }

    private var inputAudioSection: some View {
        VStack(spacing: 0) {
            SliderRow(
                symbol: store.inputMuted ? "mic.slash.fill" : "mic.fill",
                label: "输入音量",
                value: Binding(get: { store.inputVolume }, set: { store.setInput($0) }),
                percentage: "\(Int(store.inputVolume.rounded()))%",
                leadingSymbol: store.inputMuted ? "mic.slash.fill" : "mic.fill",
                onLeading: { store.toggleInputMute() },
                gearLabel: "打开声音输入设置",
                gear: { store.openSystemSettings("com.apple.Sound-Settings.extension?input") })
            if let input = snapshot.audio_input, !input.isEmpty {
                HStack(spacing: 11) {
                    ZStack {
                        Circle().fill(Color(red: 0.08, green: 0.47, blue: 0.98)).frame(width: 24, height: 24)
                        Image(systemName: "mic.fill")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                    Text(input)
                        .font(.system(size: 12.1, weight: .regular))
                        .foregroundStyle(scheme == .dark ? .white : .black)
                    Spacer(minLength: 0)
                }
                .frame(height: 37)
                .offset(y: -10.5)
            }
        }
    }

    private var brightnessRow: some View {
        SliderRow(
            symbol: "sun.max.fill",
            label: "屏幕亮度",
            value: Binding(get: { store.brightness }, set: { store.setBrightness($0) }),
            percentage: "\(Int(store.brightness.rounded()))%",
            fillLabel: "内建视网膜显示器",
            gearLabel: "打开显示器设置",
            gear: { store.openSystemSettings("com.apple.Displays-Settings.extension") })
    }

    private var inputMethodRow: some View {
        HStack(spacing: 10) {
            Button(action: { store.openInputSources() }) {
                HStack(spacing: 10) {
                    Image(systemName: "keyboard")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(Color.primary.opacity(0.55))
                        .frame(width: 24)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("输入法")
                            .font(.system(size: 12.1, weight: .bold))
                            .foregroundStyle(scheme == .dark ? .white : .black)
                        Text(store.inputMethodName)
                            .font(.system(size: 10.6))
                            .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.54 : 0.42))
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .frame(height: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("输入法")
            .accessibilityValue(store.inputMethodName)
            IconButton(symbol: "gearshape", size: 14, accessibility: "打开键盘设置") {
                store.openSystemSettings("com.apple.Keyboard-Settings.extension")
            }
        }
        .frame(height: 46)
    }

    private var footer: some View {
        HStack(spacing: 8) {
            Button(action: { store.openSettings() }) {
                HStack(spacing: 7) {
                    Image(systemName: "gearshape")
                        .font(.system(size: 15, weight: .regular))
                    Text("设置...")
                        .font(.system(size: 12.1, weight: .regular))
                }
                .foregroundStyle(Color.primary.opacity(0.48))
            }
            .buttonStyle(.plain)
            Spacer()
            Text(version)
                .font(.system(size: 11.2, weight: .regular))
                .foregroundStyle(Color.primary.opacity(0.45))
                .monospacedDigit()
            IconButton(symbol: "ellipsis.circle", size: 16) { store.navigate(.about) }
        }
        .padding(.horizontal, 16)
        .frame(height: 45)
    }
}

// MARK: - Popover panel process

private final class InputPump {
    private let store: Store
    private var buffer = Data()
    private let lock = NSLock()

    init(store: Store) { self.store = store }

    func start() {
        FileHandle.standardInput.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            if data.isEmpty {
                DispatchQueue.main.async { NSApp.terminate(nil) }
                return
            }
            self?.receive(data)
        }
    }

    private func receive(_ data: Data) {
        lock.lock()
        buffer.append(data)
        var lines: [Data] = []
        while let newline = buffer.firstIndex(of: 10) {
            lines.append(buffer.subdata(in: buffer.startIndex..<newline))
            buffer.removeSubrange(buffer.startIndex...newline)
        }
        lock.unlock()
        let decoder = JSONDecoder()
        for line in lines where !line.isEmpty {
            do {
                let snapshot = try decoder.decode(Snapshot.self, from: line)
                DispatchQueue.main.async { [weak self] in self?.store.ingest(snapshot) }
            } catch {
                FileHandle.standardError.write(Data("status snapshot decode failed: \(error)\n".utf8))
            }
        }
    }
}

private final class PopoverPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

private final class PopoverAppDelegate: NSObject, NSApplicationDelegate {
    private let store = Store()
    private var panel: PopoverPanel?
    private var pump: InputPump?
    private var localMonitor: Any?
    private var globalMonitor: Any?
    private var closing = false
    private var expandedHeight: CGFloat = 850

    private func argument(_ name: String) -> String? {
        let args = CommandLine.arguments
        guard let index = args.firstIndex(of: name), index + 1 < args.count else { return nil }
        return args[index + 1]
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let anchorX = Double(argument("--anchor-x") ?? "") ?? (NSScreen.main?.frame.midX ?? 1000)
        let anchorTop = Double(argument("--anchor-top") ?? "") ?? (NSScreen.main?.visibleFrame.maxY ?? 900)
        let version = argument("--version") ?? "v0.3.8"

        let probe = NSPoint(x: anchorX, y: max(1, anchorTop - 2))
        let screen = NSScreen.screens.first { NSMouseInRect(probe, $0.frame, false) } ?? NSScreen.main ?? NSScreen.screens[0]
        let visible = screen.visibleFrame
        let width: CGFloat = 330
        let height = min(850, max(560, anchorTop - visible.minY - 8))
        let x = min(max(anchorX - Double(width) / 2.0, Double(visible.minX) + 8), Double(visible.maxX - width - 8))
        let y = anchorTop - Double(height) - 8
        let rect = NSRect(x: x, y: y, width: width, height: height)

        let panel = PopoverPanel(contentRect: rect, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isFloatingPanel = true
        panel.level = .statusBar
        panel.collectionBehavior = [.transient, .ignoresCycle, .fullScreenAuxiliary]
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.hidesOnDeactivate = false
        panel.isMovable = false
        panel.isMovableByWindowBackground = false
        panel.becomesKeyOnlyIfNeeded = false
        panel.animationBehavior = .utilityWindow

        let root = PopoverView(store: store, version: version, popupHeight: height)
        let hosting = NSHostingView(rootView: root)
        hosting.frame = NSRect(origin: .zero, size: rect.size)
        hosting.autoresizingMask = [.width, .height]
        panel.contentView = hosting
        self.panel = panel
        self.expandedHeight = height
        self.store.requestClose = { [weak self] in self?.closePopover() }
        self.store.requestResize = { [weak self] in self?.resizeForRoute() }

        pump = InputPump(store: store)
        pump?.start()

        localMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) { [weak self] event in
            guard let self else { return event }
            if event.type == .keyDown {
                if event.keyCode == 53 { self.closePopover(); return nil }
                return event
            }
            if event.window !== self.panel {
                self.closePopover()
                return nil
            }
            return event
        }
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]) { [weak self] _ in
            // The status item is owned by the backend process. Let its click
            // handler toggle (or replace) this panel instead of closing it
            // here first and racing to reopen it on the next mouse-up.
            let location = NSEvent.mouseLocation
            if abs(location.x - anchorX) <= 28, location.y >= anchorTop - 6, location.y <= anchorTop + 34 {
                return
            }
            DispatchQueue.main.async { self?.closePopover() }
        }

        NSApp.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
    }

    private func resizeForRoute() {
        guard let panel else { return }
        let target: CGFloat = store.route == .inputSources ? 190 : expandedHeight
        var frame = panel.frame
        guard abs(frame.height - target) > 0.25 else { return }
        let top = frame.maxY
        frame.size.height = target
        frame.origin.y = top - target
        panel.setFrame(frame, display: true, animate: false)
        panel.contentView?.frame = NSRect(origin: .zero, size: frame.size)
        panel.contentView?.layoutSubtreeIfNeeded()
    }

    private func closePopover() {
        guard !closing else { return }
        closing = true
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        panel?.orderOut(nil)
        NSApp.terminate(nil)
    }

    func applicationWillTerminate(_ notification: Notification) {
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
    }
}

@main
struct OinkStatusPopoverMain {
    static func main() {
        let app = NSApplication.shared
        let delegate = PopoverAppDelegate()
        app.delegate = delegate
        app.setActivationPolicy(.accessory)
        app.run()
    }
}
