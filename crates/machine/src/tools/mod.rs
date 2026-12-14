//! One file per tool: its arguments, its answer, its handler and its tests.
//!
//! A reader module parses what the kernel publishes. A tool module shapes what the
//! readers return into an answer and speaks MCP, so the argument struct, the answer
//! struct, the handler and the router they are collected into all live together.
//! Adding a tool is one new file here and one line below.

pub mod batteries;
pub mod cgroup;
pub mod changed;
pub mod context;
pub mod cpu_info;
pub mod cpu_usage;
pub mod disk;
pub mod disk_io;
pub mod du;
pub mod health;
pub mod holders;
pub mod load;
pub mod machine_info;
pub mod memory;
pub mod netdev;
pub mod pressure;
pub mod process;
pub mod sockets;
pub mod thermal;
pub mod top_processes;

pub(crate) mod shared;
