import SwiftUI
import AppKit

// Routed Status Trio-style metric pages, native settings, and shared drawing
// primitives. No target-app files are read: every number below comes from
// Oink's backend snapshot or the read-only collectors in oink_telemetry.swift.

enum DetailPalette {
    static let green = Color(red: 0.24, green: 0.77, blue: 0.34)
    static let blue = Color(red: 0.23, green: 0.57, blue: 1.0)
    static let purple = Color(red: 0.61, green: 0.46, blue: 0.95)
    static let gray = Color(red: 0.65, green: 0.66, blue: 0.69)
    static let orange = Color(red: 0.96, green: 0.56, blue: 0.15)
    static let red = Color(red: 0.98, green: 0.29, blue: 0.28)
    static let steel = Color(red: 0.42, green: 0.47, blue: 0.56)
}

func detailPercent(_ value: Double?, decimals: Int = 0) -> String {
    guard let value, value.isFinite else { return "—" }
    return String(format: "%.\(decimals)f%%", min(100, max(0, value)))
}

func detailTemperature(_ value: Double?) -> String {
    guard let value, value.isFinite else { return "—" }
    return "\(Int(value.rounded()))°C"
}

func detailWatts(_ value: Double?) -> String {
    guard let value, value.isFinite else { return "—" }
    return String(format: "%.1f W", value)
}

func detailNumber(_ value: Double?, digits: Int = 0) -> String {
    guard let value, value.isFinite else { return "—" }
    return String(format: "%.\(digits)f", value)
}

func detailBytes(_ bytes: UInt64?, spacing: Bool = true) -> String {
    guard let bytes else { return "—" }
    let units = ["B", "KB", "MB", "GB", "TB"]
    var amount = Double(bytes)
    var unit = 0
    while amount >= 1024 && unit < units.count - 1 { amount /= 1024; unit += 1 }
    let number: String
    if unit == 0 { number = "\(bytes)" }
    else if amount >= 100 { number = String(format: "%.0f", amount) }
    else if amount >= 10 { number = String(format: "%.1f", amount) }
    else { number = String(format: "%.2f", amount) }
    var trimmed = number
    if trimmed.contains(".") {
        while trimmed.last == "0" { trimmed.removeLast() }
        if trimmed.last == "." { trimmed.removeLast() }
    }
    return trimmed + (spacing ? " " : "") + units[unit]
}

func detailRate(_ value: Double?) -> String {
    guard let value, value.isFinite else { return "—" }
    let units = ["B/s", "KB/s", "MB/s", "GB/s"]
    var amount = max(0, value)
    var unit = 0
    while amount >= 1024 && unit < units.count - 1 { amount /= 1024; unit += 1 }
    if unit == 0 { return "\(Int(amount.rounded())) \(units[unit])" }
    if amount >= 100 { return String(format: "%.0f %@", amount, units[unit]) }
    if amount >= 10 { return String(format: "%.1f %@", amount, units[unit]) }
    return String(format: "%.2f %@", amount, units[unit])
}

func detailDuration(_ seconds: TimeInterval) -> String {
    guard seconds.isFinite, seconds >= 0 else { return "刚刚" }
    if seconds < 60 { return "\(max(1, Int(seconds.rounded()))) 秒" }
    if seconds < 3600 { return "\(Int(seconds / 60)) 分钟" }
    return String(format: "%.1f 小时", seconds / 3600)
}

extension Store {
    var cpuTrend: [Double] {
        var result = history.cpu
        if let live = telemetry.cpu?.total, live.isFinite {
            if result.isEmpty || abs((result.last ?? 0) - live) > 0.01 { result.append(live) }
        }
        return result
    }
    var gpuTrend: [Double] { history.gpu }
    var memoryTrend: [Double] { history.memory }
    var fanTrend: [Double] { history.fan }
    var batteryTrend: [Double] { history.battery }
    var downloadTrend: [Double] { history.networkDownload }
    var uploadTrend: [Double] { history.networkUpload }
    var diskReadTrend: [Double] { history.diskRead }
    var diskWriteTrend: [Double] { history.diskWrite }
    var diskIOTrend: [Double] { history.diskIO }
    var telemetryIsLive: Bool { telemetry.cpu != nil || telemetry.memory != nil }
}

private struct DetailCardBackground: ViewModifier {
    @Environment(\.colorScheme) private var scheme
    func body(content: Content) -> some View {
        content
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .fill(scheme == .dark ? Color.white.opacity(0.065) : Color.white.opacity(0.50))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .stroke(scheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.075), lineWidth: 0.7)
            )
    }
}

extension View {
    func detailCardStyle() -> some View { modifier(DetailCardBackground()) }
}

struct DetailHeader: View {
    @ObservedObject var store: Store
    let title: String
    var trailingSymbol: String? = nil
    var trailingAction: (() -> Void)? = nil
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(spacing: 6) {
            Button { store.back() } label: {
                Image(systemName: "chevron.left")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Color.primary.opacity(0.82))
                    .frame(width: 30, height: 32)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("返回")
            Text(title)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(.primary)
            Spacer(minLength: 4)
            if let trailingSymbol, let trailingAction {
                Button(action: trailingAction) {
                    Image(systemName: trailingSymbol)
                        .font(.system(size: 14, weight: .regular))
                        .foregroundStyle(Color.primary.opacity(0.42))
                        .frame(width: 30, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 49)
    }
}

struct DetailBar: View {
    let fraction: Double
    var color: Color = DetailPalette.green
    var height: CGFloat = 5.0
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        GeometryReader { geometry in
            let clamped = min(1, max(0, fraction.isFinite ? fraction : 0))
            ZStack(alignment: .leading) {
                Capsule().fill(Color.primary.opacity(scheme == .dark ? 0.16 : 0.095))
                if clamped > 0 {
                    Capsule().fill(color).frame(width: max(height, geometry.size.width * clamped))
                }
            }
        }
        .frame(height: height)
    }
}

struct DetailMetric: View {
    let label: String
    let value: String
    var valueSize: CGFloat = 18.5
    var valueColor: Color? = nil
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.system(size: 11.5, weight: .regular))
                .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.56 : 0.46))
                .lineLimit(1)
                .minimumScaleFactor(0.8)
            Text(value)
                .font(.system(size: valueSize, weight: .semibold))
                .foregroundStyle(valueColor ?? Color.primary.opacity(0.95))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.66)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct DetailValueRow: View {
    let label: String
    let value: String
    var valueColor: Color? = nil
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.system(size: 12, weight: .regular))
                .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.58 : 0.48))
            Spacer(minLength: 6)
            Text(value)
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(valueColor ?? Color.primary.opacity(0.94))
                .monospacedDigit()
                .multilineTextAlignment(.trailing)
                .lineLimit(2)
                .textSelection(.enabled)
        }
        .padding(.vertical, 5)
    }
}

