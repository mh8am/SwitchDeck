// End-to-end test of the real app on Windows: launches the built exe, attaches to its WebView2
// through the remote-debugging port, and uses the interface like a person would, with the real
// Rust backend behind it (Credential Manager, settings file, window controls).
// Not covered: a real Riot sign-in (no Riot Client on the build machine) and macOS.
// Usage: build with `npx tauri build --debug --no-bundle`, then `node e2e/windows-smoke.mjs`.
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, existsSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";

const EXE = process.env.APP_EXE ?? "src-tauri/target/debug/switchdeck.exe";
const PORT = 9222;
const OUT = "e2e-out";
mkdirSync(OUT, { recursive: true });

const results = [];
const log = (...a) => console.log(...a);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function step(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    log(`ok   ${name}`);
  } catch (e) {
    results.push({ name, ok: false, error: e.message });
    log(`FAIL ${name}\n     ${e.message.split("\n")[0]}`);
    await shot(`fail-${results.length}`).catch(() => {});
  }
}

if (!existsSync(EXE)) {
  console.error(`App not found: ${EXE}`);
  process.exit(2);
}

// SWITCHDECK_NO_STATS keeps this run out of the usage numbers.
const app = spawn(EXE, [], {
  env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}`, SWITCHDECK_NO_STATS: "1" },
  stdio: ["ignore", "pipe", "pipe"],
});
let appLog = "";
app.stdout.on("data", (d) => (appLog += d));
app.stderr.on("data", (d) => (appLog += d));
let exited = false;
app.on("exit", (code) => {
  exited = true;
  log(`(app exited with code ${code})`);
});

async function waitForDebugPort() {
  for (let i = 0; i < 120; i++) {
    if (exited) throw new Error(`The app closed during startup.\n${appLog}`);
    try {
      const r = await fetch(`http://127.0.0.1:${PORT}/json/version`);
      if (r.ok) return;
    } catch {}
    await sleep(500);
  }
  throw new Error("The app's debugging port never opened (is WebView2 installed?).");
}

// What to look at when the app can't be reached: is WebView2 running, with which arguments, and what is listening.
function diagnose() {
  const run = (cmd, args) => spawnSync(cmd, args, { encoding: "utf8" }).stdout?.trim() ?? "";
  log("--- diagnostics ---");
  log("app log:\n" + (appLog.trim() || "(empty)"));
  log("WebView2 processes:\n" + (run("powershell", ["-NoProfile", "-Command",
    "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | Select-Object -First 2 | ForEach-Object { $_.CommandLine }"]) || "(none running)"));
  log("listening on 9222?\n" + (run("powershell", ["-NoProfile", "-Command", "netstat -ano | Select-String ':9222'"]) || "(nothing)"));
}

let browser, page;
const shot = (name) => page.screenshot({ path: join(OUT, `${name}.png`) });
const invoke = (cmd, args = {}) =>
  page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
const expectText = async (selector, re, timeout = 15000) => {
  await page.waitForFunction(
    ([s, source]) => new RegExp(source).test(document.querySelector(s)?.textContent ?? ""),
    [selector, re.source],
    { timeout },
  );
};

