//! macOS-only Status Trio and Dock Groups commands.
//!
//! These commands intentionally use the system command line tools that ship with
//! macOS.  Every snapshot field is optional so a missing or temporarily
//! unavailable system service does not make the whole status request fail.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{Mutex, OnceLock},
    time::Instant,
};

use oink_foundation::macos_sensors::HardwareSnapshot;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Default)]
pub struct StatusTrioSnapshot {
    pub cpu: Option<serde_json::Value>,
    pub ram: Option<serde_json::Value>,
    pub disk: Option<serde_json::Value>,
    pub battery: Option<serde_json::Value>,
    pub low_power: Option<bool>,
    pub high_power: Option<bool>,
    pub volume: Option<serde_json::Value>,
    pub display: Option<serde_json::Value>,
    pub wifi: Option<serde_json::Value>,
    pub bluetooth: Option<serde_json::Value>,
    pub audio_input: Option<serde_json::Value>,
    pub thermal: Option<serde_json::Value>,
    pub network: Option<serde_json::Value>,
    pub vpn: Option<serde_json::Value>,
    pub audio_output: Option<serde_json::Value>,
    pub gpu: Option<serde_json::Value>,
    pub fan: Option<serde_json::Value>,
    pub airpods: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockGroup {
    pub name: String,
    pub app_paths: Vec<String>,
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn command_status(program: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("{program} failed"))
}

const POWER_HELPER_AUTHORIZATION: &str = "on run argv\n do shell script (item 1 of argv) with administrator privileges with prompt \"Oink needs administrator authorization to change macOS power settings.\"\nend run";

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn bundled_helper_from(executable: &Path, name: &str) -> Option<PathBuf> {
    // Status commands run inside the nested UI helper
    // (`Contents/Helpers/Oink.app/Contents/MacOS/oink`). Its nearest Contents
    // directory has no Helpers folder; the outer application does.
    executable
        .ancestors()
        .filter(|path| path.file_name().is_some_and(|part| part == "Contents"))
        .map(|contents| contents.join("Helpers").join(name))
        .find(|path| path.is_file())
}

fn bundled_helper_path(name: &str) -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    bundled_helper_from(&executable, name)
        .ok_or_else(|| format!("Oink helper {name} is missing; reinstall the packaged application"))
}

fn power_helper_path() -> Result<PathBuf, String> {
    bundled_helper_path("oink-power-helper")
}

fn airpods_snapshot() -> Option<serde_json::Value> {
    static READY: OnceLock<bool> = OnceLock::new();
    let ready = *READY.get_or_init(|| {
        let Ok(helper) = bundled_helper_path("oink-airpods-helper") else {
            return false;
        };
        Command::new(helper).arg("--self-test").output().is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("\"protocol\":1")
        })
    });
    ready.then(|| serde_json::json!({ "protocol": 1, "helper_ready": true }))
}

fn powerui_helper_path() -> Result<PathBuf, String> {
    bundled_helper_path("oink-powerui-helper")
}

fn run_powerui_helper(verb: &str) -> Result<(), String> {
    let helper = powerui_helper_path()?;
    let output = Command::new(helper)
        .arg(verb)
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
        "PowerUI helper failed".to_owned()
    })
}

/// Run Oink's closed-set power helper through the OS authorization dialog.
///
/// Status Trio keeps a root LaunchDaemon for the same pmset/SMC operations.
/// Oink uses an on-demand root helper instead: no resident daemon, no open
/// XPC surface, and the helper itself only accepts a fixed verb + 0/1 value.
fn run_power_helper(verb: &str, enabled: bool) -> Result<(), String> {
    let helper = power_helper_path()?;
    let command = format!(
        "{} {} {}",
        shell_quote(&helper.to_string_lossy()),
        verb,
        u8::from(enabled)
    );
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", POWER_HELPER_AUTHORIZATION, &command])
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

fn parse_number(text: &str) -> Option<f64> {
    text.trim().parse().ok()
}

fn rounded(value: Option<f64>, digits: i32) -> Option<f64> {
    let factor = 10_f64.powi(digits);
    value
        .filter(|value| value.is_finite())
        .map(|value| (value * factor).round() / factor)
}

fn cpu_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let logical_cores =
        command_output("/usr/sbin/sysctl", &["-n", "hw.logicalcpu"]).and_then(|value| value.parse::<u64>().ok())?;
    let total: f64 = command_output("/bin/ps", &["-A", "-o", "%cpu="])?
        .lines()
        .filter_map(parse_number)
        .sum();
    let usage_percent = (total / logical_cores as f64).clamp(0.0, 100.0);
    Some(serde_json::json!({
        "usage_percent": usage_percent,
        "logical_cores": logical_cores,
        "temperature_c": rounded(hardware.cpu_temperature_c, 1),
    }))
}

fn ram_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let total =
        command_output("/usr/sbin/sysctl", &["-n", "hw.memsize"]).and_then(|value| value.parse::<u64>().ok())?;
    let page_size =
        command_output("/usr/sbin/sysctl", &["-n", "hw.pagesize"]).and_then(|value| value.parse::<u64>().ok())?;
    let vm_stat = command_output("/usr/bin/vm_stat", &[])?;
    let mut free_pages = 0_u64;
    let mut inactive_pages = 0_u64;
    let mut speculative_pages = 0_u64;
    for line in vm_stat.lines() {
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let Some(value) = value.trim().trim_end_matches('.').parse::<u64>().ok() else {
            continue;
        };
        match label.trim() {
            "Pages free" => free_pages = value,
            "Pages inactive" => inactive_pages = value,
            "Pages speculative" => speculative_pages = value,
            _ => {}
        }
    }
    let available = free_pages
        .saturating_add(inactive_pages)
        .saturating_add(speculative_pages)
        .saturating_mul(page_size);
    let used = total.saturating_sub(available);
    Some(serde_json::json!({
        "used_bytes": used,
        "total_bytes": total,
        "used_percent": (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0),
        "swap_used_bytes": hardware.swap_used_bytes,
        "swap_total_bytes": hardware.swap_total_bytes,
    }))
}

fn disk_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let mount = if Path::new("/System/Volumes/Data").is_dir() {
        "/System/Volumes/Data"
    } else {
        "/"
    };
    let output = command_output("/bin/df", &["-k", mount])?;
    let row = output.lines().last()?;
    let fields = row.split_whitespace().collect::<Vec<_>>();
    if fields.len() < 5 {
        return None;
    }
    let total = fields.get(1)?.parse::<u64>().ok()?.saturating_mul(1024);
    let used = fields.get(2)?.parse::<u64>().ok()?.saturating_mul(1024);
    let available = fields.get(3)?.parse::<u64>().ok()?.saturating_mul(1024);
    Some(serde_json::json!({
        "used_bytes": used,
        "total_bytes": total,
        "free_bytes": available,
        "used_percent": (used as f64 / total.max(1) as f64 * 100.0).clamp(0.0, 100.0),
        "read_bytes_per_second": hardware.disk_read_bytes_per_second,
        "write_bytes_per_second": hardware.disk_write_bytes_per_second,
    }))
}

fn battery_snapshot_from_output(output: &str) -> Option<serde_json::Value> {
    let line = output.lines().find(|line| line.contains('%'))?;
    let percent = line
        .split(';')
        .next()?
        .split('%')
        .next()?
        .split_whitespace()
        .last()
        .and_then(|value| value.parse::<u64>().ok())?;
    let lower = line.to_ascii_lowercase();
    let charging = lower.contains("charging") && !lower.contains("not charging") && !lower.contains("discharging");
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
        .filter(|value| *value != "--:--")
        .map(str::to_owned);
    let power_source = output.lines().find_map(|line| {
        let prefix = "Now drawing from '";
        let rest = line.trim().strip_prefix(prefix)?;
        let end = rest.find('\'')?;
        let source = &rest[..end];
        (!source.is_empty()).then_some(source.to_owned())
    });
    Some(serde_json::json!({
        "percent": percent,
        "charging": charging,
        "power_source": power_source,
        "time_remaining": time_remaining,
    }))
}

