// Starts the app: loads state, wires every module, and keeps background checks running.
import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "@fontsource/barlow-condensed/500.css";
import "@fontsource/barlow-condensed/600.css";
import "@fontsource/barlow-condensed/700.css";
import { api, events } from "./api";
import { doDelete, doSwitch, initAccounts, openAccountDialog, refreshRanks, refreshStaleRanks, renderAll, select, setSession } from "./accounts";
import { initContextMenu } from "./contextmenu";
import { $ } from "./dom";
import { chosenLanguage, setLanguage, t } from "./i18n";
import { initLock } from "./lock";
import { initPlatform, renderPlatformText } from "./platform";
import { initSettings } from "./settings";
import { selected, store } from "./store";
import { initToast, toast } from "./toast";
import { initUpdates, renderUpdate } from "./updates";

// Outside the app (plain `npm run dev` in a browser) show sample data.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) (await import("./devmock")).install();

async function refresh() {
  store.snapshot = await api.state();
  $("lock").classList.toggle("hidden", !store.snapshot.locked);
  $("app").classList.toggle("hidden", store.snapshot.locked);
  if (store.snapshot.platform !== "windows") {
    document.querySelectorAll<HTMLOptionElement>("option[data-win-only]").forEach((o) => (o.disabled = true));
  }
  // The Microsoft Store version is updated by the Store and can't register itself to start with Windows.
  $("check-update").classList.toggle("hidden", store.snapshot.packaged);
  $("autostart-row").classList.toggle("hidden", store.snapshot.packaged);
  if (!selected()) store.selectedId = store.snapshot.accounts[0]?.id ?? null;
  renderAll();
}

/** Everything drawn from code (not data-i18n) is redrawn when the language changes. */
function onLanguageChange() {
  renderPlatformText();
  const version = $("app-version").dataset.version;
  if (version) $("app-version").textContent = t("settings.version", { version });
  if (store.snapshot) renderAll();
  if (store.session) setSession(store.session);
  renderUpdate();
  void api
    .setTrayText({
      show: t("tray.show"),
      quit: t("tray.quit"),
      switch_to: t("tray.switch_to"),
      locked: t("tray.locked"),
      no_accounts: t("tray.none"),
      signed_in_as: t("tray.signed_in_as"),
    })
    .catch(() => {});
}

setLanguage(chosenLanguage());
initToast();
initPlatform();
initAccounts(refresh);
initSettings(refresh, onLanguageChange);
initLock(refresh, () => void refreshStaleRanks());
initUpdates();
initContextMenu({
  select,
  play: (a, launch) => void doSwitch(a, launch),
  refresh: (a) => void refreshRanks(a.id),
  edit: (a) => openAccountDialog(a),
  remove: (a) => void doDelete(a),
  addAccount: () => openAccountDialog(),
  openSettings: () => $("open-settings").click(),
});
onLanguageChange();

document.addEventListener("keydown", (e) => {
  if (!(e.metaKey || e.ctrlKey) || store.snapshot?.locked || store.busy || document.querySelector("dialog[open]")) return;
  if (e.key === "f") {
    e.preventDefault();
    $("search").focus();
  } else if (e.key === "n") {
    e.preventDefault();
    openAccountDialog();
  }
});

events.onAccountsChanged(async () => {
  await refresh();
  void refreshStaleRanks();
});
events.onLoggedOut(() => toast(t("toast.logged_out"), "info"));
events.onGameClosed(async (session) => {
  // The game was closed but the account is still signed in: show who, and the buttons are ready.
  await refresh();
  const name = session?.riot_id ?? session?.username ?? "";
  toast(t("toast.game_closed", { name }), "info");
});

await refresh();
setSession(await api.status());
void refreshStaleRanks();
setInterval(() => void refreshStaleRanks(), 5 * 60_000);
