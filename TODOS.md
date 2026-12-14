# TODO

Where this is going, roughly in the order it is worth picking up. The next tools
already exist as typed stubs in each crate, so the shape of an answer is settled before
the parsing is written. None of the stubs is registered, so `tools/list` only ever shows
tools that can answer.

## lembas-machine

- [ ] `disk_io`: per-device I/O from `/proc/diskstats`, windowed the way
      `top_processes` is. Stubbed. Sectors there are 512 bytes, so convert before
      reporting bytes.
- [ ] `thermal`: `/sys/class/thermal` and `/sys/class/hwmon`, hottest zone first.
      Stubbed.
- [ ] `netdev`: per-interface counters from `/proc/net/dev`, windowed the same way.
- [ ] Per-process depth beyond `process`: `/proc/<pid>/smaps` for where the memory
      actually went, per-thread state, and namespaces.
- [ ] The kernel log, which is where "why did this process disappear" is answered for a
      host rather than a container. `/dev/kmsg` needs `CAP_SYSLOG` whatever its
      permissions say, so it would fail for most users; `cgroup` reports the OOM kill
      count instead. A tool that reads it needs a privileged reader or a host that
      exposes the ring buffer another way.
- [ ] `du` walks for five seconds at most. Whether that ceiling should be an argument,
      and whether a truncated answer should say how much of each child it managed to
      measure, are both open.
- [ ] `health` keeps its baseline in memory and loses it when the server restarts.
      Persisting it would mean writing, which this crate does not do.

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
- [ ] Re-measure the README's answer-size table on a second machine: every number in
      it comes from one laptop. `scripts/bench.py` prints the same figures, and now
      prints the `tools/list` size as well.
- [ ] `lembas-net` should use the same lean output schema as `lembas-machine` once it
      has more than one tool; `http_headers` alone is too small to be worth it.
- [ ] `fit_lines` and `truncate_middle` still have no caller: every answer here is
      structured JSON, so nothing is text. Decide whether to keep them.
- [ ] Publish to crates.io once the names are settled.
