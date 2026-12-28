# dryrun-mcp

Model Context Protocol (MCP) stdio server for `dryrun`. It lets an AI client stage and preview file changes in an isolated shadow workspace without ever modifying real files.

## Protocol and SDK Targets

- **MCP Specification:** `2026-07-28` (also supports `2025-11-25`, `2025-06-18`, `2025-03-26`, and `2024-11-05` via `rmcp`)
- **Rust SDK:** `rmcp` `3.12` (`server` + `transport-io` features)

## Security Model

- **Human-only commit boundary:** Exposes `begin`, `list`, `read`, `write`, `delete`, `rename`, `preview`, `status`, and `rollback`. Does **not** expose `commit`, `resolve`, or `undo`—only a person can apply changes using the `dryrun` CLI.
- **Approved folders only:** Locked at launch to the `--root <folder>` directories passed on the command line. Any workspace outside the approved set or any path traversal is rejected.
- **Untrusted file contents:** `read` wraps file contents with `trust_level: "untrusted"`, a prompt-injection warning, and `<<<BEGIN UNTRUSTED FILE DATA>>>` / `<<<END UNTRUSTED FILE DATA>>>` delimiters.

## Build and Run

```bash
cargo build --release -p dryrun-mcp
./target/release/dryrun-mcp --root /path/to/approved/folder
```

To approve multiple folders or customize the state directory:

```bash
./target/release/dryrun-mcp \
  --root /path/to/folder-a \
  --root /path/to/folder-b \
  --data-dir /path/to/dryrun-data
```

## Client Configuration

Add `dryrun-mcp` to any MCP stdio client configuration (for example Claude Desktop or Cursor):

```json
{
  "mcpServers": {
    "dryrun": {
      "command": "/path/to/Dryrun/target/release/dryrun-mcp",
      "args": [
        "--root",
        "/path/to/approved/folder"
      ]
    }
  }
}
```

After the agent finishes staging edits and calls `preview`, review and apply them yourself with the `dryrun` CLI:

```bash
dryrun --root /path/to/approved/folder preview --tx tx-1
dryrun --root /path/to/approved/folder commit --tx tx-1
```
