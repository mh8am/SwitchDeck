//! Update checks. `update.json` in the repository says which version is the newest and which
//! is the oldest still supported; the signed installers come from that version's GitHub release.

use crate::error::{AppError, AppResult};
use crate::state::AppState;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;

const POLICY_URL: &str = "https://raw.githubusercontent.com/mH8am/switchdeck/main/update.json";
const RELEASE_URL: &str = "https://github.com/mH8am/switchdeck/releases/download";

/// The file you edit to announce a version or retire old ones.
#[derive(Debug, Deserialize)]
pub struct Policy {
    /// Newest version users should update to. Its release must be published (not a draft).
    pub latest: String,
    /// Older versions must update before they can be used.
    pub min_supported: String,
    /// Shown to users (optional).
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    /// A newer version exists.
    pub available: bool,
    /// The running version is below `min_supported`.
    pub mandatory: bool,
    pub message: Option<String>,
    /// The GitHub release text for `latest` ("What's new"), when there is one.
    pub notes: Option<String>,
}

/// Compares the running version with the policy. Bad version strings never force an update.
pub fn evaluate(current: &str, policy: &Policy) -> UpdateInfo {
    let cur = Version::parse(current).ok();
    let newer = |v: &str| matches!((&cur, Version::parse(v.trim_start_matches('v'))), (Some(c), Ok(v)) if v > *c);
    let latest = policy.latest.trim_start_matches('v').to_string();
    UpdateInfo {
        current: current.to_string(),
        available: newer(&latest),
        mandatory: newer(&policy.min_supported) && newer(&latest),
        latest,
        message: policy.message.clone().filter(|m| !m.trim().is_empty()),
        notes: None,
    }
}

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(concat!("SwitchDeck/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())
}

/// The release text the maintainer wrote on GitHub. Missing or failing = no notes.
async fn fetch_notes(version: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Release {
        body: Option<String>,
    }
    let url = format!("https://api.github.com/repos/mH8am/switchdeck/releases/tags/v{version}");
    let res = http().ok()?.get(url).header("Accept", "application/vnd.github+json").send().await.ok()?;
    let body = res.error_for_status().ok()?.json::<Release>().await.ok()?.body?;
    release_notes(&body)
}

/// The part of a release text above the `---` line, without the "What's new" heading.
/// Empty or still the template = no notes.
fn release_notes(body: &str) -> Option<String> {
    let top = body.replace("\r\n", "\n");
    let top = top.split("\n---").next().unwrap_or_default();
    let lines: Vec<&str> = top.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "-").collect();
    (!lines.is_empty()).then(|| lines.join("\n").chars().take(2000).collect())
}

async fn fetch_policy() -> Result<Policy, String> {
    let http = http()?;
    let res = http.get(POLICY_URL).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status()));
    }
    res.json::<Policy>().await.map_err(|e| e.to_string())
}

/// Called at startup and every few hours. Offline or a broken file means "no update", never a block.
#[tauri::command]
pub async fn check_update(app: AppHandle, state: State<'_, AppState>) -> AppResult<UpdateInfo> {
    let current = app.package_info().version.to_string();
    // The Store updates its own copy, so there is nothing to offer or to enforce here.
    if crate::package::is_packaged() {
        return Ok(UpdateInfo { current: current.clone(), latest: current, available: false, mandatory: false, message: None, notes: None });
    }
    let policy = fetch_policy().await.map_err(|e| AppError::Unknown(format!("Could not check for updates ({e}).")))?;
    let mut info = evaluate(&current, &policy);
    if info.available {
        info.notes = fetch_notes(&info.latest).await;
    }
    state.outdated.store(info.mandatory, Ordering::SeqCst);
    Ok(info)
}

#[derive(Clone, Serialize)]
struct UpdateProgress {
    downloaded: usize,
    total: Option<u64>,
}

/// Downloads the latest version, installs it and restarts the app.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> AppResult<()> {
    if crate::package::is_packaged() {
        return Err(AppError::Unknown("This copy is updated by the Microsoft Store.".into()));
    }
    let fail = |e: String| AppError::Unknown(format!("The update could not be installed ({e}). Download it from the Releases page instead."));
    let policy = fetch_policy().await.map_err(fail)?;
    let version = policy.latest.trim_start_matches('v');
    let endpoint = format!("{RELEASE_URL}/v{version}/latest.json").parse::<tauri::Url>().map_err(|e| fail(e.to_string()))?;
    let update = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|e| fail(e.to_string()))?
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| fail(e.to_string()))?
        .check()
        .await
        .map_err(|e| fail(e.to_string()))?
        .ok_or_else(|| fail("no newer version was found".into()))?;

    let mut downloaded = 0usize;
    let progress = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk;
                let _ = progress.emit("update://progress", UpdateProgress { downloaded, total });
            },
            || {},
        )
        .await
        .map_err(|e| fail(e.to_string()))?;
    // Closing the window only hides it, so restart explicitly.
    crate::riot::process::kill_debug_windows();
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(latest: &str, min: &str) -> Policy {
        Policy { latest: latest.into(), min_supported: min.into(), message: Some("hi".into()) }
    }

    #[test]
    fn up_to_date() {
        let i = evaluate("0.1.2", &policy("0.1.2", "0.1.0"));
        assert!(!i.available && !i.mandatory);
    }

    #[test]
    fn optional_update() {
        let i = evaluate("0.1.2", &policy("v0.1.3", "0.1.0"));
        assert!(i.available && !i.mandatory);
        assert_eq!(i.latest, "0.1.3");
    }

    #[test]
    fn mandatory_update() {
        let i = evaluate("0.1.2", &policy("0.2.0", "0.2.0"));
        assert!(i.available && i.mandatory);
    }

    #[test]
    fn never_mandatory_without_a_newer_release() {
        // A typo in min_supported must not lock everyone out with nothing to update to.
        let i = evaluate("0.1.2", &policy("0.1.2", "0.9.0"));
        assert!(!i.available && !i.mandatory);
    }

    #[test]
    fn notes_skip_template_and_install_text() {
        let template = "## What's new\n- \n\n---\nmacOS: .dmg. Windows: -setup.exe";
        assert_eq!(release_notes(template), None);
        let real = "## What's new\r\n- Tray quick-switch\r\n- Backups\r\n\r\n---\r\nmacOS: .dmg";
        assert_eq!(release_notes(real).as_deref(), Some("- Tray quick-switch\n- Backups"));
    }

    #[test]
    fn bad_versions_are_ignored() {
        let i = evaluate("0.1.2", &policy("latest", "x"));
        assert!(!i.available && !i.mandatory);
    }
}
