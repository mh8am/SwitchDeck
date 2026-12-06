use crate::error::{AppError, AppResult};
use crate::{backup, os_auth, stats, tray};
use crate::ranks;
use crate::riot::local_api::now_ms;
use crate::riot::login::{self, Progress, Reporter};
use crate::settings::PublicSettings;
use crate::state::AppState;
use crate::vault::{Account, AccountInput, Game, Rank};
use crate::watcher::{self, SessionStatus};
use serde::Serialize;
use std::sync::atomic::Ordering;
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;

fn require_unlocked(state: &AppState) -> AppResult<()> {
    if state.unlocked.load(Ordering::SeqCst) {
        Ok(())
    } else {
        Err(AppError::WrongPin)
    }
}

#[derive(Serialize)]
pub struct Snapshot {
    accounts: Vec<Account>,
    settings: PublicSettings,
    autostart: bool,
    locked: bool,
    platform: &'static str,
    /// Running from the Microsoft Store: the Store updates the app, not SwitchDeck.
    packaged: bool,
}

#[tauri::command]
pub fn get_state(app: AppHandle, state: State<'_, AppState>) -> Snapshot {
    let locked = !state.unlocked.load(Ordering::SeqCst);
    Snapshot {
        accounts: if locked { vec![] } else { state.vault.list() },
        settings: state.settings.lock().unwrap().public(),
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        locked,
        platform: std::env::consts::OS,
        packaged: crate::package::is_packaged(),
    }
}

#[tauri::command]
pub fn unlock(pin: String, app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let mut s = state.settings.lock().unwrap();
    let result = s.check_pin(&pin, now_ms());
    let _ = s.save(&state.data_dir); // keeps the wrong-PIN count across restarts
    drop(s);
    result?;
    state.unlocked.store(true, Ordering::SeqCst);
    tray::refresh(&app);
    Ok(())
}

/// Locks the app now (idle timeout). Does nothing without a PIN.
#[tauri::command]
pub fn lock(app: AppHandle, state: State<'_, AppState>) {
    if state.settings.lock().unwrap().pin_hash.is_some() && !state.switching.load(Ordering::SeqCst) {
        state.unlocked.store(false, Ordering::SeqCst);
        tray::refresh(&app);
    }
}

/// "Forgot PIN?": the computer's own login confirms the owner, then the app unlocks and
/// the next PIN change needs no old PIN.
#[tauri::command]
pub async fn unlock_with_os(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    os_auth::confirm_owner("unlock SwitchDeck and choose a new PIN").await?;
    {
        let mut s = state.settings.lock().unwrap();
        s.clear_pin_failures();
        let _ = s.save(&state.data_dir);
    }
    state.unlocked.store(true, Ordering::SeqCst);
    state.pin_reset_allowed.store(true, Ordering::SeqCst);
    tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn add_account(input: AccountInput, app: AppHandle, state: State<'_, AppState>) -> AppResult<Account> {
    require_unlocked(&state)?;
    let account = state.vault.add(input)?;
    stats::track(&app, "account_added", None);
    tray::refresh(&app);
    Ok(account)
}

#[tauri::command]
pub fn update_account(id: String, input: AccountInput, app: AppHandle, state: State<'_, AppState>) -> AppResult<Account> {
    require_unlocked(&state)?;
    let account = state.vault.update(&id, input)?;
    tray::refresh(&app);
    Ok(account)
}

#[tauri::command]
pub fn delete_account(id: String, app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    require_unlocked(&state)?;
    state.vault.remove(&id)?;
    tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn reorder_accounts(ids: Vec<String>, app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    require_unlocked(&state)?;
    state.vault.reorder(&ids)?;
    tray::refresh(&app);
    Ok(())
}

struct EventReporter(AppHandle);
impl Reporter for EventReporter {
    fn report(&self, p: Progress) {
        let _ = self.0.emit("riot://progress", p);
    }
}

/// Resets the `switching` flag even if the flow errors or panics.
struct SwitchGuard<'a>(&'a AppState);
impl Drop for SwitchGuard<'_> {
    fn drop(&mut self) {
        self.0.switching.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Serialize)]
struct SwitchEvent {
    id: String,
    ok: bool,
    /// The same `{ kind, message, detail }` shape a failed command returns.
    error: Option<serde_json::Value>,
}

/// What to start after signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// The account's main game, if "Play launches the main game" is on (double-click, Enter, tray).
    Default,
    /// Only sign in.
    SignInOnly,
    /// This game, whatever the account's main game is.
    Game(Game),
}

