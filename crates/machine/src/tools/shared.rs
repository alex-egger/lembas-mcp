//! What every tool shares: the ceilings an answer is held to, and the two helpers that
//! measure a row and round a percentage.

use serde::Serialize;

/// Most bytes the rows of one answer may serialize to.
///
/// Every tool that returns rows keeps this and its own row ceiling. The fields around the
/// rows are bounded and small, so the answer as a whole stays close to this.
pub(crate) const MAX_BYTES: usize = 2_000;

/// Most filesystems a `disk` answer may carry.
pub(crate) const MAX_MOUNTS: usize = 20;

/// Most sockets a `sockets` answer may carry.
pub(crate) const MAX_SOCKETS: usize = 40;

/// Most processors a `cpu_usage` answer may list separately.
pub(crate) const MAX_CPU_ROWS: usize = 32;

/// Most resources a `pressure` answer may carry. The kernel reports four at most, so
/// this is here for the byte ceiling to have a row ceiling beside it rather than to bind.
pub(crate) const MAX_STALLS: usize = 8;

/// Most block devices a `disk_io` answer may carry.
pub(crate) const MAX_DEVICES: usize = 16;

/// Most sensors a `thermal` answer may carry.
pub(crate) const MAX_ZONES: usize = 24;

/// Most interfaces a `netdev` answer may carry.
pub(crate) const MAX_INTERFACES: usize = 16;

/// What one row costs in bytes once serialized, which is what the byte ceiling counts.
/// A row that cannot be measured is treated as one that cannot fit, so it is dropped
/// rather than emitted at a size nobody knows.
pub(crate) fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// One decimal place is what a percentage needs to be read, and a third of the bytes of
/// a full float.
pub(crate) fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_a_share_to_one_decimal() {
        assert_eq!(round1(50.481_927_710_843_37), 50.5);
        assert_eq!(round1(83.333_333_333_333_33), 83.3);
        assert_eq!(round1(0.0), 0.0);
        assert_eq!(round1(100.0), 100.0);
    }
}