fn battery_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let output = command_output("/usr/bin/pmset", &["-g", "batt"])?;
    let mut value = battery_snapshot_from_output(&output)?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "input_power_watts".into(),
            serde_json::json!(rounded(hardware.input_power_watts, 2)),
        );
        object.insert(
            "system_power_watts".into(),
            serde_json::json!(rounded(hardware.system_power_watts, 2)),
        );
        object.insert(
            "battery_power_watts".into(),
            serde_json::json!(rounded(hardware.battery_power_watts, 2)),
        );
        object.insert("adapter_watts".into(), serde_json::json!(hardware.adapter_watts));
    }
    Some(value)
}

fn power_modes() -> (Option<bool>, Option<bool>) {
    let Some(output) = command_output("/usr/bin/pmset", &["-g", "custom"]) else {
        return (None, None);
    };
    let mut low = None;
    let mut high = None;
    for line in output.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 2 {
            continue;
        }
        let value = match fields[1] {
            "0" => false,
            "1" => true,
            _ => continue,
        };
        match fields[0] {
            "lowpowermode" => low = Some(value),
            "highpowermode" => high = Some(value),
            _ => {}
        }
    }
    (low, high)
}

fn default_audio_name(value: Option<&serde_json::Value>) -> Option<String> {
    value?
        .get("default_name")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

fn volume_snapshot(
    audio_input: Option<&serde_json::Value>,
    audio_output: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    let output = command_output("/usr/bin/osascript", &["-e", "get volume settings"])?;
    let mut values = serde_json::Map::new();
    for item in output.split(", ") {
        let (key, value) = item.split_once(':')?;
        let key = key.trim().replace(' ', "_");
        let value = value.trim();
        if let Ok(number) = value.parse::<u64>() {
            values.insert(key, serde_json::json!(number));
        } else if let Ok(boolean) = value.parse::<bool>() {
            values.insert(key, serde_json::json!(boolean));
        } else {
            return None;
        }
    }
    values.insert(
        "output_device".into(),
        serde_json::json!(default_audio_name(audio_output)),
    );
    values.insert(
        "input_device".into(),
        serde_json::json!(default_audio_name(audio_input)),
    );
    Some(serde_json::Value::Object(values))
}

fn display_profile_from_json(output: &str) -> (usize, Option<String>, Option<String>, bool) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output) else {
        return (0, None, None, false);
    };
    let mut count = 0_usize;
    let mut primary_name = None;
    let mut resolution = None;
    let mut primary_builtin = false;
    fn visit(
        value: &serde_json::Value,
        count: &mut usize,
        primary_name: &mut Option<String>,
        resolution: &mut Option<String>,
        primary_builtin: &mut bool,
    ) {
        match value {
            serde_json::Value::Object(object) => {
                if object.contains_key("_spdisplays_displayID")
                    || object.contains_key("spdisplays_main")
                    || object.contains_key("spdisplays_resolution")
                {
                    if object.get("spdisplays_online").and_then(serde_json::Value::as_str) != Some("spdisplays_off") {
                        *count += 1;
                    }
                    let name = object.get("_name").and_then(serde_json::Value::as_str);
                    let is_primary =
                        object.get("spdisplays_main").and_then(serde_json::Value::as_str) == Some("spdisplays_yes");
                    if is_primary && *primary_name == None {
                        *primary_name = name.map(str::to_owned);
                        *resolution = object
                            .get("_spdisplays_resolution")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned);
                        *primary_builtin = object
                            .get("spdisplays_connection_type")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|kind| kind == "spdisplays_internal")
                            || object
                                .get("spdisplays_display_type")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|kind| kind.contains("built-in"));
                    }
                }
                for child in object.values() {
                    visit(child, count, primary_name, resolution, primary_builtin);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    visit(item, count, primary_name, resolution, primary_builtin);
                }
            }
            _ => {}
        }
    }
    visit(
        &value,
        &mut count,
        &mut primary_name,
        &mut resolution,
        &mut primary_builtin,
    );
    (count, primary_name, resolution, primary_builtin)
}

fn parse_brightness(output: &str) -> Option<f64> {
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
            parse_number(&digits)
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
        parse_number(value.trim()).map(|value| {
            if value > 1.0 {
                (value / 4095.0).clamp(0.0, 1.0)
            } else {
                value.clamp(0.0, 1.0)
            }
        })
    })
}

fn display_snapshot(hardware: Option<&HardwareSnapshot>) -> Option<serde_json::Value> {
    let brightness = command_output("/usr/sbin/ioreg", &["-c", "AppleBacklightDisplay", "-d", "2"])
        .and_then(|output| parse_brightness(&output))
        .or_else(|| {
            command_output("/usr/sbin/ioreg", &["-r", "-c", "AppleARMBacklight", "-d", "2", "-w0"])
                .and_then(|output| parse_brightness(&output))
        });
    // Only report Oink's own screen-awake request. Reading the system-wide
    // `PreventUserIdleDisplaySleep` counter would show "on" whenever another
    // app (a video call, a capture tool, or the Harness itself) holds a wake
    // assertion, and toggling Oink's tile could then never turn it off.
    let keep_awake = keep_awake_active();
    let (display_count, primary_name, resolution, primary_builtin) = command_output(
        "/usr/sbin/system_profiler",
        &["SPDisplaysDataType", "-detailLevel", "mini", "-json"],
    )
    .map_or((0, None, None, false), |output| display_profile_from_json(&output));
    Some(serde_json::json!({
        "brightness": brightness,
        "keep_awake": keep_awake,
        "display_count": display_count,
        "primary_name": primary_name,
        "resolution": resolution,
        "is_builtin": primary_builtin,
        "sleep_disabled": hardware.and_then(|hardware| hardware.sleep_disabled),
        // `pmset disablesleep` is the same system switch used for closed-lid
        // operation, so it is also the best public readback for this state.
        "lid_sleep_prevented": hardware.and_then(|hardware| hardware.sleep_disabled),
    }))
}

fn parse_wifi_snapshot(
    hardware_ports: &str,
    airport_network: Option<&str>,
    network_info: Option<&str>,
) -> Option<serde_json::Value> {
    let mut wifi_interface = None;
    let mut saw_wifi_port = false;
    for line in hardware_ports.lines() {
        let line = line.trim();
        if let Some(port) = line.strip_prefix("Hardware Port:") {
            saw_wifi_port = port.trim().eq_ignore_ascii_case("wi-fi");
            continue;
        }
        if saw_wifi_port {
            if let Some(device) = line.strip_prefix("Device:") {
                wifi_interface = Some(device.trim().to_owned());
                break;
            }
        }
    }
    let wifi_interface = wifi_interface?;
    let ssid = airport_network.and_then(|output| {
        let lower = output.to_ascii_lowercase();
        if lower.contains("not associated") || lower.contains("no network") {
            return None;
        }
        let (_, value) = output.split_once(':')?;
        let value = value.trim();
        (!value.is_empty()).then_some(value.to_owned())
    });
    let ip_address = network_info.and_then(|output| {
        output.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            if !key.trim().eq_ignore_ascii_case("ip address") {
                return None;
            }
            let value = value.trim();
            (!value.is_empty() && value != "none").then_some(value.to_owned())
        })
    });
    let associated = ssid.is_some();
    Some(serde_json::json!({
        "interface": wifi_interface,
        "ssid": ssid,
        "associated": associated,
        "ip_address": ip_address,
    }))
}