impl Launch {
    /// From the window: nothing or "default", "none" (only sign in), or a game id like "tft".
    pub fn parse(text: Option<&str>) -> AppResult<Self> {
        match text {
            None | Some("default") => Ok(Launch::Default),
            Some("none") => Ok(Launch::SignInOnly),
            Some(id) => serde_json::from_value(serde_json::Value::String(id.to_string()))
                .map(Launch::Game)
                .map_err(|_| AppError::Unknown(format!("Unknown game: {id}"))),
        }
    }

    pub fn game(self, main_game: Option<Game>, main_game_setting: bool) -> Option<Game> {
        match self {
            Launch::Default => main_game.filter(|_| main_game_setting),
            Launch::SignInOnly => None,
            Launch::Game(g) => Some(g),
        }
    }
}

/// One account switch, from the window or the tray. Emits `switch://started` and
/// `switch://finished` so the window can show progress either way.
pub async fn run_switch(app: &AppHandle, id: &str, launch: Launch) -> AppResult<()> {
    let state = app.state::<AppState>();
    require_unlocked(&state)?;
    if state.outdated.load(Ordering::SeqCst) {
        return Err(AppError::Outdated);
    }
    if state.switching.swap(true, Ordering::SeqCst) {
        return Err(AppError::SwitchInProgress);
    }
    let _guard = SwitchGuard(&state);
    let account = state.vault.get(id)?;
    let password = state.vault.password(id)?;
    let setting = state.settings.lock().unwrap().launch_game_after_login;
    let game = launch.game(account.default_game, setting);
    let _ = app.emit("switch://started", id);
    let reporter = EventReporter(app.clone());
    // Dropping the flow stops it at its next wait; typing itself is never cut mid-key.
    let result = tokio::select! {
        result = login::switch_to(&account, &password, game, &reporter) => result,
        _ = state.cancel.notified() => Err(AppError::Cancelled),
    };
    match &result {
        Ok(()) => {
            let _ = state.vault.modify(id, |a| {
                a.info.last_played = Some(now_ms());
                true
            });
            stats::track(app, "switch_succeeded", Some(json!({ "launch": game.is_some() })));
        }
        Err(AppError::Cancelled) => {}
        Err(e) => stats::track(app, "switch_failed", Some(json!({ "error": e.kind() }))),
    }
    let error = result.as_ref().err().and_then(|e| serde_json::to_value(e).ok());
    let _ = app.emit("switch://finished", SwitchEvent { id: id.to_string(), ok: result.is_ok(), error });
    let _ = app.emit("accounts://changed", ());
    result
}

#[tauri::command]
pub async fn switch_account(id: String, launch: Option<String>, app: AppHandle) -> AppResult<()> {
    run_switch(&app, &id, Launch::parse(launch.as_deref())?).await
}

#[tauri::command]
pub fn cancel_switch(state: State<'_, AppState>) {
    // Wakes only a switch that is currently waiting; a later one is unaffected.
    state.cancel.notify_waiters();
}

#[tauri::command]
pub async fn riot_status() -> SessionStatus {
    watcher::current_status().await
}

#[derive(Serialize)]
pub struct RankReport {
    account: Account,
    problems: Vec<String>,
}

/// Looks up all three ranks. A failed lookup keeps the previous value.
#[tauri::command]
pub async fn refresh_ranks(id: String, state: State<'_, AppState>) -> AppResult<RankReport> {
    require_unlocked(&state)?;
    let account = state.vault.get(&id)?;
    let (Some((name, tag)), Some(region)) =
        (account.riot_id.as_deref().and_then(|r| r.rsplit_once('#')), account.region.as_deref())
    else {
        return Err(AppError::Unknown("Add this account's Riot ID (Name#TAG) and region first, or sign in once to fill them in.".into()));
    };
    if !ranks::REGIONS.contains(&region) {
        return Err(AppError::Unknown("Unknown region.".into()));
    }
    let key = if state.settings.lock().unwrap().has_valorant_key { state.vault.valorant_key().ok() } else { None };
    let now = now_ms();
    let valorant = async {
        match &key {
            Some(k) => Some(ranks::valorant(name, tag, region, k, now).await),
            None => None,
        }
    };
    let (lol, tft, val) = tokio::join!(ranks::lol(name, tag, region, now), ranks::tft(name, tag, region, now), valorant);

    let mut problems = Vec::new();
    state.vault.modify(&id, |a| {
        // The account may have been edited while we were waiting.
        if a.riot_id != account.riot_id || a.region != account.region {
            return false;
        }
        let mut put = |game: &str, slot: &mut Option<Rank>, result: Result<Rank, String>| match result {
            Ok(rank) => *slot = Some(rank),
            Err(why) => problems.push(format!("{game}: {why}")),
        };
        put("LoL", &mut a.info.lol, lol);
        put("TFT", &mut a.info.tft, tft);
        if let Some(val) = val {
            put("Valorant", &mut a.info.valorant, val);
        }
        true
    })?;
    Ok(RankReport { account: state.vault.get(&id)?, problems })
}

