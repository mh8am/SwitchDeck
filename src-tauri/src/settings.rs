//! App preferences and the optional master PIN (argon2 hash, never the PIN itself).

use crate::error::{AppError, AppResult};
use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Launch the account's default game after signing in.
    pub launch_game_after_login: bool,
    /// Show the app when the user signs out of the Riot Client.
    pub show_on_logout: bool,
    /// Bring this app forward when the game is closed but the account stays signed in.
    #[serde(default = "yes")]
    pub show_on_game_exit: bool,
    /// The key itself is in the OS secure store.
    #[serde(default)]
    pub has_valorant_key: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_hash: Option<String>,
    /// Send anonymous usage stats (install and app start, with OS and app version).
    #[serde(default = "yes")]
    pub usage_stats: bool,
    /// The one-time `install` event has been sent.
    #[serde(default)]
    pub install_reported: bool,
    /// The app version that last ran, to tell an update from a plain start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_version: Option<String>,
    /// Lock the app after this many idle minutes (0 = never). Only with a PIN.
    #[serde(default = "default_auto_lock")]
    pub auto_lock_minutes: u32,
    /// Wrong PINs in a row, and until when (ms) unlocking is refused. Kept on disk so
    /// restarting the app doesn't reset the wait.
    #[serde(default)]
    pub pin_failures: u32,
    #[serde(default)]
    pub pin_locked_until: u64,
}

fn default_auto_lock() -> u32 {
    15
}

/// Wrong PINs allowed before the first wait.
pub const FREE_PIN_TRIES: u32 = 5;
const PIN_WAITS_SECS: [u64; 4] = [30, 60, 300, 900];

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch_game_after_login: true,
            show_on_logout: true,
            show_on_game_exit: true,
            has_valorant_key: false,
            pin_hash: None,
            usage_stats: true,
            install_reported: false,
            last_version: None,
            auto_lock_minutes: default_auto_lock(),
            pin_failures: 0,
            pin_locked_until: 0,
        }
    }
}

/// What the UI sees (no hash).
#[derive(Debug, Clone, Serialize)]
pub struct PublicSettings {
    pub launch_game_after_login: bool,
    pub show_on_logout: bool,
    pub show_on_game_exit: bool,
    pub has_pin: bool,
    pub has_valorant_key: bool,
    pub usage_stats: bool,
    pub auto_lock_minutes: u32,
}

impl Settings {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(Self::path(dir))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> AppResult<()> {
        let json = serde_json::to_string_pretty(self).map_err(|e| AppError::Unknown(e.to_string()))?;
        std::fs::write(Self::path(dir), json)?;
        Ok(())
    }

    pub fn public(&self) -> PublicSettings {
        PublicSettings {
            launch_game_after_login: self.launch_game_after_login,
            show_on_logout: self.show_on_logout,
            show_on_game_exit: self.show_on_game_exit,
            has_pin: self.pin_hash.is_some(),
            has_valorant_key: self.has_valorant_key,
            usage_stats: self.usage_stats,
            auto_lock_minutes: self.auto_lock_minutes,
        }
    }

    pub fn set_pin(&mut self, pin: Option<&str>) -> AppResult<()> {
        self.pin_hash = match pin.filter(|p| !p.is_empty()) {
            None => None,
            Some(p) => {
                let salt = SaltString::generate(&mut OsRng);
                Some(
                    Argon2::default()
                        .hash_password(p.as_bytes(), &salt)
                        .map_err(|e| AppError::Unknown(e.to_string()))?
                        .to_string(),
                )
            }
        };
        Ok(())
    }

    /// Seconds left before another PIN may be tried (0 = may try now).
    pub fn pin_wait_secs(&self, now_ms: u64) -> u64 {
        self.pin_locked_until.saturating_sub(now_ms).div_ceil(1000)
    }

    /// Checks a PIN with the wrong-PIN limiter. Callers must save afterwards.
    pub fn check_pin(&mut self, pin: &str, now_ms: u64) -> AppResult<()> {
        let wait = self.pin_wait_secs(now_ms);
        if wait > 0 {
            return Err(AppError::PinLocked(wait));
        }
        if self.verify_pin(pin) {
            self.clear_pin_failures();
            return Ok(());
        }
        self.pin_failures += 1;
        if self.pin_failures >= FREE_PIN_TRIES {
            let step = (self.pin_failures - FREE_PIN_TRIES) as usize;
            let secs = PIN_WAITS_SECS[step.min(PIN_WAITS_SECS.len() - 1)];
            self.pin_locked_until = now_ms + secs * 1000;
            return Err(AppError::PinLocked(secs));
        }
        Err(AppError::WrongPin)
    }

    pub fn clear_pin_failures(&mut self) {
        self.pin_failures = 0;
        self.pin_locked_until = 0;
    }

    pub fn verify_pin(&self, pin: &str) -> bool {
        match &self.pin_hash {
            None => true,
            Some(h) => PasswordHash::new(h)
                .map(|parsed| Argon2::default().verify_password(pin.as_bytes(), &parsed).is_ok())
                .unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_pins_wait_longer_each_time() {
        let mut s = Settings::default();
        s.set_pin(Some("1234")).unwrap();
        for _ in 0..FREE_PIN_TRIES - 1 {
            assert!(matches!(s.check_pin("0000", 0), Err(AppError::WrongPin)));
        }
        assert!(matches!(s.check_pin("0000", 0), Err(AppError::PinLocked(30))));
        // Even the right PIN waits.
        assert!(matches!(s.check_pin("1234", 10_000), Err(AppError::PinLocked(20))));
        assert!(matches!(s.check_pin("0000", 30_000), Err(AppError::PinLocked(60))));
        assert!(s.check_pin("1234", 90_000).is_ok());
        assert_eq!(s.pin_failures, 0);
    }

    #[test]
    fn pin_roundtrip() {
        let mut s = Settings::default();
        assert!(s.verify_pin("anything"));
        s.set_pin(Some("1234")).unwrap();
        assert!(s.verify_pin("1234"));
        assert!(!s.verify_pin("0000"));
        assert!(!s.pin_hash.as_ref().unwrap().contains("1234"));
        s.set_pin(None).unwrap();
        assert!(!s.public().has_pin);
    }
}