fn wifi_snapshot() -> Option<serde_json::Value> {
    let hardware_ports = command_output("/usr/sbin/networksetup", &["-listallhardwareports"])?;
    let parsed_interface = hardware_ports.lines().enumerate().find_map(|(index, line)| {
        if !line.trim().eq_ignore_ascii_case("Hardware Port: Wi-Fi") {
            return None;
        }
        hardware_ports
            .lines()
            .nth(index + 1)
            .and_then(|device| device.trim().strip_prefix("Device:"))
            .map(str::trim)
            .filter(|device| !device.is_empty())
            .map(str::to_owned)
    })?;
    let airport_network = command_output("/usr/sbin/networksetup", &["-getairportnetwork", &parsed_interface]);
    let network_info = command_output("/usr/sbin/networksetup", &["-getinfo", "Wi-Fi"]);
    parse_wifi_snapshot(&hardware_ports, airport_network.as_deref(), network_info.as_deref())
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !values.iter().any(|existing| existing == value) {
        values.push(value.to_owned());
    }
}

fn collect_bluetooth_device_names(value: &serde_json::Value, names: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object {
                if key.eq_ignore_ascii_case("device_connected") {
                    if let serde_json::Value::Array(items) = child {
                        for item in items {
                            match item {
                                serde_json::Value::Object(item) => {
                                    if let Some(name) = item.get("_name").and_then(serde_json::Value::as_str) {
                                        push_unique(names, name);
                                    } else {
                                        for (name, details) in item {
                                            if !name.starts_with('_') && details.is_object() {
                                                push_unique(names, name);
                                            }
                                        }
                                    }
                                }
                                serde_json::Value::String(name) => push_unique(names, name),
                                _ => {}
                            }
                        }
                    }
                }
                collect_bluetooth_device_names(child, names);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_bluetooth_device_names(item, names);
            }
        }
        _ => {}
    }
}

fn collect_bluetooth_paired_names(value: &serde_json::Value, names: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object {
                if key.eq_ignore_ascii_case("device_connected") || key.eq_ignore_ascii_case("device_not_connected") {
                    if let serde_json::Value::Array(items) = child {
                        for item in items {
                            match item {
                                serde_json::Value::Object(item) => {
                                    for (name, details) in item {
                                        if !name.starts_with('_') && details.is_object() {
                                            push_unique(names, name);
                                        }
                                    }
                                }
                                serde_json::Value::String(name) => push_unique(names, name),
                                _ => {}
                            }
                        }
                    }
                }
                collect_bluetooth_paired_names(child, names);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_bluetooth_paired_names(item, names);
            }
        }
        _ => {}
    }
}

fn bluetooth_snapshot_from_json(output: &str) -> Option<serde_json::Value> {
    let value = serde_json::from_str::<serde_json::Value>(output).ok()?;
    let mut names = Vec::new();
    collect_bluetooth_device_names(&value, &mut names);
    let mut paired_names = Vec::new();
    collect_bluetooth_paired_names(&value, &mut paired_names);
    Some(serde_json::json!({
        "connected_count": names.len(),
        "names": names,
        "paired_count": paired_names.len(),
        "paired_names": paired_names,
    }))
}

fn bluetooth_snapshot() -> Option<serde_json::Value> {
    let output = command_output(
        "/usr/sbin/system_profiler",
        &["SPBluetoothDataType", "-detailLevel", "mini", "-json"],
    )?;
    bluetooth_snapshot_from_json(&output)
}

fn is_truthy(value: &serde_json::Value) -> bool {
    value.as_bool().unwrap_or_else(|| {
        value
            .as_str()
            .map(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "spaudio_yes"))
            .unwrap_or(false)
    })
}

fn collect_audio_devices(
    value: &serde_json::Value,
    input_names: &mut Vec<String>,
    input_default: &mut Option<String>,
    output_names: &mut Vec<String>,
    output_default: &mut Option<String>,
) {
    match value {
        serde_json::Value::Object(object) => {
            let name = object
                .get("_name")
                .and_then(serde_json::Value::as_str)
                .or_else(|| object.get("coreaudio_input_source").and_then(serde_json::Value::as_str))
                .or_else(|| {
                    object
                        .get("coreaudio_output_source")
                        .and_then(serde_json::Value::as_str)
                });
            let is_input = object
                .get("coreaudio_device_input")
                .and_then(serde_json::Value::as_i64)
                .map(|value| value > 0)
                .unwrap_or(false)
                || object.contains_key("coreaudio_input_source");
            let is_output = object
                .get("coreaudio_device_output")
                .and_then(serde_json::Value::as_i64)
                .map(|value| value > 0)
                .unwrap_or(false)
                || object.contains_key("coreaudio_output_source");
            if is_input {
                if let Some(name) = name {
                    push_unique(input_names, name);
                    if object
                        .get("coreaudio_default_audio_input_device")
                        .is_some_and(is_truthy)
                    {
                        *input_default = Some(name.to_owned());
                    }
                }
            }
            if is_output {
                if let Some(name) = name {
                    push_unique(output_names, name);
                    if object
                        .get("coreaudio_default_audio_output_device")
                        .is_some_and(is_truthy)
                        || object
                            .get("coreaudio_default_audio_system_device")
                            .is_some_and(is_truthy)
                    {
                        *output_default = Some(name.to_owned());
                    }
                }
            }
            for child in object.values() {
                collect_audio_devices(child, input_names, input_default, output_names, output_default);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_audio_devices(item, input_names, input_default, output_names, output_default);
            }
        }
        _ => {}
    }
}

fn audio_snapshots_from_json(output: &str) -> Option<(serde_json::Value, serde_json::Value)> {
    let value = serde_json::from_str::<serde_json::Value>(output).ok()?;
    let mut input_names = Vec::new();
    let mut input_default = None;
    let mut output_names = Vec::new();
    let mut output_default = None;
    collect_audio_devices(
        &value,
        &mut input_names,
        &mut input_default,
        &mut output_names,
        &mut output_default,
    );
    Some((
        serde_json::json!({
            "count": input_names.len(),
            "names": input_names,
            "default_name": input_default,
        }),
        serde_json::json!({
            "count": output_names.len(),
            "names": output_names,
            "default_name": output_default,
        }),
    ))
}

fn audio_input_snapshot_from_json(output: &str) -> Option<serde_json::Value> {
    audio_snapshots_from_json(output).map(|(input, _)| input)
}

fn audio_snapshots() -> (Option<serde_json::Value>, Option<serde_json::Value>) {
    let output = command_output(
        "/usr/sbin/system_profiler",
        &["SPAudioDataType", "-detailLevel", "mini", "-json"],
    );
    output
        .as_deref()
        .and_then(audio_snapshots_from_json)
        .map_or((None, None), |(input, output)| (Some(input), Some(output)))
}

fn thermal_level(output: &str, marker: &str, no_recorded: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        if lower.contains(no_recorded) {
            return Some("none_recorded".to_owned());
        }
        if !lower.contains(marker) {
            return None;
        }
        let value = line
            .split_once(':')
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty())?;
        Some(value.to_owned())
    })
}

fn thermal_snapshot_from_output(output: &str) -> serde_json::Value {
    let warning_level = thermal_level(output, "thermal warning level", "no thermal warning level");
    let performance_warning_level = thermal_level(output, "performance warning level", "no performance warning level");
    let available = warning_level.is_some() || performance_warning_level.is_some();
    serde_json::json!({
        "warning_level": warning_level,
        "performance_warning_level": performance_warning_level,
        "available": available,
    })
}

fn thermal_snapshot() -> Option<serde_json::Value> {
    let output = command_output("/usr/bin/pmset", &["-g", "therm"])?;
    Some(thermal_snapshot_from_output(&output))
}

