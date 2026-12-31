//! Read-only macOS hardware telemetry from public IOKit/SMC interfaces.
//!
//! The menu and the Status Trio panel both need the same low-level readings.
//! Keeping the probes here avoids spawning a separate helper and keeps every
//! unavailable value optional instead of fabricating a plausible number.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::size_of;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HardwareSnapshot {
    pub cpu_temperature_c: Option<f64>,
    pub cpu_temperature_max_c: Option<f64>,
    pub gpu_temperature_c: Option<f64>,
    pub gpu_temperature_max_c: Option<f64>,
    pub battery_temperature_c: Option<f64>,
    pub fan_count: Option<u32>,
    pub fan_rpms: Vec<f64>,
    pub fan_rpm_limits: Vec<f64>,
    pub fan_average_rpm: Option<f64>,
    pub fan_maximum_rpm: Option<f64>,
    pub fan_max_rpm_limit: Option<f64>,
    pub gpu_usage_percent: Option<f64>,
    pub gpu_memory_used_bytes: Option<u64>,
    pub disk_read_bytes_per_second: Option<u64>,
    pub disk_write_bytes_per_second: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub input_power_watts: Option<f64>,
    pub system_power_watts: Option<f64>,
    pub battery_power_watts: Option<f64>,
    pub adapter_watts: Option<f64>,
    pub sleep_disabled: Option<bool>,
}

const CPU_TEMPERATURE_KEYS: &[&str] = &[
    "Tp0j", "Tp0g", "Tp09", "Tp07", "Tp0m", "Tp0L", "Tp0I", "Tp0d", "Tp0E", "Tp0G", "Tp0b", "Tp05", "Te07", "Te08",
    "Te09", "Te0c", "Te0h", "Te0i",
];
const GPU_TEMPERATURE_KEYS: &[&str] = &[
    "Tg1e", "Tg0d", "Tg0c", "Tg0b", "Tg1c", "Tg1d", "Tg07", "Tg1f", "Tg09", "Tg0a", "Tg1g", "Tg1h",
];
const BATTERY_TEMPERATURE_KEYS: &[&str] = &["TB0T", "TB1T", "TB2T"];

