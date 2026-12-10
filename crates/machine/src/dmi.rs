//! `/sys/devices/virtual/dmi/id`: what the firmware says this machine is.
//!
//! Serial numbers and UUIDs are deliberately never read. They identify a machine rather
//! than describe it, and a tool that hands them to a model is a tool that leaks them.

use std::collections::HashMap;
use std::fs;

use serde::Serialize;

/// What the firmware says about this machine.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Dmi {
    pub sys_vendor: Option<String>,
    pub product_name: Option<String>,
    pub product_family: Option<String>,
    pub product_version: Option<String>,
    pub board_name: Option<String>,
    pub board_vendor: Option<String>,
    /// The chassis type, as a name where the code is one we know.
    pub chassis: Option<String>,
    pub bios_vendor: Option<String>,
    pub bios_version: Option<String>,
    pub bios_date: Option<String>,
}

/// The fields this module reads. Note what is missing: no serial, no UUID.
const FIELDS: &[&str] = &[
    "sys_vendor",
    "product_name",
    "product_family",
    "product_version",
    "board_name",
    "board_vendor",
    "chassis_type",
    "bios_vendor",
    "bios_version",
    "bios_date",
];

/// Build the answer from fields already read, so the mapping can be tested.
pub fn from_fields(fields: &HashMap<String, String>) -> Dmi {
    let text = |key: &str| {
        fields
            .get(key)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    Dmi {
        sys_vendor: text("sys_vendor"),
        product_name: text("product_name"),
        product_family: text("product_family"),
        product_version: text("product_version"),
        board_name: text("board_name"),
        board_vendor: text("board_vendor"),
        chassis: text("chassis_type").map(|code| chassis_name(&code)),
        bios_vendor: text("bios_vendor"),
        bios_version: text("bios_version"),
        bios_date: text("bios_date"),
    }
}

/// Read what the firmware exposes. Every field is optional: a container or a stripped
/// down virtual machine may expose none of them.
pub fn read() -> Dmi {
    let mut fields = HashMap::new();
    for field in FIELDS {
        if let Ok(value) = fs::read_to_string(format!("/sys/devices/virtual/dmi/id/{field}")) {
            fields.insert((*field).to_string(), value);
        }
    }
    from_fields(&fields)
}

/// The SMBIOS chassis type, as a name.
pub fn chassis_name(code: &str) -> String {
    let name = match code.trim() {
        "1" => "Other",
        "2" => "Unknown",
        "3" => "Desktop",
        "4" => "Low profile desktop",
        "5" => "Pizza box",
        "6" => "Mini tower",
        "7" => "Tower",
        "8" => "Portable",
        "9" => "Laptop",
        "10" => "Notebook",
        "11" => "Hand held",
        "13" => "All in one",
        "14" => "Sub notebook",
        "17" => "Main server chassis",
        "23" => "Rack mount chassis",
        "24" => "Sealed case PC",
        "30" => "Tablet",
        "31" => "Convertible",
        "32" => "Detachable",
        "34" => "Embedded PC",
        "35" => "Mini PC",
        "36" => "Stick PC",
        other => return format!("Unknown ({other})"),
    };
    name.to_string()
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
    fn reads_the_fields_it_is_given() {
        let dmi = from_fields(&fields(&[
            ("sys_vendor", "Acme\n"),
            ("product_name", "Workstation 9000\n"),
            ("board_name", "AB-1\n"),
            ("bios_vendor", "Acme BIOS\n"),
            ("bios_version", "1.4.2\n"),
        ]));
        assert_eq!(dmi.sys_vendor.as_deref(), Some("Acme"));
        assert_eq!(dmi.product_name.as_deref(), Some("Workstation 9000"));
        assert_eq!(dmi.bios_version.as_deref(), Some("1.4.2"));
    }

    #[test]
    fn maps_a_known_chassis_type() {
        let dmi = from_fields(&fields(&[("chassis_type", "10\n")]));
        assert_eq!(dmi.chassis.as_deref(), Some("Notebook"));
    }

    #[test]
    fn keeps_an_unknown_chassis_code_visible() {
        assert_eq!(chassis_name("99"), "Unknown (99)");
    }

    #[test]
    fn treats_an_empty_field_as_absent() {
        let dmi = from_fields(&fields(&[("product_family", "   \n")]));
        assert_eq!(dmi.product_family, None);
    }

    #[test]
    fn never_looks_for_an_identifier() {
        for field in FIELDS {
            assert!(
                !field.contains("serial") && !field.contains("uuid"),
                "{field} would identify the machine"
            );
        }
    }
}
