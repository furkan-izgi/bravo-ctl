use crate::model::{BatteryTelemetry, FanMode, Scenario};

pub const EC_MMIO_BASE: u64 = 0xFC00_0800;
pub const EC_MMIO_SIZE: usize = 0x100;

pub const EC_FW_PREFIX: &[u8; 8] = b"17FKEMS1";
pub const EC_FW_OFFSET_START: usize = 0xA0;
pub const EC_FW_OFFSET_END: usize = 0xBB;

pub const IOCTL_WINIO_MAPPHYSTOLIN: u32 = 0x8010_2040;
pub const IOCTL_WINIO_UNMAPPHYSADDR: u32 = 0x8010_2044;

/// Exact 40-byte request/response layout expected by KernCoreLib64.Sys (WINIO).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WinIoPhysStruct {
    pub size: u64,
    pub phys_addr: u64,
    pub section_handle: u64,
    pub linear_addr: u64,
    pub section_obj: u64,
}

const _: () = assert!(std::mem::size_of::<WinIoPhysStruct>() == 0x28);

/// G2-generation EC offsets that must never be written on MS-17FK (G1).
#[cfg(test)]
pub const FORBIDDEN_G2_REGISTERS: [u8; 3] = [0xD2, 0xD4, 0xD7];

pub const REG_CPU_TEMP: u8 = 0x68;
pub const REG_CPU_TEMPS_START: u8 = 0x69;
pub const REG_CPU_DUTY: u8 = 0x71;
pub const REG_CPU_SPEEDS_START: u8 = 0x72;
pub const REG_CPU_SPEEDS_END: u8 = 0x78;

pub const REG_GPU_TEMP: u8 = 0x80;
pub const REG_GPU_TEMPS_START: u8 = 0x81;
pub const REG_GPU_DUTY: u8 = 0x89;
pub const REG_GPU_SPEEDS_START: u8 = 0x8A;
pub const REG_GPU_SPEEDS_END: u8 = 0x90;

pub const REG_COOLER_BOOST: u8 = 0x98;
pub const COOLER_BOOST_BIT: u8 = 0x80;

pub const REG_FAN1_RPM_HI: u8 = 0xCC;
pub const REG_FAN1_RPM_LO: u8 = 0xCD;
pub const REG_FAN2_RPM_HI: u8 = 0xCA;
pub const REG_FAN2_RPM_LO: u8 = 0xCB;
pub const FAN_RPM_DIVISOR: f64 = 480_000.0;

pub const REG_SHIFT_MODE: u8 = 0xF2;
pub const SHIFT_EXTREME: u8 = 0xC4;
pub const SHIFT_BALANCED: u8 = 0xC1;
pub const SHIFT_ECO: u8 = 0xC2;
pub const SHIFT_COMFORT: u8 = 0xC0;

pub const REG_KB_BACKLIGHT: u8 = 0xF3;
pub const KB_BACKLIGHT_MASK: u8 = 0x03;
pub const KB_BACKLIGHT_HIGH_BIT: u8 = 0x80;

pub const REG_FAN_MODE: u8 = 0xF4;
pub const FAN_MODE_AUTO_CLEAR_MASK: u8 = 0x2F;
pub const FAN_MODE_SILENT_KEEP_MASK: u8 = 0x3F;
pub const FAN_MODE_SILENT_SET_BIT: u8 = 0x10;
pub const FAN_MODE_ADVANCED_SET_BIT: u8 = 0x80;

pub const REG_WIN_FN_SWAP: u8 = 0xBF;
pub const WIN_FN_SWAP_BIT: u8 = 0x10;

pub const REG_BATTERY_LIMIT: u8 = 0xEF;
pub const BATTERY_LIMIT_FLAG_BIT: u8 = 0x80;
pub const BATTERY_LIMIT_MIN_PCT: u8 = 50;
pub const BATTERY_LIMIT_MAX_PCT: u8 = 100;
#[cfg(test)]
pub const BATTERY_LIMIT_60_RAW: u8 = 0xBC;
#[cfg(test)]
pub const BATTERY_LIMIT_80_RAW: u8 = 0xD0;
#[cfg(test)]
pub const BATTERY_LIMIT_100_RAW: u8 = 0xE4;

