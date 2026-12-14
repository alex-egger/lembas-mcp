//! What this machine is doing, in as few bytes as the question allows.
//!
//! Everything here is read straight from `/proc`, `/proc/net` and `/sys`. There is no
//! shell, no subprocess and no parsing of another program's output, so there is no command
//! to inject into and no output to be surprised by. Every tool is read-only and says so.
//!
//! Results are typed rather than text. A tool returns a struct, rmcp derives its JSON
//! Schema, and the host can read the shape of the answer before it asks for one.
//!
//! Read-only is enforced rather than promised. This crate forbids `unsafe`, and
//! `tests/read_only.rs` fails if a line appears that would spawn a process, write a file
//! or open a socket.

#![forbid(unsafe_code)]

pub mod battery;
pub mod cgroup;
pub mod changed;
pub mod context;
pub mod cpuinfo;
pub mod cpustat;
pub mod diskio;
pub mod dmi;
pub mod du;
pub mod health;
pub mod holders;
pub mod loadavg;
pub mod meminfo;
pub mod mounts;
pub mod netdev;
pub mod pressure;
pub mod proc;
pub mod process;
pub mod schema;
pub mod sockets;
pub mod thermal;
mod tools;
pub mod walk;

use std::sync::{Arc, Mutex};

use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool_handler,
};

use crate::proc::Sample;

pub use tools::batteries::Batteries;
pub use tools::cgroup::CgroupArgs;
pub use tools::changed::ChangedArgs;
pub use tools::cpu_info::CpuInfoArgs;
pub use tools::cpu_usage::CpuUsageArgs;
pub use tools::disk::{DiskArgs, Disks};
pub use tools::du::DuArgs;
pub use tools::health::HealthArgs;
pub use tools::holders::HoldersArgs;
pub use tools::machine_info::MachineInfo;
pub use tools::pressure::Pressure;
pub use tools::process::ProcessArgs;
pub use tools::sockets::{Sockets, SocketsArgs};
pub use tools::top_processes::{ProcessRow, SortBy, TopProcesses, TopProcessesArgs, Window};

/// The server. It keeps the previous sample so a call can report a window rather than a
/// lifetime total; that is the difference between a useful answer and a `ps` dump.
#[derive(Debug, Clone)]
pub struct Machine {
    tool_router: ToolRouter<Self>,
    last: Arc<Mutex<Option<Sample>>>,
    /// The recent samples `health` judges this machine against.
    history: Arc<Mutex<health::History>>,
    /// The previous reading of `/proc/diskstats`, so `disk_io` can report a window.
    last_disk: Arc<Mutex<Option<diskio::Sample>>>,
    /// The previous reading of `/proc/net/dev`, so `netdev` can report a window.
    last_net: Arc<Mutex<Option<netdev::Sample>>>,
    /// The previous sample that read block-layer figures, so an answer ranked by I/O
    /// reports the window between two such samples rather than between two calls.
    last_io: Arc<Mutex<Option<Sample>>>,
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}

impl Machine {
    pub fn new() -> Self {
        Self {
            tool_router: Self::top_processes_router()
                + Self::memory_router()
                + Self::load_router()
                + Self::disk_router()
                + Self::sockets_router()
                + Self::cpu_info_router()
                + Self::cpu_usage_router()
                + Self::batteries_router()
                + Self::machine_info_router()
                + Self::pressure_router()
                + Self::cgroup_router()
                + Self::du_router()
                + Self::process_router()
                + Self::health_router()
                + Self::context_router()
                + Self::changed_router()
                + Self::holders_router()
                + Self::disk_io_router()
                + Self::thermal_router()
                + Self::netdev_router(),
            last: Arc::new(Mutex::new(None)),
            history: Arc::new(Mutex::new(health::History::default())),
            last_disk: Arc::new(Mutex::new(None)),
            last_net: Arc::new(Mutex::new(None)),
            last_io: Arc::new(Mutex::new(None)),
        }
    }

