//! Polls the Riot Client and brings the app forward when the user signs out.

use crate::insights;
use crate::riot::local_api::LocalApi;
use crate::state::AppState;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionStatus {
    pub client_running: bool,
    pub signed_in: bool,
    pub username: Option<String>,
    pub riot_id: Option<String>,
}

pub async fn current_status() -> SessionStatus {
    let mut s = SessionStatus { client_running: false, signed_in: false, username: None, riot_id: None };
    let Some(api) = LocalApi::connect() else { return s };
    if !api.ping().await {
        return s;
    }
    s.client_running = true;
    if let Ok(Some(u)) = api.signed_in_user().await {
        s.signed_in = true;
        s.username = u.username;
        s.riot_id = u.riot_id;
    }
    s
}

static LAST_USERNAME: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Who the Riot Client was signed in as at the last poll.
pub fn last_username() -> Option<String> {
    LAST_USERNAME.lock().unwrap().clone()
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// A game was running at the last look and is gone now.
pub fn game_just_closed(was_running: bool, is_running: bool) -> bool {
    was_running && !is_running
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last: Option<SessionStatus> = None;
        let mut game_was_running = false;
        let mut next_capture = Instant::now();
        loop {
            let now = current_status().await;
            if last.as_ref() != Some(&now) {
                let _ = app.emit("riot://session", &now);
                let state = app.state::<AppState>();
                let was_signed_in = last.as_ref().is_some_and(|l| l.signed_in);
                // Signed in → login screen while the client stays open = the user signed out.
                let user_signed_out = was_signed_in && now.client_running && !now.signed_in;
                let ours = state.switching.load(Ordering::SeqCst);
                let wanted = state.settings.lock().unwrap().show_on_logout;
                if user_signed_out && !ours && wanted {
                    show_main(&app);
                    let _ = app.emit("riot://logged-out", ());
                    let _ = app
                        .notification()
                        .builder()
                        .title("Signed out of Riot Client")
                        .body("Pick an account to sign in with.")
                        .show();
                }
                let user_changed = last.as_ref().map(|l| &l.username) != Some(&now.username);
                *LAST_USERNAME.lock().unwrap() = now.username.clone();
                last = Some(now);
                if user_changed {
                    crate::tray::refresh(&app);
                }
            }
            // Closing a game (Exit, not Sign out) leaves the account signed in: bring this app
            // forward so the next game or account is one click away. Only looked at while signed in.
            if last.as_ref().is_some_and(|l| l.signed_in) {
                let running = tokio::task::spawn_blocking(crate::riot::process::game_running).await.unwrap_or(false);
                let state = app.state::<AppState>();
                if game_just_closed(game_was_running, running)
                    && !state.switching.load(Ordering::SeqCst)
                    && state.settings.lock().unwrap().show_on_game_exit
                {
                    show_main(&app);
                    let _ = app.emit("riot://game-closed", last.as_ref());
                }
                game_was_running = running;
            } else {
                game_was_running = false;
            }
            // Read bans and decay when someone signs in, then once a minute.
            if !last.as_ref().is_some_and(|l| l.signed_in) {
                next_capture = Instant::now();
            } else if Instant::now() >= next_capture {
                next_capture = Instant::now() + Duration::from_secs(60);
                if let Some(api) = LocalApi::connect() {
                    if let Ok(Some(user)) = api.signed_in_user().await {
                        if insights::capture(&app.state::<AppState>().vault, &user).await {
                            let _ = app.emit("accounts://changed", ());
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(2500)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::game_just_closed;

    #[test]
    fn only_a_game_going_from_running_to_gone_counts() {
        assert!(game_just_closed(true, false));
        assert!(!game_just_closed(false, false));
        assert!(!game_just_closed(true, true));
        assert!(!game_just_closed(false, true));
    }
}
