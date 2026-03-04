<h1>
  <img src="assets/ordne.svg" alt="ordne logo" width="72" style="vertical-align: middle;">
  ordne
</h1>

<p><em>order for the digital hoarder.</em></p>

**ordne** is a Rust CLI and MCP server for indexing, deduplicating, classifying, and safely migrating large file collections.

Built for messy multi-drive archives you want to clean up and organize without risking data loss.

**Features**

- **Safe operations** - Hash-verified moves, explicit `--dry-run` / `--execute`
- **Multi-drive index** - Local and rclone-backed drives
- **Classification** - Rules + interactive review
- **Migrations** - Resumable, space-aware batches
- **MCP server** - Native Model Context Protocol integration
- **Dependencies** - [Rust](https://github.com/rust-lang/rust), [clap](https://github.com/clap-rs/clap), [rusqlite](https://github.com/rusqlite/rusqlite), [tokio](https://github.com/tokio-rs/tokio), [rmcp](https://github.com/modelcontextprotocol/rmcp), [rclone](https://github.com/rclone/rclone), [rsync](https://github.com/WayneD/rsync)

**Roadmap**

- Policy-driven recurring workflows (cron/systemd)
- Incremental scanning
- MCP status streaming and batch operations
- See `TODO.md` for the full list

## Installation

### From source

```bash
cargo build --release
```

### With Nix

```bash
nix develop  # Enter dev shell
nix build    # Build the package
```

## Quick Start

```bash
# Register a drive
ordne drive add nas_main /mnt/nas --role source

# Scan for files and duplicates
ordne scan nas_main

# View status
ordne status

# Classify files
ordne classify --auto

# Create, review, approve, and execute a migration plan
ordne plan create delete-trash --source-drive nas_main
ordne plan show <plan_id>
ordne plan approve <plan_id>
ordne migrate <plan_id> --execute
```

## MCP Server (Quick Setup)

1. Build the MCP binary:

```bash
cargo build --release -p ordne-mcp
```

2. Run it with your database path:

```bash
ordne-mcp --db ~/.local/share/ordne/ordne.db
```

3. Configure your MCP client (example for Claude Code):

```json
{
  "mcpServers": {
    "ordne": {
      "command": "ordne-mcp",
      "args": ["--db", "/path/to/ordne.db"]
    }
  }
}
```

## Documentation

- [Documentation](https://ordne.gitbook.io/dillonteknisk-docs/) - Full guides, walkthroughs, and reference
- [API Reference](https://ryanjdillon.github.io/ordne/ordne_lib/) - Rust API docs (rustdoc)
- [CLI Reference](docs/cli.md)

## License

MIT