#[cfg(target_os = "macos")]
mod ffi {
    use super::*;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        pub fn IOServiceMatching(name: *const c_char) -> *mut c_void;
        pub fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
        pub fn IOServiceOpen(service: u32, owning_task: u32, kind: u32, connection: *mut u32) -> c_int;
        pub fn IOServiceClose(connection: u32) -> c_int;
        pub fn IOObjectRelease(object: u32) -> c_int;
        pub fn IOConnectCallStructMethod(
            connection: u32,
            selector: u32,
            input: *const c_void,
            input_size: usize,
            output: *mut c_void,
            output_size: *mut usize,
        ) -> c_int;
    }

    #[link(name = "System")]
    unsafe extern "C" {
        static mach_task_self_: u32;
        pub fn sysctl(
            name: *const c_int,
            namelen: u32,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
        pub fn if_indextoname(ifindex: u32, ifname: *mut c_char) -> *mut c_char;
    }

    pub fn task_self() -> u32 {
        // SAFETY: `mach_task_self_` is the process-owned task port maintained by libSystem.
        unsafe { mach_task_self_ }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Vers {
        pub major: u8,
        pub minor: u8,
        pub build: u8,
        pub reserved: u8,
        pub release: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct PLimit {
        pub version: u16,
        pub length: u16,
        pub cpu_p_limit: u32,
        pub gpu_p_limit: u32,
        pub mem_p_limit: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct KeyInfo {
        pub data_size: u32,
        pub data_type: u32,
        pub data_attributes: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct SmcData {
        pub key: u32,
        pub vers: Vers,
        pub p_limit: PLimit,
        pub key_info: KeyInfo,
        pub result: u8,
        pub status: u8,
        pub data8: u8,
        pub data32: u32,
        pub bytes: [u8; 32],
    }
}

fn key4(key: &str) -> u32 {
    let mut value = 0_u32;
    for index in 0..4 {
        value = (value << 8) | u32::from(key.as_bytes().get(index).copied().unwrap_or(b' '));
    }
    value
}

#[cfg(test)]
fn type_code(bytes: [u8; 4]) -> u32 {
    u32::from_be_bytes(bytes)
}

fn decode_numeric(type_code: u32, bytes: &[u8]) -> Option<f64> {
    let ty = type_code.to_be_bytes();
    match &ty {
        b"flt " if bytes.len() >= 4 => {
            let value = f32::from_le_bytes(bytes[0..4].try_into().ok()?);
            value.is_finite().then_some(f64::from(value))
        }
        b"ui8 " if !bytes.is_empty() => Some(f64::from(bytes[0])),
        b"ui16" if bytes.len() >= 2 => Some(f64::from(u16::from_be_bytes(bytes[0..2].try_into().ok()?))),
        b"ui32" if bytes.len() >= 4 => Some(f64::from(u32::from_be_bytes(bytes[0..4].try_into().ok()?))),
        b"sp78" if bytes.len() >= 2 => Some(f64::from(i16::from_be_bytes(bytes[0..2].try_into().ok()?)) / 256.0),
        b"fpe2" if bytes.len() >= 2 => Some(f64::from(u16::from_be_bytes(bytes[0..2].try_into().ok()?)) / 4.0),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
struct SmcConnection {
    connection: u32,
    service: u32,
}

#[cfg(target_os = "macos")]
impl SmcConnection {
    fn open() -> Option<Self> {
        let name = b"AppleSMC\0";
        let matching = unsafe {
            // SAFETY: `name` is a NUL-terminated static C string; IOKit returns a retained dictionary.
            ffi::IOServiceMatching(name.as_ptr().cast())
        };
        if matching.is_null() {
            return None;
        }
        let service = unsafe {
            // SAFETY: IOKit consumes the matching reference returned above.
            ffi::IOServiceGetMatchingService(0, matching)
        };
        if service == 0 {
            return None;
        }
        let mut connection = 0_u32;
        let result = unsafe {
            // SAFETY: `service` is a live IOKit service and `connection` is a valid out pointer.
            ffi::IOServiceOpen(service, ffi::task_self(), 0, &mut connection)
        };
        if result != 0 || connection == 0 {
            unsafe {
                // SAFETY: release the service obtained above after the failed open.
                ffi::IOObjectRelease(service);
            }
            return None;
        }
        Some(Self { connection, service })
    }

    fn call(&self, input: &ffi::SmcData) -> Option<ffi::SmcData> {
        let mut output = ffi::SmcData::default();
        let mut output_size = size_of::<ffi::SmcData>();
        let result = unsafe {
            // SAFETY: both structs have the C ABI layout used by AppleSMC and remain valid for the call.
            ffi::IOConnectCallStructMethod(
                self.connection,
                2,
                input as *const ffi::SmcData as *const c_void,
                size_of::<ffi::SmcData>(),
                &mut output as *mut ffi::SmcData as *mut c_void,
                &mut output_size,
            )
        };
        (result == 0 && output_size == size_of::<ffi::SmcData>()).then_some(output)
    }

    fn read(&self, key: &str) -> Option<(u32, Vec<u8>)> {
        let mut info_request = ffi::SmcData::default();
        info_request.key = key4(key);
        info_request.data8 = 9; // READ_KEYINFO
        let info = self.call(&info_request)?;
        if info.result != 0 {
            return None;
        }
        let data_size = info.key_info.data_size as usize;
        if data_size == 0 || data_size > 32 {
            return None;
        }
        let mut read_request = ffi::SmcData::default();
        read_request.key = key4(key);
        read_request.data8 = 5; // READ_BYTES
        read_request.key_info.data_size = data_size as u32;
        let output = self.call(&read_request)?;
        if output.result != 0 {
            return None;
        }
        Some((info.key_info.data_type, output.bytes[..data_size].to_vec()))
    }

    fn number(&self, key: &str) -> Option<f64> {
        let (type_code, bytes) = self.read(key)?;
        decode_numeric(type_code, &bytes)
    }
}

#[cfg(target_os = "macos")]
impl Drop for SmcConnection {
    fn drop(&mut self) {
        unsafe {
            // SAFETY: both handles were opened by this connection and are released exactly once.
            ffi::IOServiceClose(self.connection);
            ffi::IOObjectRelease(self.service);
        }
    }
}

#[cfg(test)]
fn average_valid(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let mut count = 0_usize;
    let mut total = 0.0_f64;
    for value in values.flatten() {
        if value.is_finite() {
            total += value;
            count += 1;
        }
    }
    (count > 0).then_some(total / count as f64)
}

fn plausible_temperature(value: f64) -> Option<f64> {
    (-40.0..=150.0).contains(&value).then_some(value)
}

fn plausible_power(value: f64) -> Option<f64> {
    (value.is_finite() && (-1000.0..=1000.0).contains(&value)).then_some(value)
}

#[cfg(target_os = "macos")]
fn parse_smc_power(connection: &SmcConnection) -> (Option<f64>, Option<f64>, Option<f64>) {
    // These are the same live AppleSMC rails shown by the original Status
    // Trio. `PowerTelemetryData` from ioreg is only refreshed occasionally by
    // firmware and can stay frozen for seconds (or minutes) while the Mac is
    // under a steady adapter load. SMC updates these keys roughly once a second.
    let input = connection
        .number("PDTR")
        .and_then(plausible_power)
        .filter(|value| *value >= 0.0);
    let system = connection
        .number("PSTR")
        .and_then(plausible_power)
        .filter(|value| *value >= 0.0);
    let battery = connection.number("PBAT").and_then(plausible_power);
    (input, system, battery)
}

fn apply_power_fallback(snapshot: &mut HardwareSnapshot, input: f64, system: f64, battery: f64, adapter: Option<f64>) {
    if snapshot.input_power_watts.is_none() {
        snapshot.input_power_watts = Some(input);
    }
    if snapshot.system_power_watts.is_none() {
        snapshot.system_power_watts = Some(system);
    }
    // A zero PBAT on some firmware can mean "not reported" rather than no
    // battery flow. Keep the signed current*voltage fallback for that case,
    // but never overwrite a real non-zero SMC charging/discharging reading.
    if snapshot.battery_power_watts.is_none_or(|value| value.abs() < 0.0001) && battery.abs() >= 0.0001 {
        snapshot.battery_power_watts = Some(battery);
    }
    snapshot.adapter_watts = adapter;
}

#[cfg(target_os = "macos")]
fn parse_smc_temperatures(connection: &SmcConnection, keys: &[&str]) -> (Option<f64>, Option<f64>) {
    let readings = keys
        .iter()
        .filter_map(|key| connection.number(key).and_then(plausible_temperature))
        .collect::<Vec<_>>();
    let average = (!readings.is_empty()).then(|| readings.iter().sum::<f64>() / readings.len() as f64);
    let maximum = readings.iter().copied().reduce(f64::max);
    (average, maximum)
}

#[cfg(target_os = "macos")]
fn smc_metrics(snapshot: &mut HardwareSnapshot) {
    let Some(connection) = SmcConnection::open() else {
        return;
    };
    (
        snapshot.input_power_watts,
        snapshot.system_power_watts,
        snapshot.battery_power_watts,
    ) = parse_smc_power(&connection);
    (snapshot.cpu_temperature_c, snapshot.cpu_temperature_max_c) =
        parse_smc_temperatures(&connection, CPU_TEMPERATURE_KEYS);
    (snapshot.gpu_temperature_c, snapshot.gpu_temperature_max_c) =
        parse_smc_temperatures(&connection, GPU_TEMPERATURE_KEYS);
    (snapshot.battery_temperature_c, _) = parse_smc_temperatures(&connection, BATTERY_TEMPERATURE_KEYS);
    let fan_count = connection
        .number("FNum")
        .and_then(|value| (value >= 0.0).then_some(value as u32));
    snapshot.fan_count = fan_count;
    if let Some(count) = fan_count {
        let mut rpms = Vec::new();
        let mut limits = Vec::new();
        for index in 0..count.min(16) {
            let rpm = connection
                .number(&format!("F{index}Ac"))
                .filter(|value| value.is_finite() && *value >= 0.0);
            if let Some(rpm) = rpm {
                rpms.push(rpm);
            }
            if let Some(limit) = connection
                .number(&format!("F{index}Mx"))
                .filter(|value| value.is_finite() && *value > 0.0)
            {
                limits.push(limit);
            }
        }
        snapshot.fan_maximum_rpm = rpms.iter().copied().reduce(f64::max);
        snapshot.fan_average_rpm = (!rpms.is_empty()).then(|| rpms.iter().sum::<f64>() / rpms.len() as f64);
        snapshot.fan_rpm_limits = limits;
        snapshot.fan_max_rpm_limit = snapshot.fan_rpm_limits.iter().copied().reduce(f64::max);
        snapshot.fan_rpms = rpms;
    }
}

fn ioreg_output(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn dictionary_slice<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\" = {{");
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    let end = rest.find('}')?;
    Some(&rest[..end])
}

fn integer_field(text: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let value = text[start..].trim_start().strip_prefix('=')?.trim_start();
    let digits = value
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '-')
        .collect::<String>();
    digits.parse().ok()
}

/// AppleSmartBattery packs signed telemetry into an unsigned integer. Values
/// such as BatteryPower and Amperage use two's complement when discharging,
/// so a positive-only parser would either drop the reading or mistake a large
/// unsigned value for no data at all.
fn signed_integer_field(text: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let start = text.find(&needle)? + needle.len();
    let value = text[start..].trim_start().strip_prefix('=')?.trim_start();
    let digits = value
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '-')
        .collect::<String>();
    digits
        .parse::<i64>()
        .ok()
        .or_else(|| digits.parse::<u64>().ok().map(|value| value as i64))
}

fn parse_gpu_statistics(output: &str) -> Option<(f64, Option<u64>)> {
    let statistics = dictionary_slice(output, "PerformanceStatistics")?;
    let utilization = integer_field(statistics, "Device Utilization %")?;
    let memory = integer_field(statistics, "In use system memory").and_then(|value| u64::try_from(value).ok());
    Some(((utilization as f64).clamp(0.0, 100.0), memory))
}

fn parse_disk_statistics(output: &str) -> Option<(u64, u64)> {
    let mut read = 0_u64;
    let mut written = 0_u64;
    let mut saw = false;
    let mut rest = output;
    while let Some(start) = rest.find("\"Statistics\" = {") {
        let body_start = start + "\"Statistics\" = {".len();
        let after = &rest[body_start..];
        let Some(end) = after.find('}') else {
            break;
        };
        let body = &after[..end];
        if let Some(value) = integer_field(body, "Bytes (Read)").and_then(|value| u64::try_from(value).ok()) {
            read = read.saturating_add(value);
            saw = true;
        }
        if let Some(value) = integer_field(body, "Bytes (Write)").and_then(|value| u64::try_from(value).ok()) {
            written = written.saturating_add(value);
            saw = true;
        }
        rest = &after[end..];
    }
    saw.then_some((read, written))
}

fn parse_power_telemetry(output: &str) -> Option<(f64, f64, f64, Option<f64>)> {
    let telemetry = dictionary_slice(output, "PowerTelemetryData")?;
    let input = integer_field(telemetry, "SystemPowerIn")?;
    let system = integer_field(telemetry, "SystemLoad")?;
    let battery = signed_integer_field(telemetry, "BatteryPower").unwrap_or(0);
    // Some firmware revisions leave BatteryPower at zero while the battery is
    // actually supplying power. Fall back to the top-level current * voltage
    // only in that case; a true zero remains zero.
    let battery = if battery == 0 {
        signed_integer_field(output, "Amperage")
            .zip(integer_field(output, "Voltage"))
            .map(|(amps_ma, volts_mv)| amps_ma.saturating_mul(volts_mv) / 1000)
            .unwrap_or(0)
    } else {
        battery
    };
    let adapter = dictionary_slice(output, "AdapterDetails")
        .and_then(|details| integer_field(details, "Watts"))
        .filter(|value| *value > 0)
        .map(|value| value as f64);
    Some((
        input as f64 / 1000.0,
        system as f64 / 1000.0,
        battery as f64 / 1000.0,
        adapter,
    ))
}

fn parse_size(value: &str, unit: &str) -> Option<u64> {
    let multiplier = match unit.trim() {
        "B" | "" => 1_u64,
        "K" => 1024,
        "M" => 1024 * 1024,
        "G" => 1024 * 1024 * 1024,
        "T" => 1024_u64.pow(4),
        _ => return None,
    };
    let number = value.trim().parse::<f64>().ok()?;
    (number.is_finite() && number >= 0.0).then_some((number * multiplier as f64) as u64)
}

fn parse_swapusage(output: &str) -> Option<(u64, u64)> {
    let parse_field = |name: &str| -> Option<u64> {
        let needle = format!("{name} = ");
        let start = output.find(&needle)? + needle.len();
        let token = output[start..].split_whitespace().next()?;
        let split = token
            .find(|character: char| !character.is_ascii_digit() && character != '.')
            .unwrap_or(token.len());
        parse_size(&token[..split], &token[split..])
    };
    Some((parse_field("used")?, parse_field("total")?))
}

fn parse_sleep_disabled(output: &str) -> Option<bool> {
    output.lines().find_map(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        (fields.first().copied() == Some("SleepDisabled"))
            .then(|| fields.get(1).map(|value| *value == "1"))
            .flatten()
    })
}

/// Read the kernel's 64-bit interface counters without spawning `netstat`.
///
/// `netstat -ib` can take several seconds on a machine with many virtual
/// interfaces.  The same `NET_RT_IFLIST2` routing table is available from the
/// kernel through a single `sysctl`, so the status panel and the menu worker
/// can sample throughput without blocking the UI process.
#[cfg(target_os = "macos")]
pub fn network_counters() -> Option<(u64, u64, usize)> {
    let mib = [4_i32, 17_i32, 0, 0, 6, 0];
    let mut length = 0_usize;
    let result = unsafe {
        ffi::sysctl(
            mib.as_ptr(),
            mib.len() as u32,
            std::ptr::null_mut(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || length == 0 {
        return None;
    }
    for _ in 0..3 {
        let mut buffer = vec![0_u8; length];
        let mut actual = buffer.len();
        let result = unsafe {
            ffi::sysctl(
                mib.as_ptr(),
                mib.len() as u32,
                buffer.as_mut_ptr().cast(),
                &mut actual,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            buffer.truncate(actual);
            if let Some(counters) = parse_iflist2_counters(&buffer) {
                return Some(counters);
            }
            return None;
        }
        // The interface table can grow between the size query and the read.
        length = length.saturating_mul(2);
    }
    None
}

#[cfg(target_os = "macos")]
fn interface_name(index: u16) -> Option<String> {
    let mut name = [0_i8; 16];
    let pointer = unsafe { ffi::if_indextoname(u32::from(index), name.as_mut_ptr()) };
    if pointer.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned())
}

fn skip_network_interface(name: &str) -> bool {
    name.starts_with("lo") || name.starts_with("utun") || matches!(name, "awdl0" | "llw0" | "bridge0" | "gif0" | "stf0")
}

#[cfg(target_os = "macos")]
fn parse_iflist2_counters(bytes: &[u8]) -> Option<(u64, u64, usize)> {
    parse_iflist2_counters_with(bytes, interface_name)
}

fn parse_iflist2_counters_with(
    bytes: &[u8],
    mut name_for: impl FnMut(u16) -> Option<String>,
) -> Option<(u64, u64, usize)> {
    let mut offset = 0_usize;
    let mut received = 0_u64;
    let mut sent = 0_u64;
    let mut interfaces = 0_usize;
    while offset + 4 <= bytes.len() {
        let message_length = usize::from(u16::from_ne_bytes([bytes[offset], bytes[offset + 1]]));
        if message_length < 4 || offset + message_length > bytes.len() {
            break;
        }
        // RTM_IFINFO2 carries the 64-bit if_data64 statistics.  The record
        // offsets are fixed by the Darwin ABI: ifm_data at 32, ifi_ibytes at
        // +64 and ifi_obytes at +72.
        if bytes[offset + 3] == 0x12 && message_length >= 112 {
            let index = u16::from_ne_bytes([bytes[offset + 12], bytes[offset + 13]]);
            let skip = name_for(index).is_some_and(|name| skip_network_interface(&name));
            if !skip {
                let rx = u64::from_ne_bytes(bytes[offset + 96..offset + 104].try_into().ok()?);
                let tx = u64::from_ne_bytes(bytes[offset + 104..offset + 112].try_into().ok()?);
                received = received.saturating_add(rx);
                sent = sent.saturating_add(tx);
                interfaces += 1;
            }
        }
        offset += message_length;
    }
    (interfaces > 0).then_some((received, sent, interfaces))
}

#[derive(Clone, Copy)]
struct DiskSample {
    sampled_at: Instant,
    read: u64,
    written: u64,
}

fn disk_sample() -> &'static Mutex<Option<DiskSample>> {
    static SAMPLE: OnceLock<Mutex<Option<DiskSample>>> = OnceLock::new();
    SAMPLE.get_or_init(|| Mutex::new(None))
}

fn disk_rates() -> (Option<u64>, Option<u64>) {
    let Some(output) = ioreg_output(
        "/usr/sbin/ioreg",
        &["-r", "-c", "IOBlockStorageDriver", "-d", "1", "-w0"],
    ) else {
        return (None, None);
    };
    let Some((read, written)) = parse_disk_statistics(&output) else {
        return (None, None);
    };
    let now = Instant::now();
    let mut sample = disk_sample().lock().unwrap_or_else(|error| error.into_inner());
    let rates = if let Some(previous) = *sample {
        let elapsed = now.duration_since(previous.sampled_at).as_secs_f64();
        (elapsed > 0.0).then(|| {
            (
                Some((read.saturating_sub(previous.read)) as f64 / elapsed),
                Some((written.saturating_sub(previous.written)) as f64 / elapsed),
            )
        })
    } else {
        None
    };
    *sample = Some(DiskSample {
        sampled_at: now,
        read,
        written,
    });
    if let Some((read_rate, write_rate)) = rates {
        return (
            read_rate.map(|value| value as u64),
            write_rate.map(|value| value as u64),
        );
    }
    drop(sample);
    // First sample: take a short second reading so the first UI paint has real rates.
    std::thread::sleep(Duration::from_millis(120));
    let Some(output) = ioreg_output(
        "/usr/sbin/ioreg",
        &["-r", "-c", "IOBlockStorageDriver", "-d", "1", "-w0"],
    ) else {
        return (None, None);
    };
    let Some((next_read, next_written)) = parse_disk_statistics(&output) else {
        return (None, None);
    };
    let later = Instant::now();
    let elapsed = later.duration_since(now).as_secs_f64();
    let mut sample = disk_sample().lock().unwrap_or_else(|error| error.into_inner());
    *sample = Some(DiskSample {
        sampled_at: later,
        read: next_read,
        written: next_written,
    });
    (elapsed > 0.0)
        .then(|| {
            (
                Some(((next_read.saturating_sub(read)) as f64 / elapsed) as u64),
                Some(((next_written.saturating_sub(written)) as f64 / elapsed) as u64),
            )
        })
        .unwrap_or((None, None))
}

fn command_text(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

pub fn snapshot() -> HardwareSnapshot {
    let mut snapshot = HardwareSnapshot::default();
    #[cfg(target_os = "macos")]
    smc_metrics(&mut snapshot);

    if let Some(output) = ioreg_output("/usr/sbin/ioreg", &["-r", "-c", "IOAccelerator", "-d", "2", "-w0"])
        && let Some((usage, memory)) = parse_gpu_statistics(&output)
    {
        snapshot.gpu_usage_percent = Some(usage);
        snapshot.gpu_memory_used_bytes = memory;
    }
    let (disk_read, disk_write) = disk_rates();
    snapshot.disk_read_bytes_per_second = disk_read;
    snapshot.disk_write_bytes_per_second = disk_write;
    if let Some(output) = command_text("/usr/sbin/sysctl", &["-n", "vm.swapusage"])
        && let Some((used, total)) = parse_swapusage(&output)
    {
        snapshot.swap_used_bytes = Some(used);
        snapshot.swap_total_bytes = Some(total);
    }
    if let Some(output) = ioreg_output("/usr/sbin/ioreg", &["-rn", "AppleSmartBattery", "-d", "1", "-w0"])
        && let Some((input, system, battery, adapter)) = parse_power_telemetry(&output)
    {
        apply_power_fallback(&mut snapshot, input, system, battery, adapter);
    }
    snapshot.sleep_disabled = command_text("/usr/bin/pmset", &["-g"])
        .as_deref()
        .and_then(parse_sleep_disabled);
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_float_and_unsigned_smc_types() {
        assert_eq!(
            decode_numeric(type_code(*b"flt "), &[0x00, 0x00, 0xfa, 0x44]),
            Some(2000.0)
        );
        assert_eq!(decode_numeric(type_code(*b"ui8 "), &[1]), Some(1.0));
        assert_eq!(decode_numeric(type_code(*b"sp78"), &[0x2a, 0x80]), Some(42.5));
        assert_eq!(decode_numeric(type_code(*b"bad "), &[1, 2, 3, 4]), None);
    }

    #[test]
    fn decodes_live_smc_power_rails_as_floats() {
        // Captured from PDTR, PSTR and PBAT while the original Status Trio was
        // displaying 23.4 W charger input and 27.9 W system load.
        let input = decode_numeric(type_code(*b"flt "), &[0x0b, 0xf7, 0xba, 0x41]).and_then(plausible_power);
        let system = decode_numeric(type_code(*b"flt "), &[0xab, 0x18, 0xdf, 0x41]).and_then(plausible_power);
        let battery = decode_numeric(type_code(*b"flt "), &[0x00, 0x00, 0x00, 0x00]).and_then(plausible_power);
        assert!((input.unwrap() - 23.3706).abs() < 0.001);
        assert!((system.unwrap() - 27.8870).abs() < 0.001);
        assert_eq!(battery, Some(0.0));
        assert_eq!(plausible_power(f64::NAN), None);
    }

    #[test]
    fn smc_power_takes_precedence_over_stale_ioreg_telemetry() {
        let mut snapshot = HardwareSnapshot {
            input_power_watts: Some(23.3706),
            system_power_watts: Some(27.8870),
            battery_power_watts: Some(0.0),
            ..HardwareSnapshot::default()
        };
        apply_power_fallback(&mut snapshot, 17.33, 17.33, -8.25, Some(68.0));
        assert_eq!(snapshot.input_power_watts, Some(23.3706));
        assert_eq!(snapshot.system_power_watts, Some(27.8870));
        // SMC reports no battery flow while the fallback sees discharge:
        // retain the fallback for that ambiguous zero.
        assert_eq!(snapshot.battery_power_watts, Some(-8.25));
        assert_eq!(snapshot.adapter_watts, Some(68.0));
        snapshot.battery_power_watts = Some(12.5);
        apply_power_fallback(&mut snapshot, 17.33, 17.33, -8.25, Some(68.0));
        assert_eq!(snapshot.battery_power_watts, Some(12.5));
    }

    #[test]
    fn parses_gpu_statistics() {
        let output = r#""PerformanceStatistics" = {"Device Utilization %"=58,"In use system memory"=878608384,"Renderer Utilization %"=56}"#;
        assert_eq!(parse_gpu_statistics(output), Some((58.0, Some(878_608_384))));
    }

    #[test]
    fn aggregates_physical_disk_counters() {
        let output = r#""Statistics" = {"Bytes (Read)"=100,"Bytes (Write)"=200}
        "Statistics" = {"Bytes (Read)"=0,"Bytes (Write)"=0}"#;
        assert_eq!(parse_disk_statistics(output), Some((100, 200)));
    }

    #[test]
    fn parses_iflist2_counters_and_skips_virtual_interfaces() {
        let names = ["en0", "utun0", "en8"];
        let counters = [(100_u64, 200_u64), (999, 999), (50, 50)];
        let mut bytes = vec![0_u8; names.len() * 112];
        for (index, (received, sent)) in counters.into_iter().enumerate() {
            let message = &mut bytes[index * 112..(index + 1) * 112];
            message[0..2].copy_from_slice(&112_u16.to_ne_bytes());
            message[3] = 0x12;
            message[12..14].copy_from_slice(&(index as u16 + 1).to_ne_bytes());
            message[96..104].copy_from_slice(&received.to_ne_bytes());
            message[104..112].copy_from_slice(&sent.to_ne_bytes());
        }
        let parsed = parse_iflist2_counters_with(&bytes, |index| {
            names
                .get(index.saturating_sub(1) as usize)
                .map(|name| (*name).to_owned())
        });
        assert_eq!(parsed, Some((150, 250, 2)));
    }

    #[test]
    fn parses_power_telemetry_in_watts() {
        let output = r#""AdapterDetails" = {"Watts"=68,"Name"="70W USB-C Power Adapter "}
        "PowerTelemetryData" = {"SystemPowerIn"=11044,"SystemLoad"=11044,"BatteryPower"=0}"#;
        assert_eq!(parse_power_telemetry(output), Some((11.044, 11.044, 0.0, Some(68.0))));
    }

    #[test]
    fn parses_packed_negative_battery_power_as_discharge() {
        let output = r#""AdapterDetails" = {"Watts"=68}
        "Voltage"=12445
        "PowerTelemetryData" = {"SystemPowerIn"=503,"SystemLoad"=29043,"BatteryPower"=18446744073709523076}"#;
        let (input, system, battery, adapter) = parse_power_telemetry(output).expect("telemetry");
        assert_eq!(input, 0.503);
        assert_eq!(system, 29.043);
        assert!((battery + 28.54).abs() < 0.0001, "battery={battery}");
        assert_eq!(adapter, Some(68.0));
    }

    #[test]
    fn derives_battery_discharge_when_battery_power_is_missing() {
        let output = r#""AdapterDetails" = {"Watts"=68}
        "Voltage"=12445
        "Amperage"=18446744073709548982
        "PowerTelemetryData" = {"SystemPowerIn"=503,"SystemLoad"=29043,"BatteryPower"=0}"#;
        let (_, _, battery, _) = parse_power_telemetry(output).expect("telemetry");
        assert!((battery + 32.780).abs() < 0.001, "battery={battery}");
    }

    #[test]
    fn parses_swap_and_sleep_flag() {
        assert_eq!(
            parse_swapusage("total = 2048.00M  used = 512.00M  free = 1536.00M"),
            Some((512 * 1024 * 1024, 2048 * 1024 * 1024))
        );
        assert_eq!(parse_sleep_disabled(" SleepDisabled 1\n"), Some(true));
        assert_eq!(parse_sleep_disabled(" SleepDisabled 0\n"), Some(false));
        assert_eq!(parse_sleep_disabled(" standby 1\n"), None);
    }

    #[test]
    fn average_ignores_unavailable_sensors() {
        assert_eq!(average_valid([Some(40.0), None, Some(44.0)].into_iter()), Some(42.0));
        assert_eq!(average_valid([None, None].into_iter()), None);
    }

    #[test]
    #[ignore = "reads live host sensors"]
    fn host_snapshot_probe() {
        println!("{:?}", snapshot());
    }
}
