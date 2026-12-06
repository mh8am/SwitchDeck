//! Sign-in from inside the Riot Client: the client service runs headless and we
//! open its login window ourselves with a debugging port bound to 127.0.0.1.
//! The port exists only for the duration of one sign-in; the window is then
//! reopened without it. Captcha and 2FA are always completed by the user.
//! Approach adapted from Tariolle/LeagueAccounts (MIT, see THIRD_PARTY_NOTICES.md).

use super::local_api::{LocalApi, Lockfile, PromptState, SignedInUser};
use super::{paths, process};
use crate::error::{AppError, AppResult};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::time::{sleep, timeout, Instant};
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

pub const DEBUG_FLAG: &str = "--remote-debugging-port=";

type Step<'a> = &'a (dyn Fn(&'static str, &str) + Sync);

fn failed(what: &str) -> AppError {
    AppError::RendererFailed(what.to_string())
}

fn spawn(exe: &PathBuf, args: &[String]) -> std::io::Result<Child> {
    Command::new(exe).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Owns the debuggable window. Dropping it (success, error or Cancel) closes
/// that window and gives the user a normal Riot Client back.
struct DebugWindow {
    child: Option<Child>,
    exe: PathBuf,
    normal_args: Vec<String>,
    services: PathBuf,
    /// False when a game is about to start, so the client window is not reopened.
    reopen: bool,
}

impl DebugWindow {
    fn new(services: &PathBuf) -> Self {
        Self { child: None, exe: PathBuf::new(), normal_args: Vec::new(), services: services.clone(), reopen: true }
    }

    /// Opens the login window with a debugging port and returns that port.
    async fn open(&mut self, lock: &Lockfile, api: &LocalApi) -> AppResult<u16> {
        let (exe, args) = window_args(lock, api).await?;
        self.exe = exe.clone();
        self.normal_args = args.clone();
        // Ask the OS for a free port. Chromium treats port 0 as automation mode.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let mut debug_args = args;
        debug_args.extend([
            "--allow-chrome-dev-tools".to_string(),
            "--remote-debugging-address=127.0.0.1".to_string(),
            format!("{DEBUG_FLAG}{port}"),
        ]);
        self.child = Some(spawn(&exe, &debug_args)?);
        Ok(port)
    }
}

impl Drop for DebugWindow {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            process::kill_debug_windows();
            std::thread::sleep(Duration::from_millis(700));
        }
        if !self.reopen {
            return;
        }
        let reopened = !self.normal_args.is_empty() && spawn(&self.exe, &self.normal_args).is_ok();
        if !reopened {
            process::kill_client(); // a leftover headless service would open no window
            std::thread::sleep(Duration::from_millis(700));
            let _ = spawn(&self.services, &[]);
        }
    }
}

struct Cdp {
    socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    id: u64,
}

impl Cdp {
    async fn eval(&mut self, expression: &str) -> AppResult<Value> {
        self.id += 1;
        let id = self.id;
        let request = Zeroizing::new(
            json!({"id": id, "method": "Runtime.evaluate",
                   "params": {"expression": expression, "returnByValue": true, "awaitPromise": true}})
            .to_string(),
        );
        let lost = || failed("lost the connection to the login page");
        self.socket.send(Message::Text(request.as_str().into())).await.map_err(|_| lost())?;
        let socket = &mut self.socket;
        timeout(Duration::from_secs(15), async move {
            while let Some(message) = socket.next().await {
                let Ok(Message::Text(text)) = message else { continue };
                let v: Value = serde_json::from_str(text.as_str()).map_err(|_| lost())?;
                if v["id"].as_u64() != Some(id) {
                    continue;
                }
                if v.get("error").is_some() || v["result"].get("exceptionDetails").is_some() {
                    return Err(failed("the login page rejected a command"));
                }
                return Ok(v["result"]["result"]["value"].clone());
            }
            Err(lost())
        })
        .await
        .map_err(|_| failed("the login page stopped answering"))?
    }
}

/// Only accept a debugger address on our own loopback port.
fn valid_debugger_url(url: &str, port: u16) -> bool {
    url.strip_prefix(&format!("ws://127.0.0.1:{port}/devtools/page/"))
        .is_some_and(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

async fn connect_page(port: u16) -> AppResult<Cdp> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| failed("could not create a connection"))?;
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(resp) = http.get(format!("http://127.0.0.1:{port}/json/list")).send().await {
            let targets: Value = resp.json().await.unwrap_or(Value::Null);
            let url = targets.as_array().and_then(|all| {
                all.iter()
                    .find(|t| t["type"] == "page" && t["title"] == "Riot Client")
                    .and_then(|t| t["webSocketDebuggerUrl"].as_str())
            });
            if let Some(url) = url.filter(|u| valid_debugger_url(u, port)) {
                let (socket, _) = tokio_tungstenite::connect_async(url)
                    .await
                    .map_err(|_| failed("could not attach to the login page"))?;
                return Ok(Cdp { socket, id: 0 });
            }
        }
        if Instant::now() >= end {
            return Err(failed("the login page did not open"));
        }
        sleep(Duration::from_millis(250)).await;
    }
}

