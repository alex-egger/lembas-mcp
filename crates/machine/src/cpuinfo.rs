//! `/proc/cpuinfo`: what the processors are, rather than how busy they are.

use std::collections::HashSet;

use serde::Serialize;

/// What this machine's processors are.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CpuInfo {
    pub model_name: Option<String>,
    pub vendor: Option<String>,
    /// How many processors the kernel reports, which is threads when SMT is on.
    pub logical_cpus: u32,
    /// Distinct cores, worked out from the physical id and core id pairs.
    pub physical_cores: Option<u32>,
    /// Distinct physical packages.
    pub sockets: Option<u32>,
    /// The lowest clock speed the kernel reports across the processors right now. A live
    /// reading, not a rated minimum.
    pub mhz_min: Option<f64>,
    /// The highest clock speed the kernel reports across the processors right now.
    pub mhz_max: Option<f64>,
    pub cache_size: Option<String>,
    /// How many capability flags the kernel lists.
    pub flag_count: usize,
    /// The flags themselves, only when asked for, and capped.
    pub flags: Vec<String>,
    /// How many flags were left out.
    pub omitted_flags: usize,
}

/// Most flags an answer may carry. The full list runs to dozens and is rarely the point.
pub const MAX_FLAGS: usize = 32;

/// Parse `/proc/cpuinfo`, which repeats a block of `key : value` lines per processor.
pub fn parse(text: &str) -> CpuInfo {
    let mut logical_cpus = 0u32;
    let mut model_name = None;
    let mut vendor = None;
    let mut cache_size = None;
    let mut mhz_min: Option<f64> = None;
    let mut mhz_max: Option<f64> = None;
    let mut cores: HashSet<(String, String)> = HashSet::new();
    let mut packages: HashSet<String> = HashSet::new();
    let mut flags: Vec<String> = Vec::new();
    let mut physical_id = String::new();
    let mut core_id = String::new();

    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "processor" => {
                logical_cpus += 1;
                physical_id.clear();
                core_id.clear();
            }
            "model name" | "Processor" | "cpu model" => {
                if model_name.is_none() && !value.is_empty() {
                    model_name = Some(value.to_string());
                }
            }
            "vendor_id" | "CPU implementer" => {
                if vendor.is_none() && !value.is_empty() {
                    vendor = Some(value.to_string());
                }
            }
            "cache size" => {
                if cache_size.is_none() && !value.is_empty() {
                    cache_size = Some(value.to_string());
                }
            }
            "cpu MHz" | "clock" => {
                if let Ok(mhz) = value.parse::<f64>() {
                    mhz_min = Some(mhz_min.map_or(mhz, |low| low.min(mhz)));
                    mhz_max = Some(mhz_max.map_or(mhz, |high| high.max(mhz)));
                }
            }
            "physical id" => physical_id = value.to_string(),
            "core id" => core_id = value.to_string(),
            "flags" | "Features" if flags.is_empty() => {
                flags = value.split_whitespace().map(str::to_string).collect();
            }
            _ => {}
        }

        // The pair is only complete once both halves of a block have been seen.
        if !physical_id.is_empty() && !core_id.is_empty() {
            packages.insert(physical_id.clone());
            cores.insert((physical_id.clone(), core_id.clone()));
        }
    }

    let flag_count = flags.len();
    let omitted_flags = flag_count.saturating_sub(MAX_FLAGS);
    flags.truncate(MAX_FLAGS);

    CpuInfo {
        model_name,
        vendor,
        logical_cpus,
        physical_cores: (!cores.is_empty()).then_some(cores.len() as u32),
        sockets: (!packages.is_empty()).then_some(packages.len() as u32),
        mhz_min,
        mhz_max,
        cache_size,
        flag_count,
        flags,
        omitted_flags,
    }
}

/// Drop the flags from an answer, which is what a caller that did not ask for them wants.
pub fn without_flags(mut info: CpuInfo) -> CpuInfo {
    info.omitted_flags = info.flag_count;
    info.flags.clear();
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "processor\t: 0
vendor_id\t: AuthenticAMD
cpu family\t: 25
model name\t: AMD Ryzen 9 5950X 16-Core Processor
cpu MHz\t\t: 3400.000
cache size\t: 512 KB
physical id\t: 0
core id\t\t: 0
cpu cores\t: 16
flags\t\t: fpu vme de pse tsc msr

processor\t: 1
vendor_id\t: AuthenticAMD
model name\t: AMD Ryzen 9 5950X 16-Core Processor
cpu MHz\t\t: 3700.000
cache size\t: 512 KB
physical id\t: 0
core id\t\t: 1
flags\t\t: fpu vme de pse tsc msr
";

    #[test]
    fn counts_processors_and_cores() {
        let info = parse(SAMPLE);
        assert_eq!(info.logical_cpus, 2);
        assert_eq!(info.physical_cores, Some(2));
        assert_eq!(info.sockets, Some(1));
    }

    #[test]
    fn reads_the_model_once() {
        let info = parse(SAMPLE);
        assert_eq!(
            info.model_name.as_deref(),
            Some("AMD Ryzen 9 5950X 16-Core Processor")
        );
        assert_eq!(info.vendor.as_deref(), Some("AuthenticAMD"));
        assert_eq!(info.cache_size.as_deref(), Some("512 KB"));
    }

    #[test]
    fn keeps_the_clock_range() {
        let info = parse(SAMPLE);
        assert_eq!(info.mhz_min, Some(3400.0));
        assert_eq!(info.mhz_max, Some(3700.0));
    }

    #[test]
    fn counts_flags_and_keeps_them() {
        let info = parse(SAMPLE);
        assert_eq!(info.flag_count, 6);
        assert_eq!(info.flags.len(), 6);
        assert_eq!(info.omitted_flags, 0);
    }

    #[test]
    fn dropping_flags_reports_how_many_went() {
        let info = without_flags(parse(SAMPLE));
        assert!(info.flags.is_empty());
        assert_eq!(info.flag_count, 6);
        assert_eq!(info.omitted_flags, 6);
    }

    #[test]
    fn caps_a_long_flag_list() {
        let flags: Vec<String> = (0..80).map(|i| format!("flag{i}")).collect();
        let text = format!("processor\t: 0\nflags\t\t: {}\n", flags.join(" "));
        let info = parse(&text);
        assert_eq!(info.flag_count, 80);
        assert_eq!(info.flags.len(), MAX_FLAGS);
        assert_eq!(info.omitted_flags, 80 - MAX_FLAGS);
    }

    #[test]
    fn survives_an_empty_file() {
        let info = parse("");
        assert_eq!(info.logical_cpus, 0);
        assert_eq!(info.physical_cores, None);
        assert!(info.flags.is_empty());
    }
}