struct DetailSectionLabel: View {
    let text: String
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        Text(text)
            .font(.system(size: 11.5, weight: .medium))
            .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.56 : 0.46))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 3)
            .padding(.leading, 3)
    }
}

struct DetailActionButton: View {
    let title: String
    var symbol: String? = nil
    var tint: Color = DetailPalette.blue
    var filled: Bool = false
    var disabled: Bool = false
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            HStack(spacing: 7) {
                if let symbol { Image(systemName: symbol).font(.system(size: 12, weight: .semibold)) }
                Text(title).font(.system(size: 12.5, weight: .semibold))
            }
            .foregroundStyle(disabled ? Color.secondary : (filled ? Color.white : tint))
            .frame(maxWidth: .infinity, minHeight: 34)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .fill(filled ? tint.opacity(disabled ? 0.35 : 1) : tint.opacity(0.10))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .stroke(filled ? Color.clear : tint.opacity(0.16), lineWidth: 0.7)
            )
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }
}

struct DetailSlider: View {
    @Binding var value: Double
    var range: ClosedRange<Double> = 0...100
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        GeometryReader { geometry in
            let span = range.upperBound - range.lowerBound
            let fraction = span > 0 ? CGFloat(min(1, max(0, (value - range.lowerBound) / span))) : 0
            ZStack(alignment: .leading) {
                Capsule().fill(Color.primary.opacity(scheme == .dark ? 0.22 : 0.11)).frame(height: 4)
                Capsule().fill(Color.primary.opacity(scheme == .dark ? 0.90 : 0.91)).frame(width: max(4, geometry.size.width * fraction), height: 4)
            }
            .frame(height: 24)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: 0).onChanged { gesture in
                let x = min(geometry.size.width, max(0, gesture.location.x))
                value = range.lowerBound + Double(x / max(1, geometry.size.width)) * span
            })
        }
        .frame(height: 24)
    }
}

struct TrendSeries {
    let color: Color
    let values: [Double]
}

struct TrendChart: View {
    let series: [TrendSeries]
    var upperBound: Double? = nil
    var height: CGFloat = 76
    @Environment(\.colorScheme) private var scheme

    private func points(_ values: [Double], _ upper: Double, _ width: CGFloat, _ chartHeight: CGFloat) -> [CGPoint] {
        let topPad: CGFloat = 5
        let bottomPad: CGFloat = 3
        let usable = max(1, chartHeight - topPad - bottomPad)
        func position(_ value: Double) -> CGFloat {
            let fraction = min(1, max(0, (value.isFinite ? value : 0) / max(upper, 0.000001)))
            return topPad + usable * CGFloat(1 - fraction)
        }
        if values.count == 1 {
            let y = position(values[0])
            return [CGPoint(x: 0, y: y), CGPoint(x: width, y: y)]
        }
        return values.enumerated().map { index, value in
            CGPoint(x: width * CGFloat(index) / CGFloat(max(1, values.count - 1)), y: position(value))
        }
    }

    private func linePath(_ pts: [CGPoint]) -> Path {
        var path = Path()
        guard let first = pts.first else { return path }
        path.move(to: first)
        guard pts.count > 2 else {
            for point in pts.dropFirst() { path.addLine(to: point) }
            return path
        }
        for index in 1..<pts.count {
            let previous = pts[index - 1]
            let current = pts[index]
            let mid = CGPoint(x: (previous.x + current.x) / 2, y: (previous.y + current.y) / 2)
            if index == 1 { path.addLine(to: mid) } else { path.addLine(to: mid) }
            path.addQuadCurve(to: mid, control: previous)
            if index == pts.count - 1 { path.addLine(to: current) }
        }
        return path
    }

    var body: some View {
        let values = series.flatMap { $0.values }.filter { $0.isFinite }
        let observedMax = values.max() ?? 1
        let high = upperBound ?? max(1, observedMax > 0 ? observedMax * 1.12 : 1)
        let gridColor = Color.primary.opacity(scheme == .dark ? 0.075 : 0.06)
        Canvas { context, size in
            for index in 0...3 {
                let y = size.height * CGFloat(index) / 3
                var grid = Path()
                grid.move(to: CGPoint(x: 0, y: y))
                grid.addLine(to: CGPoint(x: size.width, y: y))
                context.stroke(grid, with: .color(gridColor), lineWidth: 0.65)
            }
            for item in series where !item.values.isEmpty {
                let pts = points(item.values, high, size.width, size.height)
                let line = linePath(pts)
                if let first = pts.first, let last = pts.last {
                    var area = line
                    area.addLine(to: CGPoint(x: last.x, y: size.height))
                    area.addLine(to: CGPoint(x: first.x, y: size.height))
                    area.closeSubpath()
                    context.fill(area, with: .linearGradient(
                        Gradient(colors: [item.color.opacity(0.25), item.color.opacity(0.025)]),
                        startPoint: .zero,
                        endPoint: CGPoint(x: 0, y: size.height)))
                }
                context.stroke(line, with: .color(item.color.opacity(0.92)), style: StrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .round))
                if pts.count <= 2, let p = pts.first {
                    let dot = Path(ellipseIn: CGRect(x: p.x - 1.6, y: p.y - 1.6, width: 3.2, height: 3.2))
                    context.fill(dot, with: .color(item.color.opacity(0.95)))
                }
            }
        }
        .frame(height: height)
        .accessibilityLabel("趋势图")
    }
}

enum ProcessRankingKind { case cpu, memory }

struct ProcessRankingView: View {
    @ObservedObject var store: Store
    let title: String
    let kind: ProcessRankingKind
    @Environment(\.colorScheme) private var scheme

    private var readings: [ProcessReading] {
        kind == .cpu ? store.telemetry.appsCPU : store.telemetry.appsMemory
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Text(title)
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.58 : 0.46))
                Spacer()
                if kind == .memory && store.topAppsEnabled {
                    Text("驻留内存")
                        .font(.system(size: 10, weight: .regular))
                        .foregroundStyle(Color.primary.opacity(0.36))
                }
            }
            .padding(.bottom, 8)
            if !store.topAppsEnabled {
                HStack(spacing: 8) {
                    Image(systemName: "chart.bar.xaxis").foregroundStyle(.secondary)
                    Text("应用排行已关闭，可在设置中重新开启。")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button("开启") { store.topAppsEnabled = true; store.collectTelemetry() }
                        .buttonStyle(.plain)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(DetailPalette.blue)
                }
                .frame(height: 36)
            } else if readings.isEmpty {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("正在统计进程占用…")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
                .frame(height: 36)
            } else {
                ForEach(readings) { reading in
                    HStack(spacing: 9) {
                        ProcessIconView(path: reading.path)
                        Text(reading.name)
                            .font(.system(size: 12.5, weight: .regular))
                            .foregroundStyle(Color.primary.opacity(0.92))
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer(minLength: 4)
                        Text(kind == .cpu ? String(format: "%.1f%%", reading.cpuPercent) : detailBytes(reading.memoryBytes, spacing: false))
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Color.primary.opacity(0.88))
                            .monospacedDigit()
                            .lineLimit(1)
                    }
                    .frame(height: 29)
                    .accessibilityElement(children: .combine)
                }
            }
        }
        .padding(.vertical, 3)
    }
}