pub const REG_DEVICE_CTRL: u8 = 0x2E;
pub const DEVICE_WEBCAM_BIT: u8 = 0x02;
pub const DEVICE_PANEL_OD_BIT: u8 = 0x10;
pub const REG_DEVICE_SUPPORT: u8 = 0x2F;
pub const DEVICE_SUPPORT_WEBCAM_BIT: u8 = 0x02;

pub const REG_POWER_STATUS: u8 = 0x30;
pub const POWER_AC_ONLINE_BIT: u8 = 0x01;
pub const REG_BAT_DESIGN_CAP_LO: u8 = 0x38;
pub const REG_BAT_DESIGN_VOLT_LO: u8 = 0x3A;
pub const REG_BAT_SOC: u8 = 0x42;
pub const REG_BAT_REM_CAP_LO: u8 = 0x44;
pub const REG_BAT_CURRENT_LO: u8 = 0x46;
pub const REG_BAT_FULL_CAP_LO: u8 = 0x48;
pub const REG_BAT_VOLTAGE_LO: u8 = 0x4A;
pub const REG_BAT_TEMP_LO: u8 = 0x4C;

pub const THERMAL_GUARD_CPU_C: u8 = 92;
pub const THERMAL_GUARD_GPU_C: u8 = 86;
pub const THERMAL_MIN_HIGH_SPEED: u8 = 65;

pub const FACTORY_CPU_TEMPS: [u8; 7] = [10, 52, 59, 66, 73, 79, 85];
pub const FACTORY_CPU_SPEEDS: [u8; 7] = [40, 45, 50, 55, 65, 70, 80];
pub const FACTORY_GPU_TEMPS: [u8; 7] = [45, 52, 59, 66, 73, 79, 85];
pub const FACTORY_GPU_SPEEDS: [u8; 7] = [0, 45, 50, 55, 65, 70, 80];

pub const fn is_forbidden_g2(offset: u8) -> bool {
    matches!(offset, 0xD2 | 0xD4 | 0xD7)
}

pub const fn is_write_allowed(offset: u8) -> bool {
    matches!(
        offset,
        0x2E | 0x69..=0x6F | 0x72..=0x78 | 0x81..=0x87 | 0x8A..=0x90 | 0x98 | 0xBF | 0xEF | 0xF2 | 0xF3 | 0xF4
    )
}

pub fn decode_rpm(hi: u8, lo: u8) -> u32 {
    let raw = u16::from_be_bytes([hi, lo]);
    if raw == 0 {
        return 0;
    }
    (FAN_RPM_DIVISOR / raw as f64).round() as u32
}

