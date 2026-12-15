#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod dto;
mod error;
mod state;

use std::collections::HashMap;

use tauri::Manager;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tokio::sync::Mutex;

use state::AppState;

fn main() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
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
            let pool = match tauri::async_runtime::block_on(custoreal_domain::db::connect(&db_path_str))
            {
                Ok(pool) => pool,
                Err(err) => {
                    // In a release build there's no console and nobody is
                    // watching this process's stdout — a failure here must
                    // reach the person in front of the computer some other
                    // way, and leave a trail for whoever they ask for help.
                    log::error!("failed to open or migrate the database at {db_path_str}: {err}");

                    // blocking_show() must not run on this thread (the docs
                    // for tauri-plugin-dialog call this out explicitly: it
                    // can deadlock/freeze the app) — spawn a dedicated OS
                    // thread for it, exactly as tauri-plugin-dialog's own
                    // docs show, and let that thread end the process once
                    // the user has acknowledged the message.
                    let handle = app.handle().clone();
                    std::thread::spawn(move || {
                        handle
                            .dialog()
                            .message(
                                "Não foi possível abrir o banco de dados do CustoReal.\n\n\
                                 Detalhes técnicos foram registrados no arquivo de log do aplicativo.\n\n\
                                 O aplicativo será fechado.",
                            )
                            .kind(MessageDialogKind::Error)
                            .title("Erro ao iniciar o CustoReal")
                            .blocking_show();
                        std::process::exit(1);
                    });

                    return Err("failed to open or migrate the database".into());
                }
            };

            app.manage(AppState {
                pool,
                db_path,
                session: Mutex::new(None),
                login_failures: Mutex::new(HashMap::new()),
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