/// Injects our helper and waits for the login form.
async fn prepare_page(port: u16) -> AppResult<Cdp> {
    let mut page = connect_page(port).await?;
    page.eval(include_str!("renderer.js")).await?;
    let end = Instant::now() + Duration::from_secs(30);
    while page.eval("__switcher.ready()").await? != true {
        if Instant::now() >= end {
            return Err(failed("the login form did not appear"));
        }
        sleep(Duration::from_millis(250)).await;
    }
    Ok(page)
}

/// Restarts the client service without a window and waits for it to be usable.
async fn start_headless(services: &PathBuf) -> AppResult<(Lockfile, LocalApi)> {
    // A chat proxy such as Deceive passes its own config server; keep it.
    let mut args = process::kept_service_args();
    process::stop_client().await?;
    if let Some(old) = paths::lockfile() {
        let _ = std::fs::remove_file(old);
    }
    args.insert(0, "--headless".into());
    spawn(services, &args)?;
    // Slow PCs can take well over a minute to bring the client service up.
    let end = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(lock) = Lockfile::read() {
            let api = LocalApi::new(&lock)?;
            let ready = api.login_state().await.is_some_and(|s| s == "PendingLoginStrategy")
                || matches!(api.signed_in_user().await, Ok(Some(_)));
            if ready {
                return Ok((lock, api));
            }
        }
        if Instant::now() >= end {
            return Err(AppError::ClientNotResponding);
        }
        sleep(Duration::from_millis(400)).await;
    }
}

