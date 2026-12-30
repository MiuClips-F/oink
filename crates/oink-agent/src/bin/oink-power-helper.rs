//! Oink-owned privileged power helper.
//!
//! This is an independent implementation of the small privileged surface
//! exposed by Status Trio's PowerHelper: Low Power Mode, High Power Mode and
//! `SleepDisabled`.  The helper never accepts arbitrary shell text; it only
//! maps a closed set of verbs to absolute `/usr/bin/pmset` arguments.  It is
//! intended to be launched by `osascript ... with administrator privileges`
//! (or directly as root), so no long-lived root daemon is required.

use std::process::{Command, ExitCode};

const PMSET: &str = "/usr/bin/pmset";
const SW_VERS: &str = "/usr/bin/sw_vers";

#[derive(Debug, PartialEq, Eq)]
struct Invocation {
    arguments: Vec<String>,
}

fn bool_value(text: &str) -> Result<bool, String> {
    match text {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!("expected 0 or 1, got {text:?}")),
    }
}

fn os_major_version() -> Option<u32> {
    let output = Command::new(SW_VERS).arg("-productVersion").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.trim().split('.').next()?.parse().ok()
}

fn pmset_capabilities() -> Result<String, String> {
    let output = Command::new(PMSET)
        .args(["-g", "cap"])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "pmset capabilities failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn invocation(arguments: &[String], os_major: u32) -> Result<Invocation, String> {
    let verb = arguments
        .first()
        .map(String::as_str)
        .ok_or_else(|| "missing power helper verb".to_owned())?;
    let value = arguments
        .get(1)
        .map(String::as_str)
        .ok_or_else(|| "missing power helper value".to_owned())?;
    if arguments.len() != 2 {
        return Err("power helper accepts exactly one verb and one 0/1 value".to_owned());
    }
    let enabled = bool_value(value)?;
    let pmset_arguments = match verb {
        "set-low-power" => vec![
            "-a".to_owned(),
            "lowpowermode".to_owned(),
            u8::from(enabled).to_string(),
        ],
        "set-high-power" => {
            // Status Trio's HighPowerModeCommand switches to the unified
            // `powermode` key on macOS 26 and newer: 2 = high, 0 = automatic.
            // Older systems use the per-mode `highpowermode` boolean.
            if os_major >= 26 {
                vec![
                    "-a".to_owned(),
                    "powermode".to_owned(),
                    if enabled { "2" } else { "0" }.to_owned(),
                ]
            } else {
                vec![
                    "-a".to_owned(),
                    "highpowermode".to_owned(),
                    u8::from(enabled).to_string(),
                ]
            }
        }
        "set-sleep-disabled" => vec![
            "-a".to_owned(),
            "disablesleep".to_owned(),
            u8::from(enabled).to_string(),
        ],
        _ => return Err(format!("unknown power helper verb: {verb}")),
    };
    Ok(Invocation {
        arguments: pmset_arguments,
    })
}

fn supports_high_power(os_major: u32, capabilities: &str) -> bool {
    let unified = capabilities.lines().any(|line| line.trim() == "powermode");
    let legacy = capabilities.lines().any(|line| line.trim() == "highpowermode");
    if os_major >= 26 { unified } else { legacy }
}

fn run(invocation: &Invocation) -> Result<(), String> {
    let output = Command::new(PMSET)
        .args(&invocation.arguments)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!("pmset {} failed: {detail}", invocation.arguments.join(" ")))
}

fn main() -> ExitCode {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments == ["--self-test"] {
        println!("oink-power-helper protocol=1");
        return ExitCode::SUCCESS;
    }
    // SAFETY: `geteuid` has no preconditions and does not modify memory.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("oink-power-helper must run as root (use Oink's system control button or sudo)");
        return ExitCode::from(2);
    }
    let os_major = os_major_version().unwrap_or(0);
    let invocation = match invocation(&arguments, os_major) {
        Ok(invocation) => invocation,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    if arguments[0] == "set-high-power" || arguments[0] == "set-low-power" {
        match pmset_capabilities() {
            Ok(capabilities) if arguments[0] == "set-high-power" && !supports_high_power(os_major, &capabilities) => {
                eprintln!("High Power Mode is not supported by this Mac");
                return ExitCode::from(3);
            }
            Ok(capabilities)
                if arguments[0] == "set-low-power"
                    && !capabilities.lines().any(|line| line.trim() == "lowpowermode") =>
            {
                eprintln!("Low Power Mode is not supported by this Mac");
                return ExitCode::from(3);
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("{error}");
                return ExitCode::from(3);
            }
        }
    }
    match run(&invocation) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn builds_low_power_and_sleep_arguments() {
        assert_eq!(
            invocation(&args(&["set-low-power", "1"]), 27).unwrap().arguments,
            vec!["-a", "lowpowermode", "1"]
        );
        assert_eq!(
            invocation(&args(&["set-sleep-disabled", "0"]), 27).unwrap().arguments,
            vec!["-a", "disablesleep", "0"]
        );
    }

    #[test]
    fn uses_unified_power_mode_key_on_macos_26_and_newer() {
        assert_eq!(
            invocation(&args(&["set-high-power", "1"]), 27).unwrap().arguments,
            vec!["-a", "powermode", "2"]
        );
        assert_eq!(
            invocation(&args(&["set-high-power", "0"]), 27).unwrap().arguments,
            vec!["-a", "powermode", "0"]
        );
        assert_eq!(
            invocation(&args(&["set-high-power", "1"]), 25).unwrap().arguments,
            vec!["-a", "highpowermode", "1"]
        );
    }

    #[test]
    fn rejects_untrusted_values_and_verbs() {
        assert!(invocation(&args(&["set-low-power", "1; rm -rf /"]), 27).is_err());
        assert!(invocation(&args(&["run", "1"]), 27).is_err());
        assert!(invocation(&args(&["set-low-power"]), 27).is_err());
    }

    #[test]
    fn capability_check_requires_matching_mode_key() {
        assert!(!supports_high_power(27, "Capabilities for AC Power:\n lowpowermode\n"));
        assert!(supports_high_power(27, "Capabilities for AC Power:\n powermode\n"));
        assert!(!supports_high_power(27, "Capabilities for AC Power:\n highpowermode\n"));
        assert!(supports_high_power(25, "Capabilities for AC Power:\n highpowermode\n"));
    }
}
