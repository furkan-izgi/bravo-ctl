use chrono::Local;

use crate::ec::registers::{
    decode_battery_telemetry, decode_fan_mode, decode_rpm, decode_scenario,
    BATTERY_LIMIT_FLAG_BIT, BATTERY_LIMIT_MAX_PCT, BATTERY_LIMIT_MIN_PCT, COOLER_BOOST_BIT,
    DEVICE_PANEL_OD_BIT, DEVICE_SUPPORT_WEBCAM_BIT, DEVICE_WEBCAM_BIT, EC_MMIO_SIZE,
    FAN_MODE_ADVANCED_SET_BIT, FAN_MODE_AUTO_CLEAR_MASK, FAN_MODE_SILENT_KEEP_MASK,
    FAN_MODE_SILENT_SET_BIT, KB_BACKLIGHT_HIGH_BIT, KB_BACKLIGHT_MASK, REG_BATTERY_LIMIT,
    REG_COOLER_BOOST, REG_CPU_DUTY, REG_CPU_SPEEDS_START, REG_CPU_TEMP, REG_CPU_TEMPS_START,
    REG_DEVICE_CTRL, REG_DEVICE_SUPPORT, REG_FAN1_RPM_HI, REG_FAN1_RPM_LO, REG_FAN2_RPM_HI,
    REG_FAN2_RPM_LO, REG_FAN_MODE, REG_GPU_DUTY, REG_GPU_SPEEDS_START, REG_GPU_TEMP,
    REG_GPU_TEMPS_START, REG_KB_BACKLIGHT, REG_SHIFT_MODE, REG_WIN_FN_SWAP, SHIFT_COMFORT,
    SHIFT_ECO, WIN_FN_SWAP_BIT,
};
use crate::ec::HybridEc;
use crate::model::{
    AuditEntry, ControllerError, CurvePoints, CustomProfile, FanMode, Result, Scenario,
    TelemetrySnapshot,
};
use crate::profiles::{make_profile_id, ProfileStore};
use crate::system_win;

pub const CURVE_POINTS_COUNT: usize = 7;
const MAX_KB_BACKLIGHT: u8 = 3;
const FAN_MODE_CLEAR_ALL_BITS: u8 = !FAN_MODE_AUTO_CLEAR_MASK; // 0xD0: clears bits 7, 6, 4
const FAN_MODE_CLEAR_TOP_BITS: u8 = !FAN_MODE_SILENT_KEEP_MASK; // 0xC0: clears bits 7, 6
const BATTERY_LIMIT_VALUE_MASK: u8 = !BATTERY_LIMIT_FLAG_BIT; // 0x7F
const KB_SUPER_BATTERY_CLEAR_MASK: u8 = !KB_BACKLIGHT_HIGH_BIT; // 0x7F (preserves bit 7)

fn curve_from_dump(dump: &[u8; EC_MMIO_SIZE], temp_start: u8, speed_start: u8) -> CurvePoints {
    let mut temps = [0u8; CURVE_POINTS_COUNT];
    let mut speeds = [0u8; CURVE_POINTS_COUNT];
    for idx in 0..CURVE_POINTS_COUNT {
        temps[idx] = dump[temp_start as usize + idx];
        speeds[idx] = dump[speed_start as usize + idx];
    }
    CurvePoints { temps, speeds }
}

pub fn format_hex_dump(dump: &[u8]) -> String {
    let mut out = String::with_capacity(2048);
    out.push_str("     00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F\n");
    let rows = (dump.len() + 15) / 16;
    for row in 0..rows {
        let base = row * 16;
        out.push_str(&format!("{base:02X}:  "));
        for col in 0..16 {
            if let Some(&b) = dump.get(base + col) {
                out.push_str(&format!("{b:02X} "));
            } else {
                out.push_str("   ");
            }
        }
        out.push_str(" |");
        for col in 0..16 {
            if let Some(&b) = dump.get(base + col) {
                if b.is_ascii_graphic() || b == b' ' {
                    out.push(b as char);
                } else {
                    out.push('.');
                }
            }
        }
        out.push_str("|\n");
    }
    out
}

pub struct BravoController {
    ec: HybridEc,
    pub store: ProfileStore,
    initial_low_latency: Option<bool>,
    pub saved_cb_curves: Option<(CurvePoints, CurvePoints)>,
    low_latency_modified: bool,
    saved_super_battery_kb: Option<u8>,
}