async fn sign_out(api: &LocalApi) -> AppResult<()> {
    api.sign_out().await?;
    let end = Instant::now() + Duration::from_secs(45);
    while api.login_state().await.as_deref() != Some("PendingLoginStrategy") {
        if Instant::now() >= end {
            return Err(AppError::Unknown("Could not sign out of the previous account. Sign out in the Riot Client and try again.".into()));
        }
        sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

/// The login window's own launch options, as the client service would pass them.
async fn window_args(lock: &Lockfile, api: &LocalApi) -> AppResult<(PathBuf, Vec<String>)> {
    let services = paths::client_services().ok_or(AppError::ClientNotInstalled)?;
    let root = paths::install_root(&services).ok_or(AppError::ClientNotInstalled)?;
    let data = paths::client_data_dir().ok_or(AppError::ClientNotInstalled)?;
    let machine = api.get_string("/riotclient/machine-id").await.ok_or_else(|| failed("no machine id"))?;
    let session = api.get_string("/product-session/v1/host-session/id").await.ok_or_else(|| failed("no session id"))?;
    let args = vec![
        format!("--app-port={}", lock.port),
        format!("--remoting-auth-token={}", lock.password),
        format!("--app-pid={}", lock.pid),
        format!("--machine-id={machine}"),
        format!("--session-id={session}"),
        format!("--app-root={}", root.display()),
        format!("--user-data-root={}", data.display()),
        format!("--log-dir={}", paths::window_log_dir().display()),
        format!("--crashpad-environment={}", paths::CRASHPAD_ENV),
        "--enable-hardware-acceleration".to_string(),
    ];
    Ok((paths::window_exe(&root), args))
}

/// Restarts the client service, signs `username` in and returns the API of that
/// session. With `show_window` false the client stays in the background after a
/// successful sign-in, ready to launch a game. On failure it is always reopened.
/// A Riot Client that is already running without a window, e.g. left behind after a game was
/// started from here and then closed. Reusing it saves closing it and waiting for it to disappear.
async fn reusable_headless_client() -> Option<(Lockfile, LocalApi)> {
    if process::window_running() {
        return None; // a normal client window is open: that one is restarted the usual way
    }
    let lock = Lockfile::read()?;
    let api = LocalApi::new(&lock).ok()?;
    api.ping().await.then_some((lock, api))
}

pub async fn sign_in(
    username: &str,
    password: &str,
    show_window: bool,
    step: Step<'_>,
) -> AppResult<(LocalApi, SignedInUser)> {
    step("preparing", "Preparing the Riot Client…");
    if let Some(reused) = reusable_headless_client().await {
        match sign_in_with(reused, username, password, show_window, step).await {
            // Anything wrong with the reused client: start over with a fresh one, once.
            Err(AppError::ClientNotResponding | AppError::RendererFailed(_)) => {}
            done => return done,
        }
    }
    let services = paths::client_services().ok_or(AppError::ClientNotInstalled)?;
    let started = start_headless(&services).await?;
    sign_in_with(started, username, password, show_window, step).await
}

async fn sign_in_with(
    (lock, api): (Lockfile, LocalApi),
    username: &str,
    password: &str,
    show_window: bool,
    step: Step<'_>,
) -> AppResult<(LocalApi, SignedInUser)> {
    let services = paths::client_services().ok_or(AppError::ClientNotInstalled)?;
    let mut window = DebugWindow::new(&services);
    if let Ok(Some(user)) = api.signed_in_user().await {
        // A "stay signed in" session came back.
        if user.username.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(username)) {
            window.reopen = show_window;
            return Ok((api, user));
        }
        step("signing_out", "Signing out of the previous account…");
        sign_out(&api).await?;
    }

    let port = window.open(&lock, &api).await?;
    let mut page = prepare_page(port).await?;
    page.eval("__switcher.minimize()").await?;
    sleep(Duration::from_millis(1200)).await; // let sign-in setup settle

    step("signing_in", "Signing in…");
    let before = api.auth_prompt().await?;
    let credentials = Zeroizing::new(json!([username, password]).to_string());
    let call = Zeroizing::new(format!("__switcher.fill(...{})", credentials.as_str()));
    if page.eval(&call).await? != true {
        return Err(failed("could not fill the login form"));
    }
    if page.eval("__switcher.submit()").await? != true {
        return Err(failed("could not submit the login form"));
    }

    step("verifying", "Waiting for Riot to confirm…");
    let mut deadline = Instant::now() + Duration::from_secs(45);
    let mut waiting_for_user = false;
    loop {
        if let Ok(Some(user)) = api.signed_in_user().await {
            window.reopen = show_window;
            return Ok((api, user));
        }
        let prompt = api.auth_prompt().await?;
        let fresh = prompt.timestamp != before.timestamp;
        let state = prompt.state();
        match state {
            PromptState::InvalidCredentials if fresh => return Err(AppError::InvalidCredentials),
            PromptState::RateLimited if fresh => return Err(AppError::RateLimited),
            _ => {}
        }
        let status = page.eval("__switcher.status()").await?;
        if !waiting_for_user && (status == "captcha" || state == PromptState::Multifactor) {
            waiting_for_user = true;
            deadline = Instant::now() + Duration::from_secs(300);
            step("waiting_user", "Riot needs you: finish the captcha or 2FA code in the Riot window.");
            page.eval("__switcher.show()").await?;
        } else if status == "rejected" {
            return Err(AppError::InvalidCredentials);
        }
        if Instant::now() >= deadline {
            return Err(if state == PromptState::Multifactor {
                AppError::MultifactorRequired
            } else {
                AppError::VerifyTimeout
            });
        }
        sleep(Duration::from_millis(600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_debugger_urls_on_our_port() {
        assert!(valid_debugger_url("ws://127.0.0.1:5000/devtools/page/AB12", 5000));
        assert!(!valid_debugger_url("ws://127.0.0.1:5001/devtools/page/AB12", 5000));
        assert!(!valid_debugger_url("ws://evil.example:5000/devtools/page/AB12", 5000));
        assert!(!valid_debugger_url("ws://127.0.0.1:5000/devtools/page/a?x=1", 5000));
    }

    /// Opens the login window, attaches, checks the form, restores. Fills and
    /// submits nothing. Only run while signed out:
    /// `cargo test live_attach -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_attach() {
        if let Some(api) = LocalApi::connect() {
            assert!(!matches!(api.signed_in_user().await, Ok(Some(_))), "sign out first");
        }
        let services = paths::client_services().unwrap();
        let mut window = DebugWindow::new(&services);
        let (lock, api) = start_headless(&services).await.unwrap();
        let port = window.open(&lock, &api).await.unwrap();
        let mut page = prepare_page(port).await.unwrap();
        println!("form ready, status = {}", page.eval("__switcher.status()").await.unwrap());
        assert!(process::debug_window_running(), "debug window should be detected");
        drop(page);
        drop(window);
        sleep(Duration::from_secs(4)).await;
        assert!(!process::debug_window_running(), "debug port left open");
        println!("normal window restored");
    }
}
