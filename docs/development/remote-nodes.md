# Remote nodes

[← Developer guide](../DEVELOPMENT.md)

A remote node (#322) is another machine that runs `oort-node`, a small standalone program that
connects **to** the Oort server and stays connected. It needs no SSH server, no open port and
nothing else installed, so it works behind NAT and on machines nobody can log in to. Sessions,
Project roots, terminals, the workspace pane and external agents can then be on that machine, as
they can be on an SSH host (#100).

## Connecting a machine

**Settings → Remote hosts → Connect new machine** makes a one-time token (15 minutes) and shows the
install and connect commands for Linux, macOS and Windows:

```bash
oort-node connect --server https://oort.example.com --token <one-time token>
```

The node trades the token for its own secret, saves it (`~/.config/oort-node/config.json`, readable
by its user only) and reconnects with it from then on, so later `oort-node connect` is enough. The
server keeps only hashes of both.

| Option | Default | What it does |
|---|---|---|
| `--server <URL>` | the saved one | The Oort server. Required the first time |
| `--token <TOKEN>` | `OORT_NODE_TOKEN` | One-time token; only needed the first time. The variable keeps it out of the process list |
| `--name <NAME>` | host name | Name suggested to the server; it can be changed there |
| `--root <DIR>` | current directory | Directory the server may use; repeat it for several |
| `--read-only` | off | Reading only: no writes, commands, terminals or external agents |
| `--no-exec` | off | File access and read-only Git, but no commands, terminals or external agents |
| `--config <FILE>` | see above | Where the identity is kept |

`oort-node status` says whether a node runs here and what it is connected to. There is no
installer for a background service: run it under systemd, launchd or a terminal multiplexer.
It does not use an HTTP proxy.

### What the server can do there

- **The current directory is exposed by default.** File access, search and Git stay inside the
  declared roots: paths are resolved on the node, symbolic links included, and anything outside is
  refused there, whatever the server asks.
- **Commands are not confined.** With `run_command`, terminals and external agents the roots only
  decide where a process starts; it has every right of the user running `oort-node`. Use
  `--no-exec` or `--read-only`, or run the node as a restricted user or in a container.
- `run_command` on a node always asks for approval, as on SSH hosts, also with `auto_all`. Local
  allow rules do not apply; deny rules do.
- Whoever can use the Oort server can use its nodes. The server has no login of its own (see
  [HTTP API](api.md)), so put it behind an authenticating proxy, and use HTTPS: over plain HTTP the
  token and everything else can be read on the way.
- `GET /api/nodes/ws` is where nodes connect. It checks the node's token itself, and `oort-node`
  cannot sign in to a proxy: let that one path (a WebSocket) through without the proxy's login.

### When the connection drops

The node reconnects by itself, waiting longer after each failure (up to a minute). Commands,
terminals and agents running on it end with the connection; files and sessions are unaffected and
work again once it is back. Meanwhile calls fail with "offline".

Revoking a node's token disconnects it at once; **Connect again** pairs the same node with a new
token and keeps its sessions and roots. A node still used by a Project root cannot be deleted.
Sessions of a deleted node stay, without a workspace.

## Where the code lives

| Path | What it does |
|---|---|
| `crates/node-proto` | The protocol: control messages, frames, and the server's side of a connection (`client/`): RPCs, streams with flow control, `StdioSpec` |
| `crates/node` | `oort-node`: roots and permissions, file and search operations, processes, PTYs, Git, reconnecting |
| `crates/workspace-fs` | File operations, glob and grep in pure Rust, shared by the node and the local workspace |
| `crates/server/src/nodes/` | `NodeHub` (saved nodes and live connections), the WebSocket endpoint, the REST API |
| `crates/server/src/registry/roots.rs` | `Place`: whether a folder is on this machine, an SSH host or a node |
| `crates/tools/src/node.rs`, `workspace_backend/` | The workspace tools' backend on a node |
| `crates/storage/src/remote_nodes.rs` | `remote_nodes` and enrollments (migration `0084_remote_nodes`) |
| `web/src/views/remote/`, `web/src/lib/place.ts` | Settings → Remote hosts; a machine as one value in selectors |

## Protocol

One WebSocket per node. Text messages are JSON `ControlMessage`s, binary messages are frames of a
stream (8-byte header, at most 32 KiB of payload). The node opens with `Hello` (protocol version,
token, what it offers); after that only the server starts anything:

- **RPCs**: a request and its answer, for example listing a folder or a search.
- **Streams**: file transfers, processes, PTYs and the stdio of an external agent. Each direction
  has its own 1 MiB window, so a slow reader stops one stream and not the others. Closing a stream
  ends its process with all its children.

The server pings every 20 seconds, which also gives the latency shown in the settings; a node that
hears nothing for three of them drops the link and dials again. `Goodbye` says why the server closed:
replaced by a newer connection of the same node, revoked, or shutting down.

## What works on a node

| Feature | On a node |
|---|---|
| Workspace tools, `@` mentions, uploads and downloads | Yes. Searching needs no `rg` there |
| `run_command`, terminals | Yes, unless `--no-exec` / `--read-only` |
| Workspace pane, Git changes | Yes; Git needs `git` on the node. Definitions and references are found by text search |
| ACP and Codex app-server agents | Yes, started on the node. Their session's folder must be on the same node, and they use their own terminal and file access instead of Oort's |
| Git worktree isolation, background tasks | No, as on SSH hosts |

Agents on a node reach Oort's MCP bridge at the address the node itself uses for the server.
