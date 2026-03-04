# Skill: `/organize` — Guided Drive Organization

## Overview

An interactive Claude Code skill that walks the user through the full lifecycle of organizing a drive or directory: rule creation, scanning, classification, spot-checking, cleanup, and (optionally) filesystem reorganization.

## Invocation

```
/organize [drive_label_or_path]
```

If no argument, prompt the user for which drive to work on (list registered drives via `drive_list`).

## Phases

### Phase 1: Rules Setup

**Goal:** Ensure classification rules exist and cover the target content.

1. Check for `~/.config/ordne/ordne.toml`. If missing, create one interactively.
2. If exists, load and summarize current rules (count, categories covered, priority levels).
3. Sample the target drive/directory — query top-level subdirectories, extension distribution, and file size distribution using `db_query`.
4. Identify gaps: extensions or path patterns with significant file counts that no rule covers.
5. Suggest new rules to the user. For each suggestion, show:
   - The pattern/extension/criteria
   - How many files it would match
   - Proposed category, subcategory, and priority
6. On user approval, append rules to `ordne.toml`.
7. Identify service-managed paths (Immich, Frigate, Docker volumes, k3s PVCs) and suggest `priority = "critical"` protection rules.

### Phase 2: Scan, Hash & Classify

**Goal:** Build a complete index of the target.

1. Run `scan` on the drive (or register + scan if new).
2. Run `dedup_refresh` with `min_size=1` (default) to hash and group duplicates.
3. Run `classify_auto` to apply rules.
4. Report summary: files scanned, hashed, classified, unclassified remaining, duplicate groups found, waste estimate.
5. If unclassified count is significant (>5% of total), loop back to Phase 1 to add more rules.

### Phase 3: Spot-Check & Validation

**Goal:** Verify classification quality and original selection before any destructive action.

Checks to run (all via `db_query`):

1. **Original selection audit**: Count originals on backup paths vs primary paths. Flag groups where backup path is original despite primary paths existing.
2. **Critical file protection**: Verify service-managed paths (Immich, Frigate) have `priority = "critical"`. Flag any that don't.
3. **Sensitive file scan**: Search for financial, legal, health, identity documents. Verify they are classified appropriately (not as trash/duplicates).
4. **Large group review**: Show the top 10 duplicate groups by waste. Display original and duplicate paths for user confirmation.
5. **Category sanity check**: Show category/priority distribution. Flag anomalies (e.g., >50% of files classified as trash).
6. **Zero-byte / tiny file check**: Confirm min_size filter excluded pathological groups.
7. **Cross-backup overlap**: For drives with backup directories, quantify overlap between backup sources.

Present results as a report. Ask user to confirm each category of findings before proceeding.

### Phase 4: Cleanup Planning

**Goal:** Create safe, reviewable deletion plans.

1. **Trash cleanup**: Create `delete-trash` plan for files classified as `trash`. Show summary (file count, bytes, top paths affected).
2. **Duplicate cleanup**: Create `delete-trash` plan for files classified as `duplicates` with `priority = "trash"`. The planner automatically excludes originals (see "Original-safety in duplicate cleanup" below). Show summary.
3. **Optional — large duplicate cleanup**: For duplicate groups where non-originals have other categories (photos, videos), offer per-group or batch dedup plans. Require explicit user opt-in.
4. For each plan, show:
   - Total files and bytes
   - Path distribution (which top-level directories are affected)
   - Sample of what would be deleted
   - Confirmation that no `priority = "critical"` files are included
   - For duplicate plans: count of originals excluded and why
5. User approves or rejects each plan individually.

#### Original-safety in duplicate cleanup

**Problem:** When all copies of a file live in paths classified as `duplicates/trash` (e.g., all copies are in backup trees, `to-be-organized/`, or staging areas), both the original and all duplicates get the same classification. A naive `delete-trash` plan for the `duplicates` category would delete **every copy**, causing data loss.

**Current behavior:** The `plan_create` handler automatically filters out `is_original=1` files when `category_filter=duplicates`. This guarantees at least one copy survives per duplicate group, at the cost of leaving some genuinely-trash originals behind.

**Residual cases to handle (future improvement):**

1. **All-trash groups**: Groups where every copy is genuinely trash (e.g., 3 copies of a `.pyc` in different backup venvs). The original is preserved unnecessarily. These get cleaned up by the `trash` category plan if classified correctly, or left as minor waste.

2. **Misclassified originals in non-backup paths**: Files like personal videos (`pictures/Jack/*.3gp`) or research data (`data/Blåstål215/`) that end up classified as `duplicates/trash` because the classification rules don't distinguish these paths from trash. These originals are now safely preserved, but ideally should be reclassified to a proper category.

**Potential future approaches (offer user choice):**

- **Conservative (current)**: Always preserve originals. Accept minor waste from all-trash groups.
- **Smart filter**: Before excluding originals, check if at least one non-plan copy survives. Only exclude originals that would be the last copy. Requires a cross-plan survivorship query.
- **Interactive review**: For groups where all copies would be deleted, present them to the user in batches (by path pattern) for keep/delete decisions.
- **Reclassification**: Add a spot-check sub-phase that identifies originals classified as `duplicates/trash` in non-backup paths and prompts the user to reclassify them before plan creation.

### Phase 5: Execution

**Goal:** Safely execute approved plans.

1. For each approved plan, run `migrate_execute` with `execute=true`.
2. Monitor progress and report completion.
3. Run `verify` on completed plans.
4. Report final space reclaimed.

### Phase 6: Reorganization (Optional)

**Goal:** Restructure the filesystem according to a target layout.

This phase is triggered by user request, not automatically.

1. Analyze current top-level structure and file distribution.
2. Propose a target structure based on security zones / backup policy (as in migration-plan.md).
3. Present the proposal to the user for feedback. Iterate on structure.
4. Once approved, create migration plans to move files from current paths to target paths.
5. Execute in priority order (as defined in migration-plan.md):
   a. Extract sensitive files → `private/`
   b. Consolidate service directories
   c. Move backup trees → `archive/legacy-backups/`
   d. Merge media directories
   e. Photo triage and dedup
   f. Delete verified-redundant directories

## Error Handling

- If any phase fails, report the error and ask user how to proceed (retry, skip, abort).
- Never auto-proceed past a failed spot-check.
- All destructive operations require explicit user approval via the plan approve/execute flow.

## Database Access Rules

- **Never access the ordne database directly.** Do not use `sqlite3`, `litecli`, or any database CLI/library via Bash to read or write the database.
- All reads: use `db_query` (MCP) or `ordne` CLI commands.
- All mutations: use purpose-built MCP tools (`plan_create`, `plan_approve`, `migrate_execute`, `classify`, etc.) or `ordne` CLI subcommands.
- If an operation is blocked because no MCP tool exists for it, implement the tool first — never work around the control layer.

## Dependencies

- MCP tools: `drive_list`, `scan`, `dedup_refresh`, `classify_auto`, `classify_pattern`, `plan_create`, `plan_approve`, `plan_show`, `migrate_execute`, `verify`, `db_query` (new)
- File tools: Read/Edit for `ordne.toml` manipulation
- The `db_query` MCP tool (see docs/mcp-db-query.md) is required for spot-checks and analysis

## Skill Output

The skill produces:
- Updated `ordne.toml` with new/refined rules
- Classification of all files on the target drive
- Validated duplicate grouping with safe original selection
- Executed cleanup plans with verification
- (Optional) Migration plans for filesystem reorganization
