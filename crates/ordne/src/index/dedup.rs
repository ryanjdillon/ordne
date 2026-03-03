use crate::db::{
    batch::BatchWriter,
    duplicates::{assign_files_to_duplicate_group, clear_duplicate_assignments, clear_duplicate_groups, create_duplicate_group},
    files::{list_files_by_drive, update_file_hash},
    File,
    SqliteDatabase,
};
use crate::error::{OrdneError, Result};
use crate::index::{hash_file_blake3, hash_file_md5};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy)]
pub enum DedupAlgorithm {
    Md5,
    Blake3,
}

impl DedupAlgorithm {
    pub fn from_str(value: &str) -> Result<Self> {
        match value {
            "md5" => Ok(DedupAlgorithm::Md5),
            "blake3" => Ok(DedupAlgorithm::Blake3),
            _ => Err(OrdneError::Config(format!(
                "Invalid algorithm '{}'. Use 'md5' or 'blake3'",
                value
            ))),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct DedupRefreshResult {
    pub files_hashed: usize,
    pub files_skipped: usize,
    pub groups_created: usize,
    pub duplicate_files_assigned: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum DedupPhase {
    #[default]
    Hashing,
    Grouping,
}

#[derive(Debug, Clone, Default)]
pub struct DedupProgress {
    pub phase: DedupPhase,
    pub files_processed: usize,
    pub files_total: usize,
    pub files_hashed: usize,
    pub files_skipped: usize,
    pub bytes_hashed: u64,
}

pub fn refresh_duplicates_for_drive(
    db: &mut SqliteDatabase,
    drive_id: i64,
    algorithm: DedupAlgorithm,
    rehash: bool,
    on_progress: Option<&dyn Fn(&DedupProgress)>,
) -> Result<DedupRefreshResult> {
    let mut result = DedupRefreshResult::default();

    let files = list_files_by_drive(db.conn(), drive_id)?;
    let files_total = files.len();
    let mut hash_map: HashMap<String, Vec<File>> = HashMap::new();
    let mut bytes_hashed: u64 = 0;
    let mut files_processed: usize = 0;

    // Phase 1: Hash files (batched transaction for hash updates)
    let mut batch = BatchWriter::default(db.conn())?;

    for file in files {
        if file.is_symlink || !std::path::Path::new(&file.abs_path).exists() {
            result.files_skipped += 1;
            files_processed += 1;
            if let Some(cb) = &on_progress {
                cb(&DedupProgress {
                    phase: DedupPhase::Hashing,
                    files_processed,
                    files_total,
                    files_hashed: result.files_hashed,
                    files_skipped: result.files_skipped,
                    bytes_hashed,
                });
            }
            continue;
        }

        let has_hash = match algorithm {
            DedupAlgorithm::Md5 => file.md5_hash.is_some(),
            DedupAlgorithm::Blake3 => file.blake3_hash.is_some(),
        };

        let hash = if has_hash && !rehash {
            match algorithm {
                DedupAlgorithm::Md5 => file.md5_hash.clone().unwrap(),
                DedupAlgorithm::Blake3 => file.blake3_hash.clone().unwrap(),
            }
        } else {
            let computed = match algorithm {
                DedupAlgorithm::Md5 => hash_file_md5(&file.abs_path),
                DedupAlgorithm::Blake3 => hash_file_blake3(&file.abs_path),
            };

            match computed {
                Ok(hash) => {
                    match algorithm {
                        DedupAlgorithm::Md5 => update_file_hash(batch.conn(), file.id, Some(&hash), None)?,
                        DedupAlgorithm::Blake3 => update_file_hash(batch.conn(), file.id, None, Some(&hash))?,
                    }
                    result.files_hashed += 1;
                    bytes_hashed += file.size_bytes as u64;
                    hash
                }
                Err(e) => {
                    log::warn!("Skipping file {}: {}", file.abs_path, e);
                    result.files_skipped += 1;
                    files_processed += 1;
                    if let Some(cb) = &on_progress {
                        cb(&DedupProgress {
                            phase: DedupPhase::Hashing,
                            files_processed,
                            files_total,
                            files_hashed: result.files_hashed,
                            files_skipped: result.files_skipped,
                            bytes_hashed,
                        });
                    }
                    continue;
                }
            }
        };

        hash_map.entry(hash).or_default().push(file);
        files_processed += 1;
        batch.tick()?;

        if let Some(cb) = &on_progress {
            cb(&DedupProgress {
                phase: DedupPhase::Hashing,
                files_processed,
                files_total,
                files_hashed: result.files_hashed,
                files_skipped: result.files_skipped,
                bytes_hashed,
            });
        }
    }

    batch.finish()?;

    if let Some(cb) = &on_progress {
        cb(&DedupProgress {
            phase: DedupPhase::Grouping,
            files_processed,
            files_total,
            files_hashed: result.files_hashed,
            files_skipped: result.files_skipped,
            bytes_hashed,
        });
    }

    // Phase 2: Group duplicates (batched transaction for group inserts + assignments)
    let mut batch = BatchWriter::default(db.conn())?;

    clear_duplicate_assignments(batch.conn())?;
    clear_duplicate_groups(batch.conn())?;

    for (hash, files) in hash_map.into_iter() {
        if files.len() < 2 {
            continue;
        }

        let mut drives = HashSet::new();
        let mut file_ids = Vec::new();
        let mut total_waste_bytes = 0i64;

        for file in &files {
            drives.insert(file.drive_id);
            file_ids.push(file.id);
        }

        file_ids.sort_unstable();
        let original_id = file_ids.first().copied();

        if let Some(original_id) = original_id {
            for file in &files {
                if file.id != original_id {
                    total_waste_bytes += file.size_bytes;
                }
            }
        }

        let drives_vec: Vec<i64> = drives.into_iter().collect();
        let cross_drive = drives_vec.len() > 1;

        let group_id = create_duplicate_group(
            batch.conn(),
            &hash,
            file_ids.len() as i32,
            total_waste_bytes,
            original_id,
            &drives_vec,
            cross_drive,
        )?;

        assign_files_to_duplicate_group(batch.conn(), &file_ids, group_id, original_id)?;

        result.groups_created += 1;
        result.duplicate_files_assigned += file_ids.len();
        batch.tick()?;
    }

    batch.finish()?;

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{schema::initialize_schema, Backend, Database, Drive, DriveRole, FileStatus, Priority};

    fn setup_db() -> SqliteDatabase {
        let db = SqliteDatabase::open_in_memory().unwrap();
        initialize_schema(db.conn()).unwrap();
        db
    }

    fn insert_drive(db: &mut SqliteDatabase, label: &str) -> i64 {
        let drive = Drive {
            id: 0,
            label: label.to_string(),
            device_id: None,
            device_path: None,
            uuid: None,
            mount_path: Some(format!("/mnt/{}", label)),
            fs_type: None,
            total_bytes: None,
            role: DriveRole::Source,
            is_online: true,
            is_readonly: false,
            backend: Backend::Local,
            rclone_remote: None,
            scanned_at: None,
            added_at: chrono::Utc::now(),
        };

        db.add_drive(&drive).unwrap()
    }

    fn insert_file(db: &mut SqliteDatabase, drive_id: i64, abs_path: &str) -> i64 {
        let file = File {
            id: 0,
            drive_id,
            path: abs_path.to_string(),
            abs_path: abs_path.to_string(),
            filename: abs_path.split('/').last().unwrap().to_string(),
            extension: None,
            size_bytes: 100,
            md5_hash: None,
            blake3_hash: None,
            created_at: None,
            modified_at: None,
            inode: None,
            device_num: None,
            nlinks: None,
            mime_type: None,
            is_symlink: false,
            symlink_target: None,
            git_remote_url: None,
            category: None,
            subcategory: None,
            target_path: None,
            target_drive_id: None,
            priority: Priority::Normal,
            duplicate_group: None,
            is_original: false,
            rmlint_type: None,
            status: FileStatus::Indexed,
            migrated_to: None,
            migrated_to_drive: None,
            migrated_at: None,
            verified_hash: None,
            error: None,
            indexed_at: chrono::Utc::now(),
        };

        db.add_file(&file).unwrap()
    }

    #[test]
    fn test_refresh_duplicates_for_drive() {
        let mut db = setup_db();
        let drive_id = insert_drive(&mut db, "drive1");

        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.txt");
        let path_b = dir.path().join("b.txt");
        std::fs::write(&path_a, b"same content").unwrap();
        std::fs::write(&path_b, b"same content").unwrap();

        let file1 = insert_file(&mut db, drive_id, path_a.to_str().unwrap());
        let file2 = insert_file(&mut db, drive_id, path_b.to_str().unwrap());

        db.conn().execute(
            "UPDATE files SET md5_hash = ?1 WHERE id = ?2",
            ("samehash", file1),
        ).unwrap();
        db.conn().execute(
            "UPDATE files SET md5_hash = ?1 WHERE id = ?2",
            ("samehash", file2),
        ).unwrap();

        let result = refresh_duplicates_for_drive(&mut db, drive_id, DedupAlgorithm::Md5, false, None).unwrap();
        assert_eq!(result.groups_created, 1);
        assert_eq!(result.duplicate_files_assigned, 2);
    }

    #[test]
    fn test_refresh_skips_missing_files() {
        let mut db = setup_db();
        let drive_id = insert_drive(&mut db, "drive1");

        insert_file(&mut db, drive_id, "/nonexistent/file.txt");

        let result = refresh_duplicates_for_drive(&mut db, drive_id, DedupAlgorithm::Blake3, false, None).unwrap();
        assert_eq!(result.files_skipped, 1);
        assert_eq!(result.files_hashed, 0);
        assert_eq!(result.groups_created, 0);
    }
}
