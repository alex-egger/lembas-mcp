# lembas

[![ci](https://github.com/alex-egger/lembas-mcp/actions/workflows/ci.yml/badge.svg)](https://github.com/alex-egger/lembas-mcp/actions/workflows/ci.yml)

Small, dense MCP servers in Rust.

Waybread is packed for a long road: a little of it goes a long way. These servers are
built the same way, because nobody reads the answer with a scrollbar. It lands in a
context window, and every byte of it is budget the model can't spend on the question you
asked.

Linux only for now. Every tool reads `/proc` or `/sys`, and the server refuses to start
on a system without `/proc` rather than offering twenty tools that all fail.

## Why this exists

I built these because the answer is the product, not the command. Most MCP servers hand
back whatever the program underneath them printed — a `ps` table, a `df` listing, some
JSON from an API — and leave the model to work out which part is the answer.

So every answer here has a ceiling, and says what it left out. This machine's processors
have 166 capability flags; `cpu_info` returns 32 of them and reports the other 134 as
omitted. If the model needs the rest, it can ask.

No tool runs a command or spawns a process. Each one reads `/proc`, `/proc/net` or
`/sys`, or asks the kernel directly, so there's nothing to inject into, no output format
to be surprised by, and no dependency on whether `ps` or `df` happen to be installed.

Arguments and answers are both structs. rmcp turns the argument struct into the tool's
`inputSchema` and checks what arrives against it. The answer comes back as `Json<T>`, so
each tool publishes an `outputSchema` too, and a host knows the shape before it asks.
Errors are `ErrorData` — not a panic, and not a sentence buried in a result.

That catalogue is the biggest fixed cost the server has, so the schemas are generated
without the annotations a context window can't spend bytes on: no `$schema`, no `format`
values that aren't JSON Schema formats anyway, and no `$ref` detour for a type used
once. Every assertion stays — the types, the required fields, the bounds. The trimming is
worth about a tenth of the catalogue, a test holds each schema to it, and
`scripts/bench.py` prints the figure.

## What it will not do

There's no `Command`, no `exec` and no write path in the crate, which makes read-only a
property of the code rather than a promise. Every tool declares `readOnlyHint` too, so a
host can see it without trusting a README.

`machine_info` reports the kernel release, the architecture, and what the firmware says
about the vendor, product, board, chassis and BIOS. It does not read a serial number, a
UUID or the hostname. An MCP server is a new path into a model's context, and machine
identifiers are exactly what you wouldn't want travelling through it. A test fails if
anyone adds one of those fields to the read list.

`process` describes a process without ever reading its environment, for the same reason:
the environment is where the secrets are, and a tool that hands them to a model is a tool
that leaks them. Looking a process up by name reads `/proc/<pid>/comm` and nothing else —
not the command line, which carries the same secrets in a different shape.

`lembas-machine` opens no socket. The only crate that leaves the machine is `lembas-net`,
and its tools set `open_world_hint = true` so a host can tell.

None of that is a promise in a README. Every crate forbids `unsafe`, and each one has a
test that fails if a line shows up in `src/` that would spawn a process or write a file —
and, for `lembas-machine`, open a socket. The same trick already guards the DMI field
list.

## What an answer costs

Measured on a 24-thread laptop over stdio, default arguments, one response each. The
shell column is raw stdout from the command a person would reach for.

| tool | answer | the usual way to ask | its bytes |
| --- | --- | --- | --- |
| `cpu_info` | 236 | `lscpu` | 3996 |
| `batteries` | 313 | `upower -i …` | 1059 |
| `cpu_usage`, one number | 58 | `vmstat 1 2 \| tail -1` | 84 |
| `disk` | 880 | `df -h` | 1051 |
| `memory` | 224 | `free -b` | 207 |
| `sockets` | 2000 at most | `ss -lntup` | 2774 |
| `machine_info` | 323 | `uname -a` + ten DMI fields | 213 |
| `load` | 124 | `uptime; nproc` | 67 |
| `top_processes` | 1012 | `ps -eo pid,comm,pcpu,rss --sort=-pcpu \| head -11` | 395 |

Five of the nine come out smaller than the shell equivalent. Four don't.

That table is older than the code. `memory` has grown twice since and `top_processes`
carries a little more envelope, so read those two rows as history; the current figures are
below, and `scripts/bench.py` prints them for any build.

The eleven tools added since aren't in the table, because there's no command a person
would reach for that answers them. Measured on the machine this was built on, one answer
each: `pressure` 312, `cgroup` 301, `process` 411, `du` 371 to 600 depending on the tree
and how many children you ask for, `health` 111 when nothing is wrong, `context` 195,
`changed` 109, `holders` 107, `disk_io` 388, `netdev` 474 and `thermal` 2003. `du` and
`health` are the two that change what a session costs: the first walks a filesystem, the
second keeps a baseline so a figure can be judged against what this machine usually does.

Three answers have grown to say more, and one of them twice. Against the build before
them, on the same machine, `disk` went from 1078 to 1419 bytes for the read-only flag and
the inode counts, `memory` from 224 to 329 for slab, dirty and writeback, and `process`
from 319 to 411 for the parent chain, the memory breakdown and the descriptors it can
list. Then `memory` grew again, 329 to 345, for the machine-wide count of processes the
out-of-memory killer has ended, and `top_processes` gained a fixed 33 bytes of envelope —
`sorted_by` and `unreadable` — while its rows stayed exactly the size they were. No other
answer changed.

Where the source is big, the answer is a small fraction of it: `/proc/cpuinfo` is 46 KB on
this machine and `lscpu` is 4 KB, while `cpu_info` is 236 bytes. Where a shell already
answers in a line or two, this is no smaller and sometimes larger — `free -b` is 207 bytes
against 224 for `memory`, and `uptime; nproc` is 67 against 124 for `load`.

So the budget isn't an attempt to beat a well-chosen command. It's there so an answer
can't grow without the model being told what it lost, and so the same answer comes back on
a machine where `free` is missing or is busybox.

The sizes for `top_processes`, `disk` and `sockets` move with the machine's state, and
`top_processes` also shrinks when calls come quickly, because its window is the gap
between them: 1012 bytes over a one second gap and 162 averaged over calls six
milliseconds apart, on the build that table was measured from. Per-CPU `cpu_usage` is out of the table because `mpstat` isn't installed here to
compare it against; it's 702 bytes for 24 processors. On the wire an answer costs two to
three times its own size, because rmcp sends it twice, once as text and once as
`structuredContent` — `memory` is 345 bytes of answer inside an 828-byte JSON-RPC line.

The catalogue costs more than every answer the server can give, several times over:
`tools/list` is 42.9 KB for twenty tools, charged once per session before a tool runs,
against about 11.9 KB for one answer from each of them. That's why the schemas are trimmed
rather than left at their defaults, and why `scripts/bench.py` reports the catalogue next
to the binary size.

It's also why the answer to "more features" is a bigger question rather than another
tool: the catalogue is charged whether or not a tool is ever called. Two rounds ago it was
24.8 KB for fourteen tools. The six diagnostics tools took it to 39.6 KB for twenty —
sixty percent more catalogue for six more tools, added knowing that. The round after that
added no tools at all and still cost 3.3 KB, for a sort argument, a name lookup and one
counter. What the tools buy is the part of a diagnosis that has no command a person would
reach for — what a process is confined by, what changed, who still holds a deleted file
open — and the routing that tells a model which of them to ask. Whether that's worth it is
a judgement rather than a measurement, and it's the one to make before adding a
twenty-first.

## The tools

| tool | answers |
| --- | --- |
| `top_processes` | which processes are using the most of something since the last call — CPU by default, or memory, I/O, descriptors or threads |
| `memory` | total, available, free, buffers, cache and swap in bytes, plus what the kernel holds in slab and how many processes the OOM killer has ended |
| `load` | the one, five and fifteen minute averages, running tasks, uptime and CPU count |
| `disk` | the mounted filesystems that hold data, largest first, with how full each is |
| `sockets` | listening and UDP sockets, with the process that owns each where it can be found |
| `cpu_info` | what the processors are: model, vendor, threads, cores, clock and cache; flags on request, capped and counted |
| `cpu_usage` | how busy each processor was over a window the tool measures itself, busiest first |
| `batteries` | every battery's charge, status, cycle count and remaining design capacity |
| `machine_info` | kernel, architecture and firmware: vendor, product, board, chassis and BIOS |
| `pressure` | how much of the last ten seconds and minute work spent stalled on CPU, memory, I/O or interrupts |
| `cgroup` | what the control group allows: CPU quota, throttling, memory ceiling and use, OOM kills |
| `du` | what is taking the space under a directory, its largest children first |
| `process` | one process, by pid or by name: its state, what it's blocked on, its descriptors against its limit, its I/O, where its memory went and what spawned it |
| `health` | whether anything is wrong, judged against what this machine usually does |
| `context` | what this process runs inside: container markers, pid namespace depth, namespaces that differ from init, seccomp, no_new_privs, label, root filesystem and writability |
| `changed` | the files under a directory modified inside a window, newest first |
| `holders` | which processes hold a path open, and whether each descriptor was opened for writing |
| `disk_io` | what each block device did over the window since the last call |
| `thermal` | what the thermal sensors say, hottest first, with the threshold each declares |
| `netdev` | what each network interface moved over the window since the last call |

`top_processes` measures since the previous call rather than since boot, which is the
difference between a useful answer and a `ps` dump. The first call has no window and says
so. Ask it to rank by something other than CPU and each row carries the figure it was
ranked by, and only that one, so a CPU answer is exactly the size it always was. Two of
those rankings need permission: `/proc/<pid>/io` and `/proc/<pid>/fd` are ptrace-gated, so
on the machine this was built on 473 of 695 processes could not be read for them. The
answer says how many, because a short ranking that doesn't admit it's short is worse than
no ranking. `cpu_usage` waits out its own window for the same reason, and can be asked for
a single number instead of a row per processor. `batteries`, `machine_info` and `cgroup`
are the three tools that read `/sys`.

`process` takes a pid or a name. A name matches any part of what the kernel calls the
process, ignoring case, so `fire` finds `firefox`, and a name that matches more than one
is an error listing the candidates rather than a guess at which you meant. The kernel caps
that name at fifteen characters, so a long binary name only matches on its beginning.

`health` joins the rest into one answer and says nothing when nothing is wrong, which is
the answer a model needs far more often than nine numbers that are fine. It judges each
figure against a rolling baseline of earlier calls, so eighty percent of memory used is
fine on a machine that always sits there and a warning on one that usually idles at
twenty. The first call has no baseline and says so.

`du` walks breadth first across the whole tree rather than depth first down each child, so
a ceiling that stops it early leaves a fair ranking rather than one directory and a list of
absences. A truncated answer is a floor, and says so.

`context`, `changed` and `holders` answer the questions that have no command a person
would reach for: what this process is confined by, what was touched recently, and who
still holds a file open. `holders` is the one that finds space `du` can't see, because a
descriptor to a deleted file keeps its blocks until it's closed. `disk_io` and `netdev`
are windowed the way `top_processes` is and say so on their first call, and `thermal`
reads both trees that report temperature and names the tree each row came from, because
the same sensor usually turns up in both.

## Where this is useful

An agent that has to answer "why is this box slow", "what is this machine" or "is the
disk full" on a machine where you can't install a Python runtime, can't reach a package
index, and wouldn't let a model run `sh -c` even if you could. One binary, no runtime, no
network, and nothing beyond the C library to install.

## Layout

```
crates/core      lembas-core     the output budget and the read-only audit, shared; no dependencies
crates/machine   lembas-machine  this machine's /proc and /sys, windowed between calls
crates/data      lembas-data     a table's shape, not its rows          (not built yet)
crates/net       lembas-net      what a host publishes over HTTP        (one tool, unproven)
```

## Status

Work in progress. `lembas-machine` is the part that works.

| crate | state | tests |
| --- | --- | --- |
| `lembas-core` | row and line ceilings, middle truncation, the audit | 25 |
| `lembas-machine` | twenty tools over `/proc`, `/proc/net` and `/sys` | 183 |
| `lembas-data` | stubs for `profile`, `head` and `select`; no server yet | 1 |
| `lembas-net` | `http_headers`, plus stubs for `dns`, `tls` and `rdap` | 1 |

The stubs in `lembas-data` and `lembas-net` are typed and documented but deliberately not
registered, so `tools/list` only ever shows tools that can answer. What I plan to pick up
next is written down in [TODOS.md](TODOS.md).

## Running one

```bash
cargo build --release -p lembas-machine
```

Then point a host at the binary over stdio. For Claude Code:

```bash
claude mcp add --scope project machine -- "$PWD/target/release/lembas-machine"
```

There's nothing else to install: no runtime, no dependency beyond the C library, no
configuration file, no arguments. `rmcp` is pinned to `=3.11.0` so a build stays
reproducible while the SDK moves. Every branch push builds `lembas-machine` for both
`x86_64-unknown-linux-gnu` and `x86_64-unknown-linux-musl` and attaches the two binaries to
the run; a tagged push also publishes them as a GitHub Release. The gnu one links libc,
libm and libgcc_s; the musl one is statically linked and runs on a machine with no musl
installed. See `.github/workflows/release.yml`.

`scripts/bench.py` measures a built binary: size, startup, memory, CPU per call and
answer size.

## Known gaps

- The byte ceiling covers the rows of an answer, not the few fields around them. Those are
  bounded and small, so a result lands a little over the ceiling at worst, but it isn't a
  hard bound on the whole result.
- `top_processes` ranked by I/O or descriptors reads only the processes this user may
  inspect, the same limit `holders` has, and reports how many it could not read. An I/O
  ranking is measured against the last call that read block counters rather than the last
  call, so its window can be longer than the gap between two calls.
- `memory` reports the out-of-memory kill count only when the kernel keeps one. Older
  kernels get `null` rather than a zero that would mean "never ran out of memory".
- `process` by name matches what the kernel calls a process, which it caps at fifteen
  characters, so a long binary name only matches on its beginning.
- `du` on `/` usually hits its five second ceiling on a machine with a large home
  directory, so its totals are a floor and the answer says so. It's worth asking about a
  subdirectory rather than the root when the ranking is what matters.
- `health` keeps its baseline in memory, so it starts again when the server restarts and
  is only as good as the calls before it. There's no persistence behind it.
- `holders` reads descriptors, so a file that was mapped and then closed is still held and
  is not reported. It also reads only the processes this user may inspect: on the machine
  this was built on that was 190 of 651, and the answer says how many it could not read.
- `context` compares this process's namespaces with the first process's, which needs
  `/proc/1/ns` to be readable. It isn't for an unprivileged reader, so the answer says how
  many kinds it managed to compare — none, on this machine — rather than claiming the two
  are the same. The pid namespace depth it reports doesn't need that.
- btrfs reports no inode count, so `disk` reports no inodes for a btrfs filesystem rather
  than reporting none left. The failure that figure exists for can't happen there.
- `thermal` drops a threshold a driver wrote to mean nothing: absolute zero, or the top of
  a sixteen-bit Kelvin field, which is what the NVMe driver leaves for a sensor the drive
  says nothing about. A driver with some other way of saying nothing is still reported.
- `disk_io` and `netdev` measure the gap between calls, so two calls in quick succession
  measure a window too short for the kernel's counters to have moved and answer with
  zeros. `top_processes` has the same property.
- The kernel's own log, which is where the answer to "why did this process disappear"
  lives, isn't read: `/dev/kmsg` needs `CAP_SYSLOG` whatever its permissions say, so it
  would fail for most users. `cgroup` reports the OOM kill count for a container and
  `memory` for the whole machine, which covers the question most of the time.
- `lembas-net` doesn't yet refuse loopback or private addresses, so a model can point it
  at anything the machine can reach. Treat it as a tool for hosts you'd let a person curl.
- TLS is rustls on `ring`, which has no post-quantum support and is deprecated as a
  default provider. It's kept because it builds with a C compiler alone.
- Releases cover x86_64 Linux only. aarch64 needs a cross toolchain and hasn't been set up
  yet.

## Licence

MIT.