impl BravoController {
    pub fn open(dry_run: bool) -> Result<Self> {
        let ec = HybridEc::open(dry_run)?;
        let store = ProfileStore::load()?;
        let initial_low_latency = system_win::read_low_latency().ok();
        let saved_cb_curves = match (
            store.config.saved_curve_before_cb_cpu,
            store.config.saved_curve_before_cb_gpu,
        ) {
            (Some(cpu), Some(gpu)) => Some((cpu, gpu)),
            _ => None,
        };
        Ok(Self {
            ec,
            store,
            initial_low_latency,
            saved_cb_curves,
            low_latency_modified: false,
            saved_super_battery_kb: None,
        })
    }

    pub fn snapshot(&mut self) -> Result<TelemetrySnapshot> {
        let (dump, has_full_dump) = self.ec.read_dump()?;

        let cpu_temp_c = dump[REG_CPU_TEMP as usize];
        let gpu_temp_c = dump[REG_GPU_TEMP as usize];
        let cpu_duty_pct = dump[REG_CPU_DUTY as usize];
        let gpu_duty_pct = dump[REG_GPU_DUTY as usize];
        let cpu_rpm = decode_rpm(dump[REG_FAN1_RPM_HI as usize], dump[REG_FAN1_RPM_LO as usize]);
        let gpu_rpm = decode_rpm(dump[REG_FAN2_RPM_HI as usize], dump[REG_FAN2_RPM_LO as usize]);

        let cpu_curve = curve_from_dump(&dump, REG_CPU_TEMPS_START, REG_CPU_SPEEDS_START);
        let gpu_curve = curve_from_dump(&dump, REG_GPU_TEMPS_START, REG_GPU_SPEEDS_START);

        let shift_raw = dump[REG_SHIFT_MODE as usize];
        let fan_mode_raw = dump[REG_FAN_MODE as usize];
        let cb_raw = if self.ec.supports_offset(REG_COOLER_BOOST) {
            dump[REG_COOLER_BOOST as usize]
        } else {
            0
        };
        let emulated_cb = self.saved_cb_curves.is_some();
        let cooler_boost = emulated_cb || (cb_raw & COOLER_BOOST_BIT) != 0;

        let fan_mode = decode_fan_mode(fan_mode_raw, cooler_boost);
        let scenario = decode_scenario(shift_raw, fan_mode);

        let kb_backlight_raw = dump[REG_KB_BACKLIGHT as usize];
        let kb_backlight = kb_backlight_raw & KB_BACKLIGHT_MASK;

        let win_fn_swap = self.ec.supports_offset(REG_WIN_FN_SWAP)
            && (dump[REG_WIN_FN_SWAP as usize] & WIN_FN_SWAP_BIT) != 0;

        let device_ctrl = dump[REG_DEVICE_CTRL as usize];
        let webcam_enabled = (device_ctrl & DEVICE_WEBCAM_BIT) != 0;
        let webcam_supported = (dump[REG_DEVICE_SUPPORT as usize] & DEVICE_SUPPORT_WEBCAM_BIT) != 0;
        let panel_od = (device_ctrl & DEVICE_PANEL_OD_BIT) != 0;

        let battery_limit_raw = if self.ec.supports_offset(REG_BATTERY_LIMIT) {
            dump[REG_BATTERY_LIMIT as usize]
        } else {
            BATTERY_LIMIT_FLAG_BIT
                | self
                    .store
                    .config
                    .last_battery_limit
                    .clamp(BATTERY_LIMIT_MIN_PCT, BATTERY_LIMIT_MAX_PCT)
        };
        let battery_limit_pct = (battery_limit_raw & BATTERY_LIMIT_VALUE_MASK)
            .clamp(BATTERY_LIMIT_MIN_PCT, BATTERY_LIMIT_MAX_PCT);

        let mut battery = if has_full_dump {
            decode_battery_telemetry(&dump)
        } else {
            system_win::read_windows_battery()
        };
        if has_full_dump && battery.full_charge_mah == 0 && battery.voltage_mv == 0 {
            battery = system_win::read_windows_battery();
        }
        battery.charge_limit_pct = battery_limit_pct;

        Ok(TelemetrySnapshot {
            timestamp: Local::now().format("%H:%M:%S").to_string(),
            backend: self.ec.backend_kind(),
            dry_run: self.ec.is_dry_run(),
            ec_fw_version: self.ec.ec_fw_version().to_string(),
            signature_ok: self.ec.signature_ok(),
            has_full_dump,
            cpu_temp_c,
            gpu_temp_c,
            cpu_duty_pct,
            gpu_duty_pct,
            cpu_rpm,
            gpu_rpm,
            cooler_boost,
            fan_mode,
            fan_mode_raw,
            scenario,
            shift_raw,
            kb_backlight,
            kb_backlight_raw,
            win_fn_swap,
            webcam_enabled,
            webcam_supported,
            panel_od,
            battery_limit_pct,
            battery_limit_raw,
            cpu_curve,
            gpu_curve,
            battery,
            raw_ec: Some(dump.to_vec()),
        })
    }

