# ordne

*Order for the digital hoarder.*

**ordne** is a Rust CLI and MCP server for indexing, deduplicating, classifying, and safely migrating large file collections. Built for messy multi-drive archives you want to clean up and organize without risking data loss.

## Features

- **Safe by default** — hash-verified moves, explicit dry-run/execute, audit logging, rollback support
- **Multi-drive index** — register local and rclone-backed drives in a single SQLite database
- **Duplicate detection** — native blake3/MD5 hashing with cross-drive duplicate grouping
- **Classification** — TOML-based rule engine with glob, extension, size, age, and EXIF matching
- **Migration planning** — resumable, space-aware batch plans for delete, dedup, migrate, and offload operations
- **MCP server** — full Model Context Protocol integration for AI-assisted workflows
- **Composable** — wraps proven tools (rsync, rclone) rather than reimplementing file operations

## How It Works

1. **Index** — register drives and scan files into a queryable database
2. **Analyze** — find duplicates, review unclassified files, check space usage
3. **Classify** — apply rules (automatic or interactive) to categorize files
4. **Plan** — generate migration plans that describe exactly what will change
5. **Execute** — run plans with hash verification, space checks, and audit logging
6. **Verify** — confirm integrity after migration

## Documentation

- [Getting Started](getting-started.md) — walkthrough of a multi-drive cleanup
- [CLI Reference](cli.md) — all commands and options
- [MCP Server](mcp-server.md) — AI agent integration
- [Classification Guide](classification-guide.md) — rule engine and interactive classification
- [Policy](policy.md) — policy-driven recurring workflows
- [Architecture & Design](spec.md) — system design and internals
- [API Reference](api-reference.md) — Rust API docs (rustdoc)
- [Quick Reference](quick-reference.md) — indexing module cheat sheet
