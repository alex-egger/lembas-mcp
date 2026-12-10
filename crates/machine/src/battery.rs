//! `/sys/class/power_supply`: what the batteries are doing and how they have aged.

use std::collections::HashMap;
use std::fs;

use serde::Serialize;

/// One battery.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Battery {
    /// The kernel's name for it, such as `BAT0`.
    pub name: String,
    pub status: Option<String>,
    /// Charge as the kernel reports it, as a percentage.
    pub capacity_pct: Option<f64>,
    /// What the kernel says about the battery's condition, where it says anything.
    pub health: Option<String>,
    /// How much of the original capacity is left, as a percentage. Worked out from the
    /// full and design-full figures, which is the number that actually means "health".
    pub health_pct: Option<f64>,
    pub cycle_count: Option<u64>,
    /// In the unit named by `unit`, which is microwatt-hours or microamp-hours.
    pub energy_now: Option<u64>,
    pub energy_full: Option<u64>,
    pub energy_full_design: Option<u64>,
    pub unit: Option<String>,
    /// Microvolts.
    pub voltage_now: Option<u64>,
    pub technology: Option<String>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
}

/// The fields this module reads. Anything else in the directory is ignored.
const FIELDS: &[&str] = &[
    "status",
    "capacity",
    "health",
    "cycle_count",
    "energy_now",
    "energy_full",
    "energy_full_design",
    "charge_now",
    "charge_full",
    "charge_full_design",
    "voltage_now",
    "technology",
    "manufacturer",
    "model_name",
];

/// How many entries `/sys/class/power_supply` holds, batteries or not.
///
/// `None` when the directory cannot be read, which is what keeps an empty answer honest:
/// it means there is no battery, not that the answer is missing.
pub fn count_supplies() -> Option<usize> {
    let entries = fs::read_dir("/sys/class/power_supply").ok()?;
    Some(entries.flatten().count())
}

/// Whether a power supply's `type` file names a battery. Mains adapters and USB-C
/// sources sit in the same directory and are not batteries.
fn is_battery(kind: &str) -> bool {
    kind.trim() == "Battery"
}

/// One decimal place. The figure is read rather than computed against, and a full float
/// is seventeen bytes of noise.
fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Build a battery from the fields already read, so the arithmetic can be tested.
pub fn from_fields(name: &str, fields: &HashMap<String, String>) -> Battery {
    let number = |key: &str| fields.get(key).and_then(|v| v.trim().parse::<u64>().ok());
    let text = |key: &str| {
        fields
            .get(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };

    // Older kernels report charge in microamp-hours, newer ones energy in
    // microwatt-hours. Prefer energy, and say which one the numbers are in. The choice
    // turns on whichever figures the kernel actually publishes: a driver that reports a
    // full and a design capacity but no current charge still has a health figure in it.
    let uses_energy = number("energy_now").is_some() || number("energy_full").is_some();
    let (now, full, design, unit) = if uses_energy {
        (
            number("energy_now"),
            number("energy_full"),
            number("energy_full_design"),
            Some("uWh".to_string()),
        )
    } else {
        let has_charge = number("charge_now").is_some() || number("charge_full").is_some();
        (
            number("charge_now"),
            number("charge_full"),
            number("charge_full_design"),
            if has_charge {
                Some("uAh".to_string())
            } else {
                None
            },
        )
    };

    let health_pct = match (full, design) {
        (Some(full), Some(design)) if design > 0 => {
            Some(round1(100.0 * full as f64 / design as f64))
        }
        _ => None,
    };

    Battery {
        name: name.to_string(),
        status: text("status"),
        capacity_pct: fields
            .get("capacity")
            .and_then(|v| v.trim().parse::<f64>().ok()),
        health: text("health"),
        health_pct,
        cycle_count: number("cycle_count"),
        energy_now: now,
        energy_full: full,
        energy_full_design: design,
        unit,
        voltage_now: number("voltage_now"),
        technology: text("technology"),
        manufacturer: text("manufacturer"),
        model: text("model_name"),
    }
}

/// Read every battery the kernel exposes. An empty answer means there are none, which is
/// the normal case on a desktop.
pub fn read_all() -> Vec<Battery> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/power_supply") else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let kind = fs::read_to_string(path.join("type")).unwrap_or_default();
        if !is_battery(&kind) {
            continue;
        }
        let mut fields = HashMap::new();
        for field in FIELDS {
            if let Ok(value) = fs::read_to_string(path.join(field)) {
                fields.insert((*field).to_string(), value);
            }
        }
        out.push(from_fields(&name, &fields));
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn reads_an_energy_reporting_battery() {
        let b = from_fields(
            "BAT0",
            &fields(&[
                (
                    "status",
                    "Discharging
",
                ),
                (
                    "capacity", "87
",
                ),
                (
                    "health", "Good
",
                ),
                (
                    "cycle_count",
                    "212
",
                ),
                (
                    "energy_now",
                    "45000000
",
                ),
                (
                    "energy_full",
                    "50000000
",
                ),
                (
                    "energy_full_design",
                    "60000000
",
                ),
                (
                    "voltage_now",
                    "11400000
",
                ),
                (
                    "technology",
                    "Li-poly
",
                ),
                (
                    "manufacturer",
                    "Acme
",
                ),
                (
                    "model_name",
                    "AB-1234
",
                ),
            ]),
        );
        assert_eq!(b.name, "BAT0");
        assert_eq!(b.status.as_deref(), Some("Discharging"));
        assert_eq!(b.capacity_pct, Some(87.0));
        assert_eq!(b.cycle_count, Some(212));
        assert_eq!(b.unit.as_deref(), Some("uWh"));
        assert_eq!(b.voltage_now, Some(11_400_000));
        assert_eq!(b.model.as_deref(), Some("AB-1234"));
    }

    #[test]
    fn computes_health_from_full_against_design() {
        let b = from_fields(
            "BAT0",
            &fields(&[
                ("energy_full", "50000000"),
                ("energy_full_design", "60000000"),
            ]),
        );
        let health = b.health_pct.expect("computable");
        assert!((health - 83.3).abs() < 1e-9);
    }

    #[test]
    fn falls_back_to_charge_when_energy_is_absent() {
        let b = from_fields(
            "BAT0",
            &fields(&[
                ("charge_now", "4000000"),
                ("charge_full", "5000000"),
                ("charge_full_design", "5200000"),
            ]),
        );
        assert_eq!(b.unit.as_deref(), Some("uAh"));
        assert_eq!(b.energy_now, Some(4_000_000));
        let health = b.health_pct.expect("computable");
        assert!((health - 96.2).abs() < 1e-9);
    }

    #[test]
    fn reports_no_unit_when_there_is_nothing_to_report() {
        let b = from_fields("BAT0", &fields(&[("status", "Full")]));
        assert_eq!(b.unit, None);
        assert_eq!(b.health_pct, None);
        assert_eq!(b.energy_full, None);
    }

    #[test]
    fn treats_an_empty_field_as_absent() {
        let b = from_fields("BAT0", &fields(&[("manufacturer", "  \n")]));
        assert_eq!(b.manufacturer, None);
    }

    #[test]
    fn recognises_a_battery_by_its_type() {
        assert!(is_battery("Battery\n"));
        assert!(!is_battery("Mains\n"));
        assert!(!is_battery("USB\n"));
        assert!(!is_battery(""));
    }

    #[test]
    fn ignores_a_zero_design_capacity() {
        let b = from_fields(
            "BAT0",
            &fields(&[("energy_full", "100"), ("energy_full_design", "0")]),
        );
        assert_eq!(b.health_pct, None);
    }
}
