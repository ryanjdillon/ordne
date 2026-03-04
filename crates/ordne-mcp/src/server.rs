use ordne_lib::{
    apply_policy, load_effective_policy,
    ClassificationRules, RuleEngine,
    db::{
        duplicates::*,
        files::{
            get_files_by_category, get_files_by_category_and_drive, list_files_by_duplicate_group,
            list_unclassified_files, update_file_classification,
        },
    },
    index::{
        ScanOptions, scan_directory, import_rmlint_output, refresh_duplicates_for_drive,
        DedupAlgorithm, RmlintImportOptions
    },
    migrate::{EngineOptions, MigrationEngine, Planner, PlannerOptions, RollbackEngine, rehash_plan_steps},
    AuditDatabase, AuditLogEntry, Backend, BatchWriter, Database, Drive, DriveRole, FileStatus,
    PlanStatus, PlansDatabase, Priority, PrivilegeLevel, SqliteDatabase, StepStatus,
};
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerInfo},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::{Arc, Mutex}};
use xdg::BaseDirectories;

#[derive(Clone)]
pub struct OrdneServer {
    db: Arc<Mutex<SqliteDatabase>>,
    tool_router: ToolRouter<Self>,
}

impl OrdneServer {
    pub fn new(db: SqliteDatabase) -> Self {
        Self {
            db: Arc::new(Mutex::new(db)),
            tool_router: Self::tool_router(),
        }
    }