fn netstat_counters_from_output(output: &str) -> Option<(u64, u64, usize)> {
    let lines = output.lines().collect::<Vec<_>>();
    let (header_index, header) = lines.iter().enumerate().find_map(|(index, line)| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        (fields.iter().any(|field| field.eq_ignore_ascii_case(&"Name"))
            && fields.iter().any(|field| field.eq_ignore_ascii_case(&"Ibytes"))
            && fields.iter().any(|field| field.eq_ignore_ascii_case(&"Obytes")))
        .then_some((index, fields))
    })?;
    let index_of = |name: &str| header.iter().position(|field| field.eq_ignore_ascii_case(&name));
    let name_index = index_of("Name")?;
    let network_index = index_of("Network");
    let ibytes_index = index_of("Ibytes")?;
    let obytes_index = index_of("Obytes")?;
    let required = [name_index, ibytes_index, obytes_index]
        .into_iter()
        .chain(network_index)
        .max()?;
    let mut received = 0_u64;
    let mut sent = 0_u64;
    let mut interfaces = Vec::new();
    for line in lines.into_iter().skip(header_index + 1) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() <= required {
            continue;
        }
        let name = fields[name_index];
        if name.eq_ignore_ascii_case("name") || name.starts_with("lo") {
            continue;
        }
        if let Some(index) = network_index
            && !fields[index].starts_with("<Link#")
        {
            continue;
        }
        let Some(rx) = fields[ibytes_index].parse::<u64>().ok() else {
            continue;
        };
        let Some(tx) = fields[obytes_index].parse::<u64>().ok() else {
            continue;
        };
        received = received.saturating_add(rx);
        sent = sent.saturating_add(tx);
        if !interfaces.iter().any(|existing| existing == name) {
            interfaces.push(name.to_owned());
        }
    }
    (!interfaces.is_empty()).then_some((received, sent, interfaces.len()))
}

fn network_snapshot_from_output(output: &str) -> Option<serde_json::Value> {
    let (received, sent, interfaces) = netstat_counters_from_output(output)?;
    Some(serde_json::json!({
        "received_bytes": received,
        "sent_bytes": sent,
        "interfaces": interfaces,
    }))
}

#[derive(Debug, Default)]
struct NetworkRateState {
    sampled_at: Option<Instant>,
    received_bytes: u64,
    sent_bytes: u64,
}

fn network_rate_state() -> &'static Mutex<NetworkRateState> {
    static STATE: OnceLock<Mutex<NetworkRateState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(NetworkRateState::default()))
}

fn parse_default_route_interface(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim().eq_ignore_ascii_case("interface") && !value.trim().is_empty()).then(|| value.trim().to_owned())
    })
}

fn parse_hardware_ports(output: &str) -> Vec<(String, String)> {
    let mut current_port = None;
    let mut ports = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some(port) = line.strip_prefix("Hardware Port:") {
            current_port = Some(port.trim().to_owned());
            continue;
        }
        if let (Some(port), Some(device)) = (current_port.as_deref(), line.strip_prefix("Device:")) {
            let device = device.trim();
            if !device.is_empty() {
                ports.push((device.to_owned(), port.to_owned()));
            }
            current_port = None;
        }
    }
    ports
}

fn primary_network_identity() -> (Option<String>, Option<String>, Option<String>) {
    let ports = command_output("/usr/sbin/networksetup", &["-listallhardwareports"])
        .map(|output| parse_hardware_ports(&output))
        .unwrap_or_default();
    let interface = command_output("/sbin/route", &["-n", "get", "default"])
        .and_then(|output| parse_default_route_interface(&output))
        .or_else(|| {
            ports.iter().find_map(|(device, _)| {
                command_output("/usr/sbin/ipconfig", &["getifaddr", device]).map(|_| device.clone())
            })
        });
    let Some(interface) = interface else {
        return (None, None, None);
    };
    let service_name = ports
        .iter()
        .find(|(device, _)| device == &interface)
        .map(|(_, port)| port.clone());
    let ip_address = command_output("/usr/sbin/ipconfig", &["getifaddr", &interface]);
    (Some(interface), service_name, ip_address)
}

fn network_snapshot() -> Option<serde_json::Value> {
    // `netstat -ib` takes about five seconds on machines with many virtual
    // interfaces.  Read the same 64-bit counters directly from the kernel.
    let (received, sent, interfaces) = oink_foundation::macos_sensors::network_counters()?;
    let now = Instant::now();
    let mut state = network_rate_state().lock().ok()?;
    let mut rates = state
        .sampled_at
        .and_then(|sampled_at| {
            let elapsed = now.duration_since(sampled_at).as_secs_f64();
            (elapsed > 0.0).then(|| {
                (
                    received.saturating_sub(state.received_bytes) as f64 / elapsed,
                    sent.saturating_sub(state.sent_bytes) as f64 / elapsed,
                )
            })
        })
        .map_or((None, None), |(received, sent)| (Some(received), Some(sent)));
    if rates.0.is_none() && rates.1.is_none() {
        drop(state);
        std::thread::sleep(std::time::Duration::from_millis(120));
        if let Some((next_received, next_sent, _)) = oink_foundation::macos_sensors::network_counters() {
            let later = Instant::now();
            let elapsed = later.duration_since(now).as_secs_f64();
            if elapsed > 0.0 {
                rates = (
                    Some((next_received.saturating_sub(received) as f64 / elapsed).max(0.0)),
                    Some((next_sent.saturating_sub(sent) as f64 / elapsed).max(0.0)),
                );
            }
            let mut state = network_rate_state().lock().ok()?;
            state.sampled_at = Some(later);
            state.received_bytes = next_received;
            state.sent_bytes = next_sent;
        }
    } else {
        state.sampled_at = Some(now);
        state.received_bytes = received;
        state.sent_bytes = sent;
    }
    let (interface, service_name, ip_address) = primary_network_identity();
    Some(serde_json::json!({
        "received_bytes": received,
        "sent_bytes": sent,
        "received_bytes_per_second": rates.0,
        "sent_bytes_per_second": rates.1,
        // Keep the UI-facing names stable while retaining the raw counter aliases.
        "download_bytes_per_second": rates.0,
        "upload_bytes_per_second": rates.1,
        "interfaces": interfaces,
        "interface": interface,
        "service_name": service_name,
        "ip_address": ip_address,
        "is_wifi": service_name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case("Wi-Fi")),
    }))
}

fn vpn_snapshot_from_output(output: &str) -> serde_json::Value {
    let mut connections = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some((state, rest)) = ["Connected", "Connecting", "Disconnecting", "Disconnected", "Invalid"]
            .into_iter()
            .find_map(|state| trimmed.strip_prefix(&format!("* ({state})")).map(|rest| (state, rest)))
            .or_else(|| {
                ["Connected", "Connecting", "Disconnecting", "Disconnected", "Invalid"]
                    .into_iter()
                    .find_map(|state| trimmed.strip_prefix(&format!("({state})")).map(|rest| (state, rest)))
            })
        else {
            continue;
        };
        let name = rest.trim();
        if name.is_empty() {
            continue;
        }
        connections.push(serde_json::json!({
            "name": name,
            "state": state,
            "connected": state == "Connected",
        }));
    }
    let connected_count = connections
        .iter()
        .filter(|connection| connection["connected"] == true)
        .count();
    serde_json::json!({
        "available": true,
        "connected": connected_count > 0,
        "connected_count": connected_count,
        "connections": connections,
    })
}

fn vpn_snapshot() -> Option<serde_json::Value> {
    let output = command_output("/usr/sbin/scutil", &["--nc", "list"])?;
    Some(vpn_snapshot_from_output(&output))
}

fn gpu_profile_from_json(output: &str) -> (Option<String>, Option<u64>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output) else {
        return (None, None);
    };
    let mut model = None;
    let mut cores = None;
    fn visit(value: &serde_json::Value, model: &mut Option<String>, cores: &mut Option<u64>) {
        match value {
            serde_json::Value::Object(object) => {
                if model.is_none() {
                    *model = object
                        .get("sppci_model")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                }
                if cores.is_none() {
                    *cores = object.get("sppci_cores").and_then(|value| {
                        value
                            .as_str()
                            .and_then(|text| text.parse().ok())
                            .or_else(|| value.as_u64())
                    });
                }
                for child in object.values() {
                    visit(child, model, cores);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    visit(item, model, cores);
                }
            }
            _ => {}
        }
    }
    visit(&value, &mut model, &mut cores);
    (model, cores)
}