private struct ProcessIconView: View {
    let path: String
    var body: some View {
        Image(nsImage: NSWorkspace.shared.icon(forFile: path))
            .resizable()
            .interpolation(.high)
            .frame(width: 18, height: 18)
    }
}

private func clusterColor(_ name: String, index: Int) -> Color {
    let lower = name.lowercased()
    if lower.contains("超级") || lower.contains("super") { return DetailPalette.purple }
    if lower.contains("性能") || lower.contains("performance") { return DetailPalette.blue }
    if lower.contains("能效") || lower.contains("efficiency") { return DetailPalette.green }
    return [DetailPalette.purple, DetailPalette.blue, DetailPalette.green][min(index, 2)]
}

private func clusterShortName(_ name: String) -> String {
    let lower = name.lowercased()
    if lower.contains("性能") || lower.contains("performance") { return "P" }
    if lower.contains("能效") || lower.contains("efficiency") { return "E" }
    if lower.contains("超级") || lower.contains("super") { return "S" }
    return name.prefix(1).uppercased()
}

private func clusterRank(_ name: String) -> Int {
    let lower = name.lowercased()
    if lower.contains("性能") || lower.contains("performance") { return 0 }
    if lower.contains("能效") || lower.contains("efficiency") { return 1 }
    return 2
}

struct CPUDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme

    private var live: CPUTelemetry? { store.telemetry.cpu }
    private var total: Double? {
        if let value = live?.total { return value }
        return store.snapshot.cpu_percent.map(Double.init)
    }
    private var logicalCores: Int {
        live?.logicalCores ?? ProcessInfo.processInfo.processorCount
    }
    private var temperature: Double { store.snapshot.cpu_temperature_c ?? 0 }
    private var composition: String {
        guard let clusters = live?.clusters, !clusters.isEmpty else { return "—" }
        return clusters.sorted { clusterRank($0.name) < clusterRank($1.name) }
            .map { "\($0.coreCount)\(clusterShortName($0.name))" }
            .joined(separator: " + ")
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "CPU", trailingSymbol: "waveform.path.ecg") {
                store.refreshNow(); store.collectTelemetry()
            }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    overview
                    clusterCards
                    statistics
                    trend
                    ProcessRankingView(store: store, title: "高占用应用", kind: .cpu)
                        .detailCardStyle()
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }

    private var overview: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text("总使用率")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.58 : 0.46))
                Spacer(minLength: 4)
                Text(detailPercent(total))
                    .font(.system(size: 33, weight: .semibold))
                    .foregroundStyle(.primary)
                    .monospacedDigit()
            }
            DetailBar(fraction: (total ?? 0) / 100.0, color: DetailPalette.green, height: 5.5)
                .padding(.top, 4)
            Rectangle().fill(Color.primary.opacity(scheme == .dark ? 0.12 : 0.08)).frame(height: 0.7).padding(.top, 12)
            HStack(alignment: .top, spacing: 0) {
                DetailMetric(label: "平均温度", value: detailTemperature(store.snapshot.cpu_temperature_c))
                Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                DetailMetric(label: "最高温度", value: detailTemperature(store.snapshot.cpu_temperature_max_c ?? store.snapshot.cpu_temperature_c))
                    .padding(.leading, 12)
                Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                DetailMetric(label: "逻辑核心", value: "\(logicalCores)")
                    .padding(.leading, 12)
            }
            .padding(.top, 10)
        }
        .detailCardStyle()
    }

    @ViewBuilder private var clusterCards: some View {
        if let clusters = live?.clusters, let first = clusters.first {
            VStack(spacing: 10) {
                clusterCard(first, color: clusterColor(first.name, index: 0), compact: false)
                if clusters.count > 1 {
                    HStack(alignment: .top, spacing: 10) {
                        ForEach(Array(clusters.dropFirst().enumerated()), id: \.element.id) { offset, cluster in
                            clusterCard(cluster, color: clusterColor(cluster.name, index: offset + 1), compact: true)
                        }
                    }
                }
            }
        } else {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("正在采样核心占用…")
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
            .detailCardStyle()
        }
    }

    private func clusterCard(_ cluster: CPUClusterReading, color: Color, compact: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(cluster.name)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.82)
                Spacer(minLength: 2)
                Text("核心数 \(cluster.coreCount)")
                    .font(.system(size: 10.5, weight: .regular))
                    .foregroundStyle(Color.primary.opacity(0.40))
                    .lineLimit(1)
            }
            Text(detailPercent(cluster.usage))
                .font(.system(size: compact ? 25 : 28, weight: .semibold))
                .foregroundStyle(.primary)
                .monospacedDigit()
                .padding(.top, compact ? 10 : 12)
            Text("估算频率  —")
                .font(.system(size: 10.5, weight: .regular))
                .foregroundStyle(Color.primary.opacity(0.44))
                .padding(.top, 5)
            DetailBar(fraction: (cluster.usage ?? 0) / 100.0, color: color, height: 5.5)
                .padding(.top, 7)
        }
        .padding(.horizontal, compact ? 12 : 14)
        .padding(.top, 13)
        .padding(.bottom, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .fill(scheme == .dark ? Color.white.opacity(0.065) : Color.white.opacity(0.50))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .stroke(scheme == .dark ? Color.white.opacity(0.10) : Color.black.opacity(0.075), lineWidth: 0.7)
        )
        .accessibilityElement(children: .combine)
    }

    private var statistics: some View {
        VStack(spacing: 0) {
            DetailValueRow(label: "用户", value: detailPercent(live?.user))
            DetailValueRow(label: "系统", value: detailPercent(live?.system))
            if let nice = live?.nice, nice >= 0.05 {
                DetailValueRow(label: "Nice", value: detailPercent(nice))
            }
            DetailValueRow(label: "空闲", value: detailPercent(live?.idle))
            Rectangle().fill(Color.primary.opacity(scheme == .dark ? 0.14 : 0.09)).frame(height: 0.7)
                .padding(.vertical, 4)
            DetailValueRow(label: "核心组成", value: composition)
        }
        .detailCardStyle()
    }

    private var trend: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("使用率趋势")
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(Color.primary.opacity(scheme == .dark ? 0.58 : 0.46))
            TrendChart(series: [TrendSeries(color: DetailPalette.green, values: store.cpuTrend)], upperBound: 100)
        }
        .detailCardStyle()
    }
}

