use crate::db::{Database, PlansDatabase, SqliteDatabase, StepStatus};
use crate::error::Result;
use crate::migrate::hash;
use rayon::prelude::*;
use std::path::Path;

pub struct RehashResult {
    pub steps_total: usize,
    pub steps_hashed: usize,
    pub steps_failed: usize,
    pub steps_skipped: usize,
}

pub fn rehash_plan_steps(
    db: &mut SqliteDatabase,
    plan_id: i64,
    on_progress: Option<&(dyn Fn(usize, usize) + Sync)>,
) -> Result<RehashResult> {
    let steps = db.get_steps_for_plan(plan_id)?;
    let steps_total = steps.len();

    // Filter to steps that need hashing
    let needs_hash: Vec<_> = steps
        .into_iter()
        .filter(|s| {
            s.pre_hash.is_none()
                && (s.status == StepStatus::Pending || s.status == StepStatus::Failed)
        })
        .collect();

    if needs_hash.is_empty() {
        return Ok(RehashResult {
            steps_total,
            steps_hashed: 0,
            steps_failed: 0,
            steps_skipped: 0,
        });
    }

    let total_to_hash = needs_hash.len();

    // Parallel hash computation
    let hash_results: Vec<_> = needs_hash
        .par_iter()
        .enumerate()
        .map(|(i, step)| {
            if let Some(cb) = &on_progress {
                cb(i, total_to_hash);
            }
            let path = Path::new(&step.source_path);
            if !path.exists() {
                return (step.id, step.file_id, Err("file not found".to_string()));
            }
            match hash::compute_blake3_hash(path) {
                Ok(h) => (step.id, step.file_id, Ok(h)),
                Err(e) => (step.id, step.file_id, Err(e.to_string())),
            }
        })
        .collect();

    let mut steps_hashed = 0;
    let mut steps_failed = 0;

    // Batch write results back to DB
    db.begin_transaction()?;
    for (step_id, file_id, result) in hash_results {
        match result {
            Ok(hash_value) => {
                db.update_step_hashes(step_id, hash_value.clone(), None)?;
                // Also update files.blake3_hash so future plans inherit it
                db.conn()
                    .execute(
                        "UPDATE files SET blake3_hash = ?1 WHERE id = ?2 AND blake3_hash IS NULL",
                        rusqlite::params![hash_value, file_id],
                    )?;
                // Reset failed steps (that failed due to missing hash) back to pending
                let step = db.get_step(step_id)?;
                if let Some(s) = step {
                    if s.status == StepStatus::Failed {
                        db.update_step_status(step_id, StepStatus::Pending, None)?;
                    }
                }
                steps_hashed += 1;
            }
            Err(_) => {
                steps_failed += 1;
            }
        }
    }
    db.commit_transaction()?;

    let steps_skipped = steps_total - total_to_hash;

    Ok(RehashResult {
        steps_total,
        steps_hashed,
        steps_failed,
        steps_skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{
        Database, MigrationPlan, MigrationStep, PlanStatus, PrivilegeLevel, StepAction,
    };
    use chrono::Utc;
    use std::fs;
    use tempfile::TempDir;

    fn create_test_db() -> SqliteDatabase {
        let mut db = SqliteDatabase::open_in_memory().unwrap();
        db.initialize().unwrap();
        db
    }

    #[test]
    fn test_rehash_plan_steps() {
        let mut db = create_test_db();
        let temp_dir = TempDir::new().unwrap();

        // Create drive
        db.conn()
            .execute(
                "INSERT INTO drives (id, label, role, is_online, backend) VALUES (1, 'test', 'source', 1, 'local')",
                [],
            )
            .unwrap();

        // Create test files on disk
        let file1 = temp_dir.path().join("file1.txt");
        let file2 = temp_dir.path().join("file2.txt");
        fs::write(&file1, b"content one").unwrap();
        fs::write(&file2, b"content two").unwrap();

        // Insert file records
        db.conn()
            .execute(
                "INSERT INTO files (id, drive_id, path, abs_path, filename, size_bytes, status, indexed_at)
                 VALUES (1, 1, 'file1.txt', ?1, 'file1.txt', 11, 'indexed', datetime('now'))",
                [file1.to_str().unwrap()],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO files (id, drive_id, path, abs_path, filename, size_bytes, status, indexed_at)
                 VALUES (2, 1, 'file2.txt', ?1, 'file2.txt', 11, 'indexed', datetime('now'))",
                [file2.to_str().unwrap()],
            )
            .unwrap();

        // Create plan
        let plan = MigrationPlan {
            id: 0,
            created_at: Utc::now(),
            description: Some("Test".to_string()),
            source_drive_id: Some(1),
            target_drive_id: None,
            status: PlanStatus::Draft,
            privilege_level: PrivilegeLevel::User,
            total_files: 2,
            total_bytes: 22,
            completed_files: 0,
            completed_bytes: 0,
        };
        let plan_id = db.create_plan(&plan).unwrap();

        // Add steps without pre_hash
        let step1 = MigrationStep {
            id: 0,
            plan_id,
            file_id: 1,
            action: StepAction::Delete,
            source_path: file1.to_str().unwrap().to_string(),
            source_drive_id: 1,
            dest_path: None,
            dest_drive_id: None,
            status: StepStatus::Pending,
            pre_hash: None,
            post_hash: None,
            executed_at: None,
            error: None,
            step_order: 1,
        };
        let step2 = MigrationStep {
            id: 0,
            plan_id,
            file_id: 2,
            action: StepAction::Delete,
            source_path: file2.to_str().unwrap().to_string(),
            source_drive_id: 1,
            dest_path: None,
            dest_drive_id: None,
            status: StepStatus::Failed,
            pre_hash: None,
            post_hash: None,
            executed_at: None,
            error: Some("Cannot delete without hash verification".to_string()),
            step_order: 2,
        };

        let step1_id = db.add_step(&step1).unwrap();
        let step2_id = db.add_step(&step2).unwrap();

        let result = rehash_plan_steps(&mut db, plan_id, None).unwrap();
        assert_eq!(result.steps_total, 2);
        assert_eq!(result.steps_hashed, 2);
        assert_eq!(result.steps_failed, 0);

        // Verify hashes were set on steps
        let s1 = db.get_step(step1_id).unwrap().unwrap();
        assert!(s1.pre_hash.is_some());
        assert_eq!(s1.status, StepStatus::Pending);

        // Failed step should be reset to Pending
        let s2 = db.get_step(step2_id).unwrap().unwrap();
        assert!(s2.pre_hash.is_some());
        assert_eq!(s2.status, StepStatus::Pending);

        // Verify file hashes were updated too
        let blake3: Option<String> = db
            .conn()
            .query_row(
                "SELECT blake3_hash FROM files WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(blake3.is_some());
    }
}
