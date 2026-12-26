use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ec::registers::{
    FACTORY_CPU_SPEEDS, FACTORY_CPU_TEMPS, FACTORY_GPU_SPEEDS, FACTORY_GPU_TEMPS, SHIFT_BALANCED,
    SHIFT_COMFORT, SHIFT_ECO, SHIFT_EXTREME,
};

#[derive(Error, Debug, Clone)]
pub enum ControllerError {
    #[error("Donanım arka ucu kullanılamıyor: {0}")]
    BackendUnavailable(String),
    #[error("G/Ç hatası: {0}")]
    Io(String),
    #[error("EC donanım yazılımı imzası uyumsuz: beklenen önek 17FKEMS1, bulunan '{found}'")]
    SignatureMismatch { found: String },
    #[error("0x{0:02X} yazmacına yazma işlemi güvenlik beyaz listesi tarafından engellendi")]
    DisallowedRegister(u8),
    #[error("Termal güvenlik koruması işlemi engelledi: {0}")]
    ThermalGuard(String),
    #[error("0x{offset:02X} geri okuma doğrulaması başarısız: beklenen 0x{expected:02X}, okunan 0x{actual:02X}")]
    ReadbackMismatch { offset: u8, expected: u8, actual: u8 },
    #[error("Bu yazmaç için yazma hızı sınırı aşıldı — lütfen kısa süre bekleyin")]
    RateLimited,
    #[error("Yetki reddedildi: {0}")]
    PermissionDenied(String),
    #[error("Yapılandırma hatası: {0}")]
    Config(String),
    #[error("Sistem hatası: {0}")]
    System(String),
    #[error("Desteklenmeyen işlem: {0}")]
    Unsupported(String),
}

pub type Result<T> = std::result::Result<T, ControllerError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Scenario {
    Extreme = 1,
    #[default]
    Balanced = 2,
    Silent = 3,
    SuperBattery = 4,
    User = 5,
}

impl Scenario {
    pub const fn as_index(self) -> u8 {
        self as u8
    }

    pub const fn shift_byte(self) -> u8 {
        match self {
            Self::Extreme => SHIFT_EXTREME,
            Self::Balanced | Self::Silent => SHIFT_BALANCED,
            Self::SuperBattery => SHIFT_ECO,
            Self::User => SHIFT_COMFORT,
        }
    }

    pub const fn label_tr(self) -> &'static str {
        match self {
            Self::Extreme => "Performans",
            Self::Balanced => "Dengeli",
            Self::Silent => "Sessiz",
            Self::SuperBattery => "Süper Pil",
            Self::User => "Özel",
        }
    }

    pub const fn all() -> [Self; 5] {
        [
            Self::Extreme,
            Self::Balanced,
            Self::Silent,
            Self::SuperBattery,
            Self::User,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum FanMode {
    #[default]
    Auto = 0,
    Silent = 1,
    Advanced = 2,
    CoolerBoost = 3,
}

impl FanMode {
    pub const fn as_index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::Auto),
            1 => Some(Self::Silent),
            2 => Some(Self::Advanced),
            3 => Some(Self::CoolerBoost),
            _ => None,
        }
    }

    pub const fn label_tr(self) -> &'static str {
        match self {
            Self::Auto => "Otomatik",
            Self::Silent => "Sessiz",
            Self::Advanced => "Özel Eğri",
            Self::CoolerBoost => "Cooler Boost",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    WinIo,
    WmiPipe,
    WmiCom,
    DryRunWinIo,
    DryRunWmi,
    #[default]
    DryRunSnapshot,
}