struct GPUDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme

    private var snap: Snapshot { store.snapshot }
    private var live: CPUTelemetry? { store.telemetry.cpu }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "GPU", trailingSymbol: "waveform.path.ecg") { store.refreshNow() }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("GPU 使用率").font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                            Spacer(minLength: 4)
                            Text(detailPercent(snap.gpu_usage_percent))
                                .font(.system(size: 33, weight: .semibold)).monospacedDigit()
                        }
                        DetailBar(fraction: (snap.gpu_usage_percent ?? 0) / 100.0, color: DetailPalette.blue, height: 5.5)
                            .padding(.top, 4)
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.top, 12)
                        HStack(alignment: .top, spacing: 0) {
                            DetailMetric(label: "当前温度", value: detailTemperature(snap.gpu_temperature_c))
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "最高温度", value: detailTemperature(snap.gpu_temperature_max_c ?? snap.gpu_temperature_c))
                                .padding(.leading, 12)
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "渲染核心", value: store.telemetry.gpuCores.map(String.init) ?? "—")
                                .padding(.leading, 12)
                        }
                        .padding(.top, 10)
                    }
                    .detailCardStyle()
                    VStack(spacing: 0) {
                        DetailValueRow(label: "渲染器", value: store.telemetry.gpuName ?? "Apple GPU")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "分块器", value: "系统托管")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "GPU 内存（共享）", value: detailBytes(snap.gpu_memory_used_bytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "GPU 负载", value: detailPercent(snap.gpu_usage_percent))
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 2) {
                        Text("使用率趋势").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                        TrendChart(series: [TrendSeries(color: DetailPalette.blue, values: store.gpuTrend)], upperBound: 100)
                    }
                    .detailCardStyle()
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }
}

struct MemoryDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }
    private var live: MemoryTelemetry? { store.telemetry.memory }
    private var total: UInt64? { snap.ram_total_bytes }
    private var used: UInt64? { snap.ram_used_bytes }
    private var available: UInt64? {
        guard let total else { return nil }
        return total > (used ?? 0) ? total - (used ?? 0) : 0
    }
    private var pressureColor: Color {
        switch live?.pressureLevel {
        case "严重": return DetailPalette.red
        case "警告": return DetailPalette.orange
        default: return DetailPalette.green
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "内存", trailingSymbol: "memorychip") { store.refreshNow() }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("内存使用率").font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                            Spacer(minLength: 4)
                            Text(snap.ram_percent.map { "\($0)%" } ?? "—")
                                .font(.system(size: 33, weight: .semibold)).monospacedDigit()
                        }
                        DetailBar(fraction: Double(snap.ram_percent ?? 0) / 100.0, color: DetailPalette.purple, height: 5.5)
                            .padding(.top, 4)
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.top, 12)
                        HStack(alignment: .top, spacing: 0) {
                            DetailMetric(label: "已使用", value: detailBytes(used))
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "可用", value: detailBytes(available)).padding(.leading, 12)
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "物理内存", value: detailBytes(total)).padding(.leading, 12)
                        }
                        .padding(.top, 10)
                    }
                    .detailCardStyle()
                    VStack(spacing: 0) {
                        DetailValueRow(label: "联动内存", value: detailBytes(live?.wiredBytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "压缩内存", value: detailBytes(live?.compressedBytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "缓存文件", value: detailBytes(live?.cachedBytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "应用内存", value: detailBytes(live?.appBytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "可用空间", value: detailBytes(live?.freeBytes))
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "交换空间", value: snap.swap_total_bytes.map { detailBytes(snap.swap_used_bytes ?? 0) + " / " + detailBytes($0) } ?? detailBytes(snap.swap_used_bytes))
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 7) {
                        HStack(alignment: .firstTextBaseline) {
                            Text("内存压力").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                            Spacer()
                            Text(pressureText)
                                .font(.system(size: 19, weight: .semibold))
                                .foregroundStyle(pressureColor)
                                .monospacedDigit()
                        }
                        DetailBar(fraction: Double(live?.freePercent ?? 0) / 100.0, color: pressureColor, height: 5.0)
                        Text("绿色表示系统仍有足够的空闲内存；百分比为空闲比例。")
                            .font(.system(size: 10.5))
                            .foregroundStyle(Color.primary.opacity(0.42))
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 2) {
                        Text("使用率趋势").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                        TrendChart(series: [TrendSeries(color: DetailPalette.purple, values: store.memoryTrend)], upperBound: 100)
                    }
                    .detailCardStyle()
                    ProcessRankingView(store: store, title: "内存占用排行", kind: .memory)
                        .detailCardStyle()
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }

    private var pressureText: String {
        guard let live else { return "—" }
        if let free = live.freePercent { return "\(live.pressureLevel) · \(free)%" }
        return live.pressureLevel
    }
}

struct DiskDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }
    private var readRate: Double? { snap.disk_read_bytes_per_second.map(Double.init) }
    private var writeRate: Double? { snap.disk_write_bytes_per_second.map(Double.init) }
    private var available: UInt64? {
        guard let total = snap.disk_total_bytes else { return nil }
        let used = snap.disk_used_bytes ?? 0
        return total > used ? total - used : 0
    }
    private var totalRate: Double? {
        guard readRate != nil || writeRate != nil else { return nil }
        return (readRate ?? 0) + (writeRate ?? 0)
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "磁盘", trailingSymbol: "internaldrive") { store.refreshNow() }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Text("磁盘使用率").font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                            Spacer(minLength: 4)
                            Text(snap.disk_percent.map { "\($0)%" } ?? "—")
                                .font(.system(size: 33, weight: .semibold)).monospacedDigit()
                        }
                        DetailBar(fraction: Double(snap.disk_percent ?? 0) / 100.0, color: DetailPalette.steel, height: 5.6)
                            .padding(.top, 4)
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.top, 12)
                        HStack(alignment: .top, spacing: 0) {
                            DetailMetric(label: "已使用", value: detailBytes(snap.disk_used_bytes))
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "可用", value: detailBytes(available)).padding(.leading, 12)
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                            DetailMetric(label: "总容量", value: detailBytes(snap.disk_total_bytes)).padding(.leading, 12)
                        }
                        .padding(.top, 10)
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(alignment: .firstTextBaseline) {
                            Text("磁盘 I/O").font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                            Spacer()
                            Text(detailRate(totalRate))
                                .font(.system(size: 25, weight: .semibold)).monospacedDigit()
                        }
                        HStack(spacing: 0) {
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(spacing: 5) {
                                    Circle().fill(DetailPalette.blue).frame(width: 6, height: 6)
                                    Text("读取速度").font(.system(size: 10.5)).foregroundStyle(.secondary)
                                }
                                Text(detailRate(readRate)).font(.system(size: 16, weight: .semibold)).monospacedDigit()
                            }.frame(maxWidth: .infinity, alignment: .leading)
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(spacing: 5) {
                                    Circle().fill(DetailPalette.orange).frame(width: 6, height: 6)
                                    Text("写入速度").font(.system(size: 10.5)).foregroundStyle(.secondary)
                                }
                                Text(detailRate(writeRate)).font(.system(size: 16, weight: .semibold)).monospacedDigit()
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(.top, 14)
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 12) {
                            Text("读写趋势").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                            Spacer()
                            Label("读取", systemImage: "circle.fill").font(.system(size: 10)).foregroundStyle(DetailPalette.blue)
                            Label("写入", systemImage: "circle.fill").font(.system(size: 10)).foregroundStyle(DetailPalette.orange)
                        }
                        TrendChart(series: [
                            TrendSeries(color: DetailPalette.blue, values: store.diskReadTrend),
                            TrendSeries(color: DetailPalette.orange, values: store.diskWriteTrend)
                        ], height: 86)
                    }
                    .detailCardStyle()
                    VStack(spacing: 0) {
                        DetailValueRow(label: "读取速度", value: detailRate(readRate))
                        DetailValueRow(label: "写入速度", value: detailRate(writeRate))
                        DetailValueRow(label: "合计吞吐", value: detailRate(totalRate))
                        DetailValueRow(label: "已用空间", value: detailBytes(snap.disk_used_bytes))
                        DetailValueRow(label: "剩余空间", value: detailBytes(available))
                    }
                    .detailCardStyle()
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }
}

