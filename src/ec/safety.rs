use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::ec::registers::{
    is_forbidden_g2, is_write_allowed, COOLER_BOOST_BIT, FAN_MODE_ADVANCED_SET_BIT,
    FAN_MODE_SILENT_SET_BIT, REG_COOLER_BOOST, REG_CPU_SPEEDS_END, REG_FAN_MODE,
    REG_GPU_SPEEDS_END, THERMAL_GUARD_CPU_C, THERMAL_GUARD_GPU_C, THERMAL_MIN_HIGH_SPEED,
};
use crate::model::{AuditEntry, ControllerError, CurvePoints, Result};

pub const AUDIT_CAPACITY: usize = 128;
pub const MIN_WRITE_INTERVAL_MS: u64 = 25;

pub struct SafetyGuard {
    ec_fw_version: String,
    signature_ok: bool,
    last_write_by_offset: HashMap<u8, Instant>,
    audit: VecDeque<AuditEntry>,
}

impl SafetyGuard {
    pub fn new(ec_fw_version: String, signature_ok: bool) -> Self {
        Self {
            ec_fw_version,
            signature_ok,
            last_write_by_offset: HashMap::new(),
            audit: VecDeque::with_capacity(AUDIT_CAPACITY),
        }
    }

    pub fn ec_fw_version(&self) -> &str {
        &self.ec_fw_version
    }

    pub fn signature_ok(&self) -> bool {
        self.signature_ok
    }

    pub fn check_signature(&self) -> Result<()> {
        if !self.signature_ok {
            return Err(ControllerError::SignatureMismatch {
                found: self.ec_fw_version.clone(),
            });
        }
        Ok(())
    }

    pub fn check_register(&self, offset: u8) -> Result<()> {
        if is_forbidden_g2(offset) || !is_write_allowed(offset) {
            return Err(ControllerError::DisallowedRegister(offset));
        }
        Ok(())
    }

    pub fn check_rate_limit(&self, offset: u8) -> Result<()> {
        if let Some(last) = self.last_write_by_offset.get(&offset) {
            if last.elapsed() < Duration::from_millis(MIN_WRITE_INTERVAL_MS) {
                return Err(ControllerError::RateLimited);
            }
        }
        Ok(())
    }

    pub fn record_write_time(&mut self, offset: u8) {
        self.last_write_by_offset.insert(offset, Instant::now());
    }

    pub fn check_cooler_boost_off_safe(
        &self,
        cpu_temp: Option<u8>,
        gpu_temp: Option<u8>,
    ) -> Result<()> {
        if let Some(cpu) = cpu_temp {
            if cpu >= THERMAL_GUARD_CPU_C {
                return Err(ControllerError::ThermalGuard(format!(
                    "CPU sıcaklığı {cpu}°C (güvenlik eşiği {THERMAL_GUARD_CPU_C}°C) olduğu için Cooler Boost kapatılamaz"
                )));
            }
        }
        if let Some(gpu) = gpu_temp {
            if gpu >= THERMAL_GUARD_GPU_C {
                return Err(ControllerError::ThermalGuard(format!(
                    "GPU sıcaklığı {gpu}°C (güvenlik eşiği {THERMAL_GUARD_GPU_C}°C) olduğu için Cooler Boost kapatılamaz"
                )));
            }
        }
        Ok(())
    }

