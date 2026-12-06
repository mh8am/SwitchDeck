// Development only: lets the interface run in a browser with sample data.
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";

export function install() {
  const rank = (name: string, points: string | null) => ({ name, points, wins: null, losses: null, fetched_at: Date.now() - 600_000 });
  const info = { lol: null, tft: null, valorant: null, bans: [] as object[], decay: null as object | null, checked_at: null as number | null };
  const accounts = [
    { id: "1", label: "Valorant main", username: "sample_valo", default_game: "valorant", games: ["valorant"], color: "#ff4655", riot_id: "Sample#EUW", region: "euw", info: { ...info, valorant: rank("Diamond 1", "38 RR"), bans: [{ scope: "lol", until_ms: Date.now() + 5 * 86_400_000 }] } },
    { id: "2", notes: "Main account, ranked only", label: "Ranked League", username: "sample_lol", default_game: "league_of_legends", games: ["valorant", "league_of_legends", "tft"], color: "#2f7fd8", riot_id: "Sample#EUW", region: "euw", info: { ...info, lol: rank("Diamond II", "54 LP"), tft: rank("Unranked", null), decay: { solo_days: 3, flex_days: 12, read_at: Date.now() }, checked_at: Date.now() } },
    { id: "3", label: "TFT nights", username: "sample_tft", default_game: "tft", games: ["tft"], color: "#8c5cf0", riot_id: null, region: null, info },
    { id: "4", label: "Runeterra", username: "sample_lor", default_game: "runeterra", games: ["runeterra"], color: "#1f9d7a", riot_id: null, region: null, info },
  ];
  mockIPC(
    (cmd, args) => {
      if (cmd === "get_state")
        return { accounts, settings: { launch_game_after_login: true, show_on_logout: true, show_on_game_exit: true, has_pin: false, has_valorant_key: false, usage_stats: true, auto_lock_minutes: 15 }, autostart: false, locked: false, platform: "windows", packaged: new URLSearchParams(location.search).has("packaged") };
      if (cmd === "check_update") return { current: "0.1.9", latest: "0.1.10", available: true, mandatory: false, message: null, notes: "- Tray quick-switch\n- Encrypted backups" };
      if (cmd === "plugin:app|version") return "0.1.10";
      if (cmd === "riot_status") return { client_running: true, signed_in: true, username: "sample_lol", riot_id: "Sample#EUW" };
      if (cmd === "refresh_ranks") return new Promise(() => {});
      if (cmd === "switch_account") {
        // Show the progress screen like the real backend does, then never finish (for screenshots).
        const id = (args as { id: string }).id;
        void emit("switch://started", id).then(() => emit("riot://progress", { account_id: id, step: "signing_in", message: "" }));
        return new Promise(() => {});
      }
      if (cmd === "set_tray_text" || cmd === "lock") return null;
      return null;
    },
    { shouldMockEvents: true },
  );
}