struct NetworkDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }
    private var live: NetworkTelemetry? { store.telemetry.network }
    private var connected: Bool { snap.network_service != nil || snap.network_ip != nil || snap.wifi_associated == true }
    private var title: String {
        if let service = snap.network_service, !service.isEmpty { return service }
        if snap.wifi_associated == true, let ssid = snap.wifi_ssid, !ssid.isEmpty { return ssid }
        if let interface = snap.network_interface, !interface.isEmpty { return interface }
        return "未连接网络"
    }
    private var interfaceName: String? { snap.network_interface ?? snap.wifi_interface }
    private var ipv4: String? {
        if let value = live?.ipv4, !value.isEmpty { return value }
        return snap.network_ip ?? snap.wifi_ip
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "网络", trailingSymbol: "arrow.clockwise") {
                store.refreshNow(); store.collectTelemetry()
            }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: 10) {
                            ZStack {
                                Circle().fill((connected ? DetailPalette.green : DetailPalette.gray).opacity(0.15)).frame(width: 38, height: 38)
                                Image(systemName: snap.wifi_associated == true && snap.network_service == nil ? "wifi" : "cable.connector")
                                    .font(.system(size: 16, weight: .semibold))
                                    .foregroundStyle(connected ? DetailPalette.green : .secondary)
                            }
                            VStack(alignment: .leading, spacing: 2) {
                                Text(title).font(.system(size: 16, weight: .semibold)).foregroundStyle(.primary)
                                Text(connected ? (ipv4 ?? "已连接") : "没有活动的网络连接")
                                    .font(.system(size: 11.5)).foregroundStyle(.secondary).monospacedDigit()
                            }
                            Spacer(minLength: 0)
                            Text(connected ? "已连接" : "未连接")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(connected ? DetailPalette.green : .secondary)
                                .padding(.horizontal, 9).padding(.vertical, 4)
                                .background(Capsule().fill((connected ? DetailPalette.green : DetailPalette.gray).opacity(0.12)))
                        }
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.vertical, 11)
                        HStack(spacing: 0) {
                            DetailMetric(label: "当前下载", value: detailRate(snap.network_download_rate.map(Double.init)), valueSize: 15, valueColor: DetailPalette.blue)
                            DetailMetric(label: "当前上传", value: detailRate(snap.network_upload_rate.map(Double.init)), valueSize: 15, valueColor: DetailPalette.orange)
                                .padding(.leading, 10)
                        }
                    }
                    .detailCardStyle()
                    VStack(spacing: 0) {
                        DetailValueRow(label: "接口", value: interfaceName ?? "—")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "IPv4", value: ipv4 ?? "—")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "IPv6", value: live?.ipv6 ?? "—")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "路由器", value: live?.router ?? "—")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "DNS", value: live?.dns.isEmpty == false ? live!.dns.joined(separator: ", ") : "—")
                        if let wifi = snap.wifi_interface, !wifi.isEmpty {
                            Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                            DetailValueRow(label: "Wi‑Fi", value: snap.wifi_associated == true ? (snap.wifi_ssid ?? "已关联") : ((snap.wifi_power ?? false) ? "已开启，未关联" : "已关闭"))
                        }
                    }
                    .detailCardStyle()
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: 0) {
                            DetailMetric(label: "本次下载", value: detailBytes(store.sessionDownloadBytes), valueSize: 16, valueColor: DetailPalette.blue)
                            DetailMetric(label: "本次上传", value: detailBytes(store.sessionUploadBytes), valueSize: 16, valueColor: DetailPalette.orange)
                                .padding(.leading, 12)
                        }
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.vertical, 9)
                        HStack(spacing: 12) {
                            Text("实时速率").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                            Spacer()
                            Label("下载", systemImage: "circle.fill").font(.system(size: 10)).foregroundStyle(DetailPalette.blue)
                            Label("上传", systemImage: "circle.fill").font(.system(size: 10)).foregroundStyle(DetailPalette.orange)
                        }
                        TrendChart(series: [
                            TrendSeries(color: DetailPalette.blue, values: store.downloadTrend),
                            TrendSeries(color: DetailPalette.orange, values: store.uploadTrend)
                        ], height: 88)
                        .padding(.top, 3)
                    }
                    .detailCardStyle()
                    if let wifi = snap.wifi_interface, !wifi.isEmpty {
                        DetailActionButton(title: (snap.wifi_power ?? false) ? "关闭 Wi‑Fi" : "打开 Wi‑Fi", symbol: "wifi", tint: DetailPalette.blue) {
                            store.toggleWiFi()
                        }
                    }
                    DetailActionButton(title: "打开网络设置…", symbol: "gearshape", tint: DetailPalette.blue) {
                        store.openSystemSettings("com.apple.Network-Settings.extension")
                    }
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }
}