    pub fn check_curve_safe(
        &self,
        temps: &[u8; 7],
        speeds: &[u8; 7],
        is_cpu: bool,
        current_temp: Option<u8>,
    ) -> Result<()> {
        let curve = CurvePoints {
            temps: *temps,
            speeds: *speeds,
        };
        curve.validate()?;

        let (label, threshold) = if is_cpu {
            ("CPU", THERMAL_GUARD_CPU_C)
        } else {
            ("GPU", THERMAL_GUARD_GPU_C)
        };

        if let Some(temp) = current_temp {
            if temp >= threshold {
                let effective = effective_curve_speed(temps, speeds, temp);
                if speeds[6] < THERMAL_MIN_HIGH_SPEED || effective < THERMAL_MIN_HIGH_SPEED {
                    return Err(ControllerError::ThermalGuard(format!(
                        "{label} sıcaklığı {temp}°C (eşik {threshold}°C) iken etkin ve son kademe fan hızı en az %{THERMAL_MIN_HIGH_SPEED} olmalıdır"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn check_write(
        &self,
        offset: u8,
        value: u8,
        cpu_temp: Option<u8>,
        gpu_temp: Option<u8>,
    ) -> Result<()> {
        self.check_signature()?;
        self.check_register(offset)?;
        self.check_rate_limit(offset)?;

        if offset == REG_COOLER_BOOST && (value & COOLER_BOOST_BIT) == 0 {
            self.check_cooler_boost_off_safe(cpu_temp, gpu_temp)?;
        }

        if offset == REG_FAN_MODE
            && (value & FAN_MODE_SILENT_SET_BIT) != 0
            && (value & FAN_MODE_ADVANCED_SET_BIT) == 0
        {
            if let Some(cpu) = cpu_temp {
                if cpu >= THERMAL_GUARD_CPU_C {
                    return Err(ControllerError::ThermalGuard(format!(
                        "CPU sıcaklığı {cpu}°C (eşik {THERMAL_GUARD_CPU_C}°C) iken Sessiz fan moduna geçilemez"
                    )));
                }
            }
            if let Some(gpu) = gpu_temp {
                if gpu >= THERMAL_GUARD_GPU_C {
                    return Err(ControllerError::ThermalGuard(format!(
                        "GPU sıcaklığı {gpu}°C (eşik {THERMAL_GUARD_GPU_C}°C) iken Sessiz fan moduna geçilemez"
                    )));
                }
            }
        }

        if offset == REG_CPU_SPEEDS_END {
            if let Some(cpu) = cpu_temp {
                if cpu >= THERMAL_GUARD_CPU_C && value < THERMAL_MIN_HIGH_SPEED {
                    return Err(ControllerError::ThermalGuard(format!(
                        "CPU sıcaklığı {cpu}°C (eşik {THERMAL_GUARD_CPU_C}°C) iken üst kademe fan hızı en az %{THERMAL_MIN_HIGH_SPEED} olmalıdır"
                    )));
                }
            }
        }

        if offset == REG_GPU_SPEEDS_END {
            if let Some(gpu) = gpu_temp {
                if gpu >= THERMAL_GUARD_GPU_C && value < THERMAL_MIN_HIGH_SPEED {
                    return Err(ControllerError::ThermalGuard(format!(
                        "GPU sıcaklığı {gpu}°C (eşik {THERMAL_GUARD_GPU_C}°C) iken üst kademe fan hızı en az %{THERMAL_MIN_HIGH_SPEED} olmalıdır"
                    )));
                }
            }
        }

        Ok(())
    }

    pub fn push_audit(&mut self, entry: AuditEntry) {
        if self.audit.len() >= AUDIT_CAPACITY {
            self.audit.pop_front();
        }
        self.audit.push_back(entry);
    }

    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.audit.iter().cloned().collect()
    }

    pub fn summary(&self) -> String {
        let sig = if self.signature_ok {
            "İmza Doğrulandı"
        } else {
            "İMZA UYUMSUZ"
        };
        format!(
            "{sig} ({}) · Beyaz liste + G2 koruması (0xD2/0xD4/0xD7 engelli) · Termal eşik CPU {THERMAL_GUARD_CPU_C}°C / GPU {THERMAL_GUARD_GPU_C}°C · {} kayıt",
            self.ec_fw_version,
            self.audit.len()
        )
    }
}

fn effective_curve_speed(temps: &[u8; 7], speeds: &[u8; 7], current_temp: u8) -> u8 {
    let mut selected = speeds[0];
    for idx in 0..temps.len() {
        if temps[idx] <= current_temp {
            selected = speeds[idx];
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ec::registers::{
        FACTORY_CPU_SPEEDS, FACTORY_CPU_TEMPS, FACTORY_GPU_SPEEDS, FACTORY_GPU_TEMPS,
        FORBIDDEN_G2_REGISTERS, REG_BAT_SOC, REG_CPU_TEMPS_START, REG_SHIFT_MODE,
    };

    #[test]
    fn allowlist_and_g2_blocklist_enforced() {
        let guard = SafetyGuard::new("17FKEMS1.10A0916".to_string(), true);

        for forbidden in FORBIDDEN_G2_REGISTERS {
            assert!(matches!(
                guard.check_register(forbidden),
                Err(ControllerError::DisallowedRegister(off)) if off == forbidden
            ));
        }

        assert!(matches!(
            guard.check_register(REG_BAT_SOC),
            Err(ControllerError::DisallowedRegister(REG_BAT_SOC))
        ));
        assert!(guard.check_register(0x2E).is_ok());
        assert!(guard.check_register(REG_CPU_TEMPS_START).is_ok());
        assert!(guard.check_register(REG_COOLER_BOOST).is_ok());
        assert!(guard.check_register(REG_SHIFT_MODE).is_ok());
        assert!(guard.check_register(REG_FAN_MODE).is_ok());
    }

    #[test]
    fn signature_mismatch_blocks_writes() {
        let guard = SafetyGuard::new("WRONGFW1.00".to_string(), false);
        assert!(matches!(
            guard.check_write(REG_COOLER_BOOST, 0x82, Some(50), Some(45)),
            Err(ControllerError::SignatureMismatch { found }) if found == "WRONGFW1.00"
        ));
    }

    #[test]
    fn thermal_guard_blocks_unsafe_cooling_reduction() {
        let guard = SafetyGuard::new("17FKEMS1.10A0916".to_string(), true);

        assert!(matches!(
            guard.check_write(REG_COOLER_BOOST, 0x02, Some(92), Some(50)),
            Err(ControllerError::ThermalGuard(_))
        ));
        assert!(guard.check_write(REG_COOLER_BOOST, 0x82, Some(95), Some(88)).is_ok());
        assert!(guard.check_write(REG_COOLER_BOOST, 0x02, Some(70), Some(60)).is_ok());

        assert!(matches!(
            guard.check_write(REG_FAN_MODE, 0x1D, Some(50), Some(86)),
            Err(ControllerError::ThermalGuard(_))
        ));
        assert!(matches!(
            guard.check_write(REG_CPU_SPEEDS_END, 50, Some(93), Some(50)),
            Err(ControllerError::ThermalGuard(_))
        ));
        assert!(matches!(
            guard.check_write(REG_GPU_SPEEDS_END, 60, Some(50), Some(87)),
            Err(ControllerError::ThermalGuard(_))
        ));

        let weak_speeds = [20, 30, 35, 40, 45, 50, 55];
        assert!(matches!(
            guard.check_curve_safe(&FACTORY_CPU_TEMPS, &weak_speeds, true, Some(92)),
            Err(ControllerError::ThermalGuard(_))
        ));
        assert!(guard
            .check_curve_safe(&FACTORY_CPU_TEMPS, &FACTORY_CPU_SPEEDS, true, Some(92))
            .is_ok());

        let deceptive_temps = [10, 50, 60, 70, 80, 82, 99];
        let deceptive_speeds = [20, 30, 35, 40, 45, 50, 80];
        assert!(matches!(
            guard.check_curve_safe(&deceptive_temps, &deceptive_speeds, true, Some(92)),
            Err(ControllerError::ThermalGuard(_))
        ));
        assert!(guard
            .check_curve_safe(&FACTORY_GPU_TEMPS, &FACTORY_GPU_SPEEDS, false, Some(86))
            .is_ok());
    }

    #[test]
    fn rate_limit_applies_per_register_only() {
        let mut guard = SafetyGuard::new("17FKEMS1.10A0916".to_string(), true);
        guard.record_write_time(REG_CPU_TEMPS_START);
        assert!(matches!(
            guard.check_rate_limit(REG_CPU_TEMPS_START),
            Err(ControllerError::RateLimited)
        ));
        assert!(guard.check_rate_limit(REG_CPU_TEMPS_START + 1).is_ok());
    }

    #[test]
    fn audit_ring_buffer_caps_at_128() {
        let mut guard = SafetyGuard::new("17FKEMS1.10A0916".to_string(), true);
        for idx in 0..150u32 {
            guard.push_audit(AuditEntry {
                timestamp: format!("00:00:{idx:03}"),
                backend: "Dry-Run WINIO".to_string(),
                offset: REG_SHIFT_MODE,
                old_val: 0xC1,
                new_val: 0xC4,
                status: "DRY-RUN".to_string(),
                note: format!("entry-{idx}"),
            });
        }
        let entries = guard.audit_log();
        assert_eq!(entries.len(), AUDIT_CAPACITY);
        assert_eq!(entries.first().map(|e| e.note.as_str()), Some("entry-22"));
        assert_eq!(entries.last().map(|e| e.note.as_str()), Some("entry-149"));
    }

    #[test]
    fn safety_guard_user_facing_messages_are_turkish() {
        let guard = SafetyGuard::new("17FKEMS1.10A0916".to_string(), true);
        let err = guard
            .check_write(REG_COOLER_BOOST, 0x02, Some(94), Some(50))
            .expect_err("hot CPU must block Cooler Boost off");
        let text = err.to_string();
        assert!(text.contains("Termal güvenlik koruması"));
        assert!(text.contains("Cooler Boost kapatılamaz"));
        assert!(guard.summary().contains("İmza Doğrulandı"));
        assert!(guard.summary().contains("Beyaz liste"));
    }
}
