// Pictures for the Microsoft Store listing: 1366x768 at 2x (2732x1536), from the real interface on sample data.
// Usage: start `npx vite --port 1420`, then `node tests/store-screenshots.mjs`.
import { chromium } from "playwright";

const APP = process.env.UI_URL ?? "http://localhost:1420";
const OUT = new URL("../store/listing/", import.meta.url).pathname;

const browser = await chromium.launch(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {});
const page = await browser.newPage({ viewport: { width: 1366, height: 768 }, deviceScaleFactor: 2 });
await page.addInitScript(() => localStorage.setItem("lang", "en"));
const fresh = async (query = "") => {
  await page.goto(APP + query);
  await page.waitForSelector(".tile");
  await page.evaluate(() => document.getElementById("update-bar")?.classList.add("hidden"));
  await page.locator(".tile").nth(1).click();
};
const snap = (name) => page.screenshot({ path: `${OUT}${name}.png` });

await fresh();
await snap("1-your-accounts");

await page.locator(".tile").nth(1).click({ button: "right", position: { x: 90, y: 70 } });
await page.waitForTimeout(250);
await snap("2-right-click-menu");
await page.keyboard.press("Escape");

// Dialogs are taller than 768 px, so they get a taller picture.
await page.setViewportSize({ width: 1366, height: 1000 });
await page.click("#add");
await page.fill('#account-form input[name="label"]', "Weekend account");
await page.fill('#account-form input[name="username"]', "player_one");
await page.click('#account-games .game-toggle[data-game="valorant"]');
await page.click('#account-games .game-toggle[data-game="league_of_legends"]');
await page.waitForTimeout(250);
await snap("3-choose-games");
await page.click("#account-cancel");
await page.setViewportSize({ width: 1366, height: 768 });

await fresh();
await page.click('.game-btn[data-game="tft"]');
await page.waitForSelector("#progress:not(.hidden)");
await page.waitForTimeout(300);
await snap("4-switching");

// The Store copy: no update button and no autostart option.
await page.setViewportSize({ width: 1366, height: 1000 });
await fresh("?packaged=1");
await page.click("#open-settings");
await page.waitForTimeout(300);
await snap("5-settings");

await browser.close();
console.log("Saved 5 pictures in store/listing/");