    pub fn read_curves(&mut self) -> Result<(CurvePoints, CurvePoints)> {
        let mut cpu_temps = [0u8; CURVE_POINTS_COUNT];
        let mut cpu_speeds = [0u8; CURVE_POINTS_COUNT];
        let mut gpu_temps = [0u8; CURVE_POINTS_COUNT];
        let mut gpu_speeds = [0u8; CURVE_POINTS_COUNT];

        for idx in 0..CURVE_POINTS_COUNT {
            let offset = idx as u8;
            cpu_temps[idx] = self.ec.read_byte(REG_CPU_TEMPS_START + offset)?;
            cpu_speeds[idx] = self.ec.read_byte(REG_CPU_SPEEDS_START + offset)?;
            gpu_temps[idx] = self.ec.read_byte(REG_GPU_TEMPS_START + offset)?;
            gpu_speeds[idx] = self.ec.read_byte(REG_GPU_SPEEDS_START + offset)?;
        }

        Ok((
            CurvePoints {
                temps: cpu_temps,
                speeds: cpu_speeds,
            },
            CurvePoints {
                temps: gpu_temps,
                speeds: gpu_speeds,
            },
        ))
    }

    pub fn apply_curves(
        &mut self,
        cpu: &CurvePoints,
        gpu: &CurvePoints,
        switch_to_advanced: bool,
    ) -> Result<()> {
        cpu.validate()?;
        gpu.validate()?;
        self.ec.check_curve_safe(&cpu.temps, &cpu.speeds, true)?;
        self.ec.check_curve_safe(&gpu.temps, &gpu.speeds, false)?;

        for idx in 0..CURVE_POINTS_COUNT {
            let offset = idx as u8;
            self.ec.write_byte_checked(
                REG_CPU_TEMPS_START + offset,
                cpu.temps[idx],
                &format!("CPU curve temp[{idx}]"),
            )?;
            self.ec.write_byte_checked(
                REG_CPU_SPEEDS_START + offset,
                cpu.speeds[idx],
                &format!("CPU curve speed[{idx}]"),
            )?;
            self.ec.write_byte_checked(
                REG_GPU_TEMPS_START + offset,
                gpu.temps[idx],
                &format!("GPU curve temp[{idx}]"),
            )?;
            self.ec.write_byte_checked(
                REG_GPU_SPEEDS_START + offset,
                gpu.speeds[idx],
                &format!("GPU curve speed[{idx}]"),
            )?;
        }

        if switch_to_advanced {
            self.clear_saved_cb_curves()?;
            self.ec.update_bits_checked(
                REG_FAN_MODE,
                FAN_MODE_CLEAR_ALL_BITS,
                FAN_MODE_ADVANCED_SET_BIT,
                "Fan Mode -> Advanced (0xF4 bit 7)",
            )?;
        }

        Ok(())
    }

    pub fn reset_factory_curves(&mut self) -> Result<(CurvePoints, CurvePoints)> {
        let cpu = CurvePoints::factory_cpu();
        let gpu = CurvePoints::factory_gpu();
        self.apply_curves(&cpu, &gpu, false)?;
        Ok((cpu, gpu))
    }

    pub fn is_cooler_boost_active(&mut self) -> Result<bool> {
        if self.ec.supports_offset(REG_COOLER_BOOST) {
            Ok((self.ec.read_byte(REG_COOLER_BOOST)? & COOLER_BOOST_BIT) != 0)
        } else {
            Ok(self.saved_cb_curves.is_some())
        }
    }

