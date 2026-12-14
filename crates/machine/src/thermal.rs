//! What the thermal sensors say, hottest first.
//!
//! Two trees report temperature and neither is complete: `/sys/class/thermal` holds the
//! zones the firmware declared and `/sys/class/hwmon` holds the sensors the drivers
//! registered. The same sensor often appears in both under different names, so a row
//! says which tree it came from rather than quietly merging the two.
//!
//! A driver with no threshold to report writes a figure that is not a temperature: the
//! NVMe driver leaves the top of a sixteen-bit Kelvin field behind, and others leave
//! absolute zero. Those are read as no threshold at all rather than as a number a
//! machine acts at, and a sensor whose reading is one of them is counted as unreadable
//! rather than reported as a temperature nothing could have measured.

use std::fs;
use std::path::Path;

use serde::Serialize;

/// Millidegrees, which is what both trees write.
const MILLI: f64 = 1000.0;
/// Absolute zero rounded to the nearest degree, which is what a driver writes when a
/// sensor has no figure to report.
const ABSOLUTE_ZERO: f64 = -273.0;
/// The top of a sixteen-bit Kelvin field, which is what the NVMe driver leaves behind
/// for a sensor the drive says nothing about.
const KELVIN_CEILING: f64 = 65_261.85;

/// One sensor or zone.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ThermalZone {
    /// The kernel's name for it, such as `thermal_zone0` or `hwmon4/temp1`.
    pub name: String,
    /// What it measures, where the firmware says, such as `x86_pkg_temp`.
    pub kind: Option<String>,
    /// Degrees Celsius.
    pub celsius: f64,
    /// The lowest trip point the firmware or driver declares, leaving out the one where
    /// it shuts down. Null when it declares none.
    pub trip_celsius: Option<f64>,
}

/// The answer to `thermal`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Thermal {
    /// Hottest first.
    pub zones: Vec<ThermalZone>,
    /// How many sensors could not be read, or read back a figure that is not a
    /// temperature. A sensor that is there and has no reading does not read as a
    /// machine with no such sensor.
    pub unreadable: usize,
    /// How many zones were left out to keep the answer small.
    pub omitted: usize,
}

/// A millidegree figure, as Celsius.
fn parse_milli(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().map(|milli| milli / MILLI)
}

/// A figure a sysfs file holds in millidegrees, as Celsius.
fn celsius(path: &Path) -> Option<f64> {
    parse_milli(&fs::read_to_string(path).ok()?)
}

/// A file's text, trimmed, when it holds anything.
fn text(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Whether a figure is a temperature rather than a field with no value in it.
///
/// Both ends are what a driver writes when it has nothing to report: absolute zero, and
/// the top of a sixteen-bit Kelvin field. Neither is a temperature anything can act on,
/// so neither is a reading and neither is a threshold. A driver with some other way of
/// saying nothing is still reported, because guessing at one is worse than saying which
/// rule was applied.
fn is_a_temperature(celsius: f64) -> bool {
    celsius > ABSOLUTE_ZERO && celsius < KELVIN_CEILING
}

/// A thermal zone's threshold: the lowest trip point that is not the one where it shuts
/// down. A zone that declares only a critical point has no threshold to report.
fn zone_trip(dir: &Path) -> Option<f64> {
    let mut lowest: Option<f64> = None;
    for index in 0..16 {
        let Some(kind) = text(&dir.join(format!("trip_point_{index}_type"))) else {
            break;
        };
        if kind == "critical" {
            continue;
        }
        let Some(value) = celsius(&dir.join(format!("trip_point_{index}_temp")))
            .filter(|value| is_a_temperature(*value))
        else {
            continue;
        };
        lowest = Some(lowest.map_or(value, |current| current.min(value)));
    }
    lowest
}

/// Every zone `/sys/class/thermal` declares, and how many could not be read.
fn zones() -> (Vec<ThermalZone>, usize) {
    let Ok(entries) = fs::read_dir("/sys/class/thermal") else {
        return (Vec::new(), 0);
    };
    let mut out = Vec::new();
    let mut unreadable = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("thermal_zone") {
            continue;
        }
        let dir = entry.path();
        let Some(celsius) = celsius(&dir.join("temp")).filter(|value| is_a_temperature(*value))
        else {
            unreadable += 1;
            continue;
        };
        out.push(ThermalZone {
            name,
            kind: text(&dir.join("type")),
            celsius,
            trip_celsius: zone_trip(&dir),
        });
    }
    (out, unreadable)
}

