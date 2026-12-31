//! Cached public macOS system status for the Oink menu bar.
//!
//! The backend owns the only NSStatusItem. This module keeps its menu responsive by
//! sampling public system commands on a worker and exposing a small native-menu model.

use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::UiLanguage;
use crate::native_controls::{Group, Item, Model};

// The menu-bar snapshot is shared by the status item and the live popover.
// Keep one complete refresh per interval instead of launching overlapping
// command-line probes on every UI tick.
pub const POPOVER_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const REFRESH_AFTER: Duration = POPOVER_REFRESH_INTERVAL;
const FRESH_SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(2400);
const NETWORK_IDENTITY_REFRESH_AFTER: Duration = Duration::from_secs(30);
const VPN_REFRESH_AFTER: Duration = Duration::from_secs(5);
const BLUETOOTH_REFRESH_AFTER: Duration = Duration::from_secs(4);
const AUDIO_REFRESH_AFTER: Duration = Duration::from_secs(8);
const DISPLAY_COUNT_REFRESH_AFTER: Duration = Duration::from_secs(60);
const DISK_REFRESH_AFTER: Duration = Duration::from_secs(15);
const RAM_REFRESH_AFTER: Duration = Duration::from_secs(2);
const THERMAL_REFRESH_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Snapshot {
    pub cpu_percent: Option<u8>,
    pub cpu_temperature_c: Option<f64>,
    pub cpu_temperature_max_c: Option<f64>,
    pub gpu_usage_percent: Option<f64>,
    pub gpu_temperature_c: Option<f64>,
    pub gpu_temperature_max_c: Option<f64>,
    pub gpu_memory_used_bytes: Option<u64>,
    pub ram_percent: Option<u8>,
    pub ram_used_bytes: Option<u64>,
    pub ram_total_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub disk_percent: Option<u8>,
    pub disk_used_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub disk_read_bytes_per_second: Option<u64>,
    pub disk_write_bytes_per_second: Option<u64>,
    pub fan_count: Option<u32>,
    pub fan_rpm: Option<f64>,
    pub fan_rpms: Vec<f64>,
    pub fan_rpm_limits: Vec<f64>,
    pub fan_average_rpm: Option<f64>,
    pub fan_limit_rpm: Option<f64>,
    pub battery_percent: Option<u8>,
    pub battery_temperature_c: Option<f64>,
    pub battery_charging: Option<bool>,
    pub battery_power_source: Option<String>,
    pub battery_time_remaining: Option<String>,
    pub input_power_watts: Option<f64>,
    pub system_power_watts: Option<f64>,
    pub battery_power_watts: Option<f64>,
    pub adapter_watts: Option<f64>,
    pub low_power: Option<bool>,
    pub high_power: Option<bool>,
    pub wifi_interface: Option<String>,
    pub wifi_ssid: Option<String>,
    pub wifi_associated: Option<bool>,
    pub wifi_ip: Option<String>,
    pub wifi_power: Option<bool>,
    pub network_download_rate: Option<u64>,
    pub network_upload_rate: Option<u64>,
    pub network_interface: Option<String>,
    pub network_service: Option<String>,
    pub network_ip: Option<String>,
    pub vpn_connected: Option<bool>,
    pub vpn_name: Option<String>,
    pub bluetooth_powered: Option<bool>,
    pub bluetooth_count: Option<usize>,
    pub bluetooth_names: Vec<String>,
    pub bluetooth_paired_names: Vec<String>,
    pub audio_output: Option<String>,
    pub audio_output_volume: Option<u8>,
    pub audio_input_volume: Option<u8>,
    pub audio_muted: Option<bool>,
    pub audio_input: Option<String>,
    pub thermal: Option<String>,
    pub screen_keep_awake: Option<bool>,
    pub screen_locked: Option<bool>,
    pub display_brightness: Option<f64>,
    pub display_count: Option<usize>,
    pub system_sleep_disabled: Option<bool>,
}

#[derive(Default)]
struct Cache {
    snapshot: Snapshot,
    refreshed: Option<Instant>,
    refreshing: bool,
    generation: u64,
    network_sample: Option<(Instant, u64, u64)>,
}

type NetworkIdentity = (Option<String>, Option<String>, Option<String>);
type VpnReading = (Option<bool>, Option<String>);
type BluetoothReading = (Option<bool>, Option<usize>, Vec<String>, Vec<String>);
type AudioReading = (Option<String>, Option<u8>, Option<u8>, Option<bool>, Option<String>);

/// Values that change slowly still matter in the snapshot, but do not need a
/// fresh `system_profiler` / `osascript` process every two seconds. Fast path
/// probes (power draw, temperatures, fans, network throughput) stay on the main
/// cadence.
#[derive(Default)]
struct ProbeCache {
    network_identity: Option<(Instant, NetworkIdentity)>,
    vpn: Option<(Instant, VpnReading)>,
    bluetooth: Option<(Instant, BluetoothReading)>,
    audio: Option<(Instant, AudioReading)>,
    display_count: Option<(Instant, Option<usize>)>,
    disk: Option<(Instant, (Option<u8>, Option<u64>, Option<u64>))>,
    ram: Option<(Instant, (Option<u8>, Option<u64>, Option<u64>))>,
    thermal: Option<(Instant, Option<String>)>,
}

fn probe_cache() -> &'static Mutex<ProbeCache> {
    static CACHE: OnceLock<Mutex<ProbeCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ProbeCache::default()))
}