struct FanDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "风扇", trailingSymbol: "arrow.clockwise") { store.refreshNow() }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    if snap.fan_rpm != nil || snap.fan_count != nil {
                        currentFan
                        if let rpms = snap.fan_rpms, !rpms.isEmpty {
                            VStack(spacing: 0) {
                                ForEach(Array(rpms.enumerated()), id: \.offset) { index, rpm in
                                    if index > 0 { Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.vertical, 6) }
                                    fanRow(index: index, rpm: rpm)
                                }
                            }
                            .detailCardStyle()
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            HStack {
                                Text("转速趋势").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                                Spacer()
                                Text("RPM").font(.system(size: 10)).foregroundStyle(.tertiary)
                            }
                            TrendChart(series: [TrendSeries(color: DetailPalette.blue, values: store.fanTrend)], height: 86)
                        }
                        .detailCardStyle()
                        HStack(alignment: .top, spacing: 7) {
                            Image(systemName: "info.circle").font(.system(size: 11.5)).foregroundStyle(.secondary).padding(.top, 1)
                            Text("风扇由 macOS 根据温度和负载自动调节。Oink 实时监测转速，不写入 SMC，也不会擅自改变散热策略。")
                                .font(.system(size: 10.8)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.horizontal, 4)
                    } else {
                        VStack(spacing: 9) {
                            Image(systemName: "fanblades").font(.system(size: 30, weight: .regular)).foregroundStyle(Color.primary.opacity(0.32))
                            Text("未检测到风扇传感器").font(.system(size: 13, weight: .semibold)).foregroundStyle(.primary)
                            Text("此 Mac 可能采用无风扇设计，或 SMC 未公开风扇转速。")
                                .font(.system(size: 11)).foregroundStyle(.secondary).multilineTextAlignment(.center)
                        }
                        .frame(maxWidth: .infinity).padding(.vertical, 34).detailCardStyle()
                    }
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }

    private var currentFan: some View {
        let rpm = snap.fan_rpm ?? 0
        let limit = snap.fan_limit_rpm ?? 0
        let average = snap.fan_average_rpm ?? snap.fan_rpm
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Text("当前转速").font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                Spacer(minLength: 4)
                Text("\(Int(rpm.rounded()))")
                    .font(.system(size: 33, weight: .semibold)).foregroundStyle(.primary).monospacedDigit()
                Text("RPM").font(.system(size: 12.5, weight: .semibold)).foregroundStyle(.secondary)
            }
            DetailBar(fraction: limit > 0 ? rpm / limit : 0, color: DetailPalette.blue, height: 5.5).padding(.top, 4)
            Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7).padding(.top, 12)
            HStack(alignment: .top, spacing: 0) {
                DetailMetric(label: "平均转速", value: average.map { "\(Int($0.rounded())) RPM" } ?? "—")
                Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                DetailMetric(label: "风扇数量", value: "\(snap.fan_count ?? 0)").padding(.leading, 12)
                Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 33)
                DetailMetric(label: "最高上限", value: limit > 0 ? "\(Int(limit.rounded())) RPM" : "—").padding(.leading, 12)
            }
            .padding(.top, 10)
        }
        .detailCardStyle()
    }

    private func fanRow(index: Int, rpm: Double) -> some View {
        let limits = snap.fan_rpm_limits ?? []
        let limit = index < limits.count ? limits[index] : (snap.fan_limit_rpm ?? 0)
        return VStack(spacing: 5) {
            HStack(alignment: .firstTextBaseline) {
                Text("风扇 \(index + 1)").font(.system(size: 12.5, weight: .medium)).foregroundStyle(.primary)
                Spacer()
                Text("\(Int(rpm.rounded())) RPM").font(.system(size: 12.5, weight: .semibold)).monospacedDigit()
                if limit > 0 {
                    Text("/ \(Int(limit.rounded()))").font(.system(size: 10.5)).foregroundStyle(.tertiary).monospacedDigit()
                }
            }
            DetailBar(fraction: limit > 0 ? rpm / limit : 0, color: DetailPalette.blue, height: 4.5)
        }
        .padding(.vertical, 4)
    }
}

