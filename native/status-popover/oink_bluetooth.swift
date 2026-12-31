import Foundation
import IOBluetooth
import Darwin

/// One physical paired Bluetooth device. macOS may report the same device more
/// than once (Classic + LE); the store keys rows by its hardware address.
struct BluetoothDeviceReading: Identifiable, Equatable {
    let id: String
    let name: String
    var connected: Bool
}

enum BluetoothDeviceActivity: Equatable {
    case connecting
    case disconnecting
}

/// Thin, on-demand bridge to macOS' Bluetooth controller and paired devices.
/// No method runs at import time and no credentials are stored by Oink.
enum BluetoothBridge {
    private typealias PowerGetter = @convention(c) () -> Int32
    private typealias PowerSetter = @convention(c) (Int32) -> Void

    private static let handle: UnsafeMutableRawPointer? = dlopen(
        "/System/Library/Frameworks/IOBluetooth.framework/IOBluetooth", RTLD_LAZY)

    static func powerState() -> Bool? {
        guard let handle, let symbol = dlsym(handle, "IOBluetoothPreferenceGetControllerPowerState") else { return nil }
        let getter = unsafeBitCast(symbol, to: PowerGetter.self)
        return getter() != 0
    }

    /// Changes the same controller power preference as System Settings. The
    /// caller re-reads the controller afterwards instead of assuming success.
    static func setPower(_ enabled: Bool) -> Bool {
        guard let handle, let symbol = dlsym(handle, "IOBluetoothPreferenceSetControllerPowerState") else { return false }
        let setter = unsafeBitCast(symbol, to: PowerSetter.self)
        setter(enabled ? 1 : 0)
        return true
    }

    static func pairedDevices() -> [BluetoothDeviceReading]? {
        guard let raw = IOBluetoothDevice.pairedDevices() else { return nil }
        // IOBluetooth's -isConnected can remain false for an ACL link that the
        // Bluetooth daemon actually established (notably with Windows PCs).
        // system_profiler reports the daemon's live connected/not-connected
        // groups with hardware addresses, so use that as the source of truth.
        let profilerConnected = profilerConnectedAddresses()
        var seen = Set<String>()
        var result: [BluetoothDeviceReading] = []
        for case let device as IOBluetoothDevice in raw {
            guard let address = device.addressString, !address.isEmpty else { continue }
            let key = address.lowercased()
            let normalized = normalizedAddress(address)
            let reading = BluetoothDeviceReading(
                id: key,
                name: device.name?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "蓝牙设备",
                connected: profilerConnected.map { $0.contains(normalized) } ?? device.isConnected())
            if let index = result.firstIndex(where: { $0.id == key }) {
                // Prefer a connected observation if duplicate transport rows disagree.
                if reading.connected && !result[index].connected { result[index] = reading }
            } else if seen.insert(key).inserted {
                result.append(reading)
            }
        }
        return result.sorted { lhs, rhs in
            if lhs.connected != rhs.connected { return lhs.connected && !rhs.connected }
            return lhs.name.localizedStandardCompare(rhs.name) == .orderedAscending
        }
    }

    /// Runs on the store's utility queue: IOBluetooth's open/close calls are
    /// synchronous, so they must never block the popover's main thread.
    static func setConnection(address: String, connect: Bool) -> (returnCode: IOReturn, connected: Bool) {
        guard let raw = IOBluetoothDevice.pairedDevices() else { return (-1, false) }
        let target = normalizedAddress(address)
        guard let device = raw.compactMap({ $0 as? IOBluetoothDevice })
            .first(where: { normalizedAddress($0.addressString ?? "") == target }) else { return (-1, false) }

        // Reconcile against the daemon's state instead of IOBluetooth's
        // process-local -isConnected flag. An already-established link makes
        // the request idempotent; a stale "not connected" row does not issue a
        // redundant page or falsely report a failure.
        var observed = profilerConnectedAddresses().map { $0.contains(target) } ?? device.isConnected()
        if observed == connect { return (kIOReturnSuccess, observed) }

        let result: IOReturn = connect ? device.openConnection() : device.closeConnection()
        guard result == kIOReturnSuccess else { return (result, observed) }

        // A successful IOReturn only accepts the request. Paging and ACL
        // setup happen asynchronously in bluetoothd; Windows PCs can take
        // several seconds to answer, and they do not always share the phone
        // GATT/ACL shape that IOBluetooth reports through -isConnected.
        let deadline = Date().addingTimeInterval(connect ? 12.0 : 6.0)
        repeat {
            Thread.sleep(forTimeInterval: 0.25)
            observed = profilerConnectedAddresses().map { $0.contains(target) } ?? device.isConnected()
            if observed == connect { break }
        } while Date() < deadline
        return (result, observed)
    }

    private static func normalizedAddress(_ address: String) -> String {
        address.lowercased().replacingOccurrences(of: "-", with: ":")
    }

    /// Read the addresses in the `device_connected` group emitted by macOS.
    /// Returns nil when the probe itself failed so callers can preserve the
    /// IOBluetooth fallback; an empty set is a valid "nothing connected" result.
    private static func profilerConnectedAddresses() -> Set<String>? {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/sbin/system_profiler")
        process.arguments = ["SPBluetoothDataType", "-json"]
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do {
            try process.run()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard process.terminationStatus == 0,
                  let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let sections = root["SPBluetoothDataType"] as? [[String: Any]] else { return nil }
            var result = Set<String>()
            for section in sections {
                guard let groups = section["device_connected"] as? [Any] else { continue }
                for case let group as [String: Any] in groups {
                    for case let properties as [String: Any] in group.values {
                        guard let address = properties["device_address"] as? String, !address.isEmpty else { continue }
                        result.insert(normalizedAddress(address))
                    }
                }
            }
            return result
        } catch {
            return nil
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
