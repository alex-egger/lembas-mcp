# lembas

[![ci](https://github.com/alex-egger/lembas/actions/workflows/ci.yml/badge.svg)](https://github.com/alex-egger/lembas/actions/workflows/ci.yml)

Small, dense MCP servers in Rust.

Waybread is packed for a long road: a little of it goes a long way. These servers are
built the same way. A tool result is read by a model, so it should carry the answer and
not the haystack it was found in.

Two properties, and every server keeps both:

1. **Few bytes.** A result is budgeted, and when something is left out the result says
   what and how much. Nothing is dropped silently.
2. **Nothing but the machine.** Where it can, a server reads the kernel's own files
   rather than running a command, so there is no shell to inject into and no output to
   be surprised by. Tools are read-only and declare it.

## Typed all the way through

- Arguments are a struct deriving `Deserialize` and `JsonSchema`; rmcp turns that into
  the tool's `inputSchema` and checks what arrives against it.
- Answers are a struct too, returned as `Json<T>`, so the tool publishes an
  `outputSchema` and the host knows the shape before it asks.
- Failures are `ErrorData`, not a panic and not a sentence in a result.

## Layout

```
crates/core      lembas-core     the output budget, shared; no dependencies
crates/machine   lembas-machine  this machine's /proc, windowed between calls
crates/data      lembas-data     a table's shape, not its rows          (not built yet)
crates/net       lembas-net      what a host publishes over HTTP
```

`net` is the only crate that leaves the machine, and it says so: its tools set
`open_world_hint = true` where every other tool here sets it false.

## lembas-machine

Linux only. Every tool reads `/proc`, and the server refuses to start on a system that
does not have one rather than serving five tools that all fail.

| tool | answers |
| --- | --- |
| `top_processes` | which processes used the most CPU since the last call, with their share and memory |
| `memory` | total, available, free, buffers, cache and swap, in bytes |
| `load` | the one, five and fifteen minute averages, running tasks, uptime and CPU count |
| `disk` | the mounted filesystems that hold data, largest first, with how full each is |
| `sockets` | listening and UDP sockets, with the process that owns each where it can be found |

## Status

| crate | state | tests |
| --- | --- | --- |
| `lembas-core` | row and line ceilings, middle truncation | 10 |
| `lembas-machine` | five tools over `/proc` and `/proc/net` | 25 |
| `lembas-data` | placeholder: intended tools written down | 0 |
| `lembas-net` | `http_headers`; DNS, TLS and RDAP still to come | 0 |

## Running one

```bash
cargo build --release -p lembas-machine
```

Then point a host at the binary over stdio. For Claude Code:

```bash
claude mcp add --scope project machine -- "$PWD/target/release/lembas-machine"
```

Tagged pushes build a release binary; see `.github/workflows/release.yml`.

## Known gaps

- `lembas-net` does not yet refuse loopback or private addresses, so a model can point
  it at anything the machine can reach. Treat it as a tool for hosts you would let a
  person curl.
- TLS is rustls on `ring`, which has no post-quantum support and is deprecated as a
  default provider. It is kept because it builds with a C compiler alone.
- Releases cover x86_64 Linux only. aarch64 needs a cross toolchain and has not been
  set up yet.

## Before publishing

- Set `repository` in the workspace manifest once the GitHub repo exists. The badge at
  the top of this file assumes `github.com/alex-egger/lembas`.
- `rmcp` is pinned to `=3.11.0` so a build is reproducible while the SDK moves.

## Licence

MIT.