fn cached_probe<T: Clone>(
    slot: fn(&mut ProbeCache) -> &mut Option<(Instant, T)>,
    ttl: Duration,
    probe: impl FnOnce() -> T,
) -> T {
    {
        let mut state = probe_cache().lock().unwrap_or_else(|error| error.into_inner());
        if let Some((sampled, value)) = slot(&mut state).as_ref() {
            if sampled.elapsed() < ttl {
                return value.clone();
            }
        }
    }
    let value = probe();
    let mut state = probe_cache().lock().unwrap_or_else(|error| error.into_inner());
    *slot(&mut state) = Some((Instant::now(), value.clone()));
    value
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn percent(value: f64) -> Option<u8> {
    value.is_finite().then(|| value.clamp(0.0, 100.0).round() as u8)
}

fn cpu_percent() -> Option<u8> {
    let cores = command_output("/usr/sbin/sysctl", &["-n", "hw.logicalcpu"])?
        .parse::<f64>()
        .ok()?;
    if cores <= 0.0 {
        return None;
    }
    let total = command_output("/bin/ps", &["-A", "-o", "%cpu="])?
        .lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .sum::<f64>();
    percent(total / cores)
}

fn ram_metrics() -> (Option<u8>, Option<u64>, Option<u64>) {
    let total = command_output("/usr/sbin/sysctl", &["-n", "hw.memsize"]).and_then(|value| value.parse::<u64>().ok());
    let total = match total {
        Some(total) => total,
        None => return (None, None, None),
    };
    let page_size =
        command_output("/usr/sbin/sysctl", &["-n", "hw.pagesize"]).and_then(|value| value.parse::<u64>().ok());
    let Some(page_size) = page_size else {
        return (None, None, None);
    };
    let Some(output) = command_output("/usr/bin/vm_stat", &[]) else {
        return (None, None, Some(total));
    };
    let mut available_pages = 0_u64;
    for line in output.lines() {
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let Some(value) = value.trim().trim_end_matches('.').parse::<u64>().ok() else {
            continue;
        };
        if matches!(label.trim(), "Pages free" | "Pages inactive" | "Pages speculative") {
            available_pages = available_pages.saturating_add(value);
        }
    }
    let used = total.saturating_sub(available_pages.saturating_mul(page_size));
    (
        percent(used as f64 / total.max(1) as f64 * 100.0),
        Some(used),
        Some(total),
    )
}

fn disk_metrics() -> (Option<u8>, Option<u64>, Option<u64>) {
    let mount = if std::path::Path::new("/System/Volumes/Data").is_dir() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    let Some(row) = command_output("/bin/df", &["-k", mount]) else {
        return (None, None, None);
    };
    let Some(row) = row.lines().last() else {
        return (None, None, None);
    };
    let fields = row.split_whitespace().collect::<Vec<_>>();
    let total = fields.get(1).and_then(|value| value.parse::<f64>().ok());
    let used = fields.get(2).and_then(|value| value.parse::<f64>().ok());
    match (total, used) {
        (Some(total), Some(used)) if total > 0.0 => (
            percent(used / total * 100.0),
            Some((used * 1024.0) as u64),
            Some((total * 1024.0) as u64),
        ),
        _ => (None, None, None),
    }
}

fn battery() -> (Option<u8>, Option<bool>, Option<String>, Option<String>) {
    let Some(output) = command_output("/usr/bin/pmset", &["-g", "batt"]) else {
        return (None, None, None, None);
    };
    let Some(line) = output.lines().find(|line| line.contains('%')).map(str::to_owned) else {
        return (None, None, None, None);
    };
    let value = line
        .split('%')
        .next()
        .and_then(|part| part.split_whitespace().last())
        .and_then(|value| value.parse::<f64>().ok())
        .and_then(percent);
    let lower = line.to_ascii_lowercase();
    let lower_output = output.to_ascii_lowercase();
    let charging =
        Some(lower.contains("charging") && !lower.contains("not charging") && !lower.contains("discharging"));
    let power_source = if lower_output.contains("ac attached") || lower_output.contains("ac power") {
        Some("AC power".to_owned())
    } else if lower_output.contains("battery power") || lower.contains("discharging") {
        Some("Battery power".to_owned())
    } else {
        None
    };
    let time_remaining = line
        .split(';')
        .map(str::trim)
        .find(|part| {
            let bytes = part.as_bytes();
            let Some(colon) = bytes.iter().position(|byte| *byte == b':') else {
                return false;
            };
            (colon == 1 || colon == 2)
                && bytes.len() >= colon + 3
                && bytes[..colon].iter().all(u8::is_ascii_digit)
                && bytes[colon + 1..colon + 3].iter().all(u8::is_ascii_digit)
        })
        .map(str::to_owned);
    (value, charging, power_source, time_remaining)
}

fn power_modes() -> (Option<bool>, Option<bool>) {
    let Some(output) = command_output("/usr/bin/pmset", &["-g", "custom"]) else {
        return (None, None);
    };
    let mut low = None;
    let mut high = None;
    for line in output.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let Some(value) = fields.get(1).and_then(|value| match *value {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        }) else {
            continue;
        };
        match fields.first().copied() {
            Some("lowpowermode") => low = Some(value),
            Some("highpowermode") => high = Some(value),
            _ => {}
        }
    }
    (low, high)
}

fn wifi() -> (
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<bool>,
) {
    let Some(ports) = command_output("/usr/sbin/networksetup", &["-listallhardwareports"]) else {
        return (None, None, None, None, None);
    };
    let interface = ports.lines().enumerate().find_map(|(index, line)| {
        if line.trim().eq_ignore_ascii_case("Hardware Port: Wi-Fi") {
            ports
                .lines()
                .nth(index + 1)?
                .trim()
                .strip_prefix("Device:")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        } else {
            None
        }
    });
    let Some(interface) = interface else {
        return (None, None, None, None, None);
    };
    let power = command_output("/usr/sbin/networksetup", &["-getairportpower", &interface])
        .map(|output| output.to_ascii_lowercase().contains(": on"));
    let output = command_output("/usr/sbin/networksetup", &["-getairportnetwork", &interface]);
    let ssid = output.as_deref().and_then(|output| {
        let lower = output.to_ascii_lowercase();
        if lower.contains("not associated") || lower.contains("no network") {
            return None;
        }
        output
            .split_once(':')
            .map(|(_, value)| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    });
    let ip = command_output("/usr/sbin/networksetup", &["-getinfo", "Wi-Fi"]).and_then(|output| {
        output.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim().eq_ignore_ascii_case("ip address") && value.trim() != "none").then(|| value.trim().to_owned())
        })
    });
    let associated = Some(ssid.is_some());
    (Some(interface), ssid, associated, ip, power)
}

fn parse_network_counters(output: &str) -> Option<(u64, u64)> {
    let mut received = 0_u64;
    let mut sent = 0_u64;
    let mut found = false;
    for line in output.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        // `netstat -ib` repeats each interface for its link and IP rows. The
        // `<Link#...>` row has the stable byte counters we need, while the
        // loopback and virtual interfaces would double-count local traffic.
        if fields.len() < 10
            || !fields[2].starts_with("<Link#")
            || matches!(fields[0], "lo0" | "awdl0" | "llw0" | "bridge0" | "gif0" | "stf0")
        {
            continue;
        }
        let Some(input_bytes) = fields[6].parse::<u64>().ok() else {
            continue;
        };
        let Some(output_bytes) = fields[9].parse::<u64>().ok() else {
            continue;
        };
        received = received.saturating_add(input_bytes);
        sent = sent.saturating_add(output_bytes);
        found = true;
    }
    found.then_some((received, sent))
}

fn network_rates() -> (Option<u64>, Option<u64>) {
    // Read the 64-bit routing counters directly from the kernel instead of
    // spawning `netstat -ib`, which can block for several seconds.
    let Some((received, sent, _)) = oink_foundation::macos_sensors::network_counters() else {
        return (None, None);
    };
    let now = Instant::now();
    let mut state = cache().lock().unwrap_or_else(|error| error.into_inner());
    let rates = state.network_sample.and_then(|(previous, old_received, old_sent)| {
        let seconds = now.duration_since(previous).as_secs_f64();
        (seconds > 0.0).then(|| {
            (
                (received.saturating_sub(old_received) as f64 / seconds).round() as u64,
                (sent.saturating_sub(old_sent) as f64 / seconds).round() as u64,
            )
        })
    });
    if let Some((download, upload)) = rates {
        state.network_sample = Some((now, received, sent));
        return (Some(download), Some(upload));
    }
    drop(state);
    std::thread::sleep(Duration::from_millis(120));
    let Some((next_received, next_sent, _)) = oink_foundation::macos_sensors::network_counters() else {
        return (None, None);
    };
    let later = Instant::now();
    let seconds = later.duration_since(now).as_secs_f64();
    let mut state = cache().lock().unwrap_or_else(|error| error.into_inner());
    state.network_sample = Some((later, next_received, next_sent));
    if seconds <= 0.0 {
        return (None, None);
    }
    (
        Some((next_received.saturating_sub(received) as f64 / seconds).round() as u64),
        Some((next_sent.saturating_sub(sent) as f64 / seconds).round() as u64),
    )
}

fn parse_vpn_list(output: &str) -> Option<(bool, Option<String>)> {
    let mut saw_disconnected = false;
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        let connected = if lower.contains("(connected)") {
            Some(true)
        } else if lower.contains("(disconnected)") {
            Some(false)
        } else {
            None
        };
        let Some(connected) = connected else {
            continue;
        };
        if connected {
            let name = line
                .split_once('[')
                .and_then(|(_, value)| value.split_once(']'))
                .map(|(value, _)| value.trim())
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            return Some((true, name));
        }
        saw_disconnected = true;
    }
    if saw_disconnected || output.contains("Available network connection services") {
        Some((false, None))
    } else {
        None
    }
}

