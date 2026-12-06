//! The account-switch flow:
//! Already signed in? else in-client sign-in (renderer.rs) → Verify → launch through the client API

use super::renderer;
use super::local_api::{now_ms, LocalApi};
use super::{paths, process};
use crate::error::{AppError, AppResult};
use crate::vault::{Account, Game};
use serde::Serialize;
use std::time::Duration;
use tokio::time::{sleep, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub account_id: String,
    pub step: &'static str,
    pub message: String,
}

pub trait Reporter: Send + Sync {
    fn report(&self, p: Progress);
}

fn same_user(saved: &str, user: &super::local_api::SignedInUser) -> Option<bool> {
    user.username.as_ref().map(|u| u.eq_ignore_ascii_case(saved))
}

fn describe_ban(ban: &crate::vault::Ban, now: u64) -> String {
    match ban.until_ms {
        None => "permanently".into(),
        Some(end) => {
            let hours = end.saturating_sub(now).div_ceil(3_600_000).max(1);
            if hours < 48 {
                format!("for about {hours} more hour(s)")
            } else {
                format!("for about {} more days", hours.div_ceil(24))
            }
        }
    }
}

pub async fn switch_to(
    account: &Account,
    password: &str,
    launch: Option<Game>,
    reporter: &dyn Reporter,
) -> AppResult<()> {
    let step = &|step: &'static str, msg: &str| {
        reporter.report(Progress { account_id: account.id.clone(), step, message: msg.to_string() })
    };

    if paths::client_services().is_none() {
        return Err(AppError::ClientNotInstalled);
    }
    step("starting", "Connecting to Riot Client…");
    // Only look at a client that is already open; never open one just to close it.
    let running = match LocalApi::connect() {
        Some(api) if api.ping().await => {
            let user = api.signed_in_user().await?;
            user.filter(|u| same_user(&account.username, u) == Some(true)).map(|u| (api, u))
        }
        _ => None,
    };

    // A running game blocks switching to another account, but the account that is already signed in
    // can open its other games next to it: Riot allows several games on one account at once.
    if running.is_none() && process::game_running() {
        return Err(AppError::GameRunning);
    }

    let (api, user) = match running {
        Some(found) => found,
        None => renderer::sign_in(&account.username, password, launch.is_none(), step).await?,
    };
    if same_user(&account.username, &user) == Some(false) {
        process::start_client().ok();
        let shown = user.riot_id.or(user.username).unwrap_or_default();
        return Err(AppError::WrongAccount(shown));
    }

    match launch {
        Some(game) => {
            step("launching", "Launching game…");
            if let Err(e) = launch_game(&api, game, &user).await {
                process::start_client().ok(); // let the user see what Riot says
                return Err(e);
            }
        }
        None if !process::window_running() => process::start_client()?,
        None => {}
    }
    step("done", "Signed in.");
    Ok(())
}

async fn launch_game(api: &LocalApi, game: Game, user: &super::local_api::SignedInUser) -> AppResult<()> {
    // A banned account is disconnected as soon as League starts, so say so instead.
    if matches!(game, Game::LeagueOfLegends | Game::Tft) {
        if let Some(ban) = user.league_ban() {
            return Err(AppError::Banned(describe_ban(ban, now_ms())));
        }
    }
    // Right after a sign-in the launcher needs a few seconds to become ready, and on a slow PC the
    // client can be too busy to answer for a while: keep asking instead of giving up at once.
    let end = Instant::now() + Duration::from_secs(90);
    let mut last_error = None;
    loop {
        match api.launch(game.product_id()).await {
            // 423: it is already launching or running.
            Ok(200..=299) | Ok(423) => return Ok(()),
            Ok(424) => return Err(AppError::Unknown("The game needs an update. Riot Client is updating it; press the game button again when it finishes.".into())),
            Ok(status) if Instant::now() >= end => {
                return Err(AppError::Unknown(format!("Riot could not start the game (error {status}). Check that it is installed.")))
            }
            Ok(_) => sleep(Duration::from_secs(1)).await,
            Err(e) if Instant::now() >= end => return Err(last_error.unwrap_or(e).into_slow()),
            Err(e) => {
                last_error = Some(e);
                sleep(Duration::from_secs(2)).await;
            }
        }
    }
}
