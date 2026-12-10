# TODO

Where this is going, roughly in the order it is worth picking up. The next tools
already exist as typed stubs in each crate, so the shape of an answer is settled before
the parsing is written. None of the stubs is registered, so `tools/list` only ever shows
tools that can answer.

## lembas-machine

- [ ] `pressure`: stall figures from `/proc/pressure/{cpu,memory,io}`. Stubbed. The
      kernel reports no `full` line for the CPU, so that field stays optional.
- [ ] `disk_io`: per-device I/O from `/proc/diskstats`, windowed the way
      `top_processes` is. Stubbed. Sectors there are 512 bytes, so convert before
      reporting bytes.
- [ ] `thermal`: `/sys/class/thermal` and `/sys/class/hwmon`, hottest zone first.
      Stubbed.
- [ ] A byte ceiling for `disk` and `sockets`. They cap rows only, so one long mount
      point or process name can push an answer past what `top_processes` allows.
- [ ] Round `cpu_share_pct` in `top_processes`. `cpu_usage` and battery health are
      rounded to one decimal; this one still serializes as `50.48192771084337`.
- [ ] Fix the window race in `top_processes`. Two calls in flight at once both see no
      previous sample, so both report cumulative CPU instead of a window. Send two
      `tools/call` requests back to back to reproduce it. Holding the mutex across the
      read and the replace should settle it.
- [ ] `netdev`: per-interface counters from `/proc/net/dev`, windowed the same way.
- [ ] Per-process detail: `/proc/<pid>/status`, limits, open file count, cgroup.

## lembas-data

Not built. Stubs for `profile`, `head` and `select` are in place.

- [ ] Settle the input formats. CSV first; Parquet needs a dependency that has to earn
      its place in a single-binary build.
- [ ] `profile`: per column, its type, how many values are missing, its cardinality,
      and for numeric columns its range and quartiles. Never the rows.
- [ ] `head`: the first few rows, capped hard.
- [ ] `select`: projection and filter, with both ceilings from `lembas_core::Budget`.
      The filter language is the open question, so the argument is a string for now.
- [ ] A transport and a `ServerHandler`, once one tool works end to end.

## lembas-net

- [ ] `dns`: what a name resolves to. Stubbed. Open question: resolve it here or ask
      the system resolver. The answer decides whether it can be tested offline.
- [ ] `tls`: what a host's certificate says, never the certificate. Stubbed.
- [ ] `rdap`: registration data for a domain or address, trimmed hard. Stubbed.
- [ ] Refuse loopback and private addresses. Until that exists, a model can point these
      tools at anything the machine can reach.
- [ ] Tests against recorded fixtures. Nothing in this crate has made a request yet.

## The repo

- [ ] aarch64 releases. The release workflow needs a cross toolchain.
- [ ] Prebuilt binaries, so trying it does not need a Rust toolchain.
- [ ] A benchmark that re-measures the table in the README, so those numbers can be
      checked rather than trusted.
- [ ] Publish to crates.io once the names are settled.