    pub fn set_scenario(&mut self, scenario: Scenario) -> Result<()> {
        let prev_shift = self.ec.read_byte(REG_SHIFT_MODE)?;
        let prev_fan = self.ec.read_byte(REG_FAN_MODE)?;

        if scenario != Scenario::Silent && (prev_fan & FAN_MODE_SILENT_SET_BIT) != 0 {
            self.ec.update_bits_checked(
                REG_FAN_MODE,
                FAN_MODE_SILENT_SET_BIT,
                0x00,
                "Exit Silent -> clear 0xF4 bit 4",
            )?;
        }

        if prev_shift == SHIFT_COMFORT
            && scenario != Scenario::User
            && self.is_cooler_boost_active()?
        {
            if let Err(err) = self.set_cooler_boost(false) {
                eprintln!(
                    "[controller] leaving User scenario; Cooler Boost kept active by thermal guard: {err}"
                );
            }
        }

        if prev_shift == SHIFT_ECO && scenario != Scenario::SuperBattery {
            let restore_level = self
                .saved_super_battery_kb
                .take()
                .unwrap_or(self.store.config.last_kb_backlight)
                & KB_BACKLIGHT_MASK;
            self.ec.update_bits_checked(
                REG_KB_BACKLIGHT,
                KB_BACKLIGHT_MASK,
                restore_level,
                "Exit SuperBattery -> restore KB backlight level",
            )?;
        }

        let target_shift = scenario.shift_byte();
        self.ec.write_byte_checked(
            REG_SHIFT_MODE,
            target_shift,
            &format!("Scenario -> {scenario:?} (0xF2 = 0x{target_shift:02X})"),
        )?;

        match scenario {
            Scenario::Silent => {
                self.ec.update_bits_checked(
                    REG_FAN_MODE,
                    FAN_MODE_CLEAR_TOP_BITS,
                    FAN_MODE_SILENT_SET_BIT,
                    "Silent -> set 0xF4 bit 4",
                )?;
            }
            Scenario::SuperBattery => {
                let current_kb = self.ec.read_byte(REG_KB_BACKLIGHT)?;
                if prev_shift != SHIFT_ECO {
                    let level = current_kb & KB_BACKLIGHT_MASK;
                    self.saved_super_battery_kb = Some(level);
                    if !self.ec.is_dry_run() {
                        self.store.config.last_kb_backlight = level;
                        self.store.save()?;
                    }
                }
                self.ec.update_bits_checked(
                    REG_KB_BACKLIGHT,
                    KB_SUPER_BATTERY_CLEAR_MASK,
                    0x00,
                    "SuperBattery -> KB backlight off (preserve bit 7)",
                )?;
            }
            Scenario::User => {
                if !self.is_cooler_boost_active()? {
                    self.set_cooler_boost(true)?;
                }
            }
            Scenario::Extreme | Scenario::Balanced => {}
        }

        Ok(())
    }

    pub fn set_fan_mode(&mut self, mode: FanMode) -> Result<()> {
        if mode == FanMode::CoolerBoost {
            return self.set_cooler_boost(true);
        }

        let cb_native_on = self.ec.supports_offset(REG_COOLER_BOOST)
            && (self.ec.read_byte(REG_COOLER_BOOST)? & COOLER_BOOST_BIT) != 0;
        if cb_native_on || self.saved_cb_curves.is_some() {
            self.set_cooler_boost(false)?;
        }

        let (clear_mask, set_mask) = match mode {
            FanMode::Auto => (FAN_MODE_CLEAR_ALL_BITS, 0x00),
            FanMode::Silent => (FAN_MODE_CLEAR_TOP_BITS, FAN_MODE_SILENT_SET_BIT),
            FanMode::Advanced => (FAN_MODE_CLEAR_ALL_BITS, FAN_MODE_ADVANCED_SET_BIT),
            FanMode::CoolerBoost => (0x00, 0x00),
        };
        self.ec.update_bits_checked(
            REG_FAN_MODE,
            clear_mask,
            set_mask,
            &format!("Fan Mode -> {mode:?}"),
        )?;
        Ok(())
    }

