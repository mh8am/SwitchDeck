// UI smoke test: runs the interface in Chromium against the mock backend (src/devmock.ts)
// and fails on page errors, untranslated keys, or broken core screens.
// Usage: start `npx vite --port 1420`, then `node tests/ui-smoke.mjs`.
import { chromium } from "playwright";

const URL = process.env.UI_URL ?? "http://localhost:1420";
const LANGS = ["en", "fr", "es", "pt-BR", "tr", "ko"];
const failures = [];
const check = (ok, what) => {
  if (!ok) failures.push(what);
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
};

const browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
for (const lang of LANGS) {
  const page = await browser.newPage({ viewport: { width: 1180, height: 760 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => m.type() === "error" && !m.text().startsWith("Failed to load resource") && errors.push(m.text()));
  page.on("response", (r) => r.status() >= 400 && !r.url().endsWith("/favicon.ico") && errors.push(`${r.status()} ${r.url()}`));
  await page.addInitScript((l) => localStorage.setItem("lang", l), lang);
  await page.goto(URL);
  await page.waitForSelector(".tile");

  check((await page.locator(".tile").count()) === 4, `[${lang}] shows the 4 sample accounts`);
  // Every game icon in the sidebar must really load (4 games in the sample data). They are CSS masks,
  // so read the image address from the --icon variable and load it.
  const icons = await page.locator(".rail-btn .glyph-mask").evaluateAll((nodes) =>
    Promise.all(
      nodes.map((n) => {
        const url = n.style.getPropertyValue("--icon").match(/url\("?(.*?)"?\)/)?.[1];
        return new Promise((resolve) => {
          const img = new Image();
          img.onload = () => resolve(img.naturalWidth);
          img.onerror = () => resolve(0);
          img.src = url;
        });
      }),
    ),
  );
  check(icons.length === 4 && icons.every((w) => w > 0), `[${lang}] sidebar game icons load (${icons.length})`);
  await page.locator(".tile").nth(1).click();
  check(await page.locator("#detail").isVisible(), `[${lang}] detail panel opens`);
  check((await page.locator("#detail-notes").textContent())?.includes("ranked only"), `[${lang}] notes show in the panel`);

  // When a game is closed but the account stays signed in, the app says so and keeps the buttons ready.
  await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("plugin:event|emit", {
      event: "riot://game-closed",
      payload: { client_running: true, signed_in: true, username: "sample_lol", riot_id: "Sample#EUW" },
    }),
  );
  await page.waitForFunction(() => /Sample#EUW/.test(document.getElementById("banner-text")?.textContent ?? ""));
  check((await page.locator("#play-games .game-btn:not(:disabled)").count()) >= 1, `[${lang}] after a game closes, the game buttons are ready`);
  await page.waitForTimeout(100);

  // One square button per game this account plays (Ranked League plays three), the main one marked.
  const games = await page.locator("#play-games .game-btn").evaluateAll((b) => b.map((x) => [x.dataset.game, x.classList.contains("main")]));
  check(
    JSON.stringify(games) === JSON.stringify([["valorant", false], ["league_of_legends", true], ["tft", false]]),
    `[${lang}] buttons only for the account's three games, main game marked`,
  );
  check((await page.locator("#play-games .game-btn").first().getAttribute("title")).length > 4, `[${lang}] game buttons have a name on hover`);
  await page.locator('#play-games .game-btn[data-game="tft"]').click();
  await page.waitForSelector("#progress:not(.hidden)");
  check((await page.locator("#progress-title").textContent()).includes("Ranked League"), `[${lang}] clicking a game starts the switch`);
  await page.reload();
  await page.waitForSelector(".tile");
  await page.locator(".tile").nth(1).click();
  // The add dialog makes you choose games, and the main game can only be one of them.
  await page.click("#add");
  await page.fill('#account-form input[name="label"]', "New one");
  await page.fill('#account-form input[name="username"]', "someone");
  await page.fill('#account-form input[name="password"]', "pw");
  check((await page.locator("#account-games .game-toggle").count()) === 4, `[${lang}] dialog offers the four games`);
  check((await page.locator('#account-form select[name="default_game"] option').count()) === 1, `[${lang}] main game starts with only "None"`);
  await page.click('#account-form button[type="submit"]');
  check(await page.locator("#account-dialog").evaluate((d) => d.open), `[${lang}] saving without a game is refused`);
  await page.click('#account-games .game-toggle[data-game="tft"]');
  await page.click('#account-games .game-toggle[data-game="runeterra"]');
  const mains = await page.locator('#account-form select[name="default_game"] option').evaluateAll((o) => o.map((x) => x.value));
  check(JSON.stringify(mains) === JSON.stringify(["", "tft", "runeterra"]), `[${lang}] main game lists only the ticked games`);
  await page.click("#account-cancel");

  // Right-click: accounts get a menu; the browser's own menu is blocked everywhere except text fields.
  await page.evaluate(() => {
    window.__contextPrevented = [];
    window.addEventListener("contextmenu", (e) => window.__contextPrevented.push(e.defaultPrevented));
  });
  await page.locator(".tile").nth(0).click({ button: "right" });
  check(await page.locator("#ctx-menu").isVisible(), `[${lang}] right-click on an account opens the menu`);
  const labels = await page.locator("#ctx-menu .ctx-item").allTextContents();
  check(labels.length >= 6 && labels.every((l) => !/^[a-z]+\.[a-z_]+$/.test(l)), `[${lang}] menu has ${labels.length} translated items`);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Escape");
  check(!(await page.locator("#ctx-menu").isVisible()), `[${lang}] Escape closes the menu`);
  await page.locator(".tile").nth(0).click({ button: "right" });
  await page.mouse.click(600, 600);
  check(!(await page.locator("#ctx-menu").isVisible()), `[${lang}] clicking elsewhere closes the menu`);
  await page.locator("#heading").click({ button: "right" });
  check(!(await page.locator("#ctx-menu").isVisible()), `[${lang}] no menu on the title`);
  await page.locator("#accounts").evaluate((n) => n.getBoundingClientRect()); // empty area below the tiles
  await page.mouse.click(600, 600, { button: "right" });
  check((await page.locator("#ctx-menu .ctx-item").count()) === 2, `[${lang}] empty space offers Add account and Settings`);
  await page.keyboard.press("Escape");
  await page.locator("#search").click({ button: "right" });
  const prevented = await page.evaluate(() => window.__contextPrevented);
  check(prevented.length === 5 && prevented.slice(0, 4).every(Boolean) && prevented[4] === false, `[${lang}] browser menu blocked, except in text fields`);
  await page.keyboard.press("Escape");
  await page.selectOption("#sort", "name");
  const names = await page.locator(".tile strong").allTextContents();
  check(JSON.stringify(names) === JSON.stringify([...names].sort((a, b) => a.localeCompare(b))), `[${lang}] sort by name`);

  await page.click("#open-settings");
  check(await page.locator("#settings-dialog").isVisible(), `[${lang}] settings open`);
  // An untranslated key would show up as "section.key" text.
  const text = await page.evaluate(() => document.body.innerText);
  const leftovers = text.match(/\b(?:lock|update|top|sort|detail|account|settings|backup|progress|step|err|tray|tile|empty|session|newpin|common|lang|game)\.[a-z_]+\b/g);
  check(!leftovers, `[${lang}] no untranslated keys${leftovers ? `: ${leftovers.join(", ")}` : ""}`);
  check(errors.length === 0, `[${lang}] no page errors${errors.length ? `: ${errors.join(" | ")}` : ""}`);
  await page.close();
}
// The Microsoft Store version: no in-app updates and no "start with my computer" (the Store handles both).
{
  const page = await browser.newPage({ viewport: { width: 1180, height: 760 } });
  await page.goto(`${URL}?packaged=1`);
  await page.waitForSelector(".tile");
  await page.click("#open-settings");
  check(!(await page.locator("#check-update").isVisible()), "[store] no 'Check for updates' button");
  check(!(await page.locator("#autostart-row").isVisible()), "[store] no autostart option");
  await page.close();
  const normal = await browser.newPage({ viewport: { width: 1180, height: 760 } });
  await normal.goto(URL);
  await normal.waitForSelector(".tile");
  await normal.click("#open-settings");
  check(await normal.locator("#check-update").isVisible(), "[normal] 'Check for updates' is shown");
  check(await normal.locator("#autostart-row").isVisible(), "[normal] autostart option is shown");
  await normal.close();
}

await browser.close();

if (failures.length) {
  console.error(`\n${failures.length} check(s) failed`);
  process.exit(1);
}
console.log("\nAll UI checks passed");
