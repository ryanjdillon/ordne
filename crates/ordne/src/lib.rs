pub mod classify;
pub mod config;
pub mod db;
pub mod error;
pub mod index;
pub mod migrate;
pub mod policy;
pub mod util;

pub use config::Config;
pub use db::{
    AuditDatabase, AuditLogEntry, Backend, Database, Drive, DriveRole, DuplicateGroup, File,
    FileStatus, MigrationPlan, MigrationStep, PlanStatus, PlansDatabase, Priority, PrivilegeLevel,
    SqliteDatabase, StepAction, StepStatus, batch::BatchWriter,
};
pub use error::{OrdneError, Result};
pub use classify::{
    ClassificationRule, ClassificationRules, RuleMatch, RuleType, RuleEngine,
    InteractiveClassifier, ClassificationBatch,
};
pub use index::{
    DeviceInfo, ScanStats, ScanOptions, discover_device, hash_file_md5, hash_file_blake3,
    scan_directory, import_rmlint_output, RmlintImportOptions, RmlintImportResult,
};
pub use migrate::{
    DeleteTrashResult, EngineOptions, MigrationEngine, Planner, PlannerOptions, RehashResult,
    RollbackEngine, SpaceInfo, rehash_plan_steps,
};
pub use policy::{
    apply_policy, load_effective_policy, Policy, PolicyApplyResult, PolicyClassification, PolicyPlan,
    PolicySafety, PolicySchedule, PolicyScope,
};
