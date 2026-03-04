# TODO

Planned work and known gaps to review.

**CLI**
- Add interactive duplicate resolution flow for dedup plan creation.

**MCP Server**
- Add `plan_delete` tool to remove stale/unwanted draft plans.
- Add MCP resources for real-time status updates.
- Improve query capabilities and progress reporting for long-running operations.
- Support batch classification and migration operations.

**CLI / MCP Plan Safety**
- Add `--exclude-originals` option to `delete-trash` and `duplicates` plan creation (CLI and MCP). Currently the MCP server hardcodes original exclusion for `category_filter=duplicates`; this should be user-configurable with a default of excluding originals.
- Add `plan_rebuild` MCP tool — recreate a plan's steps from current DB state (e.g., after planner bug fixes) without needing to delete and re-approve.
- Add `plan_rehash` MCP tool — hash files referenced by plan steps that are missing `pre_hash`. Needed because `dedup_refresh` only hashes files with size-based duplicates; standalone trash files (unique size, no dup group) never get hashed. The migration engine correctly refuses to delete unhashed files. The solution is to hash them before execution, not to bypass the safety check. This tool should hash the files and update the steps' `pre_hash` accordingly.
- Handle unhashed standalone trash in delete plans: 1,838 of 724,922 files in the first trash plan had no hash because they have unique sizes and were never grouped as duplicates. These files are correctly classified as trash but the engine's hash-verification safety check blocks their deletion. `plan_rehash` resolves this without weakening the safety invariant.

**Indexing**
- Incremental scanning (detect changed files only).
- Parallel hashing for large datasets.
- MIME type detection and richer metadata capture.
- Compressed file inspection.
- Remote filesystem support beyond rclone (NFS/CIFS).

**Media**
- EXIF/video metadata extraction improvements.
- Audio fingerprinting for music libraries.
- Media transcoding (out of scope for v1).

**Migration Performance**
- Batch hash verification: currently the engine hashes each file individually before deletion. For delete plans, batch the blake3 hashing using a thread pool (rayon) to saturate disk I/O, then verify in bulk before deleting. Hashing is the bottleneck — the actual `unlink` is fast.
- Skip re-hashing when pre_hash was computed recently (e.g., within the same session or within a configurable staleness window). The current engine always re-hashes even if `dedup_refresh` just computed the hash minutes ago.
- Async I/O for step status updates: the engine does a DB write per step (status update + audit log). Batch these writes using `BatchWriter` or write-ahead buffering to reduce SQLite round-trips.
- Progress reporting via MCP resource subscription so clients can poll without blocking the execution thread.

**MCP / Agent Monitoring**
- Long-running operation monitoring: allow spawning a background agent that periodically queries plan progress (`completed_files`, `failed` step count, error patterns) and can request termination if anomalies are detected (e.g., failure rate exceeds threshold, disk space drops below safe level).
- Generalize to other long operations: `dedup_refresh` on large drives, `scan` on deep directory trees, bulk `classify_auto` runs.
- Expose a `plan_cancel` MCP tool to safely stop an in-progress plan (finish current step, mark remaining as pending, set plan status to aborted).

**Authorization & Encrypted Backups**
- eCryptfs decryption workflow: mount encrypted backup → scan → classify → dedup → plan. Cannot safely delete encrypted blobs without inspecting decrypted contents first.
- External authorization gateway: elevated plan approval via out-of-band channel (Telegram webhook → Authentik IdP → MCP `plan_approve`). The plan/approval model supports this — needs an external service layer.
- `plan_cancel` tool: safely stop in-progress plan (finish current step, mark rest pending, set status to aborted).

**Ops / Integrations**
- Scheduled re-scans (systemd timer / cron).
- ZFS integration (dataset awareness, post-migrate snapshots, pool health reporting).

**Release**
- Publish crates.io package.
- Publish prebuilt GitHub Releases binaries.
