# Getting Started

This guide walks through a typical multi-drive cleanup workflow: registering drives, scanning files, finding duplicates, classifying, planning migrations, and executing them safely.

## Prerequisites

Install ordne from source:

```bash
cargo build --release
```

Or with Nix:

```bash
nix develop  # Enter dev shell with all dependencies
nix build    # Build the package
```

External tools (available in the Nix dev shell):
- **rsync** — local file operations
- **rclone** — cloud backend support

## 1. Register Drives

Register each drive you want to manage. Every drive has a label, a mount path, and a role:

- **source** — drives to clean up
- **backup** — existing backups (used for safety checks)
- **target** — destination for migrated files
- **offload** — secondary/archival storage

```bash
ordne drive add photos_raid /mnt/photos --role source
ordne drive add archive_usb /mnt/archive --role backup
ordne drive add new_nas /mnt/new_nas --role target
```

Verify registration:

```bash
ordne drive list
```

## 2. Scan Files

Scan all registered drives to build the file index:

```bash
ordne scan --all
```

Or scan a single drive:

```bash
ordne scan photos_raid
```

Scanning captures file metadata (path, size, modification time, inode) into the SQLite database.

## 3. Find Duplicates

Run native duplicate discovery to hash files and group duplicates:

```bash
ordne dedup refresh --drive photos_raid
```

Review duplicate groups:

```bash
ordne query duplicates
```

Check for files that exist only on a backup drive:

```bash
ordne query backup-unique
```

## 4. Classify Files

Apply classification rules automatically using a TOML config:

```bash
ordne classify --auto
```

This uses rules from `~/.config/ordne/ordne.toml` (or a custom path with `--config`) to categorize files by pattern, extension, size, age, and EXIF data.

Check what's still unclassified:

```bash
ordne query unclassified
```

See the [Classification Guide](classification-guide.md) for rule syntax and interactive classification.

## 5. Create a Migration Plan

Plans describe what ordne will do before anything changes. Create a plan based on what you need:

**Delete trash files:**

```bash
ordne plan create delete-trash --source-drive photos_raid
```

**Deduplicate a group (keep one copy, remove the rest):**

```bash
ordne plan create dedup --duplicate-group 42 --original-file 1234
```

**Migrate files to a new drive:**

```bash
ordne plan create migrate --target-drive new_nas --category-filter archive --source-drive photos_raid
```

## 6. Review and Approve

Inspect the plan before approving:

```bash
ordne plan show <plan_id>
```

This shows every file operation (copy, move, delete) with source and destination paths, sizes, and hashes. When satisfied:

```bash
ordne plan approve <plan_id>
```

## 7. Execute

Run the plan. By default, ordne does a dry run:

```bash
ordne migrate <plan_id> --dry-run
```

When ready to execute for real:

```bash
ordne migrate <plan_id> --execute
```

During execution, ordne:
- Checks available space before each batch
- Hashes files before and after moves
- Logs every operation to the audit log
- Stops on verification failure

## 8. Verify and Report

After execution, verify file integrity:

```bash
ordne verify
```

Generate a summary report:

```bash
ordne report
```

## Next Steps

- [CLI Reference](cli.md) — full command documentation
- [MCP Server](mcp-server.md) — use ordne with AI agents
- [Policy](policy.md) — automate recurring workflows with policy files
- [Classification Guide](classification-guide.md) — advanced rule configuration