try {
  await waitForDebugPort();
  browser = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`);
  // The app's own page, not about:blank or a helper page that exists for a moment at startup.
  const isApp = (p) => /^https?:\/\/(tauri\.localhost|localhost)/.test(p.url());
  for (let i = 0; i < 120 && !page; i++) {
    page = browser.contexts().flatMap((c) => c.pages()).find(isApp);
    if (!page) await sleep(500);
  }
  if (!page) throw new Error("No app window found.");
  page.on("pageerror", (e) => results.push({ name: `page error: ${e.message}`, ok: false }));
  await page.evaluate(() => localStorage.setItem("lang", "en"));
  await page.reload();
  await page.waitForSelector("#app:not(.hidden), #lock:not(.hidden)", { timeout: 30000 });
  await sleep(500);

  await step("window has our own title bar (no native frame)", async () => {
    if (!(await page.evaluate(() => document.body.classList.contains("win")))) throw new Error("body.win is missing");
    if (!(await page.locator(".winctl").isVisible())) throw new Error("window buttons not visible");
    const frame = await page.evaluate(() => window.outerHeight - window.innerHeight);
    if (frame > 3) throw new Error(`a native frame seems present (${frame}px)`);
  });

  await step("maximize and restore buttons work", async () => {
    await page.click("#win-max");
    await page.waitForFunction(() => window.__TAURI_INTERNALS__.invoke("plugin:window|is_maximized", { label: "main" }).then((v) => v === true));
    await page.click("#win-max");
    await page.waitForFunction(() => window.__TAURI_INTERNALS__.invoke("plugin:window|is_maximized", { label: "main" }).then((v) => v === false));
  });

  await step("first start shows the welcome screen", async () => {
    await expectText("#empty-title", /Welcome/);
    await shot("01-welcome");
  });

  await step("add an account (saves the password in Credential Manager)", async () => {
    await page.click("#add");
    await page.fill('#account-form input[name="label"]', "E2E account");
    await page.fill('#account-form input[name="username"]', "e2e_user");
    await page.fill('#account-form input[name="password"]', "not-a-real-password");
    await page.fill('#account-form textarea[name="notes"]', "made by the test");
    await page.click('#account-games .game-toggle[data-game="league_of_legends"]');
    await page.click('#account-form button[type="submit"]');
    await page.waitForSelector(".tile");
    if ((await page.locator(".tile").count()) !== 1) throw new Error("expected exactly one account");
    await expectText("#detail-notes", /made by the test/);
    await shot("02-account-added");
  });

  await step("right-click menu opens on the account, with all actions", async () => {
    await page.locator(".tile").first().click({ button: "right" });
    await page.waitForSelector("#ctx-menu:not(.hidden)");
    const labels = await page.locator("#ctx-menu .ctx-item").allTextContents();
    for (const want of ["Sign in", "Copy username", "Edit", "Delete"]) {
      if (!labels.some((l) => l.includes(want))) throw new Error(`menu lacks "${want}": ${labels.join(", ")}`);
    }
    await shot("03-context-menu");
    await page.keyboard.press("Escape");
  });

  await step("the browser's own menu is blocked on non-purpose elements", async () => {
    const blocked = await page.evaluate(() => {
      let prevented = null;
      window.addEventListener("contextmenu", (e) => (prevented = e.defaultPrevented), { once: true });
      document.getElementById("heading").dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
      return prevented;
    });
    if (blocked !== true) throw new Error("the default menu was not prevented");
  });

  await step("switching without a Riot Client fails with a clear message", async () => {
    await page.click('.game-btn[data-game="league_of_legends"]');
    await expectText("#banner-text", /Riot Client is not installed/);
    if (!(await page.locator("#progress").evaluate((n) => n.classList.contains("hidden")))) throw new Error("progress screen stayed open");
    await shot("04-switch-error");
  });

  await step("encrypted backup: save, delete the account, restore it", async () => {
    const file = join(tmpdir(), "switchdeck-e2e.switchdeck");
    const saved = await invoke("export_backup", { path: file, passphrase: "correct horse battery" });
    if (saved !== 1) throw new Error(`expected 1 account saved, got ${saved}`);
    const text = (await import("node:fs")).readFileSync(file, "utf8");
    if (text.includes("e2e_user") || text.includes("not-a-real-password")) throw new Error("the backup file is not encrypted");
    const id = (await invoke("get_state")).accounts[0].id;
    await invoke("delete_account", { id });
    if ((await invoke("get_state")).accounts.length !== 0) throw new Error("account was not deleted");
    let wrong = false;
    try { await invoke("import_backup", { path: file, passphrase: "wrong password!" }); } catch { wrong = true; }
    if (!wrong) throw new Error("a wrong backup password was accepted");
    const r = await invoke("import_backup", { path: file, passphrase: "correct horse battery" });
    if (r.added !== 1) throw new Error(`expected 1 restored, got ${JSON.stringify(r)}`);
    rmSync(file, { force: true });
    await page.reload();
    await page.waitForSelector(".tile");
  });

  await step("language switch applies at once and is remembered", async () => {
    await page.click("#open-settings");
    await page.selectOption("#language", "fr");
    await expectText("#settings-dialog h2", /Réglages/);
    await shot("05-settings-fr");
    await page.click("#settings-cancel");
    await page.reload();
    await page.waitForSelector(".tile");
    await expectText("#heading", /Vos comptes/i);
    await page.evaluate(() => localStorage.setItem("lang", "en"));
    await page.reload();
    await page.waitForSelector(".tile");
  });

  await step("update check reaches GitHub and answers", async () => {
    const info = await invoke("check_update");
    if (typeof info.current !== "string" || typeof info.latest !== "string") throw new Error(JSON.stringify(info));
  });

  await step("PIN: set it, lock, and wrong PINs lead to a wait", async () => {
    await page.click("#open-settings");
    await page.fill('#settings-form input[name="new_pin"]', "4321");
    await page.click("#save-pin");
    await expectText("#banner-text", /PIN updated/);
    await invoke("lock");
    await page.reload();
    await page.waitForSelector("#lock:not(.hidden)");
    for (let i = 0; i < 5; i++) {
      await page.fill("#unlock-pin", "0000");
      await page.press("#unlock-pin", "Enter");
      await sleep(300);
    }
    await expectText("#unlock-wait", /Try again in/);
    if (!(await page.locator("#unlock-pin").isDisabled())) throw new Error("the PIN field stayed enabled during the wait");
    if (!(await page.locator("#forgot-pin").isVisible())) throw new Error("Forgot PIN? is missing");
    await shot("06-locked");
  });
} catch (e) {
  results.push({ name: `setup: ${e.message.split("\n")[0]}`, ok: false });
  log(`FAIL setup\n     ${e.message}`);
  diagnose();
  if (page) await shot("fail-setup").catch(() => {});
} finally {
  writeFileSync(join(OUT, "app.log"), appLog);
  await browser?.close().catch(() => {});
  if (!exited) app.kill();
}

const failed = results.filter((r) => !r.ok);
log(`\n${results.length - failed.length} passed, ${failed.length} failed`);
process.exit(failed.length ? 1 : 0);