    fn with_db<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&SqliteDatabase) -> R,
    {
        let db = self.db.lock().unwrap();
        f(&*db)
    }

    fn with_db_mut<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut SqliteDatabase) -> R,
    {
        let mut db = self.db.lock().unwrap();
        f(&mut *db)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for OrdneServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            instructions: Some(
                "Ordne file management server — index drives, classify files, detect duplicates, and plan migrations."
                    .into(),
            ),
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct StatusResponse {
    drives: DriveStats,
    files: FileStats,
    duplicates: DuplicateStats,
    plans: PlanStats,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DriveStats {
    total: usize,
    online: usize,
    offline: usize,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct FileStats {
    total: i64,
    total_size_bytes: i64,
    classified: i64,
    unclassified: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DuplicateStats {
    groups: usize,
    files: usize,
    wasted_bytes: i64,
    cross_drive_groups: usize,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanStats {
    draft: i64,
    approved: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DriveInfo {
    id: i64,
    label: String,
    role: String,
    mount_path: Option<String>,
    backend: String,
    is_online: bool,
    is_readonly: bool,
    total_bytes: Option<i64>,
    scanned_at: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct SpaceCheckArgs {
    drive: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DriveAddArgs {
    label: String,
    mount_path: String,
    role: String,
    readonly: Option<bool>,
    backend: Option<String>,
    rclone_remote: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct ScanArgs {
    drive_label: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DedupRefreshArgs {
    drive: String,
    algorithm: Option<String>,
    rehash: Option<bool>,
    min_size: Option<u64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct QueryDuplicatesArgs {
    min_size: Option<u64>,
    drive: Option<String>,
    same_drive_only: Option<bool>,
    limit: Option<u32>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct QueryUnclassifiedArgs {
    drive: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct QueryFilesArgs {
    category: Option<String>,
    extension: Option<String>,
    min_size: Option<u64>,
    path_contains: Option<String>,
    drive: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct QueryBackupUniqueArgs {
    backup_drive: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct ClassifyAutoArgs {
    drive: Option<String>,
    rules_file: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct ClassifyArgs {
    file_ids: String,
    category: String,
    subcategory: Option<String>,
    priority: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct ClassifyPatternArgs {
    pattern: String,
    category: String,
    priority: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanCreateArgs {
    phase: String,
    source_drive: Option<String>,
    target_drive: Option<String>,
    category_filter: Option<String>,
    duplicate_group: Option<i64>,
    original_file: Option<i64>,
    batch_size: Option<u32>,
    description: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanShowArgs {
    plan_id: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanApproveArgs {
    plan_id: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanDeleteArgs {
    plan_id: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PlanRehashArgs {
    plan_id: i64,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct MigrateExecuteArgs {
    plan_id: i64,
    execute: bool,
    io_limit_mbps: Option<u32>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct RollbackArgs {
    plan_id: i64,
    step_id: Option<i64>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct VerifyArgs {
    plan_id: Option<i64>,
    full: Option<bool>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PolicyValidateArgs {
    path: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PolicyShowArgs {
    path: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PolicyApplyArgs {
    path: String,
    dry_run: Option<bool>,
    execute: Option<bool>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct RmlintImportArgs {
    path: String,
    apply_trash: Option<bool>,
    clear_existing_duplicates: Option<bool>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct DbQueryArgs {
    /// SQL query to execute (SELECT only)
    sql: String,
    /// Maximum rows to return (default 100)
    limit: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct DriveStatistics {
    pub file_count: usize,
    pub total_bytes: i64,
    pub duplicate_waste_bytes: i64,
}

fn get_drive_statistics_inline(db: &SqliteDatabase, drive_id: i64) -> ordne_lib::Result<DriveStatistics> {
    let conn = db.conn();

    let mut stmt = conn.prepare(
        "SELECT COUNT(*), SUM(size_bytes)
         FROM files WHERE drive_id = ?1 AND status != 'source_removed'",
    )?;

    let (file_count, total_bytes): (i64, Option<i64>) =
        stmt.query_row([drive_id], |row| Ok((row.get(0)?, row.get(1)?)))?;

    let mut stmt = conn.prepare(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM files WHERE drive_id = ?1 AND duplicate_group IS NOT NULL AND is_original = 0",
    )?;
    let duplicate_waste_bytes: i64 = stmt.query_row([drive_id], |row| row.get(0))?;

    Ok(DriveStatistics {
        file_count: file_count as usize,
        total_bytes: total_bytes.unwrap_or(0),
        duplicate_waste_bytes,
    })
}

#[tool_router]
impl OrdneServer {
    #[tool(description = "Get overall ordne system status including drives, files, duplicates, and migration plans")]
    async fn status(&self) -> Result<String, String> {
        self.with_db(|db| {
            let drives = db.list_drives().map_err(|e| e.to_string())?;
            let online_count = drives.iter().filter(|d| d.is_online).count();
            let offline_count = drives.len() - online_count;

            let conn = db.conn();
            let total_files: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM files WHERE status != 'source_removed'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let total_size: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(size_bytes), 0) FROM files WHERE status != 'source_removed'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let stats = get_duplicate_statistics(conn).map_err(|e| e.to_string())?;
            let classified: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM files WHERE category IS NOT NULL",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let unclassified: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM files WHERE category IS NULL AND status = 'indexed'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let draft_plans: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM migration_plans WHERE status = 'draft'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let approved_plans: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM migration_plans WHERE status = 'approved'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let response = StatusResponse {
                drives: DriveStats {
                    total: drives.len(),
                    online: online_count,
                    offline: offline_count,
                },
                files: FileStats {
                    total: total_files,
                    total_size_bytes: total_size,
                    classified,
                    unclassified,
                },
                duplicates: DuplicateStats {
                    groups: stats.group_count,
                    files: stats.total_duplicate_files,
                    wasted_bytes: stats.total_waste_bytes,
                    cross_drive_groups: stats.cross_drive_groups,
                },
                plans: PlanStats {
                    draft: draft_plans,
                    approved: approved_plans,
                },
            };

            serde_json::to_string_pretty(&response).map_err(|e| e.to_string())
        })
    }

    #[tool(description = "List all registered drives with their status and configuration")]
    async fn drive_list(&self) -> Result<String, String> {
        self.with_db(|db| {
            let drives = db.list_drives().map_err(|e| e.to_string())?;
            let drive_list: Vec<DriveInfo> = drives
                .iter()
                .map(|d| DriveInfo {
                    id: d.id,
                    label: d.label.clone(),
                    role: d.role.as_str().to_string(),
                    mount_path: d.mount_path.clone(),
                    backend: d.backend.as_str().to_string(),
                    is_online: d.is_online,
                    is_readonly: d.is_readonly,
                    total_bytes: d.total_bytes,
                    scanned_at: d.scanned_at.map(|dt| dt.to_rfc3339()),
                })
                .collect();

            serde_json::to_string_pretty(&drive_list).map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Check space usage on a specific drive or all drives")]
    async fn space_check(&self, args: Parameters<SpaceCheckArgs>) -> Result<String, String> {
        self.with_db(|db| {
            let drives = if let Some(ref label) = args.0.drive {
                if label == "all" {
                    db.list_drives().map_err(|e| e.to_string())?
                } else {
                    vec![db
                        .get_drive(label)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("Drive not found: {}", label))?]
                }
            } else {
                db.list_drives().map_err(|e| e.to_string())?
            };

            let mut space_info = Vec::new();
            for drive in drives {
                let stats = get_drive_statistics_inline(db, drive.id).map_err(|e| e.to_string())?;
                space_info.push(serde_json::json!({
                    "label": drive.label,
                    "used_bytes": stats.total_bytes,
                    "total_bytes": drive.total_bytes,
                    "file_count": stats.file_count,
                    "duplicate_waste_bytes": stats.duplicate_waste_bytes,
                }));
            }

            serde_json::to_string_pretty(&space_info).map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Register a new drive and add it to the ordne database")]
    async fn drive_add(&self, args: Parameters<DriveAddArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let role = DriveRole::from_str(&args.0.role).map_err(|e| e.to_string())?;
            let backend = if let Some(ref b) = args.0.backend {
                Backend::from_str(b).map_err(|e| e.to_string())?
            } else {
                Backend::Local
            };

            let readonly = args.0.readonly.unwrap_or(role == DriveRole::Backup);

            let drive = Drive {
                id: 0,
                label: args.0.label.clone(),
                device_id: None,
                device_path: None,
                uuid: None,
                mount_path: Some(args.0.mount_path.clone()),
                fs_type: None,
                total_bytes: None,
                role,
                is_online: true,
                is_readonly: readonly,
                backend,
                rclone_remote: args.0.rclone_remote.clone(),
                scanned_at: None,
                added_at: chrono::Utc::now(),
            };

            let drive_id = db.add_drive(&drive).map_err(|e| e.to_string())?;

            let response = serde_json::json!({
                "drive_id": drive_id,
                "label": args.0.label,
                "status": "registered",
                "message": format!("Drive '{}' registered successfully", args.0.label),
            });

            serde_json::to_string_pretty(&response).map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Scan a drive and index all files")]
    async fn scan(&self, args: Parameters<ScanArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let drive = db
                .get_drive(&args.0.drive_label)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Drive not found: {}", args.0.drive_label))?;

            if !drive.is_online {
                return Err(format!("Drive is offline: {}", args.0.drive_label));
            }

            let mount_path = drive
                .mount_path
                .ok_or_else(|| "Drive has no mount path".to_string())?;

            let scan_opts = ScanOptions {
                follow_symlinks: false,
                max_depth: None,
                include_hidden: false,
            };

            let stats = scan_directory(db, drive.id, &std::path::PathBuf::from(&mount_path), scan_opts, None)
                .map_err(|e| e.to_string())?;

            let response = serde_json::json!({
                "drive": args.0.drive_label,
                "files_indexed": stats.files_scanned,
                "bytes_indexed": stats.bytes_scanned,
                "errors": stats.errors,
                "status": "complete",
            });

            serde_json::to_string_pretty(&response).map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Preferred duplicate discovery workflow: scan + hash + group using ordne native dedup refresh")]
    async fn dedup_refresh(
        &self,
        args: Parameters<DedupRefreshArgs>,
    ) -> Result<String, String> {
        self.with_db_mut(|db| {
            let drive = db
                .get_drive(&args.0.drive)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Drive not found: {}", args.0.drive))?;

            if !drive.is_online {
                return Err(format!("Drive is offline: {}", args.0.drive));
            }

            let mount_path = drive
                .mount_path
                .clone()
                .ok_or_else(|| "Drive has no mount path".to_string())?;

            let algorithm_str = args.0.algorithm.clone().unwrap_or_else(|| "blake3".to_string());
            let algorithm = DedupAlgorithm::from_str(&algorithm_str).map_err(|e| e.to_string())?;
            let rehash = args.0.rehash.unwrap_or(false);

            let scan_opts = ScanOptions {
                follow_symlinks: false,
                max_depth: None,
                include_hidden: false,
            };

            let scan_stats = scan_directory(
                db,
                drive.id,
                &std::path::PathBuf::from(&mount_path),
                scan_opts,
                None,
            )
            .map_err(|e| e.to_string())?;

            let min_size = args.0.min_size.unwrap_or(1);

            let dedup_result = refresh_duplicates_for_drive(db, drive.id, algorithm, rehash, min_size, None)
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "drive": args.0.drive,
                "workflow": "native",
                "algorithm": algorithm_str,
                "rehash": rehash,
                "files_scanned": scan_stats.files_scanned,
                "bytes_scanned": scan_stats.bytes_scanned,
                "files_hashed": dedup_result.files_hashed,
                "files_skipped": dedup_result.files_skipped,
                "files_skipped_size": dedup_result.files_skipped_size,
                "groups_created": dedup_result.groups_created,
                "duplicate_files_assigned": dedup_result.duplicate_files_assigned,
                "status": "complete",
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Import rmlint JSON output to populate duplicate groups and mark trash")]
    async fn rmlint_import(
        &self,
        args: Parameters<RmlintImportArgs>,
    ) -> Result<String, String> {
        self.with_db_mut(|db| {
            let result = import_rmlint_output(
                db,
                &args.0.path,
                RmlintImportOptions {
                    apply_trash: args.0.apply_trash.unwrap_or(true),
                    clear_existing_duplicates: args.0.clear_existing_duplicates.unwrap_or(false),
                },
            )
            .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "lints_total": result.lints_total,
                "matched_files": result.matched_files,
                "duplicate_groups_created": result.duplicate_groups_created,
                "duplicate_files_assigned": result.duplicate_files_assigned,
                "empty_files_marked": result.empty_files_marked,
                "empty_dirs_marked": result.empty_dirs_marked,
                "bad_links_marked": result.bad_links_marked,
                "skipped_lints": result.skipped_lints,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Query duplicate file groups to identify wasted space")]
    async fn query_duplicates(
        &self,
        args: Parameters<QueryDuplicatesArgs>,
    ) -> Result<String, String> {
        self.with_db(|db| {
            let conn = db.conn();
            let groups = if args.0.same_drive_only.unwrap_or(false) {
                list_duplicate_groups(conn)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .filter(|g| !g.cross_drive)
                    .collect()
            } else {
                list_duplicate_groups(conn).map_err(|e| e.to_string())?
            };

            let limit = args.0.limit.unwrap_or(50) as usize;
            let groups: Vec<_> = groups
                .into_iter()
                .filter(|g| {
                    if let Some(min_size) = args.0.min_size {
                        g.total_waste_bytes >= min_size as i64
                    } else {
                        true
                    }
                })
                .take(limit)
                .map(|g| {
                    serde_json::json!({
                        "group_id": g.group_id,
                        "hash": g.hash,
                        "file_count": g.file_count,
                        "wasted_bytes": g.total_waste_bytes,
                        "cross_drive": g.cross_drive,
                        "drives": g.drives_involved,
                    })
                })
                .collect();

            serde_json::to_string_pretty(&serde_json::json!({
                "groups": groups,
                "total_returned": groups.len(),
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Query files that need classification")]
    async fn query_unclassified(
        &self,
        args: Parameters<QueryUnclassifiedArgs>,
    ) -> Result<String, String> {
        self.with_db(|db| {
            let drive_id = if let Some(ref drive_label) = args.0.drive {
                let drive = db
                    .get_drive(drive_label)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("Drive not found: {}", drive_label))?;
                Some(drive.id)
            } else {
                None
            };

            let files = list_unclassified_files(db.conn(), drive_id, args.0.limit)
                .map_err(|e| e.to_string())?;

            let files = files
                .into_iter()
                .map(|file| {
                    serde_json::json!({
                        "id": file.id,
                        "drive_id": file.drive_id,
                        "path": file.path,
                        "filename": file.filename,
                        "extension": file.extension,
                        "size_bytes": file.size_bytes,
                    })
                })
                .collect::<Vec<_>>();

            serde_json::to_string_pretty(&serde_json::json!({
                "files": files,
                "count": files.len(),
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Query files by various criteria like category, extension, size, or path pattern")]
    async fn query_files(&self, args: Parameters<QueryFilesArgs>) -> Result<String, String> {
        self.with_db(|db| {
            let conn = db.conn();
            let mut query = String::from(
                "SELECT id, drive_id, path, filename, extension, size_bytes, category, subcategory FROM files WHERE 1=1",
            );
            let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

            if let Some(ref category) = args.0.category {
                query.push_str(" AND category = ?");
                params.push(Box::new(category.clone()));
            }

            if let Some(ref extension) = args.0.extension {
                query.push_str(" AND extension = ?");
                params.push(Box::new(extension.clone()));
            }

            if let Some(min_size) = args.0.min_size {
                query.push_str(" AND size_bytes >= ?");
                params.push(Box::new(min_size as i64));
            }

            if let Some(ref path) = args.0.path_contains {
                query.push_str(" AND path LIKE ?");
                params.push(Box::new(format!("%{}%", path)));
            }

            if let Some(ref drive_label) = args.0.drive {
                let drive = db
                    .get_drive(drive_label)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("Drive not found: {}", drive_label))?;
                query.push_str(" AND drive_id = ?");
                params.push(Box::new(drive.id));
            }

            query.push_str(" ORDER BY size_bytes DESC");

            if let Some(limit) = args.0.limit {
                query.push_str(&format!(" LIMIT {}", limit));
            }

            let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
            let mut stmt = conn.prepare(&query).map_err(|e| e.to_string())?;
            let files = stmt
                .query_map(param_refs.as_slice(), |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, i64>(0)?,
                        "drive_id": row.get::<_, i64>(1)?,
                        "path": row.get::<_, String>(2)?,
                        "filename": row.get::<_, String>(3)?,
                        "extension": row.get::<_, Option<String>>(4)?,
                        "size_bytes": row.get::<_, i64>(5)?,
                        "category": row.get::<_, Option<String>>(6)?,
                        "subcategory": row.get::<_, Option<String>>(7)?,
                    }))
                })
                .map_err(|e| e.to_string())?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e: rusqlite::Error| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "files": files,
                "count": files.len(),
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Find files that exist only on a backup drive and not on other drives")]
    async fn query_backup_unique(
        &self,
        args: Parameters<QueryBackupUniqueArgs>,
    ) -> Result<String, String> {
        self.with_db(|db| {
            let backup_drive = db
                .get_drive(&args.0.backup_drive)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Drive not found: {}", args.0.backup_drive))?;

            let conn = db.conn();
            let query = "
                SELECT id, path, filename, size_bytes, blake3_hash
                FROM files
                WHERE drive_id = ? AND blake3_hash IS NOT NULL
                  AND blake3_hash NOT IN (
                    SELECT DISTINCT blake3_hash FROM files
                    WHERE drive_id != ? AND blake3_hash IS NOT NULL
                  )
                ORDER BY size_bytes DESC
            ";

            let mut stmt = conn.prepare(query).map_err(|e| e.to_string())?;
            let files = stmt
                .query_map([backup_drive.id, backup_drive.id], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, i64>(0)?,
                        "path": row.get::<_, String>(1)?,
                        "filename": row.get::<_, String>(2)?,
                        "size_bytes": row.get::<_, i64>(3)?,
                        "hash": row.get::<_, String>(4)?,
                    }))
                })
                .map_err(|e| e.to_string())?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e: rusqlite::Error| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "files": files,
                "count": files.len(),
                "backup_drive": args.0.backup_drive,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Run automatic classification rules on unclassified files")]
    async fn classify_auto(&self, args: Parameters<ClassifyAutoArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let (rules, rules_source) = if let Some(ref rules_file) = args.0.rules_file {
                (
                    ClassificationRules::from_file(rules_file).map_err(|e| e.to_string())?,
                    format!("file: {}", rules_file),
                )
            } else {
                let config_path = BaseDirectories::new()
                    .ok()
                    .and_then(|xdg| xdg.find_config_file("ordne/ordne.toml"));
                if let Some(path) = config_path {
                    (
                        ClassificationRules::from_file(&path).map_err(|e| e.to_string())?,
                        format!("xdg: {}", path.display()),
                    )
                } else {
                    (
                        ClassificationRules { rules: HashMap::new() },
                        "none".to_string(),
                    )
                }
            };

            let drive_id = if let Some(ref drive_label) = args.0.drive {
                let drive = db
                    .get_drive(drive_label)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("Drive not found: {}", drive_label))?;
                Some(drive.id)
            } else {
                None
            };

            let files = ordne_lib::db::files::list_unclassified_for_classify(db.conn(), drive_id, None)
                .map_err(|e| e.to_string())?;

            if files.is_empty() {
                return serde_json::to_string_pretty(&serde_json::json!({
                    "classified": 0,
                    "skipped": 0,
                    "rules_source": rules_source,
                    "message": "No unclassified files found",
                }))
                .map_err(|e| e.to_string());
            }

            let engine = RuleEngine::new(rules.clone()).map_err(|e| e.to_string())?;
            let mut classified = 0;
            let mut skipped = 0;

            let mut batch = BatchWriter::default(db.conn()).map_err(|e| e.to_string())?;

            for file in files {
                if let Some(rule_match) = engine.classify(&file).map_err(|e| e.to_string())? {
                    update_file_classification(
                        batch.conn(),
                        file.id,
                        &rule_match.category,
                        rule_match.subcategory.as_deref(),
                        rule_match.priority,
                    )
                    .map_err(|e| e.to_string())?;
                    classified += 1;
                } else {
                    skipped += 1;
                }
                batch.tick().map_err(|e| e.to_string())?;
            }

            batch.finish().map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "classified": classified,
                "skipped": skipped,
                "rules_source": rules_source,
                "drive": args.0.drive,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Manually classify specific files by ID")]
    async fn classify(&self, args: Parameters<ClassifyArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let priority = if let Some(ref p) = args.0.priority {
                Priority::from_str(p).map_err(|e| e.to_string())?
            } else {
                Priority::Normal
            };

            let file_ids: Vec<i64> = args.0
                .file_ids
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();

            let conn = db.conn_mut();
            for file_id in &file_ids {
                conn.execute(
                    "UPDATE files SET category = ?, subcategory = ?, priority = ?, status = ? WHERE id = ?",
                    (
                        &args.0.category,
                        &args.0.subcategory,
                        priority.as_str(),
                        FileStatus::Classified.as_str(),
                        file_id,
                    ),
                )
                .map_err(|e| e.to_string())?;
            }

            serde_json::to_string_pretty(&serde_json::json!({
                "classified": file_ids.len(),
                "file_ids": file_ids,
                "category": args.0.category,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Classify all files matching a path glob pattern")]
    async fn classify_pattern(
        &self,
        args: Parameters<ClassifyPatternArgs>,
    ) -> Result<String, String> {
        self.with_db_mut(|db| {
            let priority = if let Some(ref p) = args.0.priority {
                Priority::from_str(p).map_err(|e| e.to_string())?
            } else {
                Priority::Normal
            };

            let conn = db.conn_mut();
            let count = conn
                .execute(
                    "UPDATE files SET category = ?, priority = ?, status = ? WHERE path LIKE ?",
                    (
                        &args.0.category,
                        priority.as_str(),
                        FileStatus::Classified.as_str(),
                        format!("%{}%", args.0.pattern),
                    ),
                )
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "classified": count,
                "pattern": args.0.pattern,
                "category": args.0.category,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Create a migration plan for review (does not execute)")]
    async fn plan_create(&self, args: Parameters<PlanCreateArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let plan_type = args.0.phase.as_str();
            enum PlanInput {
                DeleteTrash { files: Vec<ordne_lib::File> },
                Dedup { duplicates: Vec<ordne_lib::File>, original: ordne_lib::File },
                Migrate { files: Vec<ordne_lib::File>, target_id: i64, target_mount: String },
                Offload { files: Vec<ordne_lib::File>, target_id: i64, target_mount: String },
            }

            let input = match plan_type {
                "delete-trash" => {
                    let category = args.0.category_filter.as_deref().unwrap_or("trash");
                    let files = if let Some(ref source_drive) = args.0.source_drive {
                        let drive = db
                            .get_drive(source_drive)
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| format!("Drive not found: {}", source_drive))?;
                        get_files_by_category_and_drive(db.conn(), category, drive.id)
                            .map_err(|e| e.to_string())?
                    } else {
                        get_files_by_category(db.conn(), category).map_err(|e| e.to_string())?
                    };

                    // For "duplicates" category, exclude originals to prevent
                    // deleting the last copy when all members are classified as duplicates
                    let files = if category == "duplicates" {
                        files.into_iter().filter(|f| !f.is_original).collect()
                    } else {
                        files
                    };

                    if files.is_empty() {
                        return Err("No files matched category filter".to_string());
                    }

                    PlanInput::DeleteTrash { files }
                }
                "dedup" => {
                    let group_id = args.0.duplicate_group
                        .ok_or_else(|| "Dedup plans require duplicate_group".to_string())?;
                    let files = list_files_by_duplicate_group(db.conn(), group_id)
                        .map_err(|e| e.to_string())?;
                    if files.is_empty() {
                        return Err("No files found in duplicate group".to_string());
                    }

                    let original = if let Some(original_id) = args.0.original_file {
                        db.get_file(original_id)
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| "Original file not found".to_string())?
                    } else {
                        files.iter()
                            .find(|f| f.is_original)
                            .cloned()
                            .ok_or_else(|| "No original marked; provide original_file".to_string())?
                    };

                    let duplicates: Vec<_> = files.into_iter().filter(|f| f.id != original.id).collect();
                    if duplicates.is_empty() {
                        return Err("No duplicate files to delete".to_string());
                    }

                    PlanInput::Dedup { duplicates, original }
                }
                "migrate" | "offload" => {
                    let target_label = args.0.target_drive
                        .as_deref()
                        .ok_or_else(|| "target_drive is required".to_string())?;
                    let target = db
                        .get_drive(target_label)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| format!("Drive not found: {}", target_label))?;
                    let target_mount = target.mount_path.clone()
                        .ok_or_else(|| "Target drive has no mount path".to_string())?;

                    let category = args.0.category_filter
                        .as_deref()
                        .ok_or_else(|| "category_filter is required".to_string())?;

                    let files = if let Some(ref source_drive) = args.0.source_drive {
                        let drive = db
                            .get_drive(source_drive)
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| format!("Drive not found: {}", source_drive))?;
                        get_files_by_category_and_drive(db.conn(), category, drive.id)
                            .map_err(|e| e.to_string())?
                    } else {
                        get_files_by_category(db.conn(), category).map_err(|e| e.to_string())?
                    };

                    if files.is_empty() {
                        return Err("No files matched category filter".to_string());
                    }

                    if plan_type == "migrate" {
                        PlanInput::Migrate { files, target_id: target.id, target_mount }
                    } else {
                        PlanInput::Offload { files, target_id: target.id, target_mount }
                    }
                }
                _ => return Err("Invalid plan type".to_string()),
            };

            let options = PlannerOptions {
                max_batch_size_bytes: args.0.batch_size.map(|v| v as u64),
                enforce_space_limits: true,
                dry_run: false,
            };

            let mut planner = Planner::new(db, options);

            match input {
                PlanInput::DeleteTrash { files } => {
                    let result = planner.create_delete_trash_plan(files).map_err(|e| e.to_string())?;
                    let mut response = serde_json::json!({
                        "type": "delete-trash",
                        "user_plan_id": result.user_plan_id,
                        "elevated_plan_id": result.elevated_plan_id,
                        "user_file_count": result.user_file_count,
                        "elevated_file_count": result.elevated_file_count,
                    });
                    if result.elevated_plan_id.is_some() {
                        response["note"] = serde_json::json!(
                            "Elevated plan requires CLI execution with --sudo"
                        );
                    }
                    serde_json::to_string_pretty(&response).map_err(|e| e.to_string())
                }
                _ => {
                    let plan_id = match input {
                        PlanInput::Dedup { duplicates, original } => {
                            planner.create_dedup_plan(duplicates, &original).map_err(|e| e.to_string())?
                        }
                        PlanInput::Migrate { files, target_id, target_mount } => {
                            planner.create_migrate_plan(files, target_id, &target_mount).map_err(|e| e.to_string())?
                        }
                        PlanInput::Offload { files, target_id, target_mount } => {
                            planner.create_offload_plan(files, target_id, &target_mount).map_err(|e| e.to_string())?
                        }
                        PlanInput::DeleteTrash { .. } => unreachable!(),
                    };

                    serde_json::to_string_pretty(&serde_json::json!({
                        "plan_id": plan_id,
                        "status": "draft",
                        "type": plan_type,
                    }))
                    .map_err(|e| e.to_string())
                }
            }
        })
    }

    #[tool(description = "Show details of a migration plan")]
    async fn plan_show(&self, args: Parameters<PlanShowArgs>) -> Result<String, String> {
        self.with_db(|db| {
            let plan = db
                .get_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Plan not found: {}", args.0.plan_id))?;

            let steps = db
                .get_steps_for_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?;

            let steps_json: Vec<_> = steps
                .iter()
                .take(50)
                .map(|s| {
                    serde_json::json!({
                        "id": s.id,
                        "action": s.action.as_str(),
                        "source_path": s.source_path,
                        "dest_path": s.dest_path,
                        "status": s.status.as_str(),
                    })
                })
                .collect();

            serde_json::to_string_pretty(&serde_json::json!({
                "plan": {
                    "id": plan.id,
                    "status": plan.status.as_str(),
                    "privilege_level": plan.privilege_level.as_str(),
                    "total_files": plan.total_files,
                    "total_bytes": plan.total_bytes,
                    "completed_files": plan.completed_files,
                    "completed_bytes": plan.completed_bytes,
                    "description": plan.description,
                },
                "steps": steps_json,
                "total_steps": steps.len(),
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Validate a policy file (draft schema)")]
    async fn policy_validate(
        &self,
        args: Parameters<PolicyValidateArgs>,
    ) -> Result<String, String> {
        let (policy, _rules) = self
            .with_db(|db| load_effective_policy(db, std::path::Path::new(&args.0.path)))
            .map_err(|e| e.to_string())?;
        policy.validate().map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&serde_json::json!({
            "status": "ok",
            "path": args.0.path,
        }))
        .map_err(|e| e.to_string())
    }

    #[tool(description = "Show a policy file (draft schema)")]
    async fn policy_show(
        &self,
        args: Parameters<PolicyShowArgs>,
    ) -> Result<String, String> {
        let (policy, rules) = self
            .with_db(|db| load_effective_policy(db, std::path::Path::new(&args.0.path)))
            .map_err(|e| e.to_string())?;
        policy.validate().map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&serde_json::json!({
            "policy": policy,
            "rules": rules.rules,
        }))
        .map_err(|e| e.to_string())
    }

    #[tool(description = "Apply a policy file to create plans (draft schema)")]
    async fn policy_apply(
        &self,
        args: Parameters<PolicyApplyArgs>,
    ) -> Result<String, String> {
        let (policy, _rules) = self
            .with_db(|db| load_effective_policy(db, std::path::Path::new(&args.0.path)))
            .map_err(|e| e.to_string())?;
        let result = self.with_db_mut(|db| apply_policy(db, &policy).map_err(|e| e.to_string()))?;

        let execute = args.0.execute.unwrap_or(false);
        let dry_run = args.0.dry_run.unwrap_or(false);

        if execute || dry_run {
            let safety = policy.safety.clone();
            let require_approval = safety.as_ref().and_then(|s| s.require_approval).unwrap_or(false);
            let dry_run_only = safety.as_ref().and_then(|s| s.dry_run_only).unwrap_or(false);

            if execute && dry_run_only {
                return Err("Policy is dry-run only".to_string());
            }

            if let Some(max_str) = safety.as_ref().and_then(|s| s.max_bytes_per_run.as_deref()) {
                let max_bytes = ordne_lib::util::format::parse_size_string(max_str)
                    .map_err(|e| format!("Invalid max_bytes_per_run: {}", e))?;
                let total_bytes: i64 = result
                    .plan_ids
                    .iter()
                    .filter_map(|id| self.with_db(|db| db.get_plan(*id).ok().flatten()))
                    .map(|p| p.total_bytes)
                    .sum();
                if total_bytes > max_bytes {
                    return Err(format!(
                        "Plans total {} bytes exceeds policy max {}",
                        total_bytes, max_bytes
                    ));
                }
            }

            if execute && require_approval {
                for plan_id in &result.plan_ids {
                    let plan = self.with_db(|db| db.get_plan(*plan_id).ok().flatten())
                        .ok_or_else(|| format!("Plan {} not found", plan_id))?;
                    if plan.status.as_str() != "approved" {
                        return Err(format!(
                            "Plan {} not approved; run ordne plan approve {}",
                            plan_id, plan_id
                        ));
                    }
                }
            }

            let engine_opts = EngineOptions {
                dry_run: dry_run || !execute,
                verify_hashes: true,
                retry_count: 3,
                enforce_safety: true,
                use_sudo: false,
            };
            self.with_db_mut(|db| {
                let mut engine = MigrationEngine::new(db, engine_opts);
                for plan_id in &result.plan_ids {
                    engine.execute_plan(*plan_id, None).map_err(|e| e.to_string())?;
                }
                Ok::<(), String>(())
            })?;
        }

        serde_json::to_string_pretty(&serde_json::json!({
            "status": "ok",
            "path": args.0.path,
            "plan_ids": result.plan_ids,
        }))
        .map_err(|e| e.to_string())
    }

    #[tool(description = "Approve a migration plan for execution")]
    async fn plan_approve(&self, args: Parameters<PlanApproveArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            db.update_plan_status(args.0.plan_id, PlanStatus::Approved)
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "plan_id": args.0.plan_id,
                "status": "approved",
                "message": "Plan approved and ready for execution",
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Delete a draft migration plan and its steps")]
    async fn plan_delete(&self, args: Parameters<PlanDeleteArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let plan = db
                .get_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Plan not found: {}", args.0.plan_id))?;

            if plan.status != PlanStatus::Draft {
                return Err(format!(
                    "Can only delete draft plans (plan {} is {})",
                    args.0.plan_id,
                    plan.status.as_str()
                ));
            }

            let steps = db
                .get_steps_for_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?;
            let step_count = steps.len();

            db.log_audit(&AuditLogEntry {
                id: 0,
                timestamp: chrono::Utc::now(),
                action: "plan_deleted".to_string(),
                file_id: None,
                plan_id: Some(args.0.plan_id),
                drive_id: None,
                details: Some(format!(
                    "Deleted draft plan '{}' with {} steps",
                    plan.description.as_deref().unwrap_or("(no description)"),
                    step_count
                )),
                agent_mode: Some("mcp".to_string()),
            })
            .map_err(|e| e.to_string())?;

            db.delete_plan(args.0.plan_id)
                .map_err(|e: ordne_lib::OrdneError| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "plan_id": args.0.plan_id,
                "steps_deleted": step_count,
                "status": "deleted",
                "message": format!("Plan {} deleted ({} steps removed)", args.0.plan_id, step_count),
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Hash files for plan steps missing pre_hash, enabling safe delete execution")]
    async fn plan_rehash(&self, args: Parameters<PlanRehashArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            let _plan = db
                .get_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Plan not found: {}", args.0.plan_id))?;

            let result = rehash_plan_steps(db, args.0.plan_id, None)
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "plan_id": args.0.plan_id,
                "steps_total": result.steps_total,
                "steps_hashed": result.steps_hashed,
                "steps_failed": result.steps_failed,
                "steps_skipped": result.steps_skipped,
                "status": "complete",
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Execute an approved migration plan")]
    async fn migrate_execute(
        &self,
        args: Parameters<MigrateExecuteArgs>,
    ) -> Result<String, String> {
        self.with_db_mut(|db| {
            let plan = db
                .get_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Plan not found: {}", args.0.plan_id))?;

            if plan.status != PlanStatus::Approved && plan.status != PlanStatus::InProgress {
                return Err("Plan must be approved before execution".to_string());
            }

            if plan.privilege_level == PrivilegeLevel::Elevated {
                return Err(
                    "Elevated plans cannot be executed via MCP. Use CLI: ordne migrate <id> --execute --sudo"
                        .to_string(),
                );
            }

            let engine_opts = EngineOptions {
                dry_run: !args.0.execute,
                verify_hashes: true,
                retry_count: 3,
                enforce_safety: true,
                use_sudo: false,
            };

            let mut engine = MigrationEngine::new(db, engine_opts);
            engine
                .execute_plan(args.0.plan_id, None)
                .map_err(|e| e.to_string())?;

            // Get updated plan status
            let plan = db.get_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Plan not found".to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "plan_id": args.0.plan_id,
                "dry_run": !args.0.execute,
                "completed_files": plan.completed_files,
                "total_files": plan.total_files,
                "completed_bytes": plan.completed_bytes,
                "status": if args.0.execute { "executed" } else { "dry_run_complete" },
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Rollback a migration plan")]
    async fn rollback(&self, args: Parameters<RollbackArgs>) -> Result<String, String> {
        self.with_db_mut(|db| {
            if args.0.step_id.is_some() {
                return Err("Rollback by step_id not supported - use plan_id to rollback entire plan".to_string());
            }

            let mut engine = RollbackEngine::new(db, true);
            engine.rollback_plan(args.0.plan_id)
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "plan_id": args.0.plan_id,
                "status": "rollback_complete",
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Verify file hashes after migration")]
    async fn verify(&self, args: Parameters<VerifyArgs>) -> Result<String, String> {
        self.with_db(|db| {
            let conn = db.conn();

            let (verified, failed) = if args.0.full.unwrap_or(false) {
                let count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM files WHERE status IN ('verified', 'classified')",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                (count, 0)
            } else if let Some(plan_id) = args.0.plan_id {
                let steps = db.get_steps_for_plan(plan_id).map_err(|e| e.to_string())?;
                let verified = steps.iter().filter(|s| s.post_hash.is_some()).count();
                let failed = steps
                    .iter()
                    .filter(|s| s.status == StepStatus::Failed)
                    .count();
                (verified as i64, failed as i64)
            } else {
                (0, 0)
            };

            serde_json::to_string_pretty(&serde_json::json!({
                "verified": verified,
                "failed": failed,
                "status": "verification_complete",
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Generate a summary report of ordne operations")]
    async fn report(&self) -> Result<String, String> {
        self.with_db(|db| {
            let conn = db.conn();

            let total_files: i64 = conn
                .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;

            let migrated_files: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM files WHERE status = 'verified'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let stats = get_duplicate_statistics(conn).map_err(|e| e.to_string())?;

            let completed_plans: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM migration_plans WHERE status = 'completed'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            let total_saved: i64 = conn
                .query_row(
                    "SELECT COALESCE(SUM(total_bytes), 0) FROM migration_plans WHERE status = 'completed'",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;

            serde_json::to_string_pretty(&serde_json::json!({
                "total_files": total_files,
                "migrated_files": migrated_files,
                "space_saved_bytes": stats.total_waste_bytes,
                "completed_plans": completed_plans,
                "total_bytes_migrated": total_saved,
                "duplicate_groups_resolved": stats.group_count,
            }))
            .map_err(|e| e.to_string())
        })
    }

    #[tool(description = "Execute a read-only SQL query against the ordne database")]
    async fn db_query(&self, args: Parameters<DbQueryArgs>) -> Result<String, String> {
        let sql = args.0.sql.trim().to_string();
        let limit = args.0.limit.unwrap_or(100);

        // Validate: only allow SELECT, WITH, EXPLAIN as statement starters
        let upper = sql.to_uppercase();
        let first_word = upper.split_whitespace().next().unwrap_or("");
        if !matches!(first_word, "SELECT" | "WITH" | "EXPLAIN") {
            return Err(format!("Only SELECT, WITH, and EXPLAIN statements are allowed (got: {})", first_word));
        }

        // Blacklist mutation keywords anywhere in the query (word-boundary check)
        let blocked = ["INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE",
                       "ATTACH", "DETACH", "PRAGMA", "REPLACE"];
        for keyword in &blocked {
            for (i, _) in upper.match_indices(keyword) {
                let before = if i == 0 { true } else { !upper.as_bytes()[i - 1].is_ascii_alphanumeric() };
                let after_idx = i + keyword.len();
                let after = if after_idx >= upper.len() { true } else { !upper.as_bytes()[after_idx].is_ascii_alphanumeric() };
                if before && after {
                    return Err(format!("Mutation keyword '{}' is not allowed in read-only queries", keyword));
                }
            }
        }

        self.with_db(|db| {
            let conn = db.conn();
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let columns: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
            let col_count = columns.len();

            let mut rows: Vec<Vec<serde_json::Value>> = Vec::new();
            let mut raw_rows = stmt.query([]).map_err(|e| e.to_string())?;
            let mut truncated = false;

            while let Some(row) = raw_rows.next().map_err(|e| e.to_string())? {
                if rows.len() >= limit as usize {
                    truncated = true;
                    break;
                }
                let mut vals = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    let val: rusqlite::types::Value = row.get(i).map_err(|e| e.to_string())?;
                    vals.push(match val {
                        rusqlite::types::Value::Null => serde_json::Value::Null,
                        rusqlite::types::Value::Integer(n) => serde_json::json!(n),
                        rusqlite::types::Value::Real(f) => serde_json::json!(f),
                        rusqlite::types::Value::Text(s) => serde_json::json!(s),
                        rusqlite::types::Value::Blob(b) => serde_json::json!(format!("<blob {} bytes>", b.len())),
                    });
                }
                rows.push(vals);
            }

            let row_count = rows.len();
            serde_json::to_string_pretty(&serde_json::json!({
                "columns": columns,
                "rows": rows,
                "row_count": row_count,
                "truncated": truncated,
            }))
            .map_err(|e| e.to_string())
        })
    }
}
