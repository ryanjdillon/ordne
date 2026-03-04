use clap::Subcommand;
use console::style;
use ordne_lib::{Database, Result, SqliteDatabase};
use ordne_lib::index::{refresh_duplicates_for_drive, DedupAlgorithm, DedupPhase};
use crate::util::format::format_bytes;
use crate::util::progress::create_spinner;

#[derive(Subcommand)]
pub enum DedupSubcommand {
    Refresh {
        #[arg(long, help = "Drive label to scan and hash")]
        drive: String,
        #[arg(long, default_value = "blake3", help = "Hash algorithm: blake3 or md5")]
        algorithm: String,
        #[arg(long, help = "Recompute hashes even if already present")]
        rehash: bool,
        #[arg(long, default_value = "1", help = "Minimum file size in bytes for dedup grouping")]
        min_size: u64,
    },
}

pub fn handle_dedup_command(
    db: &mut SqliteDatabase,
    subcommand: DedupSubcommand,
    _verbose: bool,
    quiet: bool,
) -> Result<()> {
    match subcommand {
        DedupSubcommand::Refresh { drive, algorithm, rehash, min_size } => {
            let drive_info = db.get_drive(&drive)?
                .ok_or_else(|| ordne_lib::OrdneError::DriveNotFound(drive.clone()))?;

            if !drive_info.is_online {
                return Err(ordne_lib::OrdneError::Config(format!(
                    "Drive is offline: {}",
                    drive
                )));
            }

            let mount_path = drive_info.mount_path.as_ref()
                .ok_or_else(|| ordne_lib::OrdneError::Config("Drive has no mount path".to_string()))?;

            let scan_pb = create_spinner(&format!(
                "{} Scanning drive '{}'...",
                style(">>>").cyan(),
                style(&drive).bold()
            ), quiet);

            let scan_opts = ordne_lib::ScanOptions {
                follow_symlinks: false,
                max_depth: None,
                include_hidden: false,
            };

            let stats = ordne_lib::scan_directory(db, drive_info.id, mount_path, scan_opts, Some(&|stats| {
                scan_pb.set_message(format!(
                    "{} files | {} skipped | {}",
                    stats.files_scanned,
                    stats.files_skipped,
                    format_bytes(stats.bytes_scanned as i64),
                ));
            }))?;
            scan_pb.finish_and_clear();

            let algorithm = DedupAlgorithm::from_str(&algorithm)?;

            let dedup_pb = create_spinner(&format!(
                "{} Hashing files on '{}'...",
                style(">>>").cyan(),
                style(&drive).bold()
            ), quiet);

            let result = refresh_duplicates_for_drive(db, drive_info.id, algorithm, rehash, min_size, Some(&|progress| {
                let msg = match progress.phase {
                    DedupPhase::Hashing => format!(
                        "{}/{} hashed | {} skipped | {}",
                        progress.files_hashed,
                        progress.files_total,
                        progress.files_skipped,
                        format_bytes(progress.bytes_hashed as i64),
                    ),
                    DedupPhase::Grouping => "Grouping duplicates...".to_string(),
                };
                dedup_pb.set_message(msg);
            }))?;
            dedup_pb.finish_and_clear();

            if !quiet {
                println!("{} Dedup refresh complete", style("✓").green());
                println!("  Files scanned: {}", stats.files_scanned);
                println!("  Bytes scanned: {}", format_bytes(stats.bytes_scanned as i64));
                println!("  Files hashed: {}", result.files_hashed);
                println!("  Files skipped: {}", result.files_skipped);
                println!("  Files skipped (too small): {}", result.files_skipped_size);
                println!("  Groups created: {}", result.groups_created);
                println!("  Duplicate files assigned: {}", result.duplicate_files_assigned);
            }
            Ok(())
        }
    }
}