pub fn decode_fw_version(dump: &[u8; EC_MMIO_SIZE]) -> String {
    let slice = &dump[EC_FW_OFFSET_START..=EC_FW_OFFSET_END];
    let bytes: Vec<u8> = slice
        .iter()
        .copied()
        .take_while(|&b| (0x20..=0x7E).contains(&b))
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

pub fn fw_signature_matches(fw: &str) -> bool {
    fw.as_bytes().starts_with(EC_FW_PREFIX)
}

pub fn read_u16_le(dump: &[u8; EC_MMIO_SIZE], offset: usize) -> u16 {
    u16::from_le_bytes([dump[offset], dump[offset + 1]])
}

pub fn read_i16_le(dump: &[u8; EC_MMIO_SIZE], offset: usize) -> i16 {
    i16::from_le_bytes([dump[offset], dump[offset + 1]])
}

pub fn decode_battery_temp_c(deci_kelvin: u16) -> f32 {
    if deci_kelvin == 0 {
        return 0.0;
    }
    (deci_kelvin as f32 / 10.0) - 273.15
}

pub fn decode_battery_telemetry(dump: &[u8; EC_MMIO_SIZE]) -> BatteryTelemetry {
    let ac_online = (dump[REG_POWER_STATUS as usize] & POWER_AC_ONLINE_BIT) != 0;
    let design_mah = read_u16_le(dump, REG_BAT_DESIGN_CAP_LO as usize);
    let design_voltage_mv = read_u16_le(dump, REG_BAT_DESIGN_VOLT_LO as usize);
    let soc_pct = dump[REG_BAT_SOC as usize];
    let remaining_mah = read_u16_le(dump, REG_BAT_REM_CAP_LO as usize);
    let current_ma = read_i16_le(dump, REG_BAT_CURRENT_LO as usize);
    let full_charge_mah = read_u16_le(dump, REG_BAT_FULL_CAP_LO as usize);
    let voltage_mv = read_u16_le(dump, REG_BAT_VOLTAGE_LO as usize);
    let temp_dk = read_u16_le(dump, REG_BAT_TEMP_LO as usize);
    let charge_limit_pct = dump[REG_BATTERY_LIMIT as usize] & !BATTERY_LIMIT_FLAG_BIT;

    let power_watts = (voltage_mv as f32 / 1000.0) * (current_ma.unsigned_abs() as f32 / 1000.0);
    let health_pct = if design_mah > 0 {
        (full_charge_mah as f32 / design_mah as f32) * 100.0
    } else {
        0.0
    };

    BatteryTelemetry {
        ac_online,
        soc_pct,
        voltage_mv,
        current_ma,
        power_watts,
        design_mah,
        full_charge_mah,
        remaining_mah,
        design_voltage_mv,
        health_pct,
        temp_c: decode_battery_temp_c(temp_dk),
        charge_limit_pct,
        is_charging: ac_online && current_ma > 0,
    }
}

#[cfg(test)]
pub fn encode_fan_mode(current: u8, mode: FanMode) -> u8 {
    match mode {
        FanMode::Auto => current & FAN_MODE_AUTO_CLEAR_MASK,
        FanMode::Silent => (current & FAN_MODE_SILENT_KEEP_MASK) | FAN_MODE_SILENT_SET_BIT,
        FanMode::Advanced => (current & FAN_MODE_AUTO_CLEAR_MASK) | FAN_MODE_ADVANCED_SET_BIT,
        FanMode::CoolerBoost => current,
    }
}

pub fn decode_fan_mode(fan_mode_raw: u8, cooler_boost: bool) -> FanMode {
    if cooler_boost {
        FanMode::CoolerBoost
    } else if (fan_mode_raw & FAN_MODE_ADVANCED_SET_BIT) != 0 {
        FanMode::Advanced
    } else if (fan_mode_raw & FAN_MODE_SILENT_SET_BIT) != 0 {
        FanMode::Silent
    } else {
        FanMode::Auto
    }
}

#[cfg(test)]
pub fn encode_kb_backlight(current: u8, level: u8) -> u8 {
    (current & !KB_BACKLIGHT_MASK) | (level.min(3) & KB_BACKLIGHT_MASK)
}

#[cfg(test)]
pub fn encode_battery_limit(current: u8, pct: u8) -> u8 {
    (current & BATTERY_LIMIT_FLAG_BIT) | pct.clamp(BATTERY_LIMIT_MIN_PCT, BATTERY_LIMIT_MAX_PCT)
}

pub fn decode_scenario(shift_raw: u8, fan_mode: FanMode) -> Scenario {
    match shift_raw {
        SHIFT_EXTREME => Scenario::Extreme,
        SHIFT_ECO => Scenario::SuperBattery,
        SHIFT_COMFORT => Scenario::User,
        SHIFT_BALANCED => {
            if fan_mode == FanMode::Silent {
                Scenario::Silent
            } else {
                Scenario::Balanced
            }
        }
        _ => Scenario::Balanced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CurvePoints;

    #[test]
    fn winio_phys_struct_size_matches_driver() {
        assert_eq!(std::mem::size_of::<WinIoPhysStruct>(), 0x28);
    }

    #[test]
    fn rpm_decode_handles_zero_and_typical_values() {
        assert_eq!(decode_rpm(0x00, 0x00), 0);
        assert_eq!(decode_rpm(0x00, 0xA0), 3000);
        assert_eq!(decode_rpm(0x00, 0x60), 5000);
        assert_eq!(decode_rpm(0x00, 0x50), 6000);
    }

    #[test]
    fn battery_conversions_match_spec() {
        let mut dump = [0u8; EC_MMIO_SIZE];
        dump[REG_POWER_STATUS as usize] = 0x01;
        dump[REG_BAT_DESIGN_CAP_LO as usize..=REG_BAT_DESIGN_CAP_LO as usize + 1]
            .copy_from_slice(&4600u16.to_le_bytes());
        dump[REG_BAT_DESIGN_VOLT_LO as usize..=REG_BAT_DESIGN_VOLT_LO as usize + 1]
            .copy_from_slice(&11400u16.to_le_bytes());
        dump[REG_BAT_SOC as usize] = 79;
        dump[REG_BAT_REM_CAP_LO as usize..=REG_BAT_REM_CAP_LO as usize + 1]
            .copy_from_slice(&3160u16.to_le_bytes());
        dump[REG_BAT_CURRENT_LO as usize..=REG_BAT_CURRENT_LO as usize + 1]
            .copy_from_slice(&1250i16.to_le_bytes());
        dump[REG_BAT_FULL_CAP_LO as usize..=REG_BAT_FULL_CAP_LO as usize + 1]
            .copy_from_slice(&4000u16.to_le_bytes());
        dump[REG_BAT_VOLTAGE_LO as usize..=REG_BAT_VOLTAGE_LO as usize + 1]
            .copy_from_slice(&12000u16.to_le_bytes());
        dump[REG_BAT_TEMP_LO as usize..=REG_BAT_TEMP_LO as usize + 1]
            .copy_from_slice(&3032u16.to_le_bytes());
        dump[REG_BATTERY_LIMIT as usize] = BATTERY_LIMIT_80_RAW;

        let bat = decode_battery_telemetry(&dump);
        assert!(bat.ac_online);
        assert!(bat.is_charging);
        assert_eq!(bat.soc_pct, 79);
        assert_eq!(bat.charge_limit_pct, 80);
        assert!((bat.power_watts - 15.0).abs() < 0.01);
        assert!((bat.health_pct - (4000.0 / 4600.0 * 100.0)).abs() < 0.05);
        assert!((bat.temp_c - 30.05).abs() < 0.05);
        assert_eq!(decode_battery_temp_c(0), 0.0);
    }

    #[test]
    fn g1_fan_mode_and_battery_limit_encodings_match_live_values() {
        assert_eq!(encode_fan_mode(0x8D, FanMode::Auto), 0x0D);
        assert_eq!(encode_fan_mode(0x0D, FanMode::Silent), 0x1D);
        assert_eq!(encode_fan_mode(0x1D, FanMode::Advanced), 0x8D);
        assert_eq!(decode_fan_mode(0x0D, false), FanMode::Auto);
        assert_eq!(decode_fan_mode(0x1D, false), FanMode::Silent);
        assert_eq!(decode_fan_mode(0x8D, false), FanMode::Advanced);
        assert_eq!(decode_fan_mode(0x0D, true), FanMode::CoolerBoost);

        assert_eq!(encode_battery_limit(0xE4, 60), BATTERY_LIMIT_60_RAW);
        assert_eq!(encode_battery_limit(0xBC, 80), BATTERY_LIMIT_80_RAW);
        assert_eq!(encode_battery_limit(0xD0, 100), BATTERY_LIMIT_100_RAW);
        assert_eq!(encode_battery_limit(0x80, 10), 0x80 | 50);

        assert_eq!(encode_kb_backlight(0x83, 0), 0x80);
        assert_eq!(encode_kb_backlight(0x80, 2), 0x82);
        assert_eq!(encode_kb_backlight(0x81, 9), 0x83);
    }

    #[test]
    fn fw_decoder_and_signature_check() {
        let mut dump = [0u8; EC_MMIO_SIZE];
        let fw = b"17FKEMS1.10A0916";
        dump[EC_FW_OFFSET_START..EC_FW_OFFSET_START + fw.len()].copy_from_slice(fw);
        let decoded = decode_fw_version(&dump);
        assert_eq!(decoded, "17FKEMS1.10A0916");
        assert!(fw_signature_matches(&decoded));
        assert!(!fw_signature_matches("16JFEMS1.100"));
    }

    #[test]
    fn curve_validation_and_monotonic_enforcement() {
        assert!(CurvePoints::factory_cpu().validate().is_ok());
        assert!(CurvePoints::factory_gpu().validate().is_ok());

        let mut bad = CurvePoints {
            temps: [50, 40, 60, 110, 70, 80, 85],
            speeds: [30, 20, 50, 45, 105, 70, 80],
        };
        assert!(bad.validate().is_err());

        bad.enforce_monotonic();
        assert_eq!(bad.temps, [50, 50, 60, 100, 100, 100, 100]);
        assert_eq!(bad.speeds, [30, 30, 50, 50, 100, 100, 100]);
        assert!(bad.validate().is_ok());
    }
}
