use ordne_lib::{Result, OrdneError, AuditDatabase, AuditLogEntry, Database};
use chrono::Utc;
use console::style;
use ordne_lib::{
    DeleteTrashResult, Planner, PlannerOptions, PlansDatabase, PlanStatus, PrivilegeLevel,
    SqliteDatabase, MigrationStep, rehash_plan_steps,
    db::files::{get_files_by_category, get_files_by_category_and_drive, list_files_by_duplicate_group},
};
use comfy_table::{Table, Cell, presets::UTF8_FULL};

pub fn handle_plan_command(
    db: &mut SqliteDatabase,
    subcommand: PlanSubcommand,
    verbose: bool,
    _quiet: bool,
) -> Result<()> {
    match subcommand {
        PlanSubcommand::Create { plan_type, source_drive, target_drive, category_filter, duplicate_group, original_file } => {
            create_plan(
                db,
                &plan_type,
                source_drive.as_deref(),
                target_drive.as_deref(),
                category_filter.as_deref(),
                duplicate_group,
                original_file,
                verbose,
            )
        }
        PlanSubcommand::List { status_filter } => {
            list_plans(db, status_filter.as_deref())
        }
        PlanSubcommand::Show { id } => {
            show_plan(db, id)
        }
        PlanSubcommand::Approve { id } => {
            approve_plan(db, id)
        }
        PlanSubcommand::Delete { id } => {
            delete_plan(db, id)
        }
        PlanSubcommand::Rehash { id } => {
            rehash_plan(db, id)
        }
        PlanSubcommand::ResolveMissing { id } => {
            resolve_missing(db, id)
        }
        PlanSubcommand::RetryFailed { id, hashed_only } => {
            retry_failed(db, id, hashed_only)
        }
    }
}

#[derive(clap::Subcommand)]
pub enum PlanSubcommand {
    /// Create a migration plan
    Create {
        #[arg(help = "Plan type: delete-trash, dedup, migrate, offload",
               long_help = "Plan type:\n  delete-trash  Delete files classified as trash\n  dedup         Remove duplicate files, keeping one original\n  migrate       Copy files to a target drive\n  offload       Copy files to a target drive, then delete from source")]
        plan_type: String,
        #[arg(long, help = "Source drive label")]
        source_drive: Option<String>,
        #[arg(long, help = "Target drive label (migrate, offload)")]
        target_drive: Option<String>,
        #[arg(long, help = "Category filter (default: trash for delete-trash)")]
        category_filter: Option<String>,
        #[arg(long, help = "Duplicate group ID (dedup)")]
        duplicate_group: Option<i64>,
        #[arg(long, help = "Original file ID to keep (dedup)")]
        original_file: Option<i64>,
    },
    List {
        status_filter: Option<String>,
    },
    Show {
        id: i64,
    },
    Approve {
        id: i64,
    },
    /// Delete a draft migration plan
    Delete {
        id: i64,
    },
    /// Hash files for plan steps missing pre_hash
    Rehash {
        id: i64,
    },
    /// Mark failed steps as completed when source file no longer exists
    ResolveMissing {
        id: i64,
    },
    /// Reset failed steps back to pending for retry
    RetryFailed {
        id: i64,
        /// Only reset steps that have pre_hash set
        #[arg(long)]
        hashed_only: bool,
    },
}

