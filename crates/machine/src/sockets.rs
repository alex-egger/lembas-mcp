//! `/proc/net/tcp` and its siblings, and which process owns each socket.

use std::collections::{HashMap, HashSet};
use std::fs;

use serde::Serialize;

/// One socket.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Socket {
    pub protocol: String,
    pub local_address: String,
    pub local_port: u16,
    pub state: String,
    /// `None` when no process this user can see holds the socket.
    pub pid: Option<u32>,
    pub process: Option<String>,
}

/// One line of a `/proc/net` table, before an owner is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSocket {
    pub local_address: String,
    pub local_port: u16,
    pub state: String,
    pub inode: u64,
}

/// Parse one `/proc/net` table, skipping its header line.
pub fn parse(text: &str) -> Vec<RawSocket> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (address, port) = parse_address(fields.get(1)?)?;
            Some(RawSocket {
                local_address: address,
                local_port: port,
                state: state_name(fields.get(3)?),
                inode: fields.get(9)?.parse().ok()?,
            })
        })
        .collect()
}

/// Split a `HEXADDR:HEXPORT` field into a printable address and a port.
fn parse_address(field: &str) -> Option<(String, u16)> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    Some((format_address(address)?, port))
}

/// `/proc/net` writes each 32-bit group little-endian, so the bytes come out reversed.
fn format_address(hex: &str) -> Option<String> {
    if hex.len() == 8 {
        let value = u32::from_str_radix(hex, 16).ok()?;
        let [a, b, c, d] = value.to_le_bytes();
        return Some(format!("{a}.{b}.{c}.{d}"));
    }
    if hex.len() == 32 {
        let mut bytes = Vec::with_capacity(16);
        for chunk in hex.as_bytes().chunks(8) {
            let text = std::str::from_utf8(chunk).ok()?;
            let value = u32::from_str_radix(text, 16).ok()?;
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let groups: Vec<String> = bytes
            .chunks(2)
            .map(|pair| format!("{:02x}{:02x}", pair[0], pair[1]))
            .collect();
        return Some(groups.join(":"));
    }
    None
}

/// The kernel writes the socket state as a two-digit hex code.
fn state_name(code: &str) -> String {
    match code {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        "0C" => "NEW_SYN_RECV",
        other => other,
    }
    .to_string()
}

/// Map socket inodes to the process holding them, by reading every `/proc/<pid>/fd`.
///
/// This is the expensive part of the answer, which is why a caller can turn it off.
pub fn trace_owners(inodes: &HashSet<u64>) -> HashMap<u64, (u32, String)> {
    let mut owners = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return owners;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            let Some(text) = target.to_str() else {
                continue;
            };
            let Some(inode) = text
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|digits| digits.parse::<u64>().ok())
            else {
                continue;
            };
            if !inodes.contains(&inode) || owners.contains_key(&inode) {
                continue;
            }
            let name = fs::read_to_string(format!("/proc/{pid}/comm"))
                .map(|comm| comm.trim().to_string())
                .unwrap_or_default();
            owners.insert(inode, (pid, name));
        }
    }
    owners
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 3500007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000   974        0 15604 1 00000000b04bdc04 100 0 0 10 5
   1: 00000000:E115 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 35976 1 00000000c711093b 100 0 0 10 0
";

    #[test]
    fn reads_address_port_state_and_inode() {
        let sockets = parse(SAMPLE);
        assert_eq!(sockets.len(), 2);
        assert_eq!(sockets[0].local_address, "127.0.0.53");
        assert_eq!(sockets[0].local_port, 53);
        assert_eq!(sockets[0].state, "LISTEN");
        assert_eq!(sockets[0].inode, 15604);
    }

    #[test]
    fn reverses_the_little_endian_address() {
        let sockets = parse(SAMPLE);
        assert_eq!(sockets[1].local_address, "0.0.0.0");
        assert_eq!(sockets[1].local_port, 57621);
    }

    #[test]
    fn reads_an_ipv6_address() {
        let (address, port) =
            parse_address("00000000000000000000000001000000:1F90").expect("parses");
        assert_eq!(port, 8080);
        assert_eq!(address, "0000:0000:0000:0000:0000:0000:0000:0001");
    }

    #[test]
    fn reads_a_real_ipv6_link_local_address() {
        // Taken from a live /proc/net/udp6 row.
        let (address, port) =
            parse_address("000080fe000000004cb62cb5624ecaff:0222").expect("parses");
        assert_eq!(port, 546);
        assert_eq!(address, "fe80:0000:0000:0000:b52c:b64c:ffca:4e62");
    }

    #[test]
    fn skips_a_line_without_an_inode() {
        assert!(parse("  sl  local_address\n   0: 00000000:0050\n").is_empty());
    }

    #[test]
    fn names_the_states_it_knows_and_passes_the_rest_through() {
        assert_eq!(state_name("0A"), "LISTEN");
        assert_eq!(state_name("01"), "ESTABLISHED");
        assert_eq!(state_name("FF"), "FF");
    }
}