/// An empty key removes it.
#[tauri::command]
pub fn set_valorant_key(key: String, state: State<'_, AppState>) -> AppResult<()> {
    require_unlocked(&state)?;
    let key = key.trim();
    state.vault.set_valorant_key(key)?;
    let mut s = state.settings.lock().unwrap();
    s.has_valorant_key = !key.is_empty();
    s.save(&state.data_dir)
}

#[tauri::command]
pub fn update_settings(
    launch_game_after_login: bool,
    show_on_logout: bool,
    show_on_game_exit: bool,
    autostart: bool,
    usage_stats: bool,
    auto_lock_minutes: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<PublicSettings> {
    require_unlocked(&state)?;
    let mut s = state.settings.lock().unwrap();
    s.launch_game_after_login = launch_game_after_login;
    s.show_on_logout = show_on_logout;
    s.show_on_game_exit = show_on_game_exit;
    s.usage_stats = usage_stats;
    s.auto_lock_minutes = auto_lock_minutes.min(24 * 60);
    stats::set_enabled(usage_stats);
    s.save(&state.data_dir)?;
    let al = app.autolaunch();
    let _ = if autostart { al.enable() } else { al.disable() };
    Ok(s.public())
}

#[tauri::command]
pub fn set_pin(current: String, new_pin: Option<String>, state: State<'_, AppState>) -> AppResult<()> {
    let mut s = state.settings.lock().unwrap();
    // After "Forgot PIN?" the computer's login already confirmed the owner.
    if !state.pin_reset_allowed.swap(false, Ordering::SeqCst) {
        let checked = s.check_pin(&current, now_ms());
        let _ = s.save(&state.data_dir);
        checked?;
    }
    s.set_pin(new_pin.as_deref())?;
    s.save(&state.data_dir)
}

#[derive(Serialize)]
pub struct ImportReport {
    added: usize,
    skipped: usize,
}

/// Writes every account and its password to `path`, encrypted with `passphrase`.
#[tauri::command]
pub fn export_backup(path: String, passphrase: String, state: State<'_, AppState>) -> AppResult<usize> {
    require_unlocked(&state)?;
    let passphrase = zeroize::Zeroizing::new(passphrase);
    let entries = state.vault.export_entries()?;
    std::fs::write(&path, backup::seal(&entries, &passphrase)?)?;
    Ok(entries.len())
}

#[tauri::command]
pub fn import_backup(path: String, passphrase: String, app: AppHandle, state: State<'_, AppState>) -> AppResult<ImportReport> {
    require_unlocked(&state)?;
    let passphrase = zeroize::Zeroizing::new(passphrase);
    let text = std::fs::read_to_string(&path)?;
    let (added, skipped) = state.vault.import_entries(backup::open(&text, &passphrase)?)?;
    tray::refresh(&app);
    Ok(ImportReport { added, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_the_window_sends() {
        assert_eq!(Launch::parse(None).unwrap(), Launch::Default);
        assert_eq!(Launch::parse(Some("default")).unwrap(), Launch::Default);
        assert_eq!(Launch::parse(Some("none")).unwrap(), Launch::SignInOnly);
        assert_eq!(Launch::parse(Some("tft")).unwrap(), Launch::Game(Game::Tft));
        assert_eq!(Launch::parse(Some("league_of_legends")).unwrap(), Launch::Game(Game::LeagueOfLegends));
        assert!(Launch::parse(Some("minecraft")).is_err());
    }

    #[test]
    fn a_chosen_game_ignores_the_main_game_and_the_setting() {
        let main = Some(Game::Valorant);
        assert_eq!(Launch::Game(Game::Tft).game(main, false), Some(Game::Tft));
        assert_eq!(Launch::Default.game(main, true), Some(Game::Valorant));
        assert_eq!(Launch::Default.game(main, false), None);
        assert_eq!(Launch::Default.game(None, true), None);
        assert_eq!(Launch::SignInOnly.game(main, true), None);
    }
}
