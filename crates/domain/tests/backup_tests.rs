//! Integration tests for backup/restore — these need a real file-backed
//! database (unlike the rest of the suite's in-memory one) since the whole
//! point is exercising actual file I/O: `VACUUM INTO`, reopening a backup
//! file read-only, and swapping files on disk.

use std::path::PathBuf;
use std::time::Duration;

use custoreal_domain::auth::{self, AuthenticatedUser, Role};
use custoreal_domain::models::{item, unit};
use custoreal_domain::{backup, db, DomainError};
use rust_decimal_macros::dec;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("custoreal-test-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn bootstrap(pool: &sqlx::SqlitePool) -> AuthenticatedUser {
    auth::bootstrap_owner(
        pool,
        auth::NewUser {
            username: "dono".to_string(),
            password: "senha-bem-forte".to_string(),
            role: Role::Dono,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, "dono", "senha-bem-forte").await.unwrap()
}

async fn make_actor(
    pool: &sqlx::SqlitePool,
    owner: &AuthenticatedUser,
    username: &str,
    role: Role,
) -> AuthenticatedUser {
    auth::create_user(
        pool,
        owner,
        auth::NewUser {
            username: username.to_string(),
            password: "senha-bem-forte".to_string(),
            role,
        },
    )
    .await
    .unwrap();
    auth::authenticate(pool, username, "senha-bem-forte").await.unwrap()
}

async fn seed_one_item(pool: &sqlx::SqlitePool, actor: &AuthenticatedUser, name: &str) {
    let unit_id = unit::find_by_code(pool, "UN").await.unwrap().unwrap().id;
    item::create(
        pool,
        actor,
        item::NewItem {
            sku: None,
            barcode: None,
            name: name.to_string(),
            item_type: item::ItemType::Revenda,
            unit_id,
            track_stock: true,
            allow_negative_stock: false,
            min_stock_qty: dec!(0),
        },
    )
    .await
    .unwrap();
}

async fn item_names(pool: &sqlx::SqlitePool) -> Vec<String> {
    sqlx::query_scalar("SELECT name FROM items ORDER BY name")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn backup_round_trips_through_validation_and_contains_the_live_data() {
    let dir = temp_dir("backup-roundtrip");
    let db_path = dir.join("custoreal.db");
    let backup_path = dir.join("snapshot.db");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&pool).await;
    seed_one_item(&pool, &owner, "Produto A").await;

    backup::create_backup(&pool, &backup_path).await.unwrap();
    backup::validate_backup(&backup_path).await.unwrap();

    let backup_pool = db::connect(backup_path.to_str().unwrap()).await.unwrap();
    assert_eq!(item_names(&backup_pool).await, vec!["Produto A".to_string()]);

    pool.close().await;
    backup_pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn validate_rejects_a_missing_file() {
    let dir = temp_dir("validate-missing");
    let result = backup::validate_backup(&dir.join("does-not-exist.db")).await;
    assert!(matches!(result, Err(DomainError::InvalidBackupFile { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn validate_rejects_a_file_that_is_not_a_sqlite_database() {
    let dir = temp_dir("validate-garbage");
    let garbage_path = dir.join("not-a-database.db");
    std::fs::write(&garbage_path, b"this is definitely not a sqlite file").unwrap();

    let result = backup::validate_backup(&garbage_path).await;
    assert!(matches!(result, Err(DomainError::InvalidBackupFile { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn validate_rejects_a_sqlite_file_that_is_not_a_custoreal_database() {
    let dir = temp_dir("validate-unrelated");
    let unrelated_path = dir.join("unrelated.db");

    // A real, valid SQLite database — just not this application's schema.
    let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}?mode=rwc", unrelated_path.display()))
        .await
        .unwrap();
    sqlx::query("CREATE TABLE some_other_app (id INTEGER PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let result = backup::validate_backup(&unrelated_path).await;
    assert!(matches!(result, Err(DomainError::InvalidBackupFile { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scheduled_backup_prunes_down_to_the_retention_count() {
    let dir = temp_dir("prune");
    let db_path = dir.join("custoreal.db");
    let backups_dir = dir.join("backups");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&pool).await;
    seed_one_item(&pool, &owner, "Produto A").await;

    for _ in 0..5 {
        backup::run_scheduled_backup(&pool, &backups_dir, 2).await.unwrap();
        // The backup filename's resolution is milliseconds; a tiny delay
        // keeps five rapid calls from ever producing the same name.
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let remaining: Vec<_> = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(remaining.len(), 2, "must keep exactly keep_last backups, not accumulate all five");

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restore_swaps_content_and_leaves_a_recoverable_safety_copy() {
    let dir = temp_dir("restore");
    let current_path = dir.join("current.db");
    let backup_path = dir.join("backup.db");
    let safety_dir = dir.join("pre-restore");

    let current_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    let current_owner = bootstrap(&current_pool).await;
    seed_one_item(&current_pool, &current_owner, "Conteúdo Atual").await;
    current_pool.close().await;

    // Build the backup file from a separate, differently-seeded database —
    // standing in for "a backup taken before some other change happened".
    let source_for_backup_path = dir.join("source-for-backup.db");
    let source_pool = db::connect(source_for_backup_path.to_str().unwrap()).await.unwrap();
    let source_owner = bootstrap(&source_pool).await;
    seed_one_item(&source_pool, &source_owner, "Conteúdo do Backup").await;
    backup::create_backup(&source_pool, &backup_path).await.unwrap();
    source_pool.close().await;

    let safety_copy_path = backup::restore_file(&current_path, &backup_path, &safety_dir).unwrap();

    let restored_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    assert_eq!(item_names(&restored_pool).await, vec!["Conteúdo do Backup".to_string()]);
    restored_pool.close().await;

    let safety_pool = db::connect(safety_copy_path.to_str().unwrap()).await.unwrap();
    assert_eq!(item_names(&safety_pool).await, vec!["Conteúdo Atual".to_string()]);
    safety_pool.close().await;

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restore_fails_clearly_when_the_backup_file_does_not_exist() {
    let dir = temp_dir("restore-missing-backup");
    let current_path = dir.join("current.db");
    let safety_dir = dir.join("pre-restore");

    let result = backup::restore_file(&current_path, &dir.join("missing.db"), &safety_dir);
    assert!(matches!(result, Err(DomainError::InvalidBackupFile { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn scheduled_backup_rejects_a_keep_last_of_zero() {
    let dir = temp_dir("keep-last-zero");
    let db_path = dir.join("custoreal.db");
    let backups_dir = dir.join("backups");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();

    let result = backup::run_scheduled_backup(&pool, &backups_dir, 0).await;
    assert!(matches!(result, Err(DomainError::InvalidArgument { .. })));

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn create_backup_as_is_restricted_to_dono_or_gerente() {
    let dir = temp_dir("create-backup-permission");
    let db_path = dir.join("custoreal.db");
    let backups_dir = dir.join("backups");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_actor(&pool, &owner, "caixa1", Role::Caixa).await;

    let result = backup::create_backup_as(&pool, &cashier, &backups_dir).await;
    assert!(matches!(result, Err(DomainError::PermissionDenied { .. })));

    let info = backup::create_backup_as(&pool, &owner, &backups_dir).await.unwrap();
    assert!(info.file_name.starts_with("custoreal-backup-"));
    assert!(info.size_bytes > 0);

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn list_backups_returns_newest_first_and_is_restricted() {
    let dir = temp_dir("list-backups");
    let db_path = dir.join("custoreal.db");
    let backups_dir = dir.join("backups");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&pool).await;
    let cashier = make_actor(&pool, &owner, "caixa1", Role::Caixa).await;

    assert!(matches!(
        backup::list_backups(&cashier, &backups_dir),
        Err(DomainError::PermissionDenied { .. })
    ));

    // No backup taken yet — an absent directory is an empty list, not an
    // error (nobody has used the feature yet on a fresh install).
    assert_eq!(backup::list_backups(&owner, &backups_dir).unwrap().len(), 0);

    for _ in 0..3 {
        backup::run_scheduled_backup(&pool, &backups_dir, 10).await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let listed = backup::list_backups(&owner, &backups_dir).unwrap();
    assert_eq!(listed.len(), 3);
    assert!(listed.windows(2).all(|w| w[0].created_at >= w[1].created_at));

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restore_backup_as_is_owner_only_and_swaps_content() {
    let dir = temp_dir("restore-as-permission");
    let current_path = dir.join("current.db");
    let backup_path = dir.join("backup.db");
    let safety_dir = dir.join("pre-restore");

    let current_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&current_pool).await;
    let manager = make_actor(&current_pool, &owner, "gerente1", Role::Gerente).await;
    seed_one_item(&current_pool, &owner, "Conteúdo Atual").await;
    current_pool.close().await;

    let source_for_backup_path = dir.join("source-for-backup.db");
    let source_pool = db::connect(source_for_backup_path.to_str().unwrap()).await.unwrap();
    let source_owner = bootstrap(&source_pool).await;
    seed_one_item(&source_pool, &source_owner, "Conteúdo do Backup").await;
    backup::create_backup(&source_pool, &backup_path).await.unwrap();
    source_pool.close().await;

    // A manager can create/list backups, but restoring is reserved for the
    // owner — accidentally wiping a shift's sales with a stale snapshot is
    // a much bigger blast radius than anything else a manager can do.
    let denied = backup::restore_backup_as(&manager, &current_path, &backup_path, &safety_dir).await;
    assert!(matches!(denied, Err(DomainError::PermissionDenied { .. })));

    backup::restore_backup_as(&owner, &current_path, &backup_path, &safety_dir)
        .await
        .unwrap();

    let restored_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    assert_eq!(item_names(&restored_pool).await, vec!["Conteúdo do Backup".to_string()]);
    restored_pool.close().await;

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restore_backup_as_refuses_without_touching_files_while_another_connection_is_open() {
    let dir = temp_dir("restore-refuses-while-open");
    let current_path = dir.join("current.db");
    let backup_path = dir.join("backup.db");
    let safety_dir = dir.join("pre-restore");

    let current_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&current_pool).await;
    seed_one_item(&current_pool, &owner, "Conteúdo Atual").await;
    // Deliberately never closed — stands in for `ensure_exclusive_access`'s
    // own reason for existing: a connection that is still genuinely open
    // (not just one that was closed but is slow to finish tearing down),
    // which the caller's own pool.close() can never protect against on
    // its own.

    let source_pool = db::connect(dir.join("source.db").to_str().unwrap()).await.unwrap();
    let source_owner = bootstrap(&source_pool).await;
    seed_one_item(&source_pool, &source_owner, "Conteúdo do Backup").await;
    backup::create_backup(&source_pool, &backup_path).await.unwrap();
    source_pool.close().await;

    let result = backup::restore_backup_as(&owner, &current_path, &backup_path, &safety_dir).await;
    assert!(
        matches!(result, Err(DomainError::Database(_))),
        "must refuse while another connection is genuinely still open, not silently proceed: {result:?}"
    );

    assert_eq!(
        item_names(&current_pool).await,
        vec!["Conteúdo Atual".to_string()],
        "no file may be touched once the exclusivity guard itself fails"
    );
    assert!(
        !safety_dir.is_dir() || std::fs::read_dir(&safety_dir).unwrap().next().is_none(),
        "no safety copy should be created either, since restore_file must never even run"
    );

    current_pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn list_backups_orders_by_the_filename_timestamp_not_a_tampered_mtime() {
    let dir = temp_dir("order-by-filename-timestamp");
    let db_path = dir.join("custoreal.db");
    let backups_dir = dir.join("backups");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&pool).await;

    backup::run_scheduled_backup(&pool, &backups_dir, 10).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    let second = backup::run_scheduled_backup(&pool, &backups_dir, 10).await.unwrap();

    // Simulate a copy tool or antivirus scan touching the *older* backup's
    // mtime after the fact, making it look newer by that measure alone —
    // the embedded filename timestamp must still win.
    let far_future = std::time::SystemTime::now() + Duration::from_secs(3600);
    let first_path = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p != &second)
        .unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&first_path).unwrap();
    file.set_modified(far_future).unwrap();
    drop(file);

    let listed = backup::list_backups(&owner, &backups_dir).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].file_name, second.file_name().unwrap().to_str().unwrap());

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restoring_repeatedly_prunes_safety_copies_down_to_the_retention_count() {
    let dir = temp_dir("safety-copy-pruning");
    let current_path = dir.join("current.db");
    let backup_path = dir.join("backup.db");
    let safety_dir = dir.join("pre-restore");

    let current_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    let owner = bootstrap(&current_pool).await;
    current_pool.close().await;

    let source_pool = db::connect(dir.join("source.db").to_str().unwrap()).await.unwrap();
    bootstrap(&source_pool).await;
    backup::create_backup(&source_pool, &backup_path).await.unwrap();
    source_pool.close().await;

    for _ in 0..(backup::SAFETY_COPY_KEEP_LAST + 3) {
        backup::restore_backup_as(&owner, &current_path, &backup_path, &safety_dir)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let listed = backup::list_safety_copies(&owner, &safety_dir).unwrap();
    assert_eq!(listed.len(), backup::SAFETY_COPY_KEEP_LAST);
    assert!(listed.windows(2).all(|w| w[0].created_at >= w[1].created_at));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restoring_from_a_source_with_its_own_wal_sidecar_carries_it_along() {
    let dir = temp_dir("restore-carries-source-wal");
    let current_path = dir.join("current.db");
    let source_path = dir.join("source.db");
    let safety_dir = dir.join("pre-restore");

    let current_pool = db::connect(current_path.to_str().unwrap()).await.unwrap();
    bootstrap(&current_pool).await;
    current_pool.close().await;

    // `source_path` is deliberately never opened through sqlx/SQLite at
    // all here — `restore_file` only ever does raw file copies, with no
    // regard for whether `backup_path` is a real database (that's
    // `validate_backup`'s job, exercised elsewhere, and deliberately not
    // called by `restore_file` itself — see its own doc comment). A real
    // SQLite connection's own close-time WAL checkpoint can run on a
    // delay *after* `pool.close().await` returns rather than strictly
    // within it, which raced with this test's own plain file writes to
    // the exact same `-wal`/`-shm` paths and made it flaky — using plain,
    // never-SQLite-touched files for `source_path` and its sidecars here
    // sidesteps that entirely rather than depending on timing.
    std::fs::write(&source_path, b"pretend-backup-main-file-bytes").unwrap();
    std::fs::write(dir.join("source.db-wal"), b"pretend-uncheckpointed-wal-bytes").unwrap();
    std::fs::write(dir.join("source.db-shm"), b"pretend-shm-bytes").unwrap();

    backup::restore_file(&current_path, &source_path, &safety_dir).unwrap();

    let carried = std::fs::read(dir.join("current.db-wal")).unwrap();
    assert_eq!(carried, b"pretend-uncheckpointed-wal-bytes");
    assert!(
        !dir.join("current.db-shm").exists(),
        "a source's own -shm must never be copied in — SQLite rebuilds it from the -wal itself"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn validate_rejects_a_backup_from_a_newer_schema_version_than_this_binary_knows() {
    let dir = temp_dir("validate-future-version");
    let db_path = dir.join("custoreal.db");

    let pool = db::connect(db_path.to_str().unwrap()).await.unwrap();
    // Simulate a backup produced by a future build that ran a migration
    // this binary has never heard of.
    sqlx::query("INSERT INTO _sqlx_migrations (version, description, installed_on, success, checksum, execution_time) VALUES (999999, 'future migration', datetime('now'), 1, x'00', 0)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let result = backup::validate_backup(&db_path).await;
    assert!(matches!(result, Err(DomainError::InvalidBackupFile { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}
