#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod error;
mod restore_marker;
mod state;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use tauri::Manager;
use tauri_plugin_log::RotationStrategy;
use tokio::sync::Mutex;

use state::AppState;

/// Must match tauri.conf.json's `"identifier"` field exactly — duplicated
/// by hand because `resolve_app_data_dir` runs before any `tauri::App`
/// exists to resolve this the normal way (via `app.path().app_data_dir()`).
const APP_IDENTIFIER: &str = "com.custoreal.app";

/// Mirrors tauri's own `PathResolver::app_data_dir` (`dirs::data_dir()`
/// joined with the app identifier) without needing a `tauri::App` to ask.
/// See `main`'s doc comment for why the database has to be opened before
/// one exists.
fn resolve_app_data_dir() -> PathBuf {
    dirs::data_dir()
        .expect("could not resolve the OS data directory")
        .join(APP_IDENTIFIER)
}

/// Best-effort, hand-written record of a startup failure. tauri-plugin-log
/// isn't running yet at the point this is called (it's registered on the
/// `Builder` we never get to build in that case) — this plain file is the
/// only trace of the failure that survives the process exiting.
fn write_startup_error_log(app_data_dir: &Path, message: &str) {
    let log_path = app_data_dir.join("custoreal-startup-error.log");
    let line = format!("[{}] {}\n", chrono::Utc::now().to_rfc3339(), message);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Shows a blocking native error dialog with no dependency on Tauri's own
/// event loop — unlike going through tauri-plugin-dialog, which needs
/// `Builder::run` to have actually started pumping events. Everything in
/// `main` before `tauri::Builder::default()` runs has no such event loop
/// yet, which is exactly the situation a database-open failure happens in.
fn show_fatal_dialog(message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Erro ao iniciar o CustoReal")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn fail_startup(app_data_dir: &Path, log_message: &str, dialog_message: &str) -> ! {
    write_startup_error_log(app_data_dir, log_message);
    show_fatal_dialog(dialog_message);
    std::process::exit(1);
}

/// Consumes a pending `restore_marker`, if any, writing the audit log row
/// for it into `pool` (the freshly-opened connection to whatever is on
/// disk right now) and returning the message to surface to the frontend on
/// a failed restore. `user_id` is deliberately left `NULL` — see
/// `restore_marker`'s own doc comment on why the actor who ran the restore
/// cannot be trusted to still exist in this (possibly just-replaced)
/// `users` table.
async fn record_restore_marker(app_data_dir: &Path, pool: &sqlx::SqlitePool) -> Option<String> {
    use restore_marker::RestoreOutcome;

    let marker = restore_marker::take(app_data_dir)?;

    let action = match marker.outcome {
        RestoreOutcome::Ok => "database_restored",
        RestoreOutcome::Error => "database_restore_failed",
    };
    let detail = serde_json::json!({
        "actor_id": marker.actor_id,
        "actor_username": marker.actor_username,
        "attempted_at": marker.attempted_at,
        "message": marker.message,
    });

    let result = sqlx::query(
        r#"
        INSERT INTO audit_log (id, user_id, action, entity_type, entity_id, new_value_json)
        VALUES (?, NULL, ?, 'backup', ?, ?)
        "#,
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(action)
    .bind(&marker.backup_file_name)
    .bind(detail.to_string())
    .execute(pool)
    .await;

    if let Err(err) = result {
        log::error!("failed to record the restore audit log entry: {err}");
    }

    match marker.outcome {
        RestoreOutcome::Ok => None,
        RestoreOutcome::Error => {
            Some(marker.message.unwrap_or_else(|| "motivo desconhecido".to_string()))
        }
    }
}

fn main() {
    // The database is opened here, before `tauri::Builder::default()` is
    // even constructed, rather than inside `.setup(...)`. An earlier
    // version connected inside `setup` and, on failure, spawned a thread to
    // show an error dialog before returning `Err` from the hook — but a
    // `setup` error makes `Builder::run` itself fail, which panics this
    // thread (via the `.expect(...)` at the bottom of this function) before
    // the event loop the dialog thread's `blocking_show()` needed had even
    // started. The app just closed in silence, exactly what this exists to
    // prevent. Opening the database first and using `rfd` directly (which
    // doesn't need any event loop, Tauri's or otherwise) sidesteps the
    // ordering problem entirely: fail here, and no Tauri machinery — no
    // window, no run loop, no panic racing a dialog thread — has started.
    let app_data_dir = resolve_app_data_dir();
    if let Err(err) = std::fs::create_dir_all(&app_data_dir) {
        fail_startup(
            &app_data_dir,
            &format!("could not create app data dir {}: {err}", app_data_dir.display()),
            &format!("Não foi possível criar a pasta de dados do aplicativo.\n\nDetalhes técnicos: {err}"),
        );
    }

    let db_path = app_data_dir.join("custoreal.db");
    let db_path_str = db_path
        .to_str()
        .unwrap_or_else(|| fail_startup(
            &app_data_dir,
            "app data directory path is not valid UTF-8",
            "O caminho da pasta de dados do aplicativo contém caracteres inválidos.",
        ))
        .to_string();

    let pool = match tauri::async_runtime::block_on(custoreal_domain::db::connect(&db_path_str)) {
        Ok(pool) => pool,
        Err(err) => fail_startup(
            &app_data_dir,
            &format!("failed to open or migrate the database at {db_path_str}: {err}"),
            &format!(
                "Não foi possível abrir o banco de dados do CustoReal.\n\nDetalhes técnicos: {err}\n\nO aplicativo será fechado."
            ),
        ),
    };

    // If the *previous* process just restarted after a restore attempt
    // (see commands::backup::restore_backup), this is the first and only
    // point where that attempt's outcome can still be recorded: the pool
    // above is whatever is on disk *now* — the restored backup on success,
    // the untouched original on failure — not whatever was live when the
    // restore command ran.
    let restore_notice = tauri::async_runtime::block_on(record_restore_marker(&app_data_dir, &pool));

    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                // Defaults are KeepOne at 40KB — gone in the first few
                // minutes of normal use, right when someone would want to
                // send a log file to whoever's helping them days later.
                .max_file_size(5_000_000)
                .rotation_strategy(RotationStrategy::KeepSome(5))
                .build(),
        )
        .setup(move |app| {
            app.manage(AppState {
                pool,
                db_path,
                session: Mutex::new(None),
                login_gate: Mutex::new(()),
                login_failures: Mutex::new(HashMap::new()),
                restore_notice: Mutex::new(restore_notice),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::auth::login,
            commands::auth::logout,
            commands::auth::current_user,
            commands::auth::bootstrap_owner,
            commands::auth::needs_bootstrap,
            commands::auth::create_user,
            commands::items::list_units,
            commands::items::list_items,
            commands::items::create_item,
            commands::items::update_item,
            commands::items::set_item_active,
            commands::pricing::list_payment_methods,
            commands::pricing::list_fixed_costs,
            commands::pricing::create_fixed_cost,
            commands::pricing::set_fixed_cost_active,
            commands::pricing::get_pricing_parameters,
            commands::pricing::set_pricing_parameters,
            commands::pricing::calculate_price,
            commands::pricing::override_item_price,
            commands::stock::list_low_stock_items,
            commands::stock::receive_purchase,
            commands::stock::adjust_inventory,
            commands::stock::list_stock_movements,
            commands::stock::list_open_lots,
            commands::items::find_item_by_barcode,
            commands::sale::finalize_sale,
            commands::sale::cancel_sale,
            commands::sale::list_recent_sales,
            commands::backup::create_backup,
            commands::backup::list_backups,
            commands::backup::list_restore_safety_copies,
            commands::backup::restore_backup,
            commands::backup::take_restore_notice,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the CustoReal application");
}