fn create_plan(
    db: &mut SqliteDatabase,
    plan_type: &str,
    source_drive: Option<&str>,
    target_drive: Option<&str>,
    category_filter: Option<&str>,
    duplicate_group: Option<i64>,
    original_file: Option<i64>,
    verbose: bool,
) -> Result<()> {
    if verbose {
        println!("{} Creating {} plan...", style(">>>").cyan(), plan_type);
    }

    enum PlanResult {
        Single(i64),
        DeleteTrash(DeleteTrashResult),
    }

    let plan_result = match plan_type {
        "delete-trash" => {
            // Query trash files BEFORE creating planner
            let category = category_filter.unwrap_or("trash");
            let files = if let Some(source_drive) = source_drive {
                let drive = db.get_drive(source_drive)?
                    .ok_or_else(|| OrdneError::DriveNotFound(source_drive.to_string()))?;
                get_files_by_category_and_drive(db.conn(), category, drive.id)?
            } else {
                get_files_by_category(db.conn(), category)?
            };

            if files.is_empty() {
                return Err(OrdneError::Config("No trash files found".to_string()));
            }

            // Now create planner
            let options = PlannerOptions {
                max_batch_size_bytes: None,
                enforce_space_limits: true,
                dry_run: false,
            };
            let mut planner = Planner::new(db, options);

            PlanResult::DeleteTrash(planner.create_delete_trash_plan(files)?)
        }
        "dedup" => {
            let group_id = duplicate_group.ok_or_else(|| OrdneError::Config(
                "Dedup plans require --duplicate-group <id>".to_string()
            ))?;

            let files = list_files_by_duplicate_group(db.conn(), group_id)?;
            if files.is_empty() {
                return Err(OrdneError::Config("No files found in duplicate group".to_string()));
            }

            let original = if let Some(original_id) = original_file {
                db.get_file(original_id)?
                    .ok_or_else(|| OrdneError::Config("Original file not found".to_string()))?
            } else {
                files.iter()
                    .find(|f| f.is_original)
                    .cloned()
                    .ok_or_else(|| OrdneError::Config(
                        "No original file marked in duplicate group; use --original-file".to_string()
                    ))?
            };

            let duplicates: Vec<_> = files.into_iter().filter(|f| f.id != original.id).collect();
            if duplicates.is_empty() {
                return Err(OrdneError::Config("No duplicate files to delete".to_string()));
            }

            let options = PlannerOptions {
                max_batch_size_bytes: None,
                enforce_space_limits: true,
                dry_run: false,
            };
            let mut planner = Planner::new(db, options);
            PlanResult::Single(planner.create_dedup_plan(duplicates, &original)?)
        }
        "migrate" | "offload" => {
            let target_label = target_drive.ok_or_else(|| OrdneError::Config(
                "Target drive required: --target-drive <label>".to_string()
            ))?;
            let target = db.get_drive(target_label)?
                .ok_or_else(|| OrdneError::DriveNotFound(target_label.to_string()))?;
            let target_mount = target.mount_path.clone()
                .ok_or_else(|| OrdneError::Config("Target drive has no mount path".to_string()))?;

            let category = category_filter.ok_or_else(|| OrdneError::Config(
                "Category filter required: --category-filter <category>".to_string()
            ))?;

            let files = if let Some(source_drive) = source_drive {
                let drive = db.get_drive(source_drive)?
                    .ok_or_else(|| OrdneError::DriveNotFound(source_drive.to_string()))?;
                get_files_by_category_and_drive(db.conn(), category, drive.id)?
            } else {
                get_files_by_category(db.conn(), category)?
            };

            if files.is_empty() {
                return Err(OrdneError::Config("No files matched category filter".to_string()));
            }

            let options = PlannerOptions {
                max_batch_size_bytes: None,
                enforce_space_limits: true,
                dry_run: false,
            };
            let mut planner = Planner::new(db, options);

            if plan_type == "migrate" {
                PlanResult::Single(planner.create_migrate_plan(files, target.id, &target_mount)?)
            } else {
                PlanResult::Single(planner.create_offload_plan(files, target.id, &target_mount)?)
            }
        }
        _ => {
            return Err(OrdneError::Config(format!(
                "Unknown plan type: '{}'. Valid types: delete-trash, dedup, migrate, offload",
                plan_type
            )));
        }
    };

    match plan_result {
        PlanResult::Single(plan_id) => {
            let plan = db.get_plan(plan_id)?.ok_or(OrdneError::PlanNotFound(plan_id))?;

            println!("{} Plan created (ID: {})", style("✓").green(), style(plan_id).bold());
            println!("  Type: {}", plan_type);
            println!("  Files: {}", plan.total_files);
            println!("  Size: {}", crate::util::format::format_bytes(plan.total_bytes));
            println!("  Status: {}", style(plan.status.as_str()).yellow());
            println!("\nRun 'ordne plan show {}' to see details", plan_id);
            println!("Run 'ordne plan approve {}' to approve for execution", plan_id);
        }
        PlanResult::DeleteTrash(result) => {
            if let Some(plan_id) = result.user_plan_id {
                let plan = db.get_plan(plan_id)?.ok_or(OrdneError::PlanNotFound(plan_id))?;
                println!("{} User plan created (ID: {})", style("✓").green(), style(plan_id).bold());
                println!("  Files: {} ({})", result.user_file_count, crate::util::format::format_bytes(plan.total_bytes));
            }
            if let Some(plan_id) = result.elevated_plan_id {
                let plan = db.get_plan(plan_id)?.ok_or(OrdneError::PlanNotFound(plan_id))?;
                println!("{} Elevated plan created (ID: {})", style("⚡").yellow(), style(plan_id).bold());
                println!("  Files: {} ({})", result.elevated_file_count, crate::util::format::format_bytes(plan.total_bytes));
                println!("  {} Requires: ordne migrate {} --execute --sudo", style("Note:").cyan(), plan_id);
            }
            if result.user_plan_id.is_none() && result.elevated_plan_id.is_none() {
                return Err(OrdneError::Config("No trash files found".to_string()));
            }
        }
    }

    Ok(())
}