fn gpu_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let (model, core_count) = command_output(
        "/usr/sbin/system_profiler",
        &["SPDisplaysDataType", "-detailLevel", "mini", "-json"],
    )
    .as_deref()
    .map(gpu_profile_from_json)
    .unwrap_or((None, None));
    (hardware.gpu_usage_percent.is_some()
        || hardware.gpu_temperature_c.is_some()
        || hardware.gpu_memory_used_bytes.is_some()
        || model.is_some())
    .then(|| {
        serde_json::json!({
            "usage_percent": rounded(hardware.gpu_usage_percent, 1),
            "temperature_c": rounded(hardware.gpu_temperature_c, 1),
            "memory_used_bytes": hardware.gpu_memory_used_bytes,
            "model": model,
            "core_count": core_count,
        })
    })
}

fn fan_snapshot(hardware: &HardwareSnapshot) -> Option<serde_json::Value> {
    let count = hardware.fan_count?;
    Some(serde_json::json!({
        "count": count,
        "rpms": hardware.fan_rpms,
        "average_rpm": rounded(hardware.fan_average_rpm, 0),
        "maximum_rpm": rounded(hardware.fan_maximum_rpm, 0),
        "maximum_limit_rpm": rounded(hardware.fan_max_rpm_limit, 0),
        "fanless": count == 0,
    }))
}

#[tauri::command]
pub async fn status_trio_snapshot() -> StatusTrioSnapshot {
    // Hardware/SMC reads and several public command-line probes are blocking.
    // Run them off Tauri's main thread so opening or leaving the status page
    // never freezes the window.
    tauri::async_runtime::spawn_blocking(status_trio_snapshot_blocking)
        .await
        .unwrap_or_default()
}

fn status_trio_snapshot_blocking() -> StatusTrioSnapshot {
    // The probes are independent and each one can spawn a slow helper.  Run
    // them together so opening the status page waits for the slowest probe
    // instead of paying for every probe in sequence.
    let (
        hardware,
        (low_power, high_power),
        (audio_input, audio_output),
        display,
        wifi,
        bluetooth,
        thermal,
        network,
        vpn,
        airpods,
    ) = std::thread::scope(|scope| {
        let hardware = scope.spawn(oink_foundation::macos_sensors::snapshot);
        let power = scope.spawn(power_modes);
        let audio = scope.spawn(audio_snapshots);
        let display = scope.spawn(|| display_snapshot(None));
        let wifi = scope.spawn(wifi_snapshot);
        let bluetooth = scope.spawn(bluetooth_snapshot);
        let thermal = scope.spawn(thermal_snapshot);
        let network = scope.spawn(network_snapshot);
        let vpn = scope.spawn(vpn_snapshot);
        let airpods = scope.spawn(airpods_snapshot);
        (
            hardware.join().unwrap_or_default(),
            power.join().unwrap_or((None, None)),
            audio.join().unwrap_or((None, None)),
            display.join().ok().flatten(),
            wifi.join().ok().flatten(),
            bluetooth.join().ok().flatten(),
            thermal.join().ok().flatten(),
            network.join().ok().flatten(),
            vpn.join().ok().flatten(),
            airpods.join().ok().flatten(),
        )
    });
    let mut display = display;
    if let Some(object) = display.as_mut().and_then(serde_json::Value::as_object_mut) {
        object.insert("sleep_disabled".into(), serde_json::json!(hardware.sleep_disabled));
    }
    StatusTrioSnapshot {
        cpu: cpu_snapshot(&hardware),
        ram: ram_snapshot(&hardware),
        disk: disk_snapshot(&hardware),
        battery: battery_snapshot(&hardware),
        low_power,
        high_power,
        volume: volume_snapshot(audio_input.as_ref(), audio_output.as_ref()),
        display,
        wifi,
        bluetooth,
        audio_input,
        thermal,
        network,
        vpn,
        audio_output,
        gpu: gpu_snapshot(&hardware),
        fan: fan_snapshot(&hardware),
        airpods,
    }
}

fn numeric_control(value: &serde_json::Value, max: f64) -> Result<f64, String> {
    let number = value
        .as_f64()
        .ok_or_else(|| "control value must be a number".to_owned())?;
    if !number.is_finite() || !(0.0..=max).contains(&number) {
        return Err(format!("control value must be between 0 and {max}"));
    }
    Ok(number)
}

fn bool_control(value: &serde_json::Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| "control value must be a boolean".to_owned())
}

fn set_brightness(value: f64) -> Result<(), String> {
    // There is no stable public AppleScript setter for display brightness.  The
    // keyboard brightness keys are available on every supported Mac, so use the
    // current ioreg value and apply the small delta through System Events.
    let current = display_snapshot(None)
        .and_then(|value| value.get("brightness").and_then(serde_json::Value::as_f64))
        .ok_or_else(|| "display brightness unavailable".to_owned())?;
    let steps = ((value - current) * 16.0).round() as i32;
    if steps == 0 {
        return Ok(());
    }
    let key_code = if steps > 0 { "145" } else { "144" };
    let script = format!(
        "tell application \"System Events\" to repeat {} times\nkey code {}\nend repeat",
        steps.unsigned_abs(),
        key_code
    );
    command_status("/usr/bin/osascript", &["-e", &script])
}

#[tauri::command]
pub async fn set_status_trio_control(control: String, value: serde_json::Value) -> Result<(), String> {
    // Brightness/volume can spawn osascript, and privileged controls wait for
    // an OS authorization dialog. Never occupy Tauri's main thread for that.
    tauri::async_runtime::spawn_blocking(move || set_status_trio_control_blocking(&control, value))
        .await
        .map_err(|error| error.to_string())?
}

fn set_status_trio_control_blocking(control: &str, value: serde_json::Value) -> Result<(), String> {
    match control {
        "output_volume" | "input_volume" => {
            let volume = numeric_control(&value, 100.0)?.round();
            let setting = if control == "output_volume" {
                "output volume"
            } else {
                "input volume"
            };
            let script = format!("set volume {setting} {volume}");
            command_status("/usr/bin/osascript", &["-e", &script])
        }
        "low_power" => run_power_helper("set-low-power", bool_control(&value)?),
        "high_power" => run_power_helper("set-high-power", bool_control(&value)?),
        "sleep_disabled" => run_power_helper("set-sleep-disabled", bool_control(&value)?),
        "charge_to_full" => {
            if !bool_control(&value)? {
                return Err("charge_to_full only accepts true".to_owned());
            }
            run_powerui_helper("charge-to-full")
        }
        "keep_awake" => set_keep_awake(bool_control(&value)?),
        "brightness" => set_brightness(numeric_control(&value, 1.0)?),
        _ => Err(format!("unknown status trio control: {control}")),
    }
}

fn keep_awake_child() -> &'static Mutex<Option<Child>> {
    static CHILD: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
    CHILD.get_or_init(|| Mutex::new(None))
}

fn set_keep_awake(enabled: bool) -> Result<(), String> {
    let mut slot = keep_awake_child().lock().map_err(|error| error.to_string())?;
    if let Some(mut child) = slot.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !enabled {
        return Ok(());
    }
    let parent = std::process::id().to_string();
    let child = Command::new("/usr/bin/caffeinate")
        .args(["-d", "-i", "-w", &parent])
        .spawn()
        .map_err(|error| format!("failed to start caffeinate: {error}"))?;
    *slot = Some(child);
    Ok(())
}

fn keep_awake_active() -> Option<bool> {
    let mut slot = keep_awake_child().lock().ok()?;
    let Some(child) = slot.as_mut() else {
        return Some(false);
    };
    match child.try_wait() {
        Ok(None) => Some(true),
        _ => {
            *slot = None;
            Some(false)
        }
    }
}