    pub fn set_cooler_boost(&mut self, enabled: bool) -> Result<()> {
        if !enabled {
            self.ec.check_cooler_boost_off_safe()?;
        }

        if self.ec.supports_offset(REG_COOLER_BOOST) {
            if enabled {
                self.ec.update_bits_checked(
                    REG_COOLER_BOOST,
                    0x00,
                    COOLER_BOOST_BIT,
                    "Cooler Boost ON (0x98 bit 7)",
                )?;
            } else {
                self.ec.update_bits_checked(
                    REG_COOLER_BOOST,
                    COOLER_BOOST_BIT,
                    0x00,
                    "Cooler Boost OFF (0x98 bit 7)",
                )?;
            }
            return Ok(());
        }

        if enabled {
            if self.saved_cb_curves.is_none() {
                let current = self.read_curves()?;
                self.saved_cb_curves = Some(current);
                if !self.ec.is_dry_run() {
                    self.store.config.saved_curve_before_cb_cpu = Some(current.0);
                    self.store.config.saved_curve_before_cb_gpu = Some(current.1);
                    self.store.save()?;
                }
            }

            for idx in 0..CURVE_POINTS_COUNT {
                let offset = idx as u8;
                self.ec.write_byte_checked(
                    REG_CPU_SPEEDS_START + offset,
                    100,
                    &format!("Emulated Cooler Boost CPU speed[{idx}] = 100%"),
                )?;
                self.ec.write_byte_checked(
                    REG_GPU_SPEEDS_START + offset,
                    100,
                    &format!("Emulated Cooler Boost GPU speed[{idx}] = 100%"),
                )?;
            }
            self.ec.update_bits_checked(
                REG_FAN_MODE,
                FAN_MODE_CLEAR_ALL_BITS,
                FAN_MODE_ADVANCED_SET_BIT,
                "Emulated Cooler Boost -> Advanced",
            )?;
        } else if let Some((cpu, gpu)) = self.saved_cb_curves.take() {
            self.apply_curves(&cpu, &gpu, false)?;
            self.ec.update_bits_checked(
                REG_FAN_MODE,
                FAN_MODE_CLEAR_ALL_BITS,
                0x00,
                "Emulated Cooler Boost OFF -> Auto",
            )?;
            if !self.ec.is_dry_run() {
                self.store.config.saved_curve_before_cb_cpu = None;
                self.store.config.saved_curve_before_cb_gpu = None;
                self.store.save()?;
            }
        }

        Ok(())
    }

    pub fn set_battery_limit(&mut self, pct: u8) -> Result<()> {
        if !(BATTERY_LIMIT_MIN_PCT..=BATTERY_LIMIT_MAX_PCT).contains(&pct) {
            return Err(ControllerError::Config(format!(
                "Pil şarj sınırı {BATTERY_LIMIT_MIN_PCT}–{BATTERY_LIMIT_MAX_PCT}% aralığında olmalıdır (girilen: {pct}%)"
            )));
        }
        if !self.ec.supports_offset(REG_BATTERY_LIMIT) {
            return Err(ControllerError::Unsupported(
                "Pil şarj sınırı (0xEF) yalnızca tam EC (WINIO) erişiminde kullanılabilir"
                    .to_string(),
            ));
        }

        self.ec.update_bits_checked(
            REG_BATTERY_LIMIT,
            BATTERY_LIMIT_VALUE_MASK,
            pct & BATTERY_LIMIT_VALUE_MASK,
            &format!("Battery charge limit -> {pct}%"),
        )?;

        if !self.ec.is_dry_run() {
            self.store.config.last_battery_limit = pct;
            self.store.save()?;
        }
        Ok(())
    }

    pub fn set_kb_backlight(&mut self, level: u8) -> Result<()> {
        if level > MAX_KB_BACKLIGHT {
            return Err(ControllerError::Config(format!(
                "Klavye aydınlatma seviyesi 0–{MAX_KB_BACKLIGHT} aralığında olmalıdır (girilen: {level})"
            )));
        }
        self.ec.update_bits_checked(
            REG_KB_BACKLIGHT,
            KB_BACKLIGHT_MASK,
            level & KB_BACKLIGHT_MASK,
            &format!("Keyboard backlight -> {level}"),
        )?;
        if !self.ec.is_dry_run() {
            self.store.config.last_kb_backlight = level;
            self.store.save()?;
        }
        Ok(())
    }