fn list_plans(db: &SqliteDatabase, status_filter: Option<&str>) -> Result<()> {
    let status = if let Some(s) = status_filter {
        Some(PlanStatus::from_str(s)?)
    } else {
        None
    };

    let plans = db.list_plans(status)?;

    if plans.is_empty() {
        println!("{}", style("No migration plans found").yellow());
        return Ok(());
    }

    let mut table = Table::new();
    table.load_preset(UTF8_FULL);
    table.set_header(vec!["ID", "Type", "Files", "Size", "Status", "Created"]);

    for plan in &plans {
        table.add_row(vec![
            Cell::new(plan.id),
            Cell::new(plan.description.as_deref().unwrap_or("(no description)")),
            Cell::new(plan.total_files),
            Cell::new(crate::util::format::format_bytes(plan.total_bytes)),
            Cell::new(plan.status.as_str()),
            Cell::new(crate::util::format::format_timestamp(&plan.created_at)),
        ]);
    }

    println!("{}", table);
    println!("\n{} plans total", plans.len());

    Ok(())
}

fn show_plan(db: &SqliteDatabase, id: i64) -> Result<()> {
    let plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;

    println!("{} Migration Plan #{}", style(">>>").cyan(), style(id).bold());
    println!("\n{}", style("Overview").bold());
    println!("  Description: {}", plan.description.as_deref().unwrap_or("(no description)"));
    println!("  Status: {}", style(plan.status.as_str()).yellow());
    if plan.privilege_level == PrivilegeLevel::Elevated {
        println!("  Privilege: {}", style("elevated").red());
    }
    println!("  Files: {}", plan.total_files);
    println!("  Total size: {}", crate::util::format::format_bytes(plan.total_bytes));
    println!("  Created: {}", crate::util::format::format_timestamp(&plan.created_at));

    println!("\n{}", style("Progress").bold());
    println!("  Completed files: {} / {}", plan.completed_files, plan.total_files);
    println!("  Completed bytes: {} / {}",
        crate::util::format::format_bytes(plan.completed_bytes),
        crate::util::format::format_bytes(plan.total_bytes)
    );

    let steps: Vec<MigrationStep> = vec![]; // TODO: implement list_steps
    if !steps.is_empty() {
        println!("\n{} ({} steps)", style("Steps").bold(), steps.len());

        let mut table = Table::new();
        table.load_preset(UTF8_FULL);
        table.set_header(vec!["#", "Action", "File", "Status"]);

        for (i, step) in steps.iter().take(10).enumerate() {
            table.add_row(vec![
                Cell::new(i + 1),
                Cell::new(step.action.as_str()),
                Cell::new(&step.source_path),
                Cell::new(step.status.as_str()),
            ]);
        }

        println!("{}", table);

        if steps.len() > 10 {
            println!("  ... and {} more steps", steps.len() - 10);
        }
    }

    if plan.status.as_str() == "pending" {
        println!("\n{} Run 'ordne plan approve {}' to approve this plan", style("Tip:").cyan(), id);
    } else if plan.status.as_str() == "approved" {
        println!("\n{} Run 'ordne migrate {}' to execute this plan", style("Tip:").cyan(), id);
    }

    Ok(())
}