impl BackendKind {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::WinIo => "WINIO",
            Self::WmiPipe => "WMI Pipe",
            Self::WmiCom => "WMI COM",
            Self::DryRunWinIo => "Dry-Run WINIO",
            Self::DryRunWmi => "Dry-Run WMI",
            Self::DryRunSnapshot => "Dry-Run Snapshot",
        }
    }

    pub const fn supports_mmio(&self) -> bool {
        matches!(self, Self::WinIo | Self::DryRunWinIo)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoints {
    pub temps: [u8; 7],
    pub speeds: [u8; 7],
}

impl Default for CurvePoints {
    fn default() -> Self {
        Self::factory_cpu()
    }
}

impl CurvePoints {
    pub const fn factory_cpu() -> Self {
        Self {
            temps: FACTORY_CPU_TEMPS,
            speeds: FACTORY_CPU_SPEEDS,
        }
    }

    pub const fn factory_gpu() -> Self {
        Self {
            temps: FACTORY_GPU_TEMPS,
            speeds: FACTORY_GPU_SPEEDS,
        }
    }

    pub fn enforce_monotonic(&mut self) {
        const MAX_TEMP_C: u8 = 100;
        const MAX_SPEED_PCT: u8 = 100;

        for idx in 0..self.temps.len() {
            self.temps[idx] = self.temps[idx].min(MAX_TEMP_C);
            self.speeds[idx] = self.speeds[idx].min(MAX_SPEED_PCT);
            if idx > 0 {
                if self.temps[idx] < self.temps[idx - 1] {
                    self.temps[idx] = self.temps[idx - 1];
                }
                if self.speeds[idx] < self.speeds[idx - 1] {
                    self.speeds[idx] = self.speeds[idx - 1];
                }
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        const MAX_TEMP_C: u8 = 100;
        const MAX_SPEED_PCT: u8 = 100;

        for idx in 0..self.temps.len() {
            if self.temps[idx] > MAX_TEMP_C {
                return Err(ControllerError::Config(format!(
                    "Eğri sıcaklık noktası {} ({}°C), {}°C üst sınırını aşıyor",
                    idx + 1,
                    self.temps[idx],
                    MAX_TEMP_C
                )));
            }
            if self.speeds[idx] > MAX_SPEED_PCT {
                return Err(ControllerError::Config(format!(
                    "Eğri fan hızı noktası {} (%{}), %{} üst sınırını aşıyor",
                    idx + 1,
                    self.speeds[idx],
                    MAX_SPEED_PCT
                )));
            }
            if idx > 0 {
                if self.temps[idx] < self.temps[idx - 1] {
                    return Err(ControllerError::Config(format!(
                        "Eğri sıcaklıkları azalan olamaz (nokta {}: {}°C < {}°C)",
                        idx + 1,
                        self.temps[idx],
                        self.temps[idx - 1]
                    )));
                }
                if self.speeds[idx] < self.speeds[idx - 1] {
                    return Err(ControllerError::Config(format!(
                        "Eğri fan hızları azalan olamaz (nokta {}: %{} < %{})",
                        idx + 1,
                        self.speeds[idx],
                        self.speeds[idx - 1]
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProfile {
    pub id: String,
    pub name: String,
    pub scenario: Scenario,
    pub fan_mode: FanMode,
    pub cpu_curve: CurvePoints,
    pub gpu_curve: CurvePoints,
    pub kb_backlight: u8,
    pub low_latency: bool,
}

pub const DEFAULT_CUSTOM_BATTERY_LIMIT_PCT: u8 = 80;

fn default_true() -> bool {
    true
}

pub fn default_custom_battery_limit() -> u8 {
    DEFAULT_CUSTOM_BATTERY_LIMIT_PCT
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub active_profile_id: Option<String>,
    pub custom_profiles: Vec<CustomProfile>,
    pub restore_on_resume: bool,
    pub hotkeys_enabled: bool,
    pub start_in_tray: bool,
    pub restore_idle_on_exit: bool,
    pub last_battery_limit: u8,
    #[serde(default = "default_custom_battery_limit")]
    pub last_custom_battery_limit: u8,
    pub last_kb_backlight: u8,
    pub saved_curve_before_cb_cpu: Option<CurvePoints>,
    pub saved_curve_before_cb_gpu: Option<CurvePoints>,
    #[serde(default = "default_true")]
    pub osd_enabled: bool,
    #[serde(default = "default_true")]
    pub ai_allow_writes: bool,
    #[serde(default = "default_true")]
    pub fan_animation_enabled: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_profile_id: None,
            custom_profiles: Vec::new(),
            restore_on_resume: true,
            hotkeys_enabled: true,
            start_in_tray: false,
            restore_idle_on_exit: true,
            last_battery_limit: 100,
            last_custom_battery_limit: DEFAULT_CUSTOM_BATTERY_LIMIT_PCT,
            last_kb_backlight: 3,
            saved_curve_before_cb_cpu: None,
            saved_curve_before_cb_gpu: None,
            osd_enabled: true,
            ai_allow_writes: true,
            fan_animation_enabled: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BatteryTelemetry {
    pub ac_online: bool,
    pub soc_pct: u8,
    pub voltage_mv: u16,
    pub current_ma: i16,
    pub power_watts: f32,
    pub design_mah: u16,
    pub full_charge_mah: u16,
    pub remaining_mah: u16,
    pub design_voltage_mv: u16,
    pub health_pct: f32,
    pub temp_c: f32,
    pub charge_limit_pct: u8,
    pub is_charging: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub timestamp: String,
    pub backend: BackendKind,
    pub dry_run: bool,
    pub ec_fw_version: String,
    pub signature_ok: bool,
    pub has_full_dump: bool,
    pub cpu_temp_c: u8,
    pub gpu_temp_c: u8,
    pub cpu_duty_pct: u8,
    pub gpu_duty_pct: u8,
    pub cpu_rpm: u32,
    pub gpu_rpm: u32,
    pub cooler_boost: bool,
    pub fan_mode: FanMode,
    pub fan_mode_raw: u8,
    pub scenario: Scenario,
    pub shift_raw: u8,
    pub kb_backlight: u8,
    pub kb_backlight_raw: u8,
    pub win_fn_swap: bool,
    pub webcam_enabled: bool,
    pub webcam_supported: bool,
    pub panel_od: bool,
    pub battery_limit_pct: u8,
    pub battery_limit_raw: u8,
    pub cpu_curve: CurvePoints,
    pub gpu_curve: CurvePoints,
    pub battery: BatteryTelemetry,
    pub raw_ec: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp: String,
    pub backend: String,
    pub offset: u8,
    pub old_val: u8,
    pub new_val: u8,
    pub status: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySample {
    pub epoch_ms: i64,
    pub timestamp: String,
    pub cpu_temp_c: u8,
    pub gpu_temp_c: u8,
    pub cpu_duty_pct: u8,
    pub gpu_duty_pct: u8,
    pub cpu_rpm: u32,
    pub gpu_rpm: u32,
    pub scenario: Scenario,
    pub fan_mode: FanMode,
    pub cooler_boost: bool,
    pub battery_soc: u8,
    pub battery_power_w: f32,
    pub battery_temp_c: f32,
    pub battery_ac: bool,
    pub low_latency: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiActionLogEntry {
    pub timestamp: String,
    pub tool: String,
    pub summary: String,
    pub status: String,
    pub dry_run: bool,
    pub reversible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackSnapshot {
    pub captured_at: String,
    pub reason: String,
    pub scenario: Scenario,
    pub fan_mode: FanMode,
    pub cooler_boost: bool,
    pub cpu_curve: CurvePoints,
    pub gpu_curve: CurvePoints,
    pub battery_limit_pct: u8,
    pub kb_backlight: u8,
    pub low_latency: Option<bool>,
    pub win_fn_swap: bool,
    pub webcam_enabled: bool,
    pub panel_od: bool,
    pub brightness_pct: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session_id: String,
    pub label: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub sample_count: usize,
    pub duration_sec: u64,
    pub interval_ms: u64,
    pub file_path: String,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelThermalStats {
    pub temp_min_c: u8,
    pub temp_avg_c: f32,
    pub temp_median_c: f32,
    pub temp_p95_c: f32,
    pub temp_max_c: u8,
    pub temp_std_dev_c: f32,
    pub temp_slope_c_per_min: f32,
    pub pct_ge_80c: f32,
    pub pct_ge_85c: f32,
    pub pct_throttle_risk: f32,
    pub rpm_min: u32,
    pub rpm_avg: f32,
    pub rpm_p95: f32,
    pub rpm_max: u32,
    pub duty_avg_pct: f32,
    pub duty_max_pct: u8,
    pub hunting_reversals: usize,
    pub hunting_score: u8,
    pub cooling_efficiency_rpm_per_c: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PowerAnalysisStats {
    pub avg_watts: f32,
    pub peak_watts: f32,
    pub soc_start: u8,
    pub soc_end: u8,
    pub soc_delta: i16,
    pub ac_ratio_pct: f32,
    pub battery_max_temp_c: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioTimeEntry {
    pub scenario: Scenario,
    pub label_tr: String,
    pub sample_count: usize,
    pub pct: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThermalFinding {
    pub severity: String,
    pub code: String,
    pub title_tr: String,
    pub detail_tr: String,
    pub recommendation_tr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedCurveAdjustment {
    pub target: String,
    pub reason_tr: String,
    pub current_speeds: [u8; 7],
    pub suggested_speeds: [u8; 7],
    pub temps: [u8; 7],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThermalAnalysisReport {
    pub sample_count: usize,
    pub elapsed_seconds: f32,
    pub cpu: ChannelThermalStats,
    pub gpu: ChannelThermalStats,
    pub power: PowerAnalysisStats,
    pub scenario_breakdown: Vec<ScenarioTimeEntry>,
    pub cooler_boost_pct: f32,
    pub findings: Vec<ThermalFinding>,
    pub suggested_curves: Vec<SuggestedCurveAdjustment>,
    pub overall_health_score: u8,
    pub verdict_tr: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_and_fan_mode_labels_match_unified_turkish_terminology() {
        assert_eq!(Scenario::Extreme.label_tr(), "Performans");
        assert_eq!(Scenario::Balanced.label_tr(), "Dengeli");
        assert_eq!(Scenario::Silent.label_tr(), "Sessiz");
        assert_eq!(Scenario::SuperBattery.label_tr(), "Süper Pil");
        assert_eq!(Scenario::User.label_tr(), "Özel");

        assert_eq!(FanMode::Auto.label_tr(), "Otomatik");
        assert_eq!(FanMode::Silent.label_tr(), "Sessiz");
        assert_eq!(FanMode::Advanced.label_tr(), "Özel Eğri");
        assert_eq!(FanMode::CoolerBoost.label_tr(), "Cooler Boost");
    }

    #[test]
    fn app_config_defaults_custom_battery_limit_to_80() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.last_battery_limit, 100);
        assert_eq!(cfg.last_custom_battery_limit, 80);
    }

    #[test]
    fn controller_errors_render_clear_turkish_messages() {
        let err = ControllerError::DisallowedRegister(0xD2);
        assert!(err.to_string().contains("0xD2"));
        assert!(err.to_string().contains("güvenlik beyaz listesi"));
    }
}
