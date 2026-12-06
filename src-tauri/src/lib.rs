mod commands;
mod error;
mod insights;
mod ranks;
mod riot;
mod settings;
mod state;
mod tray;
mod backup;
mod os_auth;
mod package;
mod stats;
mod update;
mod vault;
mod watcher;

use state::AppState;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use tauri::{Manager, WindowEvent};


pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| watcher::show_main(app)))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_aptabase::Builder::new(stats::APP_KEY).with_panic_hook(stats::panic_hook()).build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            riot::process::kill_debug_windows(); // left over from a crash
            let data_dir = app.path().app_data_dir()?;
            if let Some(old_dir) = data_dir.parent().map(|p| p.join("dev.riotswitcher.app")) {
                // A failure here must not stop the app; the old data stays where it is.
                let _ = vault::migrate_legacy(&data_dir, &old_dir, &vault::OsKeyring::legacy(), &vault::OsKeyring::current());
            }
            let vault = vault::Vault::open(&data_dir, Box::new(vault::OsKeyring::current()))?;
            let mut settings = settings::Settings::load(&data_dir);
            // Anonymous usage stats: never blocks startup, never sends account data.
            stats::set_enabled(settings.usage_stats);
            let current = app.package_info().version.to_string();
            let changed = settings.last_version.as_deref() != Some(current.as_str()) || !settings.install_reported;
            if stats::enabled() {
                if let Some((name, props)) = stats::lifecycle_event(settings.install_reported, settings.last_version.as_deref(), &current) {
                    stats::track(app.handle(), name, props);
                }
                stats::track(app.handle(), "app_started", None);
                settings.install_reported = true;
            }
            // Remember the version even with stats off, so turning stats on later isn't mistaken for an update.
            if changed {
                settings.last_version = Some(current);
                let _ = settings.save(&data_dir);
            }
            let unlocked = settings.pin_hash.is_none();
            app.manage(AppState {
                vault,
                settings: Mutex::new(settings),
                data_dir,
                switching: AtomicBool::new(false),
                cancel: Default::default(),
                unlocked: AtomicBool::new(unlocked),
                outdated: AtomicBool::new(false),
                pin_reset_allowed: AtomicBool::new(false),
            });

            tray::create(app.handle())?;

            // Windows: drop the native frame; the web UI draws its own title bar.
            #[cfg(target_os = "windows")]
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_decorations(false);
            }

            if std::env::args().any(|a| a == "--minimized") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            watcher::spawn(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps the app in the tray so logout detection keeps working.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::unlock,
            commands::add_account,
            commands::update_account,
            commands::delete_account,
            commands::reorder_accounts,
            commands::switch_account,
            commands::cancel_switch,
            commands::refresh_ranks,
            commands::set_valorant_key,
            commands::riot_status,
            commands::update_settings,
            commands::set_pin,
            commands::lock,
            tray::set_tray_text,
            commands::unlock_with_os,
            commands::export_backup,
            commands::import_backup,
            update::check_update,
            update::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running SwitchDeck");
}
