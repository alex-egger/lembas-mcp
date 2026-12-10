# lembas

[![ci](https://github.com/alex-egger/lembas-mcp/actions/workflows/ci.yml/badge.svg)](https://github.com/alex-egger/lembas-mcp/actions/workflows/ci.yml)

Small, dense MCP servers in Rust.

Waybread is packed for a long road: a little of it goes a long way. These servers are
built the same way, because of who reads the answer.

Linux only for now. Every tool reads `/proc` or `/sys`, and the server refuses to
start on a system without `/proc` rather than serving nine tools that all fail.

## Why this exists

A tool result is not printed for a person with a scrollbar. It goes into a context
window, and every byte of it is budget the model cannot spend on the question it was
asked. Most MCP servers return whatever the program underneath them printed (a `ps`
table, a `df` listing, a JSON blob from an API) and leave the model to work out which
part is the answer.

`lembas-machine` treats the answer as the product instead.

Every answer has a ceiling, and says what it left out. This machine's processors have
166 capability flags; `cpu_info` returns 32 of them and reports the other 134 as
omitted. A model that needs the rest can ask for it.

No tool runs a command or spawns a process. Each one reads `/proc`, `/proc/net` or
`/sys`, or asks the kernel directly, so there is nothing to inject into, no output
format to be surprised by, and no dependency on whether `ps` or `df` happen to be
installed.

Arguments and answers are both structs. rmcp turns the argument struct into the tool's
`inputSchema` and checks what arrives against it. The answer comes back as `Json<T>`,
so the tool publishes an `outputSchema` too, and a host knows the shape before it
asks. Errors are `ErrorData`, not a panic and not a sentence buried in a result.

## What it will not do

There is no `Command`, no `exec` and no write path in the crate, which makes
read-only a property of the code rather than a promise. Every tool declares
`readOnlyHint` as well, so a host can see it.

`machine_info` reports the kernel release, the architecture, and what the firmware says
about the vendor, product, board, chassis and BIOS. It does not read a serial number, a
UUID or the hostname. An MCP server is a new path into a model's context, and machine
identifiers are exactly what you would not want travelling through it. A test fails if
anyone adds one of those fields to the read list.

`lembas-machine` opens no socket. The only crate that leaves the machine is
`lembas-net`, and its tools set `open_world_hint = true` so a host can tell.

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
| `sockets` | 3251 | `ss -lntup` | 2774 |
| `machine_info` | 323 | `uname -a` + ten DMI fields | 213 |
| `load` | 124 | `uptime; nproc` | 67 |
| `top_processes` | 1012 | `ps -eo pid,comm,pcpu,rss --sort=-pcpu \| head -11` | 395 |

Four of the nine come out smaller than the shell equivalent. Five do not.

Where the source is big, the answer is a small fraction of it: `/proc/cpuinfo` is 46 KB
on this machine and `lscpu` is 4 KB, while `cpu_info` is 236 bytes. Where a shell
already answers in a line or two, this is no smaller and sometimes larger. `free -b` is
207 bytes against 224 for `memory`; `uptime; nproc` is 67 against 124 for `load`.

So the budget is not an attempt to beat a well-chosen command. It is there so that an
answer cannot grow without the model being told what it lost, and so that the same
answer comes back on a machine where `free` is missing or is busybox.

The sizes for `top_processes`, `disk` and `sockets` move with the machine's state, and
`top_processes` also shrinks when calls come quickly, because its window is the gap
between them: 1012 bytes over a one second gap, 162 bytes averaged over calls six
milliseconds apart.
Per-CPU `cpu_usage` is left out of the table because `mpstat` is not installed here
to compare it against; it is 702 bytes for 24 processors. Over the wire an answer costs
two to three times its own size, because rmcp sends it twice, once as text and once as
`structuredContent`. `memory` is 224 bytes of answer inside a 574-byte JSON-RPC line.

## The tools

| tool | answers |
| --- | --- |
| `top_processes` | which processes used the most CPU since the last call, with their share and memory |
| `memory` | total, available, free, buffers, cache and swap, in bytes |
| `load` | the one, five and fifteen minute averages, running tasks, uptime and CPU count |
| `disk` | the mounted filesystems that hold data, largest first, with how full each is |
| `sockets` | listening and UDP sockets, with the process that owns each where it can be found |
| `cpu_info` | what the processors are: model, vendor, threads, cores, clock and cache; flags on request, capped and counted |
| `cpu_usage` | how busy each processor was over a window the tool measures itself, busiest first |
| `batteries` | every battery's charge, status, cycle count and remaining design capacity |
| `machine_info` | kernel, architecture and firmware: vendor, product, board, chassis and BIOS |

`top_processes` measures since the previous call rather than since boot, which is the
difference between a useful answer and a `ps` dump. The first call has no window and
says so. `cpu_usage` waits out its own window for the same reason, and can be asked for
a single number instead of a row per processor. `batteries` and `machine_info` are the
two tools that read `/sys`.

## Where this is useful

An agent that has to answer "why is this box slow", "what is this machine" or "is the
disk full" on a machine where you cannot install a Python runtime, cannot reach a
package index, and would not let a model run `sh -c` even if you could. One binary, no runtime, no
network, and nothing beyond the C library to install.

## Layout

```
crates/core      lembas-core     the output budget, shared; no dependencies
crates/machine   lembas-machine  this machine's /proc and /sys, windowed between calls
crates/data      lembas-data     a table's shape, not its rows          (not built yet)
crates/net       lembas-net      what a host publishes over HTTP        (one tool, unproven)
```

## Status

Work in progress. `lembas-machine` is the part that works.

| crate | state | tests |
| --- | --- | --- |
| `lembas-core` | row and line ceilings, middle truncation | 10 |
| `lembas-machine` | nine tools over `/proc`, `/proc/net` and `/sys`, plus three stubs | 52 |
| `lembas-data` | stubs for `profile`, `head` and `select`; no server yet | 0 |
| `lembas-net` | `http_headers`, plus stubs for `dns`, `tls` and `rdap` | 0 |

The stubs are typed and documented but deliberately not registered, so `tools/list`
only ever shows tools that can answer. What is planned next is written down in
[TODOS.md](TODOS.md).

## Running one

```bash
cargo build --release -p lembas-machine
```

Then point a host at the binary over stdio. For Claude Code:

```bash
claude mcp add --scope project machine -- "$PWD/target/release/lembas-machine"
```

There is nothing else to install: no runtime, no dependency beyond the C library, no
configuration file, no arguments. `rmcp` is pinned to `=3.11.0` so a build is
reproducible while the SDK moves. Every branch push builds both binaries and
attaches them to the run; a tagged push also publishes a GitHub Release. See
`.github/workflows/release.yml`.

`scripts/bench.py` measures a built binary: size, startup, memory, CPU per call and
answer size.

## Known gaps

- `disk` and `sockets` cap rows but not bytes, so one long mount point or process name
  can push an answer past the ceiling `top_processes` keeps.
- The musl build in the release workflow is meant to be static, but no musl target has
  ever been compiled, so that is unproven. The gnu build links libc, libm and libgcc_s.
- `lembas-net` does not yet refuse loopback or private addresses, so a model can point
  it at anything the machine can reach. Treat it as a tool for hosts you would let a
  person curl.
- TLS is rustls on `ring`, which has no post-quantum support and is deprecated as a
  default provider. It is kept because it builds with a C compiler alone.
- Releases cover x86_64 Linux only. aarch64 needs a cross toolchain and has not been
  set up yet.

## Licence

MIT.
