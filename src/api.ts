import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Game = "valorant" | "league_of_legends" | "tft" | "runeterra";

export interface Account {
  id: string;
  label: string;
  username: string;
  default_game: Game | null;
  /** The games this account plays: only these get a button. */
  games: Game[];
  color: string | null;
  riot_id: string | null;
  region: string | null;
  notes?: string | null;
  info: AccountInfo;
}

export interface Rank {
  name: string;
  points: string | null;
  wins: number | null;
  losses: number | null;
  fetched_at: number;
}

export interface AccountInfo {
  lol: Rank | null;
  tft: Rank | null;
  valorant: Rank | null;
  bans: { scope: string; until_ms: number | null }[];
  decay: { solo_days: number | null; flex_days: number | null; read_at: number } | null;
  checked_at: number | null;
  last_played?: number | null;
}

export interface AccountInput {
  label: string;
  username: string;
  password: string | null;
  default_game: Game | null;
  games: Game[];
  color: string | null;
  riot_id: string | null;
  region: string | null;
  notes: string | null;
}

export interface Settings {
  launch_game_after_login: boolean;
  show_on_logout: boolean;
  show_on_game_exit: boolean;
  has_pin: boolean;
  has_valorant_key: boolean;
  usage_stats: boolean;
  auto_lock_minutes: number;
}

export interface Snapshot {
  accounts: Account[];
  settings: Settings;
  autostart: boolean;
  locked: boolean;
  platform: string;
  /** Running from the Microsoft Store: the Store updates the app, so no in-app updates or autostart. */
  packaged: boolean;
}

export interface SessionStatus {
  client_running: boolean;
  signed_in: boolean;
  username: string | null;
  riot_id: string | null;
}

export interface Progress {
  account_id: string;
  step: string;
  message: string;
}

export interface AppError {
  kind: string;
  message: string;
  detail?: string | null;
}

export interface SwitchFinished {
  id: string;
  ok: boolean;
  error: AppError | null;
}

export interface TrayText {
  show: string;
  quit: string;
  switch_to: string;
  locked: string;
  no_accounts: string;
  signed_in_as: string;
}

export const api = {
  state: () => invoke<Snapshot>("get_state"),
  unlock: (pin: string) => invoke<void>("unlock", { pin }),
  add: (input: AccountInput) => invoke<Account>("add_account", { input }),
  update: (id: string, input: AccountInput) => invoke<Account>("update_account", { id, input }),
  remove: (id: string) => invoke<void>("delete_account", { id }),
  reorder: (ids: string[]) => invoke<void>("reorder_accounts", { ids }),
  switchTo: (id: string, launch?: Game | "none") => invoke<void>("switch_account", { id, launch }),
  refreshRanks: (id: string) => invoke<{ account: Account; problems: string[] }>("refresh_ranks", { id }),
  cancel: () => invoke<void>("cancel_switch"),
  status: () => invoke<SessionStatus>("riot_status"),
  saveSettings: (s: {
    launchGameAfterLogin: boolean;
    showOnLogout: boolean;
    showOnGameExit: boolean;
    autostart: boolean;
    usageStats: boolean;
    autoLockMinutes: number;
  }) => invoke<Settings>("update_settings", s),
  setPin: (current: string, newPin: string | null) => invoke<void>("set_pin", { current, newPin }),
  lock: () => invoke<void>("lock"),
  unlockWithOs: () => invoke<void>("unlock_with_os"),
  exportBackup: (path: string, passphrase: string) => invoke<number>("export_backup", { path, passphrase }),
  importBackup: (path: string, passphrase: string) =>
    invoke<{ added: number; skipped: number }>("import_backup", { path, passphrase }),
  setTrayText: (text: TrayText) => invoke<void>("set_tray_text", { text }),
  checkUpdate: () => invoke<UpdateInfo>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
};

export interface UpdateInfo {
  current: string;
  latest: string;
  available: boolean;
  mandatory: boolean;
  message: string | null;
  notes: string | null;
}

export const events = {
  onAccountsChanged: (f: () => void) => listen("accounts://changed", () => f()),
  onSession: (f: (s: SessionStatus) => void) => listen<SessionStatus>("riot://session", (e) => f(e.payload)),
  onProgress: (f: (p: Progress) => void) => listen<Progress>("riot://progress", (e) => f(e.payload)),
  onLoggedOut: (f: () => void) => listen("riot://logged-out", () => f()),
  onGameClosed: (f: (s: SessionStatus | null) => void) => listen<SessionStatus | null>("riot://game-closed", (e) => f(e.payload)),
  onSwitchStarted: (f: (id: string) => void) => listen<string>("switch://started", (e) => f(e.payload)),
  onSwitchFinished: (f: (r: SwitchFinished) => void) => listen<SwitchFinished>("switch://finished", (e) => f(e.payload)),
  onUpdateProgress: (f: (p: { downloaded: number; total: number | null }) => void) =>
    listen<{ downloaded: number; total: number | null }>("update://progress", (e) => f(e.payload)),
};