fn vpn() -> (Option<bool>, Option<String>) {
    command_output("/usr/sbin/scutil", &["--nc", "list"])
        .and_then(|output| parse_vpn_list(&output))
        .map_or((None, None), |(connected, name)| (Some(connected), name))
}

#[cfg(target_os = "macos")]
fn owned_caffeinate(pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` is writable for the supplied length. proc_pidpath only
    // fills that buffer and returns the executable path length or a negative
    // error for a missing/unreadable PID.
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    length > 0 && &buffer[..length as usize] == b"/usr/bin/caffeinate"
}

#[cfg(not(target_os = "macos"))]
fn owned_caffeinate(_pid: i32) -> bool {
    false
}

fn screen_status() -> (Option<bool>, Option<bool>) {
    // Other applications can hold PreventUserIdleDisplaySleep too. Only expose
    // the caffeinate process that Oink's own status popover recorded in its
    // pidfile, and verify the executable before calling the tile enabled.
    let keep_awake = std::fs::read_to_string(oink_foundation::paths::data_dir().join("status-keep-awake.pid"))
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
        .is_some_and(owned_caffeinate);
    // There is no stable public command-line status for the current login
    // window lock state. Keep it explicit in the menu instead of guessing.
    (Some(keep_awake), None)
}

fn bluetooth_devices() -> (Option<bool>, Option<usize>, Vec<String>, Vec<String>) {
    let Some(output) = command_output(
        "/usr/sbin/system_profiler",
        &["SPBluetoothDataType", "-detailLevel", "mini", "-json"],
    ) else {
        return (None, None, Vec::new(), Vec::new());
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&output) else {
        return (None, None, Vec::new(), Vec::new());
    };
    fn collect(value: &serde_json::Value, connected: &mut Vec<String>, paired: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(object) => {
                for (key, child) in object {
                    if key.eq_ignore_ascii_case("device_connected") || key.eq_ignore_ascii_case("device_not_connected")
                    {
                        if let Some(items) = child.as_array() {
                            for item in items {
                                if let Some(item) = item.as_object() {
                                    for (name, details) in item {
                                        if !name.starts_with('_') && details.is_object() {
                                            if !paired.contains(name) {
                                                paired.push(name.clone());
                                            }
                                            if key.eq_ignore_ascii_case("device_connected") && !connected.contains(name)
                                            {
                                                connected.push(name.clone());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    collect(child, connected, paired);
                }
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| collect(item, connected, paired));
            }
            _ => {}
        }
    }
    let mut connected = Vec::new();
    let mut paired = Vec::new();
    let powered = parse_bluetooth_power(&value);
    collect(&value, &mut connected, &mut paired);
    (powered, Some(connected.len()), connected, paired)
}

fn parse_bluetooth_power(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(state) = object.get("controller_state").and_then(serde_json::Value::as_str) {
                if state.eq_ignore_ascii_case("attrib_on") || state.eq_ignore_ascii_case("on") {
                    return Some(true);
                }
                if state.eq_ignore_ascii_case("attrib_off") || state.eq_ignore_ascii_case("off") {
                    return Some(false);
                }
            }
            object.values().find_map(parse_bluetooth_power)
        }
        serde_json::Value::Array(items) => items.iter().find_map(parse_bluetooth_power),
        _ => None,
    }
}

fn parse_volume_settings(text: &str) -> (Option<u8>, Option<u8>, Option<bool>) {
    let field = |name: &str| -> Option<&str> {
        text.split(", ").find_map(|item| {
            let (key, value) = item.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then_some(value.trim())
        })
    };
    (
        field("output volume").and_then(|value| value.parse::<u8>().ok()),
        field("input volume").and_then(|value| value.parse::<u8>().ok()),
        field("output muted").and_then(|value| value.parse::<bool>().ok()),
    )
}

fn audio_devices() -> (Option<String>, Option<u8>, Option<u8>, Option<bool>, Option<String>) {
    let Some(output) = command_output(
        "/usr/sbin/system_profiler",
        &["SPAudioDataType", "-detailLevel", "mini", "-json"],
    ) else {
        return (None, None, None, None, None);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&output) else {
        return (None, None, None, None, None);
    };
    #[derive(Default)]
    struct Devices {
        input: Option<String>,
        output: Option<String>,
        default_input: Option<String>,
        default_output: Option<String>,
    }
    fn is_yes(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> bool {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case("spaudio_yes"))
    }
    fn find(value: &serde_json::Value, devices: &mut Devices) {
        match value {
            serde_json::Value::Object(object) => {
                let is_input = object
                    .get("coreaudio_device_input")
                    .and_then(serde_json::Value::as_i64)
                    .is_some_and(|value| value > 0)
                    || object.contains_key("coreaudio_input_source");
                let name = object.get("_name").and_then(serde_json::Value::as_str);
                if is_input {
                    if devices.input.is_none() {
                        devices.input = name.map(str::to_owned);
                    }
                    if (is_yes(object, "coreaudio_default_audio_input_device")
                        || is_yes(object, "coreaudio_default_audio_system_device"))
                        && devices.default_input.is_none()
                    {
                        devices.default_input = name.map(str::to_owned);
                    }
                }
                let is_output = object
                    .get("coreaudio_device_output")
                    .and_then(serde_json::Value::as_i64)
                    .is_some_and(|value| value > 0);
                if is_output {
                    if devices.output.is_none() {
                        devices.output = name.map(str::to_owned);
                    }
                    if (is_yes(object, "coreaudio_default_audio_output_device")
                        || is_yes(object, "coreaudio_default_audio_system_device"))
                        && devices.default_output.is_none()
                    {
                        devices.default_output = name.map(str::to_owned);
                    }
                }
                object.values().for_each(|child| find(child, devices));
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| find(item, devices)),
            _ => {}
        }
    }
    let mut devices = Devices::default();
    find(&value, &mut devices);
    let (output_volume, input_volume, muted) = command_output("/usr/bin/osascript", &["-e", "get volume settings"])
        .as_deref()
        .map(parse_volume_settings)
        .unwrap_or((None, None, None));
    (
        devices.default_output.or(devices.output),
        output_volume,
        input_volume,
        muted,
        devices.default_input.or(devices.input),
    )
}

fn parse_primary_network(
    route_output: &str,
    ports_output: &str,
    ip_output: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let interface = route_output.lines().find_map(|line| {
        line.trim()
            .strip_prefix("interface:")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    });
    let service = interface.as_ref().and_then(|interface| {
        let mut current_service = None;
        for line in ports_output.lines() {
            if let Some(service) = line.trim().strip_prefix("Hardware Port:") {
                current_service = Some(service.trim().to_owned());
            } else if let Some(device) = line.trim().strip_prefix("Device:") {
                if device.trim() == interface {
                    return current_service;
                }
            }
        }
        None
    });
    let ip = ip_output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.contains(' '))
        .map(str::to_owned);
    (interface, service, ip)
}

fn network_identity() -> (Option<String>, Option<String>, Option<String>) {
    let route = command_output("/sbin/route", &["-n", "get", "default"]).unwrap_or_default();
    let ports = command_output("/usr/sbin/networksetup", &["-listallhardwareports"]).unwrap_or_default();
    let interface = route.lines().find_map(|line| {
        line.trim()
            .strip_prefix("interface:")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    });
    let ip = interface
        .as_deref()
        .and_then(|interface| command_output("/usr/sbin/ipconfig", &["getifaddr", interface]))
        .unwrap_or_default();
    parse_primary_network(&route, &ports, &ip)
}

fn parse_brightness_output(output: &str) -> Option<f64> {
    if let Some(start) = output.find("\"brightness\"={") {
        let rest = &output[start + "\"brightness\"={".len()..];
        let body = &rest[..rest.find('}')?];
        let field = |name: &str| -> Option<f64> {
            let needle = format!("\"{name}\"=");
            let start = body.find(&needle)? + needle.len();
            let digits = body[start..]
                .chars()
                .take_while(|character| character.is_ascii_digit() || *character == '-' || *character == '.')
                .collect::<String>();
            digits.parse::<f64>().ok()
        };
        let value = field("value")?;
        let maximum = field("max")?;
        if maximum > 0.0 {
            return Some((value / maximum).clamp(0.0, 1.0));
        }
    }
    output.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("brightness") {
            return None;
        }
        let (_, value) = line.rsplit_once('=')?;
        let value = value.trim().parse::<f64>().ok()?;
        Some(if value > 1.0 {
            (value / 4095.0).clamp(0.0, 1.0)
        } else {
            value.clamp(0.0, 1.0)
        })
    })
}

fn display_details() -> (Option<f64>, Option<usize>) {
    let brightness = command_output("/usr/sbin/ioreg", &["-c", "AppleBacklightDisplay", "-d", "2"])
        .as_deref()
        .and_then(parse_brightness_output)
        .or_else(|| {
            command_output("/usr/sbin/ioreg", &["-r", "-c", "AppleARMBacklight", "-d", "2", "-w0"])
                .as_deref()
                .and_then(parse_brightness_output)
        });
    let display_count = cached_probe(
        |state| &mut state.display_count,
        DISPLAY_COUNT_REFRESH_AFTER,
        || {
            command_output("/usr/sbin/system_profiler", &["SPDisplaysDataType", "-json"])
                .and_then(|output| {
                    serde_json::from_str::<serde_json::Value>(&output)
                        .ok()
                        .map(|_| output.matches("\"_spdisplays_displayID\"").count())
                })
                .filter(|count| *count > 0)
        },
    );
    (brightness, display_count.filter(|count| *count > 0))
}

fn thermal() -> Option<String> {
    let output = command_output("/usr/bin/pmset", &["-g", "therm"])?;
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("no thermal warning") && lower.contains("recorded") {
            return Some("No warning".to_owned());
        }
        if lower.contains("thermal warning") || lower.contains("performance warning") {
            return line
                .split_once(':')
                .map(|(_, value)| value.trim().to_owned())
                .filter(|value| !value.is_empty());
        }
    }
    None
}

fn sample() -> Snapshot {
    let hardware = oink_foundation::macos_sensors::snapshot();
    let (battery_percent, battery_charging, battery_power_source, battery_time_remaining) = battery();
    let (low_power, high_power) = power_modes();
    let (wifi_interface, wifi_ssid, wifi_associated, wifi_ip, wifi_power) = wifi();
    let (network_download_rate, network_upload_rate) = network_rates();
    let (network_interface, network_service, network_ip) = cached_probe(
        |state| &mut state.network_identity,
        NETWORK_IDENTITY_REFRESH_AFTER,
        network_identity,
    );
    let (vpn_connected, vpn_name) = cached_probe(|state| &mut state.vpn, VPN_REFRESH_AFTER, vpn);
    let (bluetooth_powered, bluetooth_count, bluetooth_names, bluetooth_paired_names) =
        cached_probe(|state| &mut state.bluetooth, BLUETOOTH_REFRESH_AFTER, bluetooth_devices);
    let (audio_output, audio_output_volume, audio_input_volume, audio_muted, audio_input) =
        cached_probe(|state| &mut state.audio, AUDIO_REFRESH_AFTER, audio_devices);
    let (screen_keep_awake, screen_locked) = screen_status();
    let (display_brightness, display_count) = display_details();
    let (ram_percent, ram_used_bytes, ram_total_bytes) =
        cached_probe(|state| &mut state.ram, RAM_REFRESH_AFTER, ram_metrics);
    let (disk_percent, disk_used_bytes, disk_total_bytes) =
        cached_probe(|state| &mut state.disk, DISK_REFRESH_AFTER, disk_metrics);
    Snapshot {
        cpu_percent: cpu_percent(),
        cpu_temperature_c: hardware.cpu_temperature_c,
        cpu_temperature_max_c: hardware.cpu_temperature_max_c,
        gpu_usage_percent: hardware.gpu_usage_percent,
        gpu_temperature_c: hardware.gpu_temperature_c,
        gpu_temperature_max_c: hardware.gpu_temperature_max_c,
        gpu_memory_used_bytes: hardware.gpu_memory_used_bytes,
        ram_percent,
        ram_used_bytes,
        ram_total_bytes,
        swap_used_bytes: hardware.swap_used_bytes,
        swap_total_bytes: hardware.swap_total_bytes,
        disk_percent,
        disk_used_bytes,
        disk_total_bytes,
        disk_read_bytes_per_second: hardware.disk_read_bytes_per_second,
        disk_write_bytes_per_second: hardware.disk_write_bytes_per_second,
        fan_count: hardware.fan_count,
        fan_rpm: hardware.fan_maximum_rpm,
        fan_rpms: hardware.fan_rpms,
        fan_rpm_limits: hardware.fan_rpm_limits,
        fan_average_rpm: hardware.fan_average_rpm,
        fan_limit_rpm: hardware.fan_max_rpm_limit,
        battery_percent,
        battery_temperature_c: hardware.battery_temperature_c,
        battery_charging,
        battery_power_source,
        battery_time_remaining,
        input_power_watts: hardware.input_power_watts,
        system_power_watts: hardware.system_power_watts,
        battery_power_watts: hardware.battery_power_watts,
        adapter_watts: hardware.adapter_watts,
        low_power,
        high_power,
        wifi_interface,
        wifi_ssid,
        wifi_associated,
        wifi_ip,
        wifi_power,
        network_download_rate,
        network_upload_rate,
        network_interface,
        network_service,
        network_ip,
        vpn_connected,
        vpn_name,
        bluetooth_powered,
        bluetooth_count,
        bluetooth_names,
        bluetooth_paired_names,
        audio_output,
        audio_output_volume,
        audio_input_volume,
        audio_muted,
        audio_input,
        thermal: cached_probe(|state| &mut state.thermal, THERMAL_REFRESH_AFTER, thermal),
        screen_keep_awake,
        screen_locked,
        display_brightness,
        display_count,
        system_sleep_disabled: hardware.sleep_disabled,
    }
}

fn request_refresh() -> u64 {
    let (should_spawn, generation) = {
        let mut state = cache().lock().unwrap_or_else(|error| error.into_inner());
        if state.refreshing {
            (false, state.generation)
        } else {
            state.refreshing = true;
            state.generation = state.generation.wrapping_add(1);
            (true, state.generation)
        }
    };
    if should_spawn {
        std::thread::spawn(|| {
            // Keep the worker recoverable: a transient probe failure must not
            // leave `refreshing` stuck and freeze every later refresh.
            let snapshot = std::panic::catch_unwind(sample).ok();
            let mut state = cache().lock().unwrap_or_else(|error| error.into_inner());
            if let Some(snapshot) = snapshot {
                state.snapshot = snapshot;
                state.refreshed = Some(Instant::now());
            }
            state.refreshing = false;
        });
    }
    generation
}

pub fn warm() {
    let _ = request_refresh();
}

fn cached_snapshot() -> Snapshot {
    let snapshot = {
        let state = cache().lock().unwrap_or_else(|error| error.into_inner());
        if state.refreshed.is_none_or(|time| time.elapsed() >= REFRESH_AFTER) {
            drop(state);
            let _ = request_refresh();
            cache()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .snapshot
                .clone()
        } else {
            state.snapshot.clone()
        }
    };
    snapshot
}

/// Serialize the current cached snapshot for Oink's independent status-popover
/// helper. The snapshot refreshes in the background; a popup stays live without
/// making menu-bar clicks wait for every hardware probe.
pub fn snapshot_json() -> String {
    serde_json::to_string(&cached_snapshot()).unwrap_or_else(|_| "{}".to_owned())
}

/// Capture a new sample for the live popover instead of returning the previous
/// cache entry. Hardware power can change within a single second, so the
/// streamer waits for its own refresh (or the one already in flight) before
/// pushing the next row. The timeout keeps a slow probe from freezing the UI;
/// in that case the last complete snapshot is sent and refreshed next tick.
pub fn live_snapshot_json() -> String {
    let target_generation = request_refresh();
    let deadline = Instant::now() + FRESH_SNAPSHOT_TIMEOUT;
    loop {
        let state = cache().lock().unwrap_or_else(|error| error.into_inner());
        // Do not publish an older in-flight result as if it were the sample
        // requested by this popover tick.
        if (!state.refreshing && state.generation >= target_generation) || Instant::now() >= deadline {
            return serde_json::to_string(&state.snapshot).unwrap_or_else(|_| "{}".to_owned());
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn text(language: UiLanguage, id: &str) -> &'static str {
    let values = match id {
        "status" => [
            "Status Trio",
            "Status Trio",
            "Status Trio",
            "Status Trio",
            "Status Trio",
            "Status Trio",
        ],
        "connections" => ["Connections", "连接", "接続", "연결", "連線", "Conexões"],
        "environment" => ["Environment", "环境", "環境", "환경", "環境", "Ambiente"],
        "controls" => ["Controls", "控制", "コントロール", "제어", "控制", "Controles"],
        "charging" => ["Charging", "充电中", "充電中", "충전 중", "充電中", "Carregando"],
        "power_source" => ["Power source", "电源", "電源", "전원", "電源", "Fonte de energia"],
        "time_remaining" => ["Remaining", "剩余", "残り", "남은 시간", "剩餘", "Restante"],
        "interface" => [
            "Interface",
            "接口",
            "インターフェイス",
            "인터페이스",
            "介面",
            "Interface",
        ],
        "ip" => [
            "IP address",
            "IP 地址",
            "IP アドレス",
            "IP 주소",
            "IP 位址",
            "Endereço IP",
        ],
        "network" => ["Network", "网络", "ネットワーク", "네트워크", "網路", "Rede"],
        "download" => ["Down", "下行", "下り", "다운", "下載", "Download"],
        "upload" => ["Up", "上行", "上り", "업", "上傳", "Upload"],
        "vpn" => ["VPN", "VPN", "VPN", "VPN", "VPN", "VPN"],
        "connected" => ["Connected", "已连接", "接続済み", "연결됨", "已連線", "Conectada"],
        "wifi_power" => ["Radio", "无线电", "無線", "무선", "無線電", "Rádio"],
        "screen" => ["Screen", "屏幕", "画面", "화면", "螢幕", "Tela"],
        "awake" => [
            "Keep awake",
            "保持唤醒",
            "スリープ防止",
            "깨우기 유지",
            "保持喚醒",
            "Manter ativo",
        ],
        "locked" => [
            "Lock state unavailable",
            "锁定状态不可用",
            "ロック状態は利用不可",
            "잠금 상태 사용 불가",
            "鎖定狀態無法取得",
            "Estado de bloqueio indisponível",
        ],
        "on" => ["On", "开启", "オン", "켜짐", "開啟", "Ligado"],
        "off" => ["Off", "关闭", "オフ", "꺼짐", "關閉", "Desligado"],
        "output" => ["Output", "输出", "出力", "출력", "輸出", "Saída"],
        "muted" => ["Muted", "已静音", "消音", "음소거", "已靜音", "Silenciado"],
        "unmuted" => ["Unmuted", "未静音", "消音解除", "음소거 해제", "未靜音", "Com som"],
        "disconnected" => [
            "Disconnected",
            "未连接",
            "未接続",
            "연결 안 됨",
            "未連線",
            "Desconectado",
        ],
        "devices" => ["devices", "台设备", "台のデバイス", "대 기기", "部裝置", "dispositivos"],
        "cpu" => ["CPU", "处理器", "CPU", "CPU", "CPU", "CPU"],
        "gpu" => ["GPU", "显卡", "GPU", "GPU", "GPU", "GPU"],
        "temperature" => ["Temp", "温度", "温度", "온도", "溫度", "Temp."],
        "fan" => ["Fan", "风扇", "ファン", "팬", "風扇", "Ventoinha"],
        "fanless" => ["Fanless", "无风扇", "ファンレス", "팬 없음", "無風扇", "Sem ventoinha"],
        "disk_io" => [
            "Disk I/O",
            "磁盘读写",
            "ディスク I/O",
            "디스크 I/O",
            "磁碟讀寫",
            "E/S do disco",
        ],
        "read" => ["Read", "读", "読取", "읽기", "讀取", "Leitura"],
        "write" => ["Write", "写", "書込", "쓰기", "寫入", "Gravação"],
        "input_power" => [
            "Charger input",
            "充电器输入",
            "充電器入力",
            "충전기 입력",
            "充電器輸入",
            "Entrada do carregador",
        ],
        "system_power" => [
            "System power",
            "整机功耗",
            "システム消費電力",
            "시스템 전력",
            "系統耗電",
            "Potência do sistema",
        ],
        "battery_power" => [
            "Battery power",
            "电池功率",
            "バッテリー電力",
            "배터리 전력",
            "電池功率",
            "Potência da bateria",
        ],
        "adapter" => [
            "Adapter",
            "电源适配器",
            "電源アダプタ",
            "전원 어댑터",
            "電源轉接器",
            "Adaptador",
        ],
        "brightness" => ["Brightness", "亮度", "明るさ", "밝기", "亮度", "Brilho"],
        "display" => ["Display", "显示器", "ディスプレイ", "디스플레이", "顯示器", "Tela"],
        "system_sleep" => [
            "System sleep",
            "系统睡眠",
            "システムスリープ",
            "시스템 잠자기",
            "系統睡眠",
            "Repouso do sistema",
        ],
        "lid_sleep" => [
            "Lid sleep",
            "合盖睡眠",
            "蓋を閉じたときのスリープ",
            "덮개 잠자기",
            "闔蓋睡眠",
            "Repouso com tampa fechada",
        ],
        "enabled" => ["Enabled", "已启用", "有効", "활성화", "已啟用", "Ativado"],
        "disabled" => ["Disabled", "已禁用", "無効", "비활성화", "已停用", "Desativado"],
        "unavailable" => [
            "Unavailable",
            "不可用",
            "利用不可",
            "사용 불가",
            "無法取得",
            "Indisponível",
        ],
        "swap" => ["Swap", "交换空间", "スワップ", "스왑", "交換空間", "Swap"],
        "paired" => [
            "Paired",
            "已配对",
            "ペアリング済み",
            "페어링됨",
            "已配對",
            "Emparelhados",
        ],
        "no_devices" => [
            "No connected devices",
            "没有已连接设备",
            "接続中のデバイスなし",
            "연결된 기기 없음",
            "沒有已連線裝置",
            "Nenhum dispositivo conectado",
        ],
        "audio_output" => [
            "Audio output",
            "音频输出",
            "オーディオ出力",
            "오디오 출력",
            "音訊輸出",
            "Saída de áudio",
        ],
        "audio_input" => ["Microphone", "麦克风", "マイク", "마이크", "麥克風", "Microfone"],
        "ram" => ["Memory", "内存", "メモリ", "메모리", "記憶體", "Memória"],
        "disk" => ["Disk", "磁盘", "ディスク", "디스크", "磁碟", "Disco"],
        "battery" => ["Battery", "电池", "バッテリー", "배터리", "電池", "Bateria"],
        "wifi" => ["Wi-Fi", "Wi-Fi", "Wi-Fi", "Wi-Fi", "Wi-Fi", "Wi-Fi"],
        "bluetooth" => ["Bluetooth", "蓝牙", "Bluetooth", "Bluetooth", "藍牙", "Bluetooth"],
        "audio" => ["Input", "输入", "入力", "입력", "輸入", "Entrada"],
        "thermal" => ["Thermal", "热状态", "温度", "열 상태", "溫度", "Térmico"],
        "low_power" => [
            "Low Power Mode",
            "低电量模式",
            "低電力モード",
            "저전력 모드",
            "低耗電模式",
            "Modo de Pouca Energia",
        ],
        "high_power" => [
            "High Power Mode",
            "高性能模式",
            "高出力モード",
            "고성능 모드",
            "高效能模式",
            "Modo de Alta Potência",
        ],
        "open" => [
            "Open system status and Dock",
            "打开系统状态与程序坞",
            "システム状態と Dock を開く",
            "시스템 상태 및 Dock 열기",
            "開啟系統狀態與 Dock",
            "Abrir status do sistema e Dock",
        ],
        _ => ["", "", "", "", "", ""],
    };
    values[match language {
        UiLanguage::SimplifiedChinese => 1,
        UiLanguage::Japanese => 2,
        UiLanguage::Korean => 3,
        UiLanguage::TraditionalChinese => 4,
        UiLanguage::BrazilianPortuguese => 5,
        UiLanguage::English | UiLanguage::Auto => 0,
    }]
}

fn value(value: Option<u8>) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{value}%"))
}

fn rate(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "—".to_owned();
    };
    let units = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut amount = value as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < units.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", value, units[unit])
    } else {
        format!("{amount:.1} {}", units[unit])
    }
}

fn bytes(value: Option<u64>) -> String {
    let Some(value) = value else {
        return "—".to_owned();
    };
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut amount = value as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < units.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} {}", units[unit])
    } else {
        format!("{amount:.1} {}", units[unit])
    }
}

fn temperature(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{value:.1}°C"))
}

fn watts(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{value:.1} W"))
}

fn brightness(value: Option<f64>) -> String {
    value.map_or_else(|| "—".to_owned(), |value| format!("{:.0}%", value * 100.0))
}

/// Live values for Status Trio's composite main icon: battery ring, centre
/// network glyph and four bottom volume dots.
pub fn menu_bar_icon_state() -> crate::status_icon::StatusIconState {
    let snapshot = cached_snapshot();
    let plugged = snapshot.battery_charging.unwrap_or(false)
        || snapshot
            .battery_power_source
            .as_deref()
            .is_some_and(|source| source.to_ascii_lowercase().contains("ac"));
    let network_connected = snapshot.network_service.is_some() || snapshot.wifi_associated == Some(true);
    let network_is_wifi = snapshot.wifi_associated == Some(true)
        && snapshot.network_interface.is_some()
        && snapshot.network_interface == snapshot.wifi_interface;
    crate::status_icon::StatusIconState {
        battery_percent: snapshot.battery_percent.map(f32::from),
        battery_charging: snapshot.battery_charging.unwrap_or(false),
        battery_plugged: plugged,
        network_connected,
        network_is_wifi,
        volume_percent: snapshot.audio_output_volume.map(f32::from),
        muted: snapshot.audio_muted.unwrap_or(false),
    }
}

pub fn append_menu(model: &mut Model, language: UiLanguage) {
    let snapshot = cached_snapshot();
    let overview = vec![
        Item {
            id: "status-cpu",
            label: format!(
                "{}  {}{}",
                text(language, "cpu"),
                value(snapshot.cpu_percent),
                snapshot.cpu_temperature_c.map_or_else(String::new, |temperature_c| {
                    format!(" · {}", temperature(Some(temperature_c)))
                })
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-gpu",
            label: format!(
                "{}  {}{}{}",
                text(language, "gpu"),
                snapshot
                    .gpu_usage_percent
                    .map_or_else(|| "—".to_owned(), |usage| format!("{usage:.0}%"),),
                snapshot.gpu_temperature_c.map_or_else(String::new, |temperature_c| {
                    format!(" · {}", temperature(Some(temperature_c)))
                }),
                snapshot
                    .gpu_memory_used_bytes
                    .map_or_else(String::new, |used| { format!(" · {}", bytes(Some(used))) })
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-ram",
            label: format!(
                "{}  {}{}",
                text(language, "ram"),
                value(snapshot.ram_percent),
                snapshot.ram_used_bytes.zip(snapshot.ram_total_bytes).map_or_else(
                    String::new,
                    |(used, total)| format!(" · {} / {}", bytes(Some(used)), bytes(Some(total)))
                )
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-swap",
            label: format!(
                "{}  {} / {}",
                text(language, "swap"),
                bytes(snapshot.swap_used_bytes),
                bytes(snapshot.swap_total_bytes)
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-disk",
            label: format!(
                "{}  {} · {} {} · {} {}",
                text(language, "disk"),
                value(snapshot.disk_percent),
                text(language, "read"),
                rate(snapshot.disk_read_bytes_per_second),
                text(language, "write"),
                rate(snapshot.disk_write_bytes_per_second)
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-fan",
            label: if snapshot.fan_count == Some(0) {
                format!("{}  {}", text(language, "fan"), text(language, "fanless"))
            } else {
                format!(
                    "{}  {}{}",
                    text(language, "fan"),
                    snapshot.fan_rpm.map_or_else(
                        || text(language, "unavailable").to_owned(),
                        |rpm| format!("{rpm:.0} RPM"),
                    ),
                    snapshot
                        .fan_limit_rpm
                        .map_or_else(String::new, |limit| { format!(" · max {limit:.0} RPM") })
                )
            },
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-battery",
            label: format!(
                "{}  {}{}{}{}",
                text(language, "battery"),
                value(snapshot.battery_percent),
                if snapshot.battery_charging == Some(true) {
                    format!(" · {}", text(language, "charging"))
                } else {
                    String::new()
                },
                snapshot
                    .battery_power_source
                    .as_ref()
                    .map_or_else(String::new, |source| format!(" · {source}")),
                snapshot
                    .battery_time_remaining
                    .as_ref()
                    .map_or_else(String::new, |remaining| format!(
                        " · {} {remaining}",
                        text(language, "time_remaining")
                    ))
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-input-power",
            label: format!(
                "{}  {}{}",
                text(language, "input_power"),
                watts(snapshot.input_power_watts),
                snapshot.adapter_watts.map_or_else(String::new, |watts| {
                    format!(" · {} {watts:.0} W", text(language, "adapter"))
                })
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-system-power",
            label: format!(
                "{}  {}",
                text(language, "system_power"),
                watts(snapshot.system_power_watts)
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-battery-power",
            label: format!(
                "{}  {}",
                text(language, "battery_power"),
                watts(snapshot.battery_power_watts.map(f64::abs))
            ),
            checked: None,
            enabled: true,
        },
    ];
    let connections = vec![
        Item {
            id: "status-network",
            label: format!(
                "{}  {}{}{} · {}: {} · {}: {}",
                text(language, "network"),
                snapshot
                    .network_service
                    .as_ref()
                    .map_or_else(|| "—".to_owned(), Clone::clone),
                snapshot
                    .network_ip
                    .as_ref()
                    .map_or_else(String::new, |ip| format!(" · {ip}")),
                snapshot
                    .network_interface
                    .as_ref()
                    .map_or_else(String::new, |interface| format!(" · {interface}")),
                text(language, "download"),
                rate(snapshot.network_download_rate),
                text(language, "upload"),
                rate(snapshot.network_upload_rate)
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-wifi",
            label: format!(
                "{}  {}{}{}{}",
                text(language, "wifi"),
                snapshot
                    .wifi_ssid
                    .clone()
                    .unwrap_or_else(|| if snapshot.wifi_associated == Some(false) {
                        text(language, "disconnected").to_owned()
                    } else {
                        "—".to_owned()
                    }),
                snapshot
                    .wifi_interface
                    .as_ref()
                    .map_or_else(String::new, |interface| format!(" · {interface}")),
                snapshot
                    .wifi_ip
                    .as_ref()
                    .map_or_else(String::new, |ip| format!(" · {ip}")),
                snapshot.wifi_power.map_or_else(String::new, |enabled| {
                    format!(
                        " · {} {}",
                        text(language, "wifi_power"),
                        text(language, if enabled { "on" } else { "off" })
                    )
                }),
            ),
            checked: snapshot.wifi_power,
            enabled: true,
        },
        Item {
            id: "status-vpn",
            label: format!(
                "{}  {}{}",
                text(language, "vpn"),
                snapshot.vpn_name.clone().unwrap_or_else(|| {
                    snapshot.vpn_connected.map_or_else(
                        || "—".to_owned(),
                        |connected| text(language, if connected { "connected" } else { "disconnected" }).to_owned(),
                    )
                }),
                snapshot.vpn_connected.map_or_else(String::new, |connected| {
                    if connected {
                        String::new()
                    } else {
                        format!(" · {}", text(language, "disconnected"))
                    }
                })
            ),
            checked: snapshot.vpn_connected,
            enabled: true,
        },
        Item {
            id: "status-bluetooth",
            label: format!(
                "{}  {}{}",
                text(language, "bluetooth"),
                snapshot.bluetooth_count.map_or_else(
                    || "—".to_owned(),
                    |count| {
                        let names = snapshot.bluetooth_names.iter().take(3).cloned().collect::<Vec<_>>();
                        if names.is_empty() {
                            text(language, "no_devices").to_owned()
                        } else {
                            format!("{count} {} · {}", text(language, "devices"), names.join(", "))
                        }
                    }
                ),
                if snapshot.bluetooth_paired_names.is_empty() {
                    String::new()
                } else {
                    format!(
                        " · {} {}: {}",
                        text(language, "paired"),
                        snapshot.bluetooth_paired_names.len(),
                        snapshot
                            .bluetooth_paired_names
                            .iter()
                            .take(4)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            ),
            checked: None,
            enabled: true,
        },
    ];
    let environment = vec![
        Item {
            id: "status-audio-output",
            label: format!(
                "{}  {}{}{}",
                text(language, "audio_output"),
                snapshot.audio_output.clone().unwrap_or_else(|| "—".to_owned()),
                snapshot
                    .audio_output_volume
                    .map_or_else(String::new, |volume| format!(" · {volume}%")),
                snapshot.audio_muted.map_or_else(String::new, |muted| {
                    format!(" · {}", text(language, if muted { "muted" } else { "unmuted" }))
                })
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-audio-input",
            label: format!(
                "{}  {}{}",
                text(language, "audio_input"),
                snapshot.audio_input.clone().unwrap_or_else(|| "—".to_owned()),
                snapshot
                    .audio_input_volume
                    .map_or_else(String::new, |volume| format!(" · {volume}%"))
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-thermal",
            label: format!(
                "{}  {}",
                text(language, "thermal"),
                snapshot.thermal.clone().unwrap_or_else(|| "—".to_owned())
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-display",
            label: format!(
                "{}  {}{}",
                text(language, "display"),
                snapshot.display_count.map_or_else(
                    || "—".to_owned(),
                    |count| format!("{count} {}", text(language, "devices")),
                ),
                snapshot.display_brightness.map_or_else(String::new, |value| {
                    format!(" · {} {}", text(language, "brightness"), brightness(Some(value)))
                }),
            ),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-screen",
            label: format!(
                "{}  {}{}",
                text(language, "screen"),
                snapshot.screen_keep_awake.map_or_else(
                    || "—".to_owned(),
                    |awake| {
                        format!(
                            "{} {}",
                            text(language, "awake"),
                            text(language, if awake { "on" } else { "off" })
                        )
                    }
                ),
                if snapshot.screen_locked.is_none() {
                    format!(" · {}", text(language, "locked"))
                } else {
                    String::new()
                }
            ),
            checked: snapshot.screen_keep_awake,
            enabled: true,
        },
        Item {
            id: "status-lid-sleep",
            label: format!("{}  {}", text(language, "lid_sleep"), text(language, "unavailable")),
            checked: None,
            enabled: true,
        },
        Item {
            id: "status-system-sleep",
            label: format!(
                "{}  {}",
                text(language, "system_sleep"),
                snapshot.system_sleep_disabled.map_or_else(
                    || text(language, "unavailable").to_owned(),
                    |disabled| text(language, if disabled { "disabled" } else { "enabled" }).to_owned(),
                )
            ),
            checked: snapshot.system_sleep_disabled.map(|disabled| !disabled),
            enabled: snapshot.system_sleep_disabled.is_some(),
        },
    ];
    let controls = vec![
        Item {
            id: "status-low-power",
            label: text(language, "low_power").into(),
            checked: snapshot.low_power,
            enabled: snapshot.low_power.is_some(),
        },
        Item {
            id: "status-high-power",
            label: text(language, "high_power").into(),
            checked: snapshot.high_power,
            enabled: snapshot.high_power.is_some(),
        },
        Item {
            id: "status-mute-toggle",
            label: if snapshot.audio_muted == Some(true) {
                text(language, "unmuted").into()
            } else {
                text(language, "muted").into()
            },
            checked: snapshot.audio_muted,
            enabled: snapshot.audio_muted.is_some(),
        },
        Item {
            id: "status-wifi-toggle",
            label: format!(
                "{} {}",
                text(language, "wifi"),
                text(language, if snapshot.wifi_power == Some(true) { "on" } else { "off" })
            ),
            checked: snapshot.wifi_power,
            enabled: snapshot.wifi_power.is_some() && snapshot.wifi_interface.is_some(),
        },
    ];
    model.groups.insert(
        0,
        Group {
            id: "status-trio",
            label: text(language, "status").into(),
            items: overview,
        },
    );
    model.groups.insert(
        1,
        Group {
            id: "status-connections",
            label: text(language, "connections").into(),
            items: connections,
        },
    );
    model.groups.insert(
        2,
        Group {
            id: "status-environment",
            label: text(language, "environment").into(),
            items: environment,
        },
    );
    model.groups.insert(
        3,
        Group {
            id: "status-controls",
            label: text(language, "controls").into(),
            items: controls,
        },
    );
    model.tasks.insert(
        0,
        Item {
            id: "status-open",
            label: text(language, "open").into(),
            checked: None,
            enabled: true,
        },
    );
}

pub fn dispatch(id: &str) -> Option<Result<(), String>> {
    if id == "status-wifi-toggle" {
        let current = cached_snapshot();
        let interface = current.wifi_interface?;
        let enabled = current.wifi_power?;
        let result = Command::new("/usr/sbin/networksetup")
            .args(["-setairportpower", &interface, if enabled { "off" } else { "on" }])
            .status()
            .map_err(|error| error.to_string())
            .and_then(|status| {
                status
                    .success()
                    .then_some(())
                    .ok_or_else(|| "networksetup failed to toggle Wi-Fi power".to_owned())
            });
        request_refresh();
        return Some(result);
    }
    if id == "status-mute-toggle" {
        let current = cached_snapshot();
        let muted = current.audio_muted?;
        let script = format!("set volume output muted {}", if muted { "false" } else { "true" });
        let result = Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .status()
            .map_err(|error| error.to_string())
            .and_then(|status| {
                status
                    .success()
                    .then_some(())
                    .ok_or_else(|| "osascript failed to toggle output mute".to_owned())
            });
        request_refresh();
        return Some(result);
    }
    let verb = match id {
        "status-low-power" => "set-low-power",
        "status-high-power" => "set-high-power",
        "status-system-sleep" => "set-sleep-disabled",
        _ => return None,
    };
    let current = cached_snapshot();
    let enabled = match id {
        "status-low-power" => current.low_power.map(|value| !value),
        "status-high-power" => current.high_power.map(|value| !value),
        "status-system-sleep" => current.system_sleep_disabled.map(|disabled| !disabled),
        _ => None,
    }?;
    let result = run_power_helper(verb, enabled);
    request_refresh();
    Some(result)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn run_power_helper(verb: &str, enabled: bool) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let helper = executable
        .parent()
        .and_then(Path::parent)
        .map(|contents| contents.join("Helpers").join("oink-power-helper"))
        .filter(|path| path.is_file())
        .ok_or_else(|| "Oink power helper is missing; reinstall the packaged application".to_owned())?;
    let command = format!(
        "{} {} {}",
        shell_quote(&helper.to_string_lossy()),
        verb,
        u8::from(enabled)
    );
    let output = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv\n do shell script (item 1 of argv) with administrator privileges with prompt \"Oink needs administrator authorization to change macOS power settings.\"\nend run",
            &command,
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Err(if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        "power helper failed".to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels_are_stable_in_all_languages() {
        for language in [
            UiLanguage::English,
            UiLanguage::SimplifiedChinese,
            UiLanguage::TraditionalChinese,
            UiLanguage::Japanese,
            UiLanguage::Korean,
            UiLanguage::BrazilianPortuguese,
        ] {
            assert!(!text(language, "status").is_empty());
            assert!(!text(language, "open").is_empty());
        }
    }

    #[test]
    fn percentage_rounding_is_bounded() {
        assert_eq!(percent(12.4), Some(12));
        assert_eq!(percent(140.0), Some(100));
        assert_eq!(percent(-2.0), Some(0));
        assert_eq!(percent(f64::NAN), None);
    }

    #[test]
    fn parses_network_link_counters_and_ignores_virtual_interfaces() {
        let output = "Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll\n\
en0 1500 <Link#6> aa:bb:cc:dd:ee:ff 10 0 2048 20 0 4096 0\n\
lo0 16384 <Link#1> 00:00:00:00:00:00 2 0 100 2 0 200 0\n";
        assert_eq!(parse_network_counters(output), Some((2048, 4096)));
    }

    #[test]
    fn parses_bluetooth_controller_power_and_connected_devices() {
        let sample = serde_json::json!({
            "SPBluetoothDataType": [{
                "controller_properties": {"controller_state": "attrib_on"},
                "device_connected": [{"Keyboard": {"device_connected": "attrib_yes"}}],
                "device_not_connected": [{"Mouse": {"device_connected": "attrib_no"}}]
            }]
        });
        assert_eq!(parse_bluetooth_power(&sample), Some(true));
        assert_eq!(
            parse_bluetooth_power(&serde_json::json!({"controller_state": "attrib_off"})),
            Some(false)
        );
        assert_eq!(parse_bluetooth_power(&serde_json::json!({})), None);
    }

    #[test]
    fn parses_vpn_connection_and_service_name() {
        let output = "Available network connection services in the current set (*=active):\n\
* (Connected) [Office VPN]\n  (Disconnected) [Old VPN]\n";
        assert_eq!(parse_vpn_list(output), Some((true, Some("Office VPN".to_owned()))));
        assert_eq!(parse_vpn_list("  (Disconnected) [Office VPN]\n"), Some((false, None)));
        assert_eq!(
            parse_vpn_list("Available network connection services in the current set (*=enabled):\n"),
            Some((false, None))
        );
        assert_eq!(parse_vpn_list("No services\n"), None);
    }

    #[test]
    fn formats_network_rates_with_binary_units() {
        assert_eq!(rate(None), "—");
        assert_eq!(rate(Some(512)), "512 B/s");
        assert_eq!(rate(Some(1536)), "1.5 KB/s");
    }

    #[test]
    fn parses_audio_volume_and_mute_settings() {
        assert_eq!(
            parse_volume_settings("output volume:50, input volume:75, alert volume:100, output muted:false"),
            (Some(50), Some(75), Some(false))
        );
        assert_eq!(
            parse_volume_settings("output volume:0, output muted:true"),
            (Some(0), None, Some(true))
        );
    }

    #[test]
    fn resolves_primary_network_identity() {
        let route = "   gateway: 192.168.52.1\n  interface: en8\n    flags: <UP,GATEWAY>\n";
        let ports = "Hardware Port: Wi-Fi\nDevice: en0\nEthernet Address: aa\n\nHardware Port: AX88179B\nDevice: en8\nEthernet Address: bb\n";
        assert_eq!(
            parse_primary_network(route, ports, "192.168.52.233\n"),
            (
                Some("en8".to_owned()),
                Some("AX88179B".to_owned()),
                Some("192.168.52.233".to_owned())
            )
        );
        assert_eq!(parse_primary_network("", "", ""), (None, None, None));
    }

    #[test]
    fn parses_apple_silicon_brightness_dictionary() {
        let output = r#""IODisplayParameters" = {"BrightnessMilliNits"={"value"=381794,"max"=1599999},"brightness"={"min"=0,"max"=65536,"value"=32768},"rawBrightness"={"value"=1488}}"#;
        assert_eq!(parse_brightness_output(output), Some(0.5));
    }

    #[test]
    #[ignore]
    fn profile_status_refresh_components() {
        for _ in 0..3 {
            let mut line = String::new();
            macro_rules! timed {
                ($name:literal, $body:expr) => {{
                    let started = Instant::now();
                    let _ = $body;
                    line.push_str(&format!(
                        " {}={:.1}ms",
                        $name,
                        started.elapsed().as_secs_f64() * 1000.0
                    ));
                }};
            }
            let total = Instant::now();
            timed!("hardware", oink_foundation::macos_sensors::snapshot());
            timed!("battery", battery());
            timed!("power_modes", power_modes());
            timed!("wifi", wifi());
            timed!("net_rates", network_rates());
            timed!("net_identity", network_identity());
            timed!("vpn", vpn());
            timed!("bluetooth", bluetooth_devices());
            timed!("audio", audio_devices());
            timed!("screen", screen_status());
            timed!("display", display_details());
            timed!("ram", ram_metrics());
            timed!("disk", disk_metrics());
            timed!("cpu", cpu_percent());
            timed!("thermal", thermal());
            fn self_cpu_ms() -> f64 {
                let mut value = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                // SAFETY: clock_gettime writes one initialized timespec.
                unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut value) };
                value.tv_sec as f64 * 1000.0 + value.tv_nsec as f64 / 1_000_000.0
            }
            let cpu_before = self_cpu_ms();
            let sample_started = Instant::now();
            let _ = sample();
            let cpu_sample = self_cpu_ms() - cpu_before;
            line.push_str(&format!(
                " sample_total={:.1}ms sample_self_cpu={:.1}ms",
                sample_started.elapsed().as_secs_f64() * 1000.0,
                cpu_sample
            ));
            eprintln!("PROFILE{} total={:.1}ms", line, total.elapsed().as_secs_f64() * 1000.0);
        }
    }
}