    /// Take a sample and hand back the previous one, under a single lock.
    ///
    /// Sampling inside the lock is the point. Sampling outside it lets two calls in
    /// flight at once hand each other samples taken microseconds apart, or a sample
    /// from after the call's own, and a window like that means nothing.
    ///
    /// `keep_io` asks for the previous sample that read block-layer figures rather
    /// than the previous call's, so an answer ranked by I/O is measured against
    /// figures that exist. That sample carries CPU ticks too, so one window still
    /// describes every column of the answer.
    fn swap_sample(
        &self,
        sample: impl FnOnce() -> Sample,
        keep_io: bool,
    ) -> (Sample, Option<Sample>) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = sample();
        let previous = if keep_io {
            // Always `last` before `last_io`, so two calls cannot each wait on the
            // other.
            let mut slot = self.last_io.lock().unwrap_or_else(|e| e.into_inner());
            let previous = slot.replace(now.clone());
            last.replace(now.clone());
            previous
        } else {
            last.replace(now.clone())
        };
        (now, previous)
    }

    /// Take a sample of something that may not be readable, and hand back the previous one.
    ///
    /// The same rule as `swap_sample`, and for the same reason: sampling happens inside
    /// the lock, so two calls in flight at once cannot hand each other a sample from each
    /// other's future. A sampler that cannot read leaves the last sample alone rather
    /// than replacing it with an empty one, so a later call cannot be handed a window
    /// measured against nothing.
    fn swap_windowed<T: Clone>(
        slot: &Mutex<Option<T>>,
        sample: impl FnOnce() -> Option<T>,
    ) -> Option<(T, Option<T>)> {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let now = sample()?;
        let previous = guard.replace(now.clone());
        Some((now, previous))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Machine {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "What this machine is and is doing, read from /proc and /sys. Twenty \
read-only tools, no shell, no network, nothing written.\n\n\
Start with `health` when something seems wrong: it joins load, CPU, memory, disk, \
pressure and control group limits against what this machine usually does, and answers in \
a few dozen bytes when nothing is. From there `pressure` says what slow means when the \
processors are idle, `disk` then `du` says what filled a filesystem, `holders` finds the \
space `du` cannot see, `process` and `top_processes` say who, `cgroup` says why a \
container is slow while the machine is idle, `context` says what this process is confined \
by, and `changed` says what was touched recently.\n\n\
Every answer is budgeted and says what it left out: `omitted` counts the rows dropped to \
keep it small, and `truncated` means a walk stopped at a ceiling, so its totals are a \
floor. A windowed tool reports a null window on its first call, which means the figures \
are since boot rather than over a window.",
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::Machine;
    use crate::proc::{IoFigures, Sample};

    fn fake_sample() -> Sample {
        Sample {
            at: Instant::now(),
            total_ticks: 0,
            procs: HashMap::new(),
            io: None,
        }
    }

    /// A sample that read block-layer figures, as an answer ranked by I/O takes.
    fn fake_io_sample() -> Sample {
        Sample {
            io: Some(IoFigures {
                procs: HashMap::new(),
                unreadable: 0,
            }),
            ..fake_sample()
        }
    }

    /// Two calls in flight at once. The first samples and then waits for the second to
    /// store before storing itself, which is the order that used to hand the first call a
    /// sample from its own future. With sampling inside the lock the second cannot store
    /// until the first lets go, so the wait times out and the order is the safe one.
    #[test]
    fn a_call_is_never_handed_a_sample_from_its_own_future() {
        let machine = Machine::new();
        let (a_sampled_tx, a_sampled_rx) = mpsc::channel::<()>();
        let (b_stored_tx, b_stored_rx) = mpsc::channel::<()>();

        let first = {
            let machine = machine.clone();
            thread::spawn(move || {
                machine.swap_sample(
                    || {
                        let sample = fake_sample();
                        a_sampled_tx.send(()).expect("the second call is waiting");
                        let _ = b_stored_rx.recv_timeout(Duration::from_millis(200));
                        sample
                    },
                    false,
                )
            })
        };

        let second = {
            let machine = machine.clone();
            thread::spawn(move || {
                a_sampled_rx.recv().expect("the first call sampled");
                let result = machine.swap_sample(fake_sample, false);
                let _ = b_stored_tx.send(());
                result
            })
        };

        let results = [
            first.join().expect("the first call finished"),
            second.join().expect("the second call finished"),
        ];

        for (now, previous) in &results {
            if let Some(previous) = previous {
                assert!(
                    previous.at < now.at,
                    "a call was handed a sample taken after its own"
                );
            }
        }

        assert_eq!(
            results
                .iter()
                .filter(|(_, previous)| previous.is_none())
                .count(),
            1,
            "exactly one call in a burst has no window"
        );
    }

    /// An answer ranked by I/O is measured against the last sample that read
    /// block-layer figures. A call that did not read them must not throw that window
    /// away, or every I/O answer after a CPU one would report no window at all.
    #[test]
    fn an_io_window_survives_a_call_that_did_not_read_block_counters() {
        let machine = Machine::new();

        let (_, first) = machine.swap_sample(fake_io_sample, true);
        assert!(first.is_none(), "the first reading has nothing before it");

        let (_, cpu_previous) = machine.swap_sample(fake_sample, false);
        assert!(cpu_previous.is_some(), "a CPU call keeps its own window");

        let (_, io_previous) = machine.swap_sample(fake_io_sample, true);
        assert!(
            io_previous.is_some(),
            "the call in between took the window the I/O answer was measured over"
        );
    }

    #[test]
    fn a_cpu_window_is_not_taken_from_the_io_slot() {
        let machine = Machine::new();
        machine.swap_sample(fake_io_sample, true);

        // The second call read no block counters, so it must be handed the sample the
        // first one took rather than nothing.
        let (_, previous) = machine.swap_sample(fake_sample, false);
        assert!(previous.is_some_and(|sample| sample.io.is_some()));
    }
}