fn dock_groups_file() -> PathBuf {
    oink_foundation::paths::data_dir().join("dock-groups.json")
}

fn dock_groups_root() -> PathBuf {
    oink_foundation::paths::data_dir().join("Dock Groups")
}

fn group_metadata_path(folder: &Path) -> PathBuf {
    folder.join(".oink-group.json")
}

fn legacy_group_metadata_path(folder: &Path) -> PathBuf {
    folder.join("group.json")
}

fn unique_child_path(parent: &Path, stem: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    parent.join(format!(".{stem}-{}-{stamp}", std::process::id()))
}

fn same_path(left: &Path, right: &Path) -> bool {
    left.canonicalize().unwrap_or_else(|_| left.to_owned()) == right.canonicalize().unwrap_or_else(|_| right.to_owned())
}

fn read_optional_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read(path).map(Some).map_err(|error| error.to_string())
}

fn restore_optional_file(path: &Path, contents: Option<&[u8]>) -> Result<(), String> {
    match contents {
        Some(contents) => fs::write(path, contents).map_err(|error| error.to_string()),
        None if path.exists() => fs::remove_file(path).map_err(|error| error.to_string()),
        None => Ok(()),
    }
}

fn write_group_metadata(folder: &Path, group: &DockGroup) -> Result<(), String> {
    let path = group_metadata_path(folder);
    let temporary = unique_child_path(folder, ".oink-group.json.tmp");
    let contents = serde_json::to_string_pretty(group).map_err(|error| error.to_string())?;
    if let Err(error) = fs::write(&temporary, format!("{contents}\n")) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.to_string());
    }
    Ok(())
}

fn metadata_group(folder: &Path) -> Option<DockGroup> {
    let contents = fs::read_to_string(group_metadata_path(folder)).ok()?;
    let group = serde_json::from_str::<DockGroup>(&contents).ok()?;
    clean_group_name(&group.name).map(|name| DockGroup { name, ..group })
}

fn group_matches_folder(group: &DockGroup, folder: &Path) -> bool {
    same_path(&dock_groups_root().join(&group.name), folder)
        || metadata_group(folder).is_some_and(|metadata| metadata.name == group.name)
}

fn read_groups() -> Result<Vec<DockGroup>, String> {
    let path = dock_groups_file();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let contents = fs::read_to_string(path).map_err(|error| error.to_string())?;
    serde_json::from_str(&contents).map_err(|error| error.to_string())
}

fn write_groups(groups: &[DockGroup]) -> Result<(), String> {
    let path = dock_groups_file();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let contents = serde_json::to_string_pretty(groups).map_err(|error| error.to_string())?;
    let temp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    fs::write(&temp, format!("{contents}\n")).map_err(|error| error.to_string())?;
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(())
}

fn dock_mutation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn install_folder_in_dock(folder: &Path) -> Result<(), String> {
    // macOS ships Python with plistlib on the supported development machines, and
    // using it here keeps the Rust target free of a second plist dependency.
    let script = r#"
import plistlib, subprocess, sys, tempfile, os, shutil
from pathlib import Path
folder = Path(sys.argv[1]).resolve()
fd, export = tempfile.mkstemp(prefix='oink-dock-', suffix='.plist')
os.close(fd)
backup = export + '.backup'
try:
    subprocess.run(['/usr/bin/defaults', 'export', 'com.apple.dock', export], check=True)
    shutil.copy2(export, backup)
    with open(export, 'rb') as f:
        root = plistlib.load(f)
    item = {
        'GUID': int(__import__('time').time_ns() / 1_000_000),
        'tile-data': {
            'file-data': {'_CFURLString': folder.as_uri(), '_CFURLStringType': 15},
            'file-label': folder.name,
            'file-type': 2,
            # Folder presentation with a predictable grid view is easier to scan
            # than the automatic fan/list choice for a group of applications.
            'displayas': 1,
            'showas': 2,
            'arrangement': 1,
            'preferreditemsize': 48,
        },
        'tile-type': 'directory-tile',
    }
    def path_key(value):
        if not isinstance(value, str):
            return None
        try:
            if value.startswith('file://'):
                from urllib.parse import unquote, urlparse
                return Path(unquote(urlparse(value).path)).resolve()
            return Path(value).expanduser().resolve()
        except Exception:
            return None
    items = root.setdefault('persistent-others', [])
    folder_key = folder.resolve()
    filtered = []
    for existing in items:
        if not isinstance(existing, dict):
            filtered.append(existing)
            continue
        file_data = existing.get('tile-data', {}).get('file-data', {})
        existing_url = file_data.get('_CFURLString') if isinstance(file_data, dict) else None
        if path_key(existing_url) == folder_key:
            continue
        filtered.append(existing)
    items[:] = filtered
    items.append(item)
    with open(export, 'wb') as f:
        plistlib.dump(root, f, fmt=plistlib.FMT_BINARY)
    subprocess.run(['/usr/bin/defaults', 'import', 'com.apple.dock', export], check=True)
    subprocess.run(['/usr/bin/killall', 'Dock'], check=True)
except Exception:
    if os.path.exists(backup):
        subprocess.run(['/usr/bin/defaults', 'import', 'com.apple.dock', backup], check=False)
        subprocess.run(['/usr/bin/killall', 'Dock'], check=False)
    raise
finally:
    for path in (export, backup):
        try:
            os.unlink(path)
        except FileNotFoundError:
            pass
"#;
    let status = Command::new("/usr/bin/python3")
        .args(["-c", script, folder.to_string_lossy().as_ref()])
        .status()
        .map_err(|error| error.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "无法把分组加入 Dock".to_owned())
}

fn clean_group_name(name: &str) -> Option<String> {
    let cleaned = name
        .trim()
        .chars()
        .filter(|character| character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.'))
        .collect::<String>();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        None
    } else {
        Some(cleaned)
    }
}

fn allowed_application_roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications"), PathBuf::from("/System/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    roots
}

fn validate_app_path(path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    if path.extension().and_then(|extension| extension.to_str()) != Some("app") {
        return Err(format!("app path must end in .app: {}", path.display()));
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("app path unavailable: {error}"))?;
    if !canonical.is_dir() {
        return Err(format!("app path is not a bundle directory: {}", canonical.display()));
    }
    if !canonical.join("Contents/Info.plist").is_file() {
        return Err(format!(
            "app bundle has no Contents/Info.plist: {}",
            canonical.display()
        ));
    }
    let allowed = allowed_application_roots().into_iter().any(|root| {
        root.canonicalize()
            .map(|root| canonical.starts_with(&root) && canonical != root)
            .unwrap_or(false)
    });
    if !allowed {
        return Err(format!("app path is outside Applications: {}", canonical.display()));
    }
    Ok(canonical)
}

fn validate_folder_path(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("Dock folder unavailable: {error}"))?;
    if !canonical.is_dir() {
        return Err(format!("Dock target is not a folder: {}", canonical.display()));
    }
    let managed_root = dock_groups_root().canonicalize().ok();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let allowed = managed_root
        .as_ref()
        .is_some_and(|root| canonical.starts_with(root) && canonical != *root)
        || home
            .as_ref()
            .is_some_and(|home| canonical.starts_with(home) && canonical != *home)
        || allowed_application_roots().into_iter().any(|root| {
            root.canonicalize()
                .map(|root| canonical.starts_with(&root) && canonical != root)
                .unwrap_or(false)
        });
    if !allowed {
        return Err(format!("Dock folder is outside Applications: {}", canonical.display()));
    }
    Ok(canonical)
}