/// Every temperature `/sys/class/hwmon` reports, and how many could not be read.
fn sensors() -> (Vec<ThermalZone>, usize) {
    let Ok(entries) = fs::read_dir("/sys/class/hwmon") else {
        return (Vec::new(), 0);
    };
    let mut out = Vec::new();
    let mut unreadable = 0;
    for entry in entries.flatten() {
        let dir = entry.path();
        let driver = text(&dir.join("name"));
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let Some(index) = name
                .strip_prefix("temp")
                .and_then(|rest| rest.strip_suffix("_input"))
                .filter(|index| !index.is_empty() && index.chars().all(|c| c.is_ascii_digit()))
            else {
                continue;
            };
            let Some(value) = celsius(&file.path()).filter(|value| is_a_temperature(*value)) else {
                unreadable += 1;
                continue;
            };
            // A sensor's label is what it measures, where the driver says: the difference
            // between `nvme` and `nvme Composite` is the difference between a drive and a
            // figure on it.
            let label = text(&dir.join(format!("temp{index}_label")));
            let kind = match (driver.as_deref(), label.as_deref()) {
                (Some(driver), Some(label)) => Some(format!("{driver} {label}")),
                (Some(driver), None) => Some(driver.to_string()),
                (None, Some(label)) => Some(label.to_string()),
                (None, None) => None,
            };
            out.push(ThermalZone {
                name: format!("{}/temp{index}", entry.file_name().to_string_lossy()),
                kind,
                celsius: value,
                trip_celsius: celsius(&dir.join(format!("temp{index}_max")))
                    .filter(|value| is_a_temperature(*value)),
            });
        }
    }
    (out, unreadable)
}

/// Every temperature this machine reports, hottest first.
pub fn read() -> Thermal {
    let (mut zones, mut unreadable) = zones();
    let (sensors, sensors_unreadable) = sensors();
    zones.extend(sensors);
    unreadable += sensors_unreadable;
    zones.sort_by(|a, b| b.celsius.total_cmp(&a.celsius));
    Thermal {
        zones,
        unreadable,
        omitted: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_millidegrees_as_celsius() {
        assert_eq!(parse_milli("61800\n"), Some(61.8));
        assert_eq!(parse_milli("  -5000 "), Some(-5.0));
        assert_eq!(parse_milli("nonsense"), None);
    }

    #[test]
    fn tells_a_temperature_from_a_field_with_no_value_in_it() {
        // What a driver writes when it has nothing to report, at both ends.
        assert!(!is_a_temperature(-273.0));
        assert!(!is_a_temperature(-273.15));
        assert!(!is_a_temperature(65_261.85));
        // And what a sensor could really have measured.
        assert!(is_a_temperature(-40.0));
        assert!(is_a_temperature(0.0));
        assert!(is_a_temperature(105.0));
    }

    #[test]
    fn lists_the_hottest_zone_first() {
        let zones = read().zones;
        assert!(
            zones
                .windows(2)
                .all(|pair| pair[0].celsius >= pair[1].celsius),
            "the answer is sorted hottest first"
        );
    }

    #[test]
    fn every_zone_read_from_this_machine_is_a_temperature() {
        for zone in read().zones {
            assert!(!zone.name.is_empty());
            assert!(zone.celsius.is_finite());
            assert!(
                is_a_temperature(zone.celsius),
                "{} reported {} which no sensor could have measured",
                zone.name,
                zone.celsius
            );
            assert!(
                zone.trip_celsius.is_none_or(is_a_temperature),
                "a threshold that is there is a temperature"
            );
        }
    }
}