struct BatteryDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }
    private var live: BatteryTelemetry? { store.telemetry.battery }
    private var percent: Int? { snap.battery_percent }
    private var charging: Bool { snap.battery_charging == true }
    private var power: Double { snap.battery_power_watts ?? 0 }
    private var powerInbound: Bool { charging || power > 0.2 }
    private var discharging: Bool { !charging && power < -0.2 }
    private var onAC: Bool {
        let source = snap.battery_power_source?.lowercased() ?? ""
        return charging || source.contains("ac") || source.contains("charger") || source.contains("external")
    }
    private var status: String {
        if charging && (percent ?? 0) >= 100 { return "已充满" }
        if charging { return "正在充电" }
        if discharging { return onAC ? "电池放电" : "使用电池" }
        if onAC { return "已连接电源" }
        return "电池供电"
    }
    private func remainingText(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = trimmed.split(separator: ":").compactMap { Int($0) }
        if parts.count == 2 {
            return parts[0] > 0 ? "\(parts[0]) 小时 \(parts[1]) 分钟" : "\(parts[1]) 分钟"
        }
        if let minutes = Int(trimmed), minutes < 60 * 24 { return "\(minutes) 分钟" }
        return nil
    }
    private var subtitle: String {
        if let text = remainingText(snap.battery_time_remaining) {
            if charging { return "预计 \(text) 充满" }
            if !onAC || discharging { return "预计 \(text) 可用" }
        }
        if charging { return onAC ? "已连接电源" : "电池供电" }
        if discharging { return onAC ? "已连接电源" : "正在使用电池" }
        if onAC { return "未在充电" }
        return status
    }
    private var batteryPowerLabel: String {
        if powerInbound { return "电池充电" }
        if discharging { return "电池放电" }
        if onAC { return "未在充电" }
        return "电池放电"
    }
    private var batteryPowerColor: Color {
        if powerInbound { return DetailPalette.green }
        if discharging || !onAC { return DetailPalette.orange }
        if onAC { return Color.secondary }
        return DetailPalette.orange
    }
    private var batteryPowerValue: String {
        guard let value = snap.battery_power_watts else { return "—" }
        return detailWatts(abs(value))
    }
    private var healthText: String {
        if let capacity = live?.maximumCapacityPercent { return "\(capacity)%" }
        return "—"
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "电池", trailingSymbol: "arrow.clockwise") {
                store.refreshNow(); store.collectTelemetry()
            }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    HStack(spacing: 14) {
                        BatteryRingDetail(percent: percent ?? 0, charging: powerInbound)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(percent.map { "电池 · \($0)%" } ?? "电池").font(.system(size: 18, weight: .bold)).foregroundStyle(.primary).monospacedDigit()
                            Text(subtitle).font(.system(size: 12.5, weight: .medium)).foregroundStyle(.secondary)
                            Label(status, systemImage: charging ? "bolt.fill" : (discharging ? "battery.75" : (onAC ? "powerplug.fill" : "battery.75")))
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(charging ? DetailPalette.green : (discharging ? DetailPalette.orange : .secondary))
                                .padding(.top, 1)
                        }
                        Spacer(minLength: 0)
                    }
                    .detailCardStyle()

                    VStack(alignment: .leading, spacing: 0) {
                        Text("功耗").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                        HStack(alignment: .top, spacing: 0) {
                            DetailMetric(label: "充电器输入", value: detailWatts(snap.input_power_watts), valueSize: 16, valueColor: DetailPalette.blue)
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 34)
                            DetailMetric(label: batteryPowerLabel, value: batteryPowerValue, valueSize: 16, valueColor: batteryPowerColor).padding(.leading, 10)
                            Rectangle().fill(Color.primary.opacity(0.09)).frame(width: 0.7, height: 34)
                            DetailMetric(label: "整机功耗", value: detailWatts(snap.system_power_watts), valueSize: 16).padding(.leading, 10)
                        }
                        .padding(.top, 8)
                    }
                    .detailCardStyle()

                    VStack(spacing: 0) {
                        DetailValueRow(label: "电池健康度", value: healthText)
                        rowDivider
                        DetailValueRow(label: "循环次数", value: live?.cycleCount.map(String.init) ?? "—")
                        rowDivider
                        DetailValueRow(label: "电池温度", value: detailTemperature(snap.battery_temperature_c))
                        rowDivider
                        DetailValueRow(label: "电池状态", value: live?.condition ?? "—")
                        rowDivider
                        DetailValueRow(label: "电池电压", value: live?.voltageVolts.map { String(format: "%.2f V", $0) } ?? "—")
                        rowDivider
                        DetailValueRow(label: "电池电流", value: batteryCurrent)
                        rowDivider
                        DetailValueRow(label: "电池功率", value: live?.watts.map { String(format: "%.1f W", abs($0)) } ?? batteryPowerValue)
                        rowDivider
                        DetailValueRow(label: "设计容量", value: live?.designCapacityMah.map { "\($0) mAh" } ?? "—")
                        rowDivider
                        DetailValueRow(label: "满充容量", value: live?.fullChargeCapacityMah.map { "\($0) mAh" } ?? "—")
                        rowDivider
                        DetailValueRow(label: "电源适配器", value: detailWatts(snap.adapter_watts))
                    }
                    .detailCardStyle()

                    VStack(alignment: .leading, spacing: 0) {
                        Text("电量趋势").font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary)
                        TrendChart(series: [TrendSeries(color: DetailPalette.green, values: store.batteryTrend)], upperBound: 100, height: 86)
                            .padding(.top, 3)
                    }
                    .detailCardStyle()

                    DetailActionButton(title: "立即充满电", symbol: "bolt.fill", tint: DetailPalette.green, filled: true) {
                        store.chargeToFull()
                    }
                    if snap.low_power != nil {
                        DetailActionButton(title: (snap.low_power ?? false) ? "关闭低电量模式" : "开启低电量模式", symbol: "leaf.fill", tint: DetailPalette.orange) {
                            store.setLowPower(!(snap.low_power ?? false))
                        }
                    }
                    if snap.high_power != nil {
                        DetailActionButton(title: (snap.high_power ?? false) ? "关闭高性能模式" : "开启高性能模式", symbol: "flame.fill", tint: DetailPalette.red) {
                            store.setHighPower(!(snap.high_power ?? false))
                        }
                    }
                    DetailActionButton(title: "打开电池设置…", symbol: "gearshape", tint: DetailPalette.blue) {
                        store.openSystemSettings("com.apple.Battery-Settings.extension")
                    }
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }

    private var rowDivider: some View {
        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
    }

    private var batteryCurrent: String {
        if let current = live?.currentAmps, current.isFinite {
            return abs(current) < 0.005 ? "0.00 A" : String(format: "%+.2f A", current)
        }
        if let watts = live?.watts, let volts = live?.voltageVolts, watts.isFinite, volts > 0.1 {
            let amps = (charging ? 1.0 : (discharging ? -1.0 : 0.0)) * abs(watts) / volts
            return abs(amps) < 0.005 ? "0.00 A" : String(format: "%+.2f A", amps)
        }
        return "—"
    }
}

private struct BatteryRingDetail: View {
    let percent: Int
    let charging: Bool
    var body: some View {
        let fraction = Double(min(100, max(0, percent))) / 100.0
        ZStack {
            Circle().stroke(Color.primary.opacity(0.12), lineWidth: 6.5)
            Circle().trim(from: 0, to: max(0.001, fraction))
                .stroke(DetailPalette.green, style: StrokeStyle(lineWidth: 6.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
            VStack(spacing: 0) {
                Image(systemName: charging ? "bolt.fill" : "battery.75")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(DetailPalette.green)
                Text("\(percent)%").font(.system(size: 17, weight: .bold)).foregroundStyle(.primary).monospacedDigit()
            }
        }
        .frame(width: 80, height: 80)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("电池电量 \(percent)%")
    }
}

struct VPNDetailView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    private var snap: Snapshot { store.snapshot }
    private var connected: Bool { snap.vpn_connected == true }
    private var name: String { snap.vpn_name?.isEmpty == false ? snap.vpn_name! : "VPN" }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "VPN", trailingSymbol: "arrow.clockwise") { store.refreshNow() }
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(spacing: 10) {
                        ZStack {
                            Circle().fill((connected ? DetailPalette.green : DetailPalette.gray).opacity(0.14)).frame(width: 56, height: 56)
                            Image(systemName: connected ? "lock.shield.fill" : "lock.shield")
                                .font(.system(size: 24, weight: .medium))
                                .foregroundStyle(connected ? DetailPalette.green : DetailPalette.gray)
                        }
                        Text(connected ? name : "VPN 未连接").font(.system(size: 17, weight: .semibold)).foregroundStyle(.primary)
                        Text(connected ? "VPN 隧道已连接" : "当前没有活动的 VPN 隧道")
                            .font(.system(size: 11.5)).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 14).detailCardStyle()
                    VStack(spacing: 0) {
                        DetailValueRow(label: "连接状态", value: connected ? "已连接" : "未连接")
                        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
                        DetailValueRow(label: "隧道名称", value: connected ? name : "—")
                    }
                    .detailCardStyle()
                    HStack(alignment: .top, spacing: 7) {
                        Image(systemName: "info.circle").font(.system(size: 11.5)).foregroundStyle(.secondary).padding(.top, 1)
                        Text("Oink 只读取当前活动的 VPN 配置和连接状态，不会创建、断开或修改你的 VPN 凭据。连接管理仍在系统 VPN 设置中完成。")
                            .font(.system(size: 10.8)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.horizontal, 4)
                    DetailActionButton(title: "打开 VPN 设置…", symbol: "gearshape", tint: DetailPalette.blue) {
                        store.openSystemSettings("com.apple.Network-Settings.extension")
                    }
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 18)
            }
        }
    }
}

private struct DetailToggleRow: View {
    let title: String
    let subtitle: String
    @Binding var isOn: Bool
    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(.primary)
                Text(subtitle).font(.system(size: 10.5)).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            Toggle("", isOn: $isOn)
                .toggleStyle(.switch)
                .controlSize(.mini)
                .labelsHidden()
                .accessibilityLabel(title)
        }
        .padding(.vertical, 7)
    }
}