pub(crate) fn is_supported_dock_folder(path: &Path) -> bool {
    let Ok(canonical) = path.canonicalize() else {
        return false;
    };
    if !canonical.is_dir() {
        return false;
    }
    if is_managed_dock_folder(&canonical) {
        return true;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.as_ref()
        .is_some_and(|home| canonical.starts_with(home) && canonical != *home)
        || allowed_application_roots().into_iter().any(|root| {
            root.canonicalize()
                .map(|root| canonical.starts_with(&root) && canonical != root)
                .unwrap_or(false)
        })
}

pub(crate) fn is_managed_dock_folder(path: &Path) -> bool {
    let Ok(canonical) = path.canonicalize() else {
        return false;
    };
    if !canonical.is_dir() {
        return false;
    }
    if let Ok(root) = dock_groups_root().canonicalize()
        && canonical.starts_with(&root)
        && canonical != root
    {
        return true;
    }
    metadata_group(&canonical).is_some()
}

fn copy_app_into_folder(folder: &Path, app: &Path) -> Result<(), String> {
    let destination = folder.join(app.file_name().ok_or_else(|| "app path has no name".to_owned())?);
    if destination.exists() {
        if same_path(&destination, app) {
            return Ok(());
        }
        if destination.is_dir() && destination.join("Contents/Info.plist").is_file() {
            // A previous clone with the same bundle name is already present.  Do
            // not overwrite it during a repeated drag.
            return Ok(());
        }
        return Err(format!(
            "destination already contains a different app bundle: {}",
            destination.display()
        ));
    }
    command_status(
        "/bin/cp",
        &["-cR", &app.to_string_lossy(), &destination.to_string_lossy()],
    )
}

fn merge_group_app_path(group: &mut DockGroup, app: &Path) -> bool {
    if group.app_paths.iter().any(|path| same_path(Path::new(path), app)) {
        return false;
    }
    group.app_paths.push(app.to_string_lossy().into_owned());
    true
}

pub(crate) fn dock_folder_add_app(folder: &Path, app_path: &str) -> Result<(), String> {
    let folder = validate_folder_path(folder)?;
    let app = validate_app_path(app_path)?;
    let _guard = dock_mutation_lock()
        .lock()
        .map_err(|_| "Dock folder mutation lock poisoned".to_owned())?;
    // Refresh an Oink-managed folder's metadata when it exists. Other folders
    // still receive the requested clone without creating an unrelated record.
    let groups_before = read_groups()?;
    let managed_index = groups_before
        .iter()
        .position(|group| group_matches_folder(group, &folder));
    let metadata_before = read_optional_file(&group_metadata_path(&folder))?;
    let legacy_before = read_optional_file(&legacy_group_metadata_path(&folder))?;
    let groups_file = dock_groups_file();
    let groups_file_before = read_optional_file(&groups_file)?;
    let destination = folder.join(app.file_name().ok_or_else(|| "app path has no name".to_owned())?);
    let destination_existed = destination.exists();
    if let Some(index) = managed_index {
        if groups_before[index]
            .app_paths
            .iter()
            .any(|path| same_path(Path::new(path), &app))
        {
            return Ok(());
        }
    }
    copy_app_into_folder(&folder, &app)?;
    let rollback = |error: String| -> Result<(), String> {
        if !destination_existed && destination.exists() {
            let _ = fs::remove_dir_all(&destination);
        }
        let _ = restore_optional_file(&group_metadata_path(&folder), metadata_before.as_deref());
        let _ = restore_optional_file(&legacy_group_metadata_path(&folder), legacy_before.as_deref());
        let _ = restore_optional_file(&groups_file, groups_file_before.as_deref());
        Err(error)
    };
    if let Some(index) = managed_index {
        let mut updated = groups_before[index].clone();
        if !merge_group_app_path(&mut updated, &app) {
            return Ok(());
        }
        let mut all = groups_before;
        all[index] = updated.clone();
        if let Err(error) = write_groups(&all) {
            return rollback(error);
        }
        if let Err(error) = write_group_metadata(&folder, &updated) {
            return rollback(error);
        }
        let _ = fs::remove_file(legacy_group_metadata_path(&folder));
    }
    Ok(())
}

pub(crate) fn apply_folder_display(folder: &Path) -> Result<(), String> {
    let _guard = dock_mutation_lock()
        .lock()
        .map_err(|_| "Dock folder mutation lock poisoned".to_owned())?;
    let folder = validate_folder_path(folder)?;
    install_folder_in_dock(&folder)
}

#[tauri::command]
pub fn dock_groups_list() -> Result<Vec<DockGroup>, String> {
    read_groups()
}

#[tauri::command]
pub fn dock_group_create(name: String, app_paths: Vec<String>) -> Result<DockGroup, String> {
    let _guard = dock_mutation_lock()
        .lock()
        .map_err(|_| "Dock folder mutation lock poisoned".to_owned())?;
    let name = clean_group_name(&name).ok_or_else(|| "invalid dock group name".to_owned())?;
    if app_paths.is_empty() {
        return Err("dock group must contain at least one app".to_owned());
    }
    let apps = app_paths
        .iter()
        .map(|path| validate_app_path(path))
        .collect::<Result<Vec<_>, _>>()?;
    let root = dock_groups_root();
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let group_dir = root.join(&name);
    let staging = root.join(format!(".{name}.tmp-{}", std::process::id()));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|error| error.to_string())?;
    }
    fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    for app in &apps {
        if let Err(error) = copy_app_into_folder(&staging, app) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    }
    let group = DockGroup {
        name,
        app_paths: apps.iter().map(|app| app.to_string_lossy().into_owned()).collect(),
    };
    let metadata = serde_json::to_string_pretty(&group).map_err(|error| error.to_string())?;
    if let Err(error) = fs::write(group_metadata_path(&staging), format!("{metadata}\n")) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error.to_string());
    }
    if group_dir.exists() {
        fs::remove_dir_all(&group_dir).map_err(|error| error.to_string())?;
    }
    if let Err(error) = fs::rename(&staging, &group_dir) {
        let _ = fs::remove_dir_all(&staging);
        return Err(error.to_string());
    }
    let mut groups = read_groups()?;
    groups.retain(|existing| existing.name != group.name);
    groups.push(group.clone());
    write_groups(&groups)?;
    if let Err(error) = install_folder_in_dock(&group_dir) {
        groups.retain(|existing| existing.name != group.name);
        write_groups(&groups)?;
        fs::remove_dir_all(&group_dir).map_err(|cleanup| format!("{error}; cleanup failed: {cleanup}"))?;
        return Err(error);
    }
    Ok(group)
}

fn open_group(name: String, reveal: bool) -> Result<(), String> {
    let name = clean_group_name(&name).ok_or_else(|| "invalid dock group name".to_owned())?;
    let path = dock_groups_root().join(name);
    if !path.is_dir() {
        return Err("dock group unavailable".to_owned());
    }
    if reveal {
        command_status("/usr/bin/open", &["-R", &path.to_string_lossy()])
    } else {
        command_status("/usr/bin/open", &[&path.to_string_lossy()])
    }
}

#[tauri::command]
pub fn dock_group_open(name: String) -> Result<(), String> {
    open_group(name, false)
}

