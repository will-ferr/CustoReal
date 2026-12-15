#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod error;
mod state;

use tauri::Manager;
use tokio::sync::Mutex;

use state::AppState;

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("could not resolve the app data directory");
            std::fs::create_dir_all(&app_data_dir)
                .expect("could not create the app data directory");

            let db_path = app_data_dir.join("custoreal.db");
            let db_path_str = db_path
                .to_str()
                .expect("app data directory path must be valid UTF-8")
                .to_string();

            // The database must be ready before any command can run, so
            // this blocks startup rather than connecting lazily on first
            // use — a window that opens before the DB is ready would just
            // have every initial command fail instead.
            let pool = tauri::async_runtime::block_on(custoreal_domain::db::connect(&db_path_str))
                .expect("failed to open or migrate the database");

            app.manage(AppState {
                pool,
                db_path,
                session: Mutex::new(None),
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running the CustoReal application");
}