struct StatusSettingsView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme

    private var topAppsBinding: Binding<Bool> {
        Binding(get: { store.topAppsEnabled }, set: { value in
            store.topAppsEnabled = value
            store.collectTelemetry()
        })
    }
    private var fullTemperatureBinding: Binding<Bool> {
        Binding(get: { store.temperatureFull }, set: { store.temperatureFull = $0 })
    }
    private var keepHistoryBinding: Binding<Bool> {
        Binding(get: { store.keepHistory }, set: { store.keepHistory = $0 })
    }

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "设置")
            ScrollView(.vertical, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("监控与数据").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(.secondary)
                        .padding(.horizontal, 4)
                    VStack(spacing: 0) {
                        DetailToggleRow(title: "完整温度单位", subtitle: "主仪表显示 °C，关闭时显示 °", isOn: fullTemperatureBinding)
                        settingsDivider
                        DetailToggleRow(title: "高占用应用排行", subtitle: "在 CPU 和内存详情页启用进程采样", isOn: topAppsBinding)
                        settingsDivider
                        DetailToggleRow(title: "保留历史趋势", subtitle: "退出后保存图表数据；关闭时清除已保存历史", isOn: keepHistoryBinding)
                        settingsDivider
                        VStack(alignment: .leading, spacing: 8) {
                            Text("历史时间范围").font(.system(size: 12.5, weight: .semibold)).foregroundStyle(.primary)
                            Text("限制各详情趋势图保留的采样时长").font(.system(size: 10.5)).foregroundStyle(.secondary)
                            HStack(spacing: 6) {
                                ForEach([1, 5, 15, 30], id: \.self) { minutes in
                                    Button {
                                        store.historyMinutes = minutes
                                    } label: {
                                        Text(minutes == 1 ? "1 分钟" : "\(minutes) 分钟")
                                            .font(.system(size: 10.5, weight: .semibold))
                                            .foregroundStyle(store.historyMinutes == minutes ? DetailPalette.blue : .secondary)
                                            .frame(maxWidth: .infinity, minHeight: 27)
                                            .background(
                                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                                    .fill(store.historyMinutes == minutes ? DetailPalette.blue.opacity(0.13) : Color.primary.opacity(0.055))
                                            )
                                            .overlay(
                                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                                    .stroke(store.historyMinutes == minutes ? DetailPalette.blue.opacity(0.28) : Color.clear, lineWidth: 0.7)
                                            )
                                    }
                                    .buttonStyle(.plain)
                                    .accessibilityAddTraits(store.historyMinutes == minutes ? [.isSelected] : [])
                                }
                            }
                        }
                        .padding(.vertical, 8)
                    }
                    .detailCardStyle()

                    Text("刷新与数据来源").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(.secondary)
                        .padding(.horizontal, 4).padding(.top, 2)
                    HStack(spacing: 9) {
                        Image(systemName: "waveform.path.ecg")
                            .font(.system(size: 15)).foregroundStyle(DetailPalette.green).frame(width: 23)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("原生系统遥测").font(.system(size: 12.5, weight: .semibold))
                            Text("主状态约每 2 秒推送；详情辅助采样约每秒更新。估算频率等未公开的数值标为 —，不会填入猜测值。")
                                .font(.system(size: 10.5)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .detailCardStyle()

                    DetailActionButton(title: "立即刷新全部读数", symbol: "arrow.clockwise", tint: DetailPalette.blue) {
                        store.refreshNow()
                        store.collectTelemetry()
                    }
                    DetailActionButton(title: "恢复默认设置", symbol: "arrow.counterclockwise", tint: DetailPalette.orange) {
                        store.restoreDefaults()
                    }
                    Text("恢复默认设置只重置显示、排行、趋势保留策略和本次会话流量统计，不会关闭屏幕常亮、合盖不睡、低电量模式或更改充电策略。")
                        .font(.system(size: 10.2)).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 4)
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 20)
            }
        }
    }

    private var settingsDivider: some View {
        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
    }
}

struct StatusAboutView: View {
    @ObservedObject var store: Store
    @Environment(\.colorScheme) private var scheme
    let version: String

    var body: some View {
        VStack(spacing: 0) {
            DetailHeader(store: store, title: "关于")
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 10) {
                    VStack(spacing: 8) {
                        Image(systemName: "waveform.path.ecg.rectangle.fill")
                            .font(.system(size: 40, weight: .medium))
                            .foregroundStyle(LinearGradient(colors: [DetailPalette.green, DetailPalette.blue], startPoint: .topLeading, endPoint: .bottomTrailing))
                            .padding(.top, 5)
                        Text("Oink 系统状态").font(.system(size: 17, weight: .bold)).foregroundStyle(.primary)
                        Text(version).font(.system(size: 11.5, weight: .medium)).foregroundStyle(.secondary).monospacedDigit()
                        Text("Status Trio 风格的菜单栏系统仪表盘")
                            .font(.system(size: 10.8)).foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 17).detailCardStyle()

                    VStack(spacing: 0) {
                        DetailValueRow(label: "监控", value: "CPU · GPU · 内存 · 磁盘")
                        aboutDivider
                        DetailValueRow(label: "电源", value: "电池 · 风扇 · 功耗")
                        aboutDivider
                        DetailValueRow(label: "连接", value: "网络 · VPN · 蓝牙")
                        aboutDivider
                        DetailValueRow(label: "设备", value: "音量 · 亮度 · 输入法")
                        aboutDivider
                        DetailValueRow(label: "趋势历史", value: "\(store.historyMinutes) 分钟 · \(store.keepHistory ? "已保留" : "仅本次")")
                    }
                    .detailCardStyle()

                    HStack(alignment: .top, spacing: 7) {
                        Image(systemName: "lock.shield").font(.system(size: 12)).foregroundStyle(DetailPalette.green).padding(.top, 1)
                        Text("所有读数都来自本机公开接口或 Oink 自带助手。权限更改仅在你点击相应控制后发生；密码由 macOS 管理员授权窗口直接处理，Oink 不保存密码。")
                            .font(.system(size: 10.5)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.horizontal, 4)

                    DetailActionButton(title: "打开 Oink 主界面", symbol: "macwindow", tint: DetailPalette.blue, filled: true) {
                        store.openOinkApp()
                    }
                    DetailActionButton(title: "打开活动监视器", symbol: "waveform", tint: DetailPalette.blue) {
                        store.openActivityMonitor()
                    }
                    DetailActionButton(title: "打开设置", symbol: "gearshape", tint: DetailPalette.steel) {
                        store.navigate(.settings)
                    }
                }
                .padding(.horizontal, 13)
                .padding(.bottom, 20)
            }
        }
    }

    private var aboutDivider: some View {
        Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.7)
    }
}
