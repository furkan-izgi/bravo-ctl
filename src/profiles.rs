use std::fs;
use std::io::Write;
use std::path::PathBuf;

use crate::model::{
    default_custom_battery_limit, AppConfig, ControllerError, CustomProfile, Result,
};

const APP_DIR_NAME: &str = "BravoCtl";
const CONFIG_FILE_NAME: &str = "config.json";
const TEMP_EXTENSION: &str = "json.tmp";
const FALLBACK_PROFILE_ID: &str = "profil";
pub const CUSTOM_BATTERY_LIMIT_MIN: u8 = 50;
pub const CUSTOM_BATTERY_LIMIT_MAX: u8 = 99;

pub struct ProfileStore {
    path: PathBuf,
    pub config: AppConfig,
}

pub fn default_config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join(APP_DIR_NAME);
        return dir.join(CONFIG_FILE_NAME);
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join(CONFIG_FILE_NAME);
        }
    }

    PathBuf::from(CONFIG_FILE_NAME)
}

pub fn make_profile_id(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut last_was_dash = false;

    for ch in name.chars() {
        let mapped = match ch {
            'ğ' | 'Ğ' => Some('g'),
            'ü' | 'Ü' => Some('u'),
            'ş' | 'Ş' => Some('s'),
            'ı' | 'İ' => Some('i'),
            'ö' | 'Ö' => Some('o'),
            'ç' | 'Ç' => Some('c'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        };

        if let Some(ascii) = mapped {
            slug.push(ascii);
            last_was_dash = false;
        } else if !slug.is_empty() && !last_was_dash {
            slug.push('-');
            last_was_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.is_empty() {
        FALLBACK_PROFILE_ID.to_string()
    } else {
        slug
    }
}

impl ProfileStore {
    pub fn load() -> Result<Self> {
        Self::load_from(default_config_path())
    }

    pub fn load_from(path: PathBuf) -> Result<Self> {
        if !path.exists() {
            return Ok(Self {
                path,
                config: AppConfig::default(),
            });
        }

        let raw = fs::read_to_string(&path).map_err(|err| {
            ControllerError::Io(format!(
                "Yapılandırma dosyası okunamadı ({}): {err}",
                path.display()
            ))
        })?;

        let mut config = serde_json::from_str::<AppConfig>(&raw).map_err(|err| {
            ControllerError::Config(format!(
                "Yapılandırma JSON ayrıştırılamadı ({}): {err}",
                path.display()
            ))
        })?;

        if !raw.contains("\"last_custom_battery_limit\"")
            && (CUSTOM_BATTERY_LIMIT_MIN..=CUSTOM_BATTERY_LIMIT_MAX)
                .contains(&config.last_battery_limit)
        {
            config.last_custom_battery_limit = config.last_battery_limit;
        }
        if !(CUSTOM_BATTERY_LIMIT_MIN..=CUSTOM_BATTERY_LIMIT_MAX)
            .contains(&config.last_custom_battery_limit)
        {
            config.last_custom_battery_limit = default_custom_battery_limit();
        }

        Ok(Self { path, config })
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|err| {
                    ControllerError::Io(format!(
                        "Yapılandırma klasörü oluşturulamadı ({}): {err}",
                        parent.display()
                    ))
                })?;
            }
        }

        let json = serde_json::to_string_pretty(&self.config).map_err(|err| {
            ControllerError::Config(format!("Yapılandırma JSON serileştirilemedi: {err}"))
        })?;

        let tmp_path = self.path.with_extension(TEMP_EXTENSION);
        let mut file = fs::File::create(&tmp_path).map_err(|err| {
            ControllerError::Io(format!(
                "Geçici yapılandırma dosyası oluşturulamadı ({}): {err}",
                tmp_path.display()
            ))
        })?;

        file.write_all(json.as_bytes()).map_err(|err| {
            ControllerError::Io(format!(
                "Geçici yapılandırma dosyasına yazılamadı ({}): {err}",
                tmp_path.display()
            ))
        })?;

        file.sync_all().map_err(|err| {
            ControllerError::Io(format!(
                "Geçici yapılandırma dosyası diske eşitlenemedi ({}): {err}",
                tmp_path.display()
            ))
        })?;
        drop(file);

        fs::rename(&tmp_path, &self.path).map_err(|err| {
            ControllerError::Io(format!(
                "Yapılandırma dosyası atomik olarak güncellenemedi ({} -> {}): {err}",
                tmp_path.display(),
                self.path.display()
            ))
        })?;

        Ok(())
    }

    pub fn upsert_profile(&mut self, profile: CustomProfile) -> Result<()> {
        if let Some(existing) = self
            .config
            .custom_profiles
            .iter_mut()
            .find(|item| item.id == profile.id)
        {
            *existing = profile;
        } else {
            self.config.custom_profiles.push(profile);
        }
        self.save()
    }

    pub fn delete_profile(&mut self, id: &str) -> Result<bool> {
        let initial_len = self.config.custom_profiles.len();
        self.config.custom_profiles.retain(|item| item.id != id);
        let removed = self.config.custom_profiles.len() != initial_len;

        if removed {
            if self.config.active_profile_id.as_deref() == Some(id) {
                self.config.active_profile_id = None;
            }
            self.save()?;
        }

        Ok(removed)
    }

    pub fn find_profile(&self, id: &str) -> Option<&CustomProfile> {
        self.config.custom_profiles.iter().find(|item| item.id == id)
    }

    pub fn find_profile_by_name_or_id(&self, query: &str) -> Option<&CustomProfile> {
        let needle = query.trim();
        self.config
            .custom_profiles
            .iter()
            .find(|item| item.id == needle || item.name.eq_ignore_ascii_case(needle))
            .or_else(|| {
                let slug = make_profile_id(needle);
                self.config
                    .custom_profiles
                    .iter()
                    .find(|item| item.id == slug)
            })
    }

    pub fn effective_custom_battery_limit(&self) -> u8 {
        let custom = self.config.last_custom_battery_limit;
        if (CUSTOM_BATTERY_LIMIT_MIN..=CUSTOM_BATTERY_LIMIT_MAX).contains(&custom) {
            custom
        } else if (CUSTOM_BATTERY_LIMIT_MIN..=CUSTOM_BATTERY_LIMIT_MAX)
            .contains(&self.config.last_battery_limit)
        {
            self.config.last_battery_limit
        } else {
            default_custom_battery_limit()
        }
    }

    pub fn record_battery_limit(&mut self, pct: u8, persist: bool) -> Result<()> {
        let mut changed = false;
        if (CUSTOM_BATTERY_LIMIT_MIN..=CUSTOM_BATTERY_LIMIT_MAX).contains(&pct)
            && self.config.last_custom_battery_limit != pct
        {
            self.config.last_custom_battery_limit = pct;
            changed = true;
        }
        if persist && self.config.last_battery_limit != pct {
            self.config.last_battery_limit = pct;
            changed = true;
        }
        if persist && changed {
            self.save()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CurvePoints;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("bravo_ctl_test_{label}_{pid}_{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("failed to create temp test directory");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn sample_profile(id: &str, name: &str, cpu_boost: u8) -> CustomProfile {
        use crate::model::{FanMode, Scenario};
        CustomProfile {
            id: id.to_string(),
            name: name.to_string(),
            scenario: Scenario::User,
            fan_mode: FanMode::Advanced,
            cpu_curve: CurvePoints {
                temps: [10, 52, 59, 66, 73, 79, 85],
                speeds: [40, 45, 50, 55, 65, 70, cpu_boost],
            },
            gpu_curve: CurvePoints {
                temps: [45, 52, 59, 66, 73, 79, 85],
                speeds: [0, 45, 50, 55, 65, 70, 80],
            },
            kb_backlight: 3,
            low_latency: false,
        }
    }

    #[test]
    fn slugify_handles_turkish_chars_and_punctuation() {
        assert_eq!(make_profile_id("Sessiz Çalışma Modu!"), "sessiz-calisma-modu");
        assert_eq!(make_profile_id("Oyun / Yüksek Soğutma"), "oyun-yuksek-sogutma");
        assert_eq!(make_profile_id("   İstanbul 24/7  "), "istanbul-24-7");
        assert_eq!(make_profile_id("!!!---"), "profil");
    }

    #[test]
    fn store_round_trips_upsert_and_delete() {
        let temp = TempDirGuard::new("profiles");
        let cfg_path = temp.path.join("nested").join("config.json");

        let mut store = ProfileStore::load_from(cfg_path.clone()).expect("load missing config");
        assert!(store.config.custom_profiles.is_empty());

        let initial = sample_profile("oyun", "Oyun", 85);
        store.upsert_profile(initial).expect("insert profile");
        store.config.active_profile_id = Some("oyun".to_string());
        store.save().expect("save active profile");

        let mut reloaded = ProfileStore::load_from(cfg_path.clone()).expect("reload config");
        assert_eq!(reloaded.find_profile("oyun").expect("find oyun").cpu_curve.speeds[6], 85);
        assert_eq!(reloaded.config.active_profile_id.as_deref(), Some("oyun"));

        let updated = sample_profile("oyun", "Oyun Turbo", 95);
        reloaded.upsert_profile(updated).expect("update profile");
        assert_eq!(reloaded.config.custom_profiles.len(), 1);
        assert_eq!(
            reloaded
                .find_profile_by_name_or_id("oyun turbo")
                .expect("find by name")
                .cpu_curve
                .speeds[6],
            95
        );

        assert!(!reloaded.delete_profile("missing").expect("delete missing"));
        assert!(reloaded.delete_profile("oyun").expect("delete existing"));
        assert!(reloaded.config.active_profile_id.is_none());

        let after_delete = ProfileStore::load_from(cfg_path).expect("reload after delete");
        assert!(after_delete.config.custom_profiles.is_empty());
    }

    #[test]
    fn load_rejects_corrupted_json() {
        let temp = TempDirGuard::new("corrupt");
        let cfg_path = temp.path.join("config.json");
        fs::write(&cfg_path, "{ not valid json").expect("write bad json");

        let result = ProfileStore::load_from(cfg_path);
        assert!(result.is_err());
    }

    #[test]
    fn custom_battery_limit_persists_across_full_charge_toggle_and_legacy_load() {
        let temp = TempDirGuard::new("custom_bat");
        let cfg_path = temp.path.join("config.json");

        let mut store = ProfileStore::load_from(cfg_path.clone()).expect("init store");
        assert_eq!(store.effective_custom_battery_limit(), 80);

        store.record_battery_limit(93, true).expect("save 93%");
        assert_eq!(store.config.last_custom_battery_limit, 93);
        assert_eq!(store.effective_custom_battery_limit(), 93);

        store.record_battery_limit(100, true).expect("save 100%");
        assert_eq!(store.config.last_battery_limit, 100);
        assert_eq!(store.effective_custom_battery_limit(), 93);

        let reloaded = ProfileStore::load_from(cfg_path.clone()).expect("reload store");
        assert_eq!(reloaded.config.last_battery_limit, 100);
        assert_eq!(reloaded.effective_custom_battery_limit(), 93);

        // Legacy JSON without last_custom_battery_limit migrates an active <100% limit (e.g. 60%).
        let legacy_json = r#"{
            "active_profile_id": null,
            "custom_profiles": [],
            "restore_on_resume": true,
            "hotkeys_enabled": true,
            "start_in_tray": false,
            "restore_idle_on_exit": true,
            "last_battery_limit": 60,
            "last_kb_backlight": 3,
            "saved_curve_before_cb_cpu": null,
            "saved_curve_before_cb_gpu": null
        }"#;
        fs::write(&cfg_path, legacy_json).expect("write legacy json");
        let migrated = ProfileStore::load_from(cfg_path).expect("load legacy json");
        assert_eq!(migrated.effective_custom_battery_limit(), 60);
    }
}
