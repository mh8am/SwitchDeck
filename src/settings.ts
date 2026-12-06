// The Settings dialog: preferences, language, PIN, auto-lock and encrypted backups.
import { open as openFile, save as saveFile } from "@tauri-apps/plugin-dialog";
import { api } from "./api";
import { $, el } from "./dom";
import { chosenLanguage, errorText, LANGUAGES, setLanguage, t, type Lang } from "./i18n";
import { store } from "./store";
import { toast } from "./toast";

const AUTO_LOCK_CHOICES = [0, 5, 15, 60];

function fillLanguageSelect() {
  const select = $<HTMLSelectElement>("language");
  const system = el("option", "", t("lang.system"));
  system.value = "system";
  select.replaceChildren(
    system,
    ...LANGUAGES.map((l) => {
      const o = el("option", "", l.name);
      o.value = l.id;
      return o;
    }),
  );
  select.value = chosenLanguage();
}

function fillAutoLockSelect() {
  const select = $<HTMLSelectElement>("auto-lock");
  select.replaceChildren(
    ...AUTO_LOCK_CHOICES.map((n) => {
      const o = el("option", "", n === 0 ? t("settings.auto_lock_off") : t("settings.minutes", { n }));
      o.value = String(n);
      return o;
    }),
  );
  const current = store.snapshot.settings.auto_lock_minutes;
  select.value = AUTO_LOCK_CHOICES.includes(current) ? String(current) : "15";
}

// ---- Backup dialog: asks for the backup password, then the file. ----
type BackupMode = "export" | "import";
let backupMode: BackupMode = "export";

function openBackupDialog(mode: BackupMode) {
  backupMode = mode;
  const form = $<HTMLFormElement>("backup-form");
  form.reset();
  $("backup-title").textContent = mode === "export" ? t("backup.export_title") : t("backup.import_title");
  $("backup-confirm-row").classList.toggle("hidden", mode === "import");
  (form.elements as any).confirm.required = mode === "export";
  $("backup-error").textContent = "";
  $<HTMLDialogElement>("settings-dialog").close();
  $<HTMLDialogElement>("backup-dialog").showModal();
}

async function runBackup(passphrase: string) {
  const filters = [{ name: "SwitchDeck", extensions: ["switchdeck"] }];
  if (backupMode === "export") {
    const path = await saveFile({ defaultPath: `${t("backup.file_name")}.switchdeck`, filters });
    if (!path) return false;
    const n = await api.exportBackup(path, passphrase);
    toast(t("backup.saved", { n }), "info");
  } else {
    const path = await openFile({ multiple: false, directory: false, filters });
    if (!path || Array.isArray(path)) return false;
    const { added, skipped } = await api.importBackup(path, passphrase);
    toast(t("backup.restored", { added, skipped }), "info");
    await reload();
  }
  return true;
}

let reload: () => Promise<void> = async () => {};

export function initSettings(reloadState: () => Promise<void>, onLanguageChange: () => void) {
  reload = reloadState;
  const dialog = $<HTMLDialogElement>("settings-dialog");
  const form = $<HTMLFormElement>("settings-form");

  $("open-settings").addEventListener("click", () => {
    const f = form.elements as any;
    const s = store.snapshot.settings;
    f.launch_game_after_login.checked = s.launch_game_after_login;
    f.show_on_logout.checked = s.show_on_logout;
    f.show_on_game_exit.checked = s.show_on_game_exit;
    f.autostart.checked = store.snapshot.autostart;
    f.usage_stats.checked = s.usage_stats;
    fillLanguageSelect();
    fillAutoLockSelect();
    $("current-pin-row").classList.toggle("hidden", !s.has_pin);
    $("auto-lock-row").classList.toggle("hidden", !s.has_pin);
    dialog.showModal();
  });
  $("settings-cancel").addEventListener("click", () => dialog.close());

  // Language applies at once, so the dialog itself shows the new language.
  $<HTMLSelectElement>("language").addEventListener("change", (e) => {
    setLanguage((e.target as HTMLSelectElement).value as Lang | "system");
    fillAutoLockSelect();
    onLanguageChange();
  });

  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const f = form.elements as any;
    try {
      await api.saveSettings({
        launchGameAfterLogin: f.launch_game_after_login.checked,
        showOnLogout: f.show_on_logout.checked,
        showOnGameExit: f.show_on_game_exit.checked,
        autostart: f.autostart.checked,
        usageStats: f.usage_stats.checked,
        autoLockMinutes: Number($<HTMLSelectElement>("auto-lock").value),
      });
      dialog.close();
      await reload();
    } catch (err) {
      dialog.close();
      toast(errorText(err));
    }
  });

  $("save-pin").addEventListener("click", async () => {
    const f = form.elements as any;
    try {
      await api.setPin(f.current_pin.value, f.new_pin.value || null);
      f.current_pin.value = f.new_pin.value = "";
      dialog.close();
      toast(t("settings.pin_updated"), "info");
      await reload();
    } catch (err) {
      dialog.close();
      toast(errorText(err));
    }
  });

  $("export-backup").addEventListener("click", () => openBackupDialog("export"));
  $("import-backup").addEventListener("click", () => openBackupDialog("import"));
  $("backup-cancel").addEventListener("click", () => {
    $<HTMLFormElement>("backup-form").reset();
    $<HTMLDialogElement>("backup-dialog").close();
  });
  $("backup-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const f = (e.target as HTMLFormElement).elements as any;
    const passphrase = String(f.passphrase.value);
    if (backupMode === "export" && passphrase !== f.confirm.value) {
      $("backup-error").textContent = t("backup.mismatch");
      return;
    }
    try {
      const done = await runBackup(passphrase);
      if (done) {
        (e.target as HTMLFormElement).reset();
        $<HTMLDialogElement>("backup-dialog").close();
      }
    } catch (err) {
      $("backup-error").textContent = errorText(err);
    }
  });
}