fn approve_plan(db: &mut SqliteDatabase, id: i64) -> Result<()> {
    let plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;

    if plan.status.as_str() != "pending" {
        return Err(OrdneError::Config(format!(
            "Plan #{} is already {} (must be pending to approve)",
            id, plan.status.as_str()
        )));
    }

    let mut planner = Planner::new(db, PlannerOptions {
        max_batch_size_bytes: None,
        enforce_space_limits: true,
        dry_run: false,
    });

    planner.approve_plan(id)?;

    println!("{} Plan #{} approved for execution", style("✓").green(), id);
    println!("\nRun 'ordne migrate {}' to execute", id);

    Ok(())
}

fn delete_plan(db: &mut SqliteDatabase, id: i64) -> Result<()> {
    let plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;

    let steps = db.get_steps_for_plan(id)?;
    let step_count = steps.len();

    db.log_audit(&AuditLogEntry {
        id: 0,
        timestamp: Utc::now(),
        action: "plan_deleted".to_string(),
        file_id: None,
        plan_id: Some(id),
        drive_id: None,
        details: Some(format!(
            "Deleted draft plan '{}' with {} steps",
            plan.description.as_deref().unwrap_or("(no description)"),
            step_count
        )),
        agent_mode: Some("manual".to_string()),
    })?;

    db.delete_plan(id)?;

    println!("{} Plan #{} deleted ({} steps removed)", style("✓").green(), id, step_count);

    Ok(())
}

fn rehash_plan(db: &mut SqliteDatabase, id: i64) -> Result<()> {
    let _plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;

    println!("{} Hashing files for plan #{}...", style(">>>").cyan(), id);

    let result = rehash_plan_steps(db, id, Some(&|done, total| {
        if done % 1000 == 0 {
            eprintln!("  [{}/{}]", done, total);
        }
    }))?;

    println!("{} Rehash complete for plan #{}", style("✓").green(), id);
    println!("  Steps total:   {}", result.steps_total);
    println!("  Steps hashed:  {}", result.steps_hashed);
    println!("  Steps failed:  {}", result.steps_failed);
    println!("  Steps skipped: {}", result.steps_skipped);

    Ok(())
}

fn resolve_missing(db: &mut SqliteDatabase, id: i64) -> Result<()> {
    use ordne_lib::StepStatus;

    let _plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;
    let steps = db.get_steps_for_plan(id)?;

    let mut resolved = 0;
    for step in &steps {
        if step.status != StepStatus::Failed {
            continue;
        }
        if !std::path::Path::new(&step.source_path).exists() {
            db.update_step_status(step.id, StepStatus::Completed, None)?;
            resolved += 1;
        }
    }

    println!("{} Resolved {} missing-file steps as completed", style("✓").green(), resolved);

    Ok(())
}

fn retry_failed(db: &mut SqliteDatabase, id: i64, hashed_only: bool) -> Result<()> {
    use ordne_lib::StepStatus;

    let _plan = db.get_plan(id)?.ok_or(OrdneError::PlanNotFound(id))?;
    let steps = db.get_steps_for_plan(id)?;

    let mut reset = 0;
    for step in &steps {
        if step.status != StepStatus::Failed {
            continue;
        }
        if hashed_only && step.pre_hash.is_none() {
            continue;
        }
        db.update_step_status(step.id, StepStatus::Pending, None)?;
        reset += 1;
    }

    println!("{} Reset {} failed steps to pending", style("✓").green(), reset);

    Ok(())
}
