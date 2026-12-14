//! `/proc/pressure`: how much of the time work was stalled waiting for a resource.
//!
//! A machine can look idle and still be slow, because the processors are not busy: the
//! work is waiting on memory, or on a disk, or on an interrupt. Pressure is the figure
//! that says so, and it is the difference between "nothing is running" and "everything
//! is waiting". No one-liner gives it in three lines.

use std::fs;

use serde::Serialize;

/// The resources `/proc/pressure` reports on. `irq` exists only on newer kernels.
const RESOURCES: &[&str] = &["cpu", "memory", "io", "irq"];

/// One resource's stall figures, as `/proc/pressure/<resource>` reports them.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Stall {
    /// `cpu`, `memory`, `io` or `irq`.
    pub resource: String,
    /// Share of the last ten seconds in which at least one task was stalled. Absent for
    /// interrupts, which stall everything or nothing and so report only `full`.
    pub some_avg10: Option<f64>,
    /// The same over the last minute.
    pub some_avg60: Option<f64>,
    /// Share of the last ten seconds in which every task was stalled. Absent for the CPU
    /// on kernels that do not report it, rather than reported as a zero.
    pub full_avg10: Option<f64>,
}

/// Parse one `/proc/pressure/<resource>` file.
///
/// `None` when the file carries no stall figure at all, which means it was not what it
/// claims to be rather than that nothing was stalled. A resource that reports only one
/// of the two lines keeps the one it has: the kernel writes no `some` line for
/// interrupts, and no `full` line for the CPU on some versions.
pub fn parse(resource: &str, text: &str) -> Option<Stall> {
    let mut some10 = None;
    let mut some60 = None;
    let mut full10 = None;

    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(kind) = fields.next() else {
            continue;
        };
        let mut avg10 = None;
        let mut avg60 = None;
        for field in fields {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            match key {
                "avg10" => avg10 = value.parse::<f64>().ok(),
                "avg60" => avg60 = value.parse::<f64>().ok(),
                _ => {}
            }
        }
        match kind {
            "some" => {
                some10 = avg10;
                some60 = avg60;
            }
            "full" => full10 = avg10,
            _ => {}
        }
    }

    (some10.is_some() || some60.is_some() || full10.is_some()).then(|| Stall {
        resource: resource.to_string(),
        some_avg10: some10,
        some_avg60: some60,
        full_avg10: full10,
    })
}

/// Read every resource the kernel reports.
///
/// `None` when `/proc/pressure` cannot be read at all, which is a kernel built without
/// pressure stall information rather than a machine under no pressure. An empty list
/// would say the second thing, so it is not what an unreadable directory returns.
pub fn read_all() -> Option<Vec<Stall>> {
    let mut stalls = Vec::new();
    let mut readable = false;
    for resource in RESOURCES {
        let Ok(text) = fs::read_to_string(format!("/proc/pressure/{resource}")) else {
            continue;
        };
        readable = true;
        if let Some(stall) = parse(resource, &text) {
            stalls.push(stall);
        }
    }
    readable.then_some(stalls)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CPU: &str = "some avg10=0.03 avg60=0.29 avg300=1.28 total=251442498\n";
    const MEMORY: &str = "some avg10=0.00 avg60=0.00 avg300=0.00 total=2909898\n\
full avg10=1.50 avg60=0.75 avg300=0.25 total=2441860\n";

    const IRQ: &str = "full avg10=0.54 avg60=0.58 avg300=0.34 total=257869994\n";

    #[test]
    fn reads_the_some_line() {
        let stall = parse("cpu", CPU).expect("parses");
        assert_eq!(stall.resource, "cpu");
        assert_eq!(stall.some_avg10, Some(0.03));
        assert_eq!(stall.some_avg60, Some(0.29));
    }

    #[test]
    fn keeps_a_full_line_when_the_kernel_reports_one() {
        let stall = parse("memory", MEMORY).expect("parses");
        assert_eq!(stall.full_avg10, Some(1.5));
    }

    #[test]
    fn leaves_full_absent_rather_than_zero() {
        // The kernel reports no full line for the CPU on some versions, and a zero would
        // read as "nothing was fully stalled" rather than "the kernel did not say".
        let stall = parse("cpu", CPU).expect("parses");
        assert_eq!(stall.full_avg10, None);
    }

    #[test]
    fn reads_a_resource_that_reports_only_full() {
        // Interrupts stall everything or nothing, so the kernel writes no some line for
        // them. Dropping the resource would leave the answer quietly one short.
        let stall = parse("irq", IRQ).expect("parses");
        assert_eq!(stall.some_avg10, None);
        assert_eq!(stall.some_avg60, None);
        assert_eq!(stall.full_avg10, Some(0.54));
    }

    #[test]
    fn ignores_a_field_it_does_not_know() {
        let stall =
            parse("io", "some avg10=0.34 avg60=0.22 avg300=0.62 total=1\n").expect("parses");
        assert_eq!(stall.some_avg10, Some(0.34));
    }

    #[test]
    fn refuses_a_file_with_no_stall_figure_in_it() {
        assert!(parse("cpu", "").is_none());
        assert!(parse("cpu", "nonsense\n").is_none());
        assert!(parse("cpu", "some total=12345\n").is_none());
    }

    #[test]
    fn keeps_the_figures_it_could_read() {
        let stall = parse("cpu", "some avg10=nope avg60=0.29\n").expect("parses");
        assert_eq!(stall.some_avg10, None);
        assert_eq!(stall.some_avg60, Some(0.29));
    }
}