    pub fn set_win_fn_swap(&mut self, swapped: bool) -> Result<()> {
        if !self.ec.supports_offset(REG_WIN_FN_SWAP) {
            return Err(ControllerError::Unsupported(
                "Win↔Fn tuş takası (0xBF) yalnızca tam EC (WINIO) erişiminde kullanılabilir"
                    .to_string(),
            ));
        }
        let set_mask = if swapped { WIN_FN_SWAP_BIT } else { 0x00 };
        self.ec.update_bits_checked(
            REG_WIN_FN_SWAP,
            WIN_FN_SWAP_BIT,
            set_mask,
            &format!("Win<->Fn swap -> {swapped}"),
        )?;
        Ok(())
    }

    pub fn set_webcam(&mut self, enabled: bool) -> Result<()> {
        let set_mask = if enabled { DEVICE_WEBCAM_BIT } else { 0x00 };
        self.ec.update_bits_checked(
            REG_DEVICE_CTRL,
            DEVICE_WEBCAM_BIT,
            set_mask,
            &format!("Webcam -> {enabled}"),
        )?;
        Ok(())
    }

    pub fn set_panel_od(&mut self, enabled: bool) -> Result<()> {
        let set_mask = if enabled { DEVICE_PANEL_OD_BIT } else { 0x00 };
        self.ec.update_bits_checked(
            REG_DEVICE_CTRL,
            DEVICE_PANEL_OD_BIT,
            set_mask,
            &format!("Panel OD -> {enabled}"),
        )?;
        Ok(())
    }

    pub fn set_low_latency(&mut self, enabled: bool) -> Result<()> {
        system_win::set_low_latency(enabled, self.ec.is_dry_run())?;
        if !self.ec.is_dry_run() {
            self.low_latency_modified = true;
        }
        Ok(())
    }

    pub fn set_brightness(&mut self, pct: u8) -> Result<()> {
        system_win::set_brightness(pct, self.ec.is_dry_run())
    }

    pub fn toggle_touchpad(&self) -> Result<()> {
        if self.ec.is_dry_run() {
            return Ok(());
        }
        system_win::toggle_touchpad()
    }

    pub fn apply_custom_profile(&mut self, id: &str) -> Result<()> {
        let profile = self
            .store
            .find_profile_by_name_or_id(id)
            .cloned()
            .ok_or_else(|| ControllerError::Config(format!("Özel profil bulunamadı: '{id}'")))?;

        self.apply_curves(&profile.cpu_curve, &profile.gpu_curve, true)?;

        if !self.ec.is_dry_run() {
            self.store.config.active_profile_id = Some(profile.id);
            self.store.save()?;
        }
        Ok(())
    }