#[tauri::command]
pub fn dock_group_reveal(name: String) -> Result<(), String> {
    open_group(name, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_helpers_resolve_from_nested_ui_app_to_outer_bundle() {
        let root = std::env::temp_dir().join(format!("oink-helper-path-{}", std::process::id()));
        let nested = root.join("Outer.app/Contents/Helpers/Oink.app/Contents/MacOS");
        let helpers = root.join("Outer.app/Contents/Helpers");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&helpers).unwrap();
        let executable = nested.join("oink");
        fs::write(&executable, b"test").unwrap();
        let expected = helpers.join("oink-powerui-helper");
        fs::write(&expected, b"test").unwrap();
        assert_eq!(bundled_helper_from(&executable, "oink-powerui-helper"), Some(expected));
        assert_eq!(bundled_helper_from(&executable, "missing-helper"), None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn group_names_are_cleaned_without_path_components() {
        assert_eq!(clean_group_name("  Work / Today  "), Some("Work Today".to_owned()));
        assert_eq!(clean_group_name("../"), None);
        assert_eq!(clean_group_name("  "), None);
    }

    #[test]
    fn app_paths_require_app_extension() {
        assert!(validate_app_path("/tmp/NotAnApp").is_err());
        assert!(validate_app_path("/tmp/NotAnApp.app").is_err());
    }

    #[test]
    fn group_metadata_stays_hidden_and_app_paths_merge_once() {
        let folder = Path::new("/Applications/Work");
        assert_eq!(group_metadata_path(folder), folder.join(".oink-group.json"));
        let app = Path::new("/Applications/Notes.app");
        let mut group = DockGroup {
            name: "Work".to_owned(),
            app_paths: vec![app.display().to_string()],
        };
        assert!(!merge_group_app_path(&mut group, app));
        assert!(merge_group_app_path(
            &mut group,
            Path::new("/Applications/Calendar.app")
        ));
        assert_eq!(group.app_paths.len(), 2);
    }

    #[test]
    fn parses_wifi_association_and_ip_from_public_networksetup_output() {
        let ports = "Hardware Port: Wi-Fi\nDevice: en0\nEthernet Address: aa:bb:cc:dd:ee:ff\n";
        let snapshot = parse_wifi_snapshot(
            ports,
            Some("Current Wi-Fi Network: Office\n"),
            Some("DHCP Configuration\nIP address: 192.168.1.20\n"),
        )
        .expect("Wi-Fi hardware port should be detected");
        assert_eq!(snapshot["interface"], "en0");
        assert_eq!(snapshot["ssid"], "Office");
        assert_eq!(snapshot["associated"], true);
        assert_eq!(snapshot["ip_address"], "192.168.1.20");
    }

    #[test]
    fn parses_unassociated_wifi_without_fabricating_an_ssid() {
        let snapshot = parse_wifi_snapshot(
            "Hardware Port: Wi-Fi\nDevice: en0\n",
            Some("You are not associated with an AirPort network.\n"),
            Some("IP address: none\n"),
        )
        .expect("Wi-Fi hardware port should be detected");
        assert!(snapshot["ssid"].is_null());
        assert_eq!(snapshot["associated"], false);
        assert!(snapshot["ip_address"].is_null());
    }

    #[test]
    fn parses_connected_bluetooth_names_from_system_profiler_json() {
        let output = r#"{
            "SPBluetoothDataType": [{
                "device_connected": [{"Office Headset": {"device_minorType": "Headset"}}],
                "device_not_connected": [{"Keyboard": {}}]
            }]
        }"#;
        let snapshot = bluetooth_snapshot_from_json(output).expect("valid JSON");
        assert_eq!(snapshot["connected_count"], 1);
        assert_eq!(snapshot["names"][0], "Office Headset");
    }

    #[test]
    fn parses_audio_input_names_and_default_from_system_profiler_json() {
        let output = r#"{
            "SPAudioDataType": [{"_items": [
                {"_name": "MacBook Pro Microphone", "coreaudio_device_input": 1,
                 "coreaudio_default_audio_input_device": "spaudio_yes"},
                {"_name": "MacBook Pro Speakers", "coreaudio_device_output": 2}
            ]}]
        }"#;
        let snapshot = audio_input_snapshot_from_json(output).expect("valid JSON");
        assert_eq!(snapshot["count"], 1);
        assert_eq!(snapshot["names"][0], "MacBook Pro Microphone");
        assert_eq!(snapshot["default_name"], "MacBook Pro Microphone");
    }

    #[test]
    fn preserves_public_thermal_warning_markers() {
        let snapshot = thermal_snapshot_from_output(
            "Note: No thermal warning level has been recorded\nNote: No performance warning level has been recorded\n",
        );
        assert_eq!(snapshot["warning_level"], "none_recorded");
        assert_eq!(snapshot["performance_warning_level"], "none_recorded");
        assert_eq!(snapshot["available"], true);
    }

    #[test]
    fn parses_netstat_link_counters_and_ignores_loopback() {
        let output = "Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes\nen0 1500 <Link#4> aa:bb 10 0 1000 20 0 2000\nlo0 16384 <Link#1> 00:00 30 0 3000 40 0 4000\n";
        assert_eq!(netstat_counters_from_output(output), Some((1000, 2000, 1)));
        let snapshot = network_snapshot_from_output(output).unwrap();
        assert_eq!(snapshot["received_bytes"], 1000);
        assert_eq!(snapshot["sent_bytes"], 2000);
        assert_eq!(snapshot["interfaces"], 1);
    }

    #[test]
    fn parses_battery_power_source_and_time_remaining() {
        let snapshot = battery_snapshot_from_output(
            "Now drawing from 'AC Power'\n -InternalBattery-0 (id=123)\t85%; charging; 0:42 remaining\n",
        )
        .unwrap();
        assert_eq!(snapshot["percent"], 85);
        assert_eq!(snapshot["charging"], true);
        assert_eq!(snapshot["power_source"], "AC Power");
        assert_eq!(snapshot["time_remaining"], "0:42 remaining");
    }

    #[test]
    fn does_not_treat_not_charging_or_present_flag_as_a_time_remaining() {
        let snapshot = battery_snapshot_from_output(
            "Now drawing from 'AC Power'\n -InternalBattery-0 (id=123)\t80%; AC attached; not charging present: true\n",
        )
        .unwrap();
        assert_eq!(snapshot["percent"], 80);
        assert_eq!(snapshot["charging"], false);
        assert_eq!(snapshot["power_source"], "AC Power");
        assert!(snapshot["time_remaining"].is_null());
    }

    #[test]
    fn parses_scutil_vpn_states_and_connected_count() {
        let snapshot = vpn_snapshot_from_output(
            "Available network connection services in the current set (*=active)\n* (Connected) Office VPN\n  (Disconnected) Home VPN\n",
        );
        assert_eq!(snapshot["connected"], true);
        assert_eq!(snapshot["connected_count"], 1);
        assert_eq!(snapshot["connections"][0]["name"], "Office VPN");
        assert_eq!(snapshot["connections"][1]["state"], "Disconnected");
    }

    #[test]
    #[ignore = "reads live host status"]
    fn host_status_snapshot_probe() {
        let started = Instant::now();
        let snapshot = status_trio_snapshot_blocking();
        println!("first snapshot: {:?}", started.elapsed());
        let started = Instant::now();
        let _ = status_trio_snapshot_blocking();
        println!("second snapshot: {:?}", started.elapsed());
        println!("{}", serde_json::to_string_pretty(&snapshot).unwrap());
    }

    #[test]
    #[ignore = "reads live host status"]
    fn host_status_probe_breakdown() {
        let mut times = Vec::new();
        let started = Instant::now();
        let _ = oink_foundation::macos_sensors::snapshot();
        times.push(("hardware", started.elapsed()));
        let started = Instant::now();
        let _ = power_modes();
        times.push(("power_modes", started.elapsed()));
        let started = Instant::now();
        let _ = audio_snapshots();
        times.push(("audio", started.elapsed()));
        let started = Instant::now();
        let _ = display_snapshot(None);
        times.push(("display", started.elapsed()));
        let started = Instant::now();
        let _ = wifi_snapshot();
        times.push(("wifi", started.elapsed()));
        let started = Instant::now();
        let _ = bluetooth_snapshot();
        times.push(("bluetooth", started.elapsed()));
        let started = Instant::now();
        let _ = thermal_snapshot();
        times.push(("thermal", started.elapsed()));
        let started = Instant::now();
        let _ = network_snapshot();
        times.push(("network", started.elapsed()));
        let started = Instant::now();
        let _ = vpn_snapshot();
        times.push(("vpn", started.elapsed()));
        for (name, duration) in times {
            println!("{name}: {duration:?}");
        }
    }
}
