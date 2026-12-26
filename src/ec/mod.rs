pub mod registers;
pub mod safety;
pub mod winio;
pub mod wmi;

use std::collections::HashMap;

use chrono::Local;

use crate::ec::registers::{
    decode_fw_version, fw_signature_matches, EC_FW_OFFSET_END, EC_FW_OFFSET_START, EC_MMIO_SIZE,
    REG_CPU_TEMP, REG_GPU_TEMP,
};
use crate::ec::safety::SafetyGuard;
use crate::ec::winio::WinIoBackend;
use crate::ec::wmi::{WmiComBackend, WmiPipeBackend};
use crate::model::{AuditEntry, BackendKind, ControllerError, Result};

pub trait EcBackend: Send {
    fn kind(&self) -> BackendKind;
    fn supports_offset(&self, offset: u8) -> bool;
    fn read_byte(&mut self, offset: u8) -> Result<u8>;
    fn write_byte(&mut self, offset: u8, value: u8) -> Result<()>;
    /// Returns `(ec_bytes, has_full_dump)`.
    fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)>;
}

pub struct HybridEc {
    backend: Box<dyn EcBackend>,
    dry_run: bool,
    shadow: HashMap<u8, u8>,
    safety: SafetyGuard,
}

impl HybridEc {
    pub fn open(dry_run: bool) -> Result<Self> {
        let mut errors = Vec::with_capacity(3);

        let backend: Box<dyn EcBackend> = match WinIoBackend::open() {
            Ok(winio) => Box::new(winio),
            Err(err) => {
                errors.push(format!("WINIO: {err}"));
                match WmiPipeBackend::open() {
                    Ok(pipe) => Box::new(pipe),
                    Err(pipe_err) => {
                        errors.push(format!("WMI Pipe: {pipe_err}"));
                        match WmiComBackend::open() {
                            Ok(com) => Box::new(com),
                            Err(com_err) => {
                                errors.push(format!("WMI COM: {com_err}"));
                                return Err(ControllerError::BackendUnavailable(
                                    errors.join(" | "),
                                ));
                            }
                        }
                    }
                }
            }
        };

        Self::from_backend(backend, dry_run)
    }

    pub fn from_backend(mut backend: Box<dyn EcBackend>, dry_run: bool) -> Result<Self> {
        let mut fw_buf = [0u8; EC_MMIO_SIZE];
        for offset in EC_FW_OFFSET_START..=EC_FW_OFFSET_END {
            fw_buf[offset] = backend.read_byte(offset as u8)?;
        }
        let fw_version = decode_fw_version(&fw_buf);
        let signature_ok = fw_signature_matches(&fw_version);
        let safety = SafetyGuard::new(fw_version, signature_ok);

        Ok(Self {
            backend,
            dry_run,
            shadow: HashMap::new(),
            safety,
        })
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    pub fn backend_kind(&self) -> BackendKind {
        let base = self.backend.kind();
        if !self.dry_run {
            return base;
        }
        match base {
            BackendKind::WinIo | BackendKind::DryRunWinIo => BackendKind::DryRunWinIo,
            BackendKind::WmiPipe | BackendKind::WmiCom | BackendKind::DryRunWmi => {
                BackendKind::DryRunWmi
            }
            BackendKind::DryRunSnapshot => BackendKind::DryRunSnapshot,
        }
    }

    pub fn supports_offset(&self, offset: u8) -> bool {
        self.backend.supports_offset(offset)
    }

    pub fn ec_fw_version(&self) -> &str {
        self.safety.ec_fw_version()
    }

    pub fn signature_ok(&self) -> bool {
        self.safety.signature_ok()
    }

    pub fn read_byte(&mut self, offset: u8) -> Result<u8> {
        if self.dry_run {
            if let Some(&shadow_val) = self.shadow.get(&offset) {
                return Ok(shadow_val);
            }
        }
        self.backend.read_byte(offset)
    }

    pub fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)> {
        let (mut dump, has_full) = self.backend.read_dump()?;
        if self.dry_run {
            for (&offset, &val) in &self.shadow {
                dump[offset as usize] = val;
            }
        }
        Ok((dump, has_full))
    }

    pub fn write_byte_checked(&mut self, offset: u8, value: u8, note: &str) -> Result<()> {
        if !self.supports_offset(offset) {
            let err = ControllerError::Unsupported(format!(
                "Backend {} does not expose EC offset 0x{offset:02X}",
                self.backend_kind().label()
            ));
            self.record_audit(offset, 0, value, "UNSUPPORTED", note);
            return Err(err);
        }

        let old_val = self.read_byte(offset)?;
        let cpu_temp = self.read_byte(REG_CPU_TEMP)?;
        let gpu_temp = self.read_byte(REG_GPU_TEMP)?;

        if let Err(err) = self
            .safety
            .check_write(offset, value, Some(cpu_temp), Some(gpu_temp))
        {
            self.record_audit(offset, old_val, value, "BLOCKED", &format!("{note} ({err})"));
            return Err(err);
        }

        if self.dry_run {
            self.shadow.insert(offset, value);
            self.safety.record_write_time(offset);
            self.record_audit(offset, old_val, value, "DRY-RUN", note);
            return Ok(());
        }

        if let Err(err) = self.backend.write_byte(offset, value) {
            self.record_audit(offset, old_val, value, "ERROR", &format!("{note} ({err})"));
            return Err(err);
        }
        self.safety.record_write_time(offset);

        let actual = self.backend.read_byte(offset)?;
        if actual != value {
            self.record_audit(
                offset,
                old_val,
                actual,
                "MISMATCH",
                &format!("{note} (expected 0x{value:02X})"),
            );
            return Err(ControllerError::ReadbackMismatch {
                offset,
                expected: value,
                actual,
            });
        }

        self.record_audit(offset, old_val, value, "OK", note);
        Ok(())
    }

    pub fn update_bits_checked(
        &mut self,
        offset: u8,
        clear_mask: u8,
        set_mask: u8,
        note: &str,
    ) -> Result<u8> {
        let current = self.read_byte(offset)?;
        let next = (current & !clear_mask) | set_mask;
        self.write_byte_checked(offset, next, note)?;
        Ok(next)
    }

    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.safety.audit_log()
    }

    pub fn safety_summary(&self) -> String {
        self.safety.summary()
    }

    pub fn check_cooler_boost_off_safe(&mut self) -> Result<()> {
        let cpu_temp = self.read_byte(REG_CPU_TEMP)?;
        let gpu_temp = self.read_byte(REG_GPU_TEMP)?;
        self.safety
            .check_cooler_boost_off_safe(Some(cpu_temp), Some(gpu_temp))
    }

    pub fn check_curve_safe(
        &mut self,
        temps: &[u8; 7],
        speeds: &[u8; 7],
        is_cpu: bool,
    ) -> Result<()> {
        let temp_reg = if is_cpu { REG_CPU_TEMP } else { REG_GPU_TEMP };
        let current_temp = self.read_byte(temp_reg)?;
        self.safety
            .check_curve_safe(temps, speeds, is_cpu, Some(current_temp))
    }

    fn record_audit(&mut self, offset: u8, old_val: u8, new_val: u8, status: &str, note: &str) {
        self.safety.push_audit(AuditEntry {
            timestamp: Local::now().format("%H:%M:%S%.3f").to_string(),
            backend: self.backend_kind().label().to_string(),
            offset,
            old_val,
            new_val,
            status: status.to_string(),
            note: note.to_string(),
        });
    }
}