    pub fn save_custom_profile(
        &mut self,
        name: &str,
        cpu: CurvePoints,
        gpu: CurvePoints,
    ) -> Result<CustomProfile> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ControllerError::Config("Profil adı boş olamaz".to_string()));
        }
        cpu.validate()?;
        gpu.validate()?;

        let shift_raw = self.ec.read_byte(REG_SHIFT_MODE)?;
        let fan_raw = self.ec.read_byte(REG_FAN_MODE)?;
        let kb_backlight = self.ec.read_byte(REG_KB_BACKLIGHT)? & KB_BACKLIGHT_MASK;
        let low_latency = system_win::read_low_latency().unwrap_or(false);

        let profile = CustomProfile {
            id: make_profile_id(trimmed),
            name: trimmed.to_string(),
            scenario: decode_scenario(shift_raw, FanMode::Advanced),
            fan_mode: decode_fan_mode(fan_raw, false),
            cpu_curve: cpu,
            gpu_curve: gpu,
            kb_backlight,
            low_latency,
        };
        self.store.upsert_profile(profile.clone())?;
        Ok(profile)
    }

    pub fn delete_custom_profile(&mut self, id: &str) -> Result<bool> {
        self.store.delete_profile(id)
    }

    pub fn restore_after_resume(&mut self) -> Result<()> {
        if !self.store.config.restore_on_resume {
            return Ok(());
        }

        if let Some(active_id) = self.store.config.active_profile_id.clone() {
            if let Some(profile) = self.store.find_profile(&active_id).cloned() {
                self.apply_curves(&profile.cpu_curve, &profile.gpu_curve, true)?;
            }
        }

        if self.ec.supports_offset(REG_BATTERY_LIMIT) {
            let limit = self.store.config.last_battery_limit;
            if (BATTERY_LIMIT_MIN_PCT..=BATTERY_LIMIT_MAX_PCT).contains(&limit) {
                self.ec.update_bits_checked(
                    REG_BATTERY_LIMIT,
                    BATTERY_LIMIT_VALUE_MASK,
                    limit & BATTERY_LIMIT_VALUE_MASK,
                    &format!("Resume restore battery limit -> {limit}%"),
                )?;
            }
        }

        Ok(())
    }

    pub fn on_exit(&mut self) -> Result<()> {
        if !self.store.config.restore_idle_on_exit
            || self.ec.is_dry_run()
            || !self.low_latency_modified
        {
            return Ok(());
        }
        if let Some(initial) = self.initial_low_latency {
            system_win::set_low_latency(initial, false)?;
            self.low_latency_modified = false;
        }
        Ok(())
    }

    pub fn is_dry_run(&self) -> bool {
        self.ec.is_dry_run()
    }

    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.ec.audit_log()
    }

    pub fn safety_summary(&self) -> String {
        self.ec.safety_summary()
    }

    pub fn supports_offset(&self, offset: u8) -> bool {
        self.ec.supports_offset(offset)
    }

    fn clear_saved_cb_curves(&mut self) -> Result<()> {
        let had_saved = self.saved_cb_curves.take().is_some();
        if had_saved && !self.ec.is_dry_run() {
            self.store.config.saved_curve_before_cb_cpu = None;
            self.store.config.saved_curve_before_cb_gpu = None;
            self.store.save()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ec::registers::{
        encode_battery_limit, encode_fan_mode, encode_kb_backlight, BATTERY_LIMIT_100_RAW,
        BATTERY_LIMIT_60_RAW, BATTERY_LIMIT_80_RAW, EC_FW_OFFSET_START, SHIFT_BALANCED,
        SHIFT_EXTREME,
    };
    use crate::ec::EcBackend;
    use crate::model::BackendKind;

    struct FakeEc {
        regs: [u8; EC_MMIO_SIZE],
    }

    impl FakeEc {
        fn new(shift: u8, cooler_boost_raw: u8, cpu_temp: u8, gpu_temp: u8) -> Self {
            let mut regs = [0u8; EC_MMIO_SIZE];
            let fw = b"17FKEMS1.10A0916";
            regs[EC_FW_OFFSET_START..EC_FW_OFFSET_START + fw.len()].copy_from_slice(fw);
            regs[REG_SHIFT_MODE as usize] = shift;
            regs[REG_FAN_MODE as usize] = 0x0D;
            regs[REG_COOLER_BOOST as usize] = cooler_boost_raw;
            regs[REG_CPU_TEMP as usize] = cpu_temp;
            regs[REG_GPU_TEMP as usize] = gpu_temp;
            Self { regs }
        }
    }

    impl EcBackend for FakeEc {
        fn kind(&self) -> BackendKind {
            BackendKind::WinIo
        }

        fn supports_offset(&self, _offset: u8) -> bool {
            true
        }

        fn read_byte(&mut self, offset: u8) -> Result<u8> {
            Ok(self.regs[offset as usize])
        }

        fn write_byte(&mut self, offset: u8, value: u8) -> Result<()> {
            self.regs[offset as usize] = value;
            Ok(())
        }

        fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)> {
            Ok((self.regs, true))
        }
    }

    fn make_test_controller(fake: FakeEc) -> BravoController {
        let ec = HybridEc::from_backend(Box::new(fake), false).expect("build HybridEc");
        let cfg_path = std::env::temp_dir().join(format!(
            "bravo_ctl_controller_unit_{}.json",
            std::process::id()
        ));
        let store = ProfileStore::load_from(cfg_path).expect("build ProfileStore");
        BravoController {
            ec,
            store,
            initial_low_latency: None,
            saved_cb_curves: None,
            low_latency_modified: false,
            saved_super_battery_kb: None,
        }
    }

    #[test]
    fn user_scenario_sets_comfort_shift_and_enables_cooler_boost() {
        let mut ctrl = make_test_controller(FakeEc::new(SHIFT_BALANCED, 0x02, 55, 50));
        ctrl.set_scenario(Scenario::User)
            .expect("switch to User scenario");
        assert_eq!(ctrl.ec.read_byte(REG_SHIFT_MODE).unwrap(), SHIFT_COMFORT);
        assert_ne!(
            ctrl.ec.read_byte(REG_COOLER_BOOST).unwrap() & COOLER_BOOST_BIT,
            0
        );
        assert!(ctrl.is_cooler_boost_active().unwrap());
    }

    #[test]
    fn leaving_user_scenario_when_cool_disables_cooler_boost() {
        let mut ctrl =
            make_test_controller(FakeEc::new(SHIFT_COMFORT, COOLER_BOOST_BIT | 0x02, 55, 50));
        ctrl.set_scenario(Scenario::Balanced)
            .expect("leave User scenario while cool");
        assert_eq!(ctrl.ec.read_byte(REG_SHIFT_MODE).unwrap(), SHIFT_BALANCED);
        assert_eq!(
            ctrl.ec.read_byte(REG_COOLER_BOOST).unwrap() & COOLER_BOOST_BIT,
            0
        );
        assert!(!ctrl.is_cooler_boost_active().unwrap());
    }

    #[test]
    fn leaving_user_scenario_when_hot_switches_shift_and_keeps_cooler_boost() {
        let mut ctrl =
            make_test_controller(FakeEc::new(SHIFT_COMFORT, COOLER_BOOST_BIT | 0x02, 92, 50));
        ctrl.set_scenario(Scenario::Balanced)
            .expect("leave User scenario must not trap user when hot");
        assert_eq!(ctrl.ec.read_byte(REG_SHIFT_MODE).unwrap(), SHIFT_BALANCED);
        assert_ne!(
            ctrl.ec.read_byte(REG_COOLER_BOOST).unwrap() & COOLER_BOOST_BIT,
            0
        );
        assert!(ctrl.is_cooler_boost_active().unwrap());
    }

    #[test]
    fn scenario_and_fan_mode_roundtrip_matches_g1_spec() {
        assert_eq!(Scenario::Extreme.shift_byte(), SHIFT_EXTREME);
        assert_eq!(Scenario::Balanced.shift_byte(), SHIFT_BALANCED);
        assert_eq!(Scenario::Silent.shift_byte(), SHIFT_BALANCED);
        assert_eq!(Scenario::SuperBattery.shift_byte(), SHIFT_ECO);
        assert_eq!(Scenario::User.shift_byte(), SHIFT_COMFORT);

        assert_eq!(decode_scenario(SHIFT_EXTREME, FanMode::Auto), Scenario::Extreme);
        assert_eq!(decode_scenario(SHIFT_BALANCED, FanMode::Auto), Scenario::Balanced);
        assert_eq!(decode_scenario(SHIFT_BALANCED, FanMode::Silent), Scenario::Silent);
        assert_eq!(decode_scenario(SHIFT_ECO, FanMode::Auto), Scenario::SuperBattery);
        assert_eq!(decode_scenario(SHIFT_COMFORT, FanMode::Auto), Scenario::User);

        assert_eq!(encode_fan_mode(0x8D, FanMode::Auto), 0x0D);
        assert_eq!(encode_fan_mode(0x1D, FanMode::Auto), 0x0D);
        assert_eq!(encode_fan_mode(0x0D, FanMode::Silent), 0x1D);
        assert_eq!(encode_fan_mode(0x0D, FanMode::Advanced), 0x8D);
    }

    #[test]
    fn battery_and_kb_masks_preserve_high_bit() {
        assert_eq!(encode_battery_limit(0xE4, 60), BATTERY_LIMIT_60_RAW);
        assert_eq!(encode_battery_limit(0xE4, 80), BATTERY_LIMIT_80_RAW);
        assert_eq!(encode_battery_limit(0xE4, 100), BATTERY_LIMIT_100_RAW);
        assert_eq!(encode_kb_backlight(0x83, 0), 0x80);
        assert_eq!(encode_kb_backlight(0x80, 3), 0x83);
        assert_eq!((0x83u8 & !KB_SUPER_BATTERY_CLEAR_MASK) | 0x00, 0x80);
        assert_eq!((0xE4u8 & !BATTERY_LIMIT_VALUE_MASK) | 80, 0xD0);
    }

    #[test]
    fn hex_dump_formats_header_rows_and_ascii_gutter() {
        let mut buf = [0u8; 32];
        buf[0] = b'A';
        buf[15] = 0xFF;
        buf[16] = b'Z';
        let text = format_hex_dump(&buf);
        assert!(text.contains("00 01 02 03"));
        assert!(text.contains("00:  41 "));
        assert!(text.contains("|A.............."));
        assert!(text.contains("10:  5A "));
    }
}
