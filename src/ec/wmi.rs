use std::ffi::c_void;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::core::{w, BSTR, IUnknown, PCSTR, PCWSTR, VARIANT};
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, RPC_E_TOO_LATE, S_FALSE, S_OK};
use windows::Win32::Security::PSECURITY_DESCRIPTOR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize,
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Pipes::CallNamedPipeA;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_UPDATE_ONLY, WBEM_GENERIC_FLAG_TYPE,
};

use crate::ec::registers::{is_forbidden_g2, is_write_allowed, EC_FW_OFFSET_START, EC_MMIO_SIZE};
use crate::ec::EcBackend;
use crate::model::{BackendKind, ControllerError, Result};

const WMI_PIPE_NAME: &[u8] = b"\\\\.\\pipe\\simple\0";
const PIPE_REQ_LEN: usize = 260;
const PIPE_RESP_LEN: usize = 360;
const PIPE_TIMEOUT_MS: u32 = 1000;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const WBEM_E_ACCESS_DENIED: i32 = 0x8004_1003_u32 as i32;

#[derive(Clone, Copy)]
struct WmiEntry {
    offset: u8,
    class_name: &'static str,
    property: &'static str,
    instance: u8,
}

const DSDT_MAP: &[WmiEntry] = &[
    // MSI_CPU: 0:0x33, 1:0x68, 2:0x71, 3:0x70, 4..=10:0x69..=0x6F, 11..=18:0x72..=0x79
    WmiEntry { offset: 0x33, class_name: "MSI_CPU", property: "CPU", instance: 0 },
    WmiEntry { offset: 0x68, class_name: "MSI_CPU", property: "CPU", instance: 1 },
    WmiEntry { offset: 0x71, class_name: "MSI_CPU", property: "CPU", instance: 2 },
    WmiEntry { offset: 0x70, class_name: "MSI_CPU", property: "CPU", instance: 3 },
    WmiEntry { offset: 0x69, class_name: "MSI_CPU", property: "CPU", instance: 4 },
    WmiEntry { offset: 0x6A, class_name: "MSI_CPU", property: "CPU", instance: 5 },
    WmiEntry { offset: 0x6B, class_name: "MSI_CPU", property: "CPU", instance: 6 },
    WmiEntry { offset: 0x6C, class_name: "MSI_CPU", property: "CPU", instance: 7 },
    WmiEntry { offset: 0x6D, class_name: "MSI_CPU", property: "CPU", instance: 8 },
    WmiEntry { offset: 0x6E, class_name: "MSI_CPU", property: "CPU", instance: 9 },
    WmiEntry { offset: 0x6F, class_name: "MSI_CPU", property: "CPU", instance: 10 },
    WmiEntry { offset: 0x72, class_name: "MSI_CPU", property: "CPU", instance: 11 },
    WmiEntry { offset: 0x73, class_name: "MSI_CPU", property: "CPU", instance: 12 },
    WmiEntry { offset: 0x74, class_name: "MSI_CPU", property: "CPU", instance: 13 },
    WmiEntry { offset: 0x75, class_name: "MSI_CPU", property: "CPU", instance: 14 },
    WmiEntry { offset: 0x76, class_name: "MSI_CPU", property: "CPU", instance: 15 },
    WmiEntry { offset: 0x77, class_name: "MSI_CPU", property: "CPU", instance: 16 },
    WmiEntry { offset: 0x78, class_name: "MSI_CPU", property: "CPU", instance: 17 },
    WmiEntry { offset: 0x79, class_name: "MSI_CPU", property: "CPU", instance: 18 },
    // MSI_VGA: 0:0x33 (duplicate skipped on lookup), 1:0x80, 2:0x89, 3:0x88, 4..=10:0x81..=0x87, 11..=17:0x8A..=0x90
    WmiEntry { offset: 0x33, class_name: "MSI_VGA", property: "VGA", instance: 0 },
    WmiEntry { offset: 0x80, class_name: "MSI_VGA", property: "VGA", instance: 1 },
    WmiEntry { offset: 0x89, class_name: "MSI_VGA", property: "VGA", instance: 2 },
    WmiEntry { offset: 0x88, class_name: "MSI_VGA", property: "VGA", instance: 3 },
    WmiEntry { offset: 0x81, class_name: "MSI_VGA", property: "VGA", instance: 4 },
    WmiEntry { offset: 0x82, class_name: "MSI_VGA", property: "VGA", instance: 5 },
    WmiEntry { offset: 0x83, class_name: "MSI_VGA", property: "VGA", instance: 6 },
    WmiEntry { offset: 0x84, class_name: "MSI_VGA", property: "VGA", instance: 7 },
    WmiEntry { offset: 0x85, class_name: "MSI_VGA", property: "VGA", instance: 8 },
    WmiEntry { offset: 0x86, class_name: "MSI_VGA", property: "VGA", instance: 9 },
    WmiEntry { offset: 0x87, class_name: "MSI_VGA", property: "VGA", instance: 10 },
    WmiEntry { offset: 0x8A, class_name: "MSI_VGA", property: "VGA", instance: 11 },
    WmiEntry { offset: 0x8B, class_name: "MSI_VGA", property: "VGA", instance: 12 },
    WmiEntry { offset: 0x8C, class_name: "MSI_VGA", property: "VGA", instance: 13 },
    WmiEntry { offset: 0x8D, class_name: "MSI_VGA", property: "VGA", instance: 14 },
    WmiEntry { offset: 0x8E, class_name: "MSI_VGA", property: "VGA", instance: 15 },
    WmiEntry { offset: 0x8F, class_name: "MSI_VGA", property: "VGA", instance: 16 },
    WmiEntry { offset: 0x90, class_name: "MSI_VGA", property: "VGA", instance: 17 },
    // MSI_System: 2:0xE7, 3:0xF0, 4:0xF1, 5:0xFE, 6:0xFF, 7..=18:0xF2..=0xFD, 19:0xE0, 20:0xE3
    WmiEntry { offset: 0xE7, class_name: "MSI_System", property: "System", instance: 2 },
    WmiEntry { offset: 0xF0, class_name: "MSI_System", property: "System", instance: 3 },
    WmiEntry { offset: 0xF1, class_name: "MSI_System", property: "System", instance: 4 },
    WmiEntry { offset: 0xFE, class_name: "MSI_System", property: "System", instance: 5 },
    WmiEntry { offset: 0xFF, class_name: "MSI_System", property: "System", instance: 6 },
    WmiEntry { offset: 0xF2, class_name: "MSI_System", property: "System", instance: 7 },
    WmiEntry { offset: 0xF3, class_name: "MSI_System", property: "System", instance: 8 },
    WmiEntry { offset: 0xF4, class_name: "MSI_System", property: "System", instance: 9 },
    WmiEntry { offset: 0xF5, class_name: "MSI_System", property: "System", instance: 10 },
    WmiEntry { offset: 0xF6, class_name: "MSI_System", property: "System", instance: 11 },
    WmiEntry { offset: 0xF7, class_name: "MSI_System", property: "System", instance: 12 },
    WmiEntry { offset: 0xF8, class_name: "MSI_System", property: "System", instance: 13 },
    WmiEntry { offset: 0xF9, class_name: "MSI_System", property: "System", instance: 14 },
    WmiEntry { offset: 0xFA, class_name: "MSI_System", property: "System", instance: 15 },
    WmiEntry { offset: 0xFB, class_name: "MSI_System", property: "System", instance: 16 },
    WmiEntry { offset: 0xFC, class_name: "MSI_System", property: "System", instance: 17 },
    WmiEntry { offset: 0xFD, class_name: "MSI_System", property: "System", instance: 18 },
    WmiEntry { offset: 0xE0, class_name: "MSI_System", property: "System", instance: 19 },
    WmiEntry { offset: 0xE3, class_name: "MSI_System", property: "System", instance: 20 },
    // MSI_AP: 0:0xCF, 1:0xCE, 2:0xCD, 3:0xCC, 4:0xCB, 5:0xCA, 6:0xC9, 7:0xC8
    WmiEntry { offset: 0xCF, class_name: "MSI_AP", property: "AP", instance: 0 },
    WmiEntry { offset: 0xCE, class_name: "MSI_AP", property: "AP", instance: 1 },
    WmiEntry { offset: 0xCD, class_name: "MSI_AP", property: "AP", instance: 2 },
    WmiEntry { offset: 0xCC, class_name: "MSI_AP", property: "AP", instance: 3 },
    WmiEntry { offset: 0xCB, class_name: "MSI_AP", property: "AP", instance: 4 },
    WmiEntry { offset: 0xCA, class_name: "MSI_AP", property: "AP", instance: 5 },
    WmiEntry { offset: 0xC9, class_name: "MSI_AP", property: "AP", instance: 6 },
    WmiEntry { offset: 0xC8, class_name: "MSI_AP", property: "AP", instance: 7 },
    // MSI_Device: 0:0x2E, 1:0x2F, 2:0x2B, 3:0x2C
    WmiEntry { offset: 0x2E, class_name: "MSI_Device", property: "Device", instance: 0 },
    WmiEntry { offset: 0x2F, class_name: "MSI_Device", property: "Device", instance: 1 },
    WmiEntry { offset: 0x2B, class_name: "MSI_Device", property: "Device", instance: 2 },
    WmiEntry { offset: 0x2C, class_name: "MSI_Device", property: "Device", instance: 3 },
    // MSI_Software: 6..=33:0xA0..=0xBB
    WmiEntry { offset: 0xA0, class_name: "MSI_Software", property: "Software", instance: 6 },
    WmiEntry { offset: 0xA1, class_name: "MSI_Software", property: "Software", instance: 7 },
    WmiEntry { offset: 0xA2, class_name: "MSI_Software", property: "Software", instance: 8 },
    WmiEntry { offset: 0xA3, class_name: "MSI_Software", property: "Software", instance: 9 },
    WmiEntry { offset: 0xA4, class_name: "MSI_Software", property: "Software", instance: 10 },
    WmiEntry { offset: 0xA5, class_name: "MSI_Software", property: "Software", instance: 11 },
    WmiEntry { offset: 0xA6, class_name: "MSI_Software", property: "Software", instance: 12 },
    WmiEntry { offset: 0xA7, class_name: "MSI_Software", property: "Software", instance: 13 },
    WmiEntry { offset: 0xA8, class_name: "MSI_Software", property: "Software", instance: 14 },
    WmiEntry { offset: 0xA9, class_name: "MSI_Software", property: "Software", instance: 15 },
    WmiEntry { offset: 0xAA, class_name: "MSI_Software", property: "Software", instance: 16 },
    WmiEntry { offset: 0xAB, class_name: "MSI_Software", property: "Software", instance: 17 },
    WmiEntry { offset: 0xAC, class_name: "MSI_Software", property: "Software", instance: 18 },
    WmiEntry { offset: 0xAD, class_name: "MSI_Software", property: "Software", instance: 19 },
    WmiEntry { offset: 0xAE, class_name: "MSI_Software", property: "Software", instance: 20 },
    WmiEntry { offset: 0xAF, class_name: "MSI_Software", property: "Software", instance: 21 },
    WmiEntry { offset: 0xB0, class_name: "MSI_Software", property: "Software", instance: 22 },
    WmiEntry { offset: 0xB1, class_name: "MSI_Software", property: "Software", instance: 23 },
    WmiEntry { offset: 0xB2, class_name: "MSI_Software", property: "Software", instance: 24 },
    WmiEntry { offset: 0xB3, class_name: "MSI_Software", property: "Software", instance: 25 },
    WmiEntry { offset: 0xB4, class_name: "MSI_Software", property: "Software", instance: 26 },
    WmiEntry { offset: 0xB5, class_name: "MSI_Software", property: "Software", instance: 27 },
    WmiEntry { offset: 0xB6, class_name: "MSI_Software", property: "Software", instance: 28 },
    WmiEntry { offset: 0xB7, class_name: "MSI_Software", property: "Software", instance: 29 },
    WmiEntry { offset: 0xB8, class_name: "MSI_Software", property: "Software", instance: 30 },
    WmiEntry { offset: 0xB9, class_name: "MSI_Software", property: "Software", instance: 31 },
    WmiEntry { offset: 0xBA, class_name: "MSI_Software", property: "Software", instance: 32 },
    WmiEntry { offset: 0xBB, class_name: "MSI_Software", property: "Software", instance: 33 },
];

fn lookup_offset(offset: u8) -> Option<WmiEntry> {
    DSDT_MAP.iter().copied().find(|entry| entry.offset == offset)
}

fn property_wide(property: &str) -> PCWSTR {
    match property {
        "CPU" => w!("CPU"),
        "VGA" => w!("VGA"),
        "System" => w!("System"),
        "AP" => w!("AP"),
        "Device" => w!("Device"),
        "Software" => w!("Software"),
        _ => w!(""),
    }
}

fn is_access_denied_text(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    upper.contains("ACCESS_DENIED") || upper.contains("0X80041003")
}

fn pipe_transact(command: &str) -> Result<String> {
    let bytes = command.as_bytes();
    if bytes.len() >= PIPE_REQ_LEN {
        return Err(ControllerError::Io(format!(
            "WMI pipe command exceeds {PIPE_REQ_LEN} bytes"
        )));
    }

    let mut req = [0u8; PIPE_REQ_LEN];
    req[..bytes.len()].copy_from_slice(bytes);

    let mut resp = [0u8; PIPE_RESP_LEN];
    let mut bytes_read: u32 = 0;

    unsafe {
        CallNamedPipeA(
            PCSTR::from_raw(WMI_PIPE_NAME.as_ptr()),
            Some(req.as_ptr() as *const c_void),
            PIPE_REQ_LEN as u32,
            Some(resp.as_mut_ptr() as *mut c_void),
            PIPE_RESP_LEN as u32,
            &mut bytes_read,
            PIPE_TIMEOUT_MS,
        )
        .map_err(|err| ControllerError::BackendUnavailable(format!(r"\\.\pipe\simple: {err}")))?;
    }

    // MSIService leaves uninitialized stack bytes after the first NUL terminator.
    let valid_len = (bytes_read as usize).min(PIPE_RESP_LEN);
    let end = resp[..valid_len]
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(valid_len);
    Ok(String::from_utf8_lossy(&resp[..end]).trim().to_string())
}

pub struct WmiPipeBackend;

impl WmiPipeBackend {
    pub fn open() -> Result<Self> {
        let mut backend = Self;
        // Read-only probe against EC firmware prefix byte 0xA0 (MSI_Software[6]).
        backend.read_byte(EC_FW_OFFSET_START as u8)?;
        Ok(backend)
    }
}

impl EcBackend for WmiPipeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::WmiPipe
    }

    fn supports_offset(&self, offset: u8) -> bool {
        lookup_offset(offset).is_some()
    }

    fn read_byte(&mut self, offset: u8) -> Result<u8> {
        let entry = lookup_offset(offset).ok_or_else(|| {
            ControllerError::Unsupported(format!(
                "EC offset 0x{offset:02X} is not mapped by Bravo 17 DSDT WMI v1"
            ))
        })?;
        let cmd = format!(
            "root\\WMI:Q:{}:{}:{}",
            entry.class_name, entry.property, entry.instance
        );
        let reply = pipe_transact(&cmd)?;
        reply.parse::<u8>().map_err(|_| {
            if is_access_denied_text(&reply) {
                ControllerError::PermissionDenied(format!(
                    "WMI pipe access denied for 0x{offset:02X}: {reply}"
                ))
            } else {
                ControllerError::Io(format!(
                    "WMI pipe query failed for 0x{offset:02X}: '{reply}'"
                ))
            }
        })
    }

    fn write_byte(&mut self, offset: u8, value: u8) -> Result<()> {
        if is_forbidden_g2(offset) || !is_write_allowed(offset) {
            return Err(ControllerError::DisallowedRegister(offset));
        }
        let entry = lookup_offset(offset).ok_or_else(|| {
            ControllerError::Unsupported(format!(
                "EC offset 0x{offset:02X} is not mapped by Bravo 17 DSDT WMI v1"
            ))
        })?;
        let cmd = format!(
            "root\\WMI:S:{}:{}:{}:{value}",
            entry.class_name, entry.property, entry.instance
        );
        let reply = pipe_transact(&cmd)?;
        if reply.parse::<u8>().ok() == Some(value) {
            return Ok(());
        }
        if is_access_denied_text(&reply) {
            Err(ControllerError::PermissionDenied(format!(
                "WMI pipe write denied for 0x{offset:02X}: {reply}"
            )))
        } else {
            Err(ControllerError::Io(format!(
                "WMI pipe write failed for 0x{offset:02X}={value}: '{reply}'"
            )))
        }
    }

    fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)> {
        let mut dump = [0u8; EC_MMIO_SIZE];
        let mut seen = [false; EC_MMIO_SIZE];
        for entry in DSDT_MAP {
            if seen[entry.offset as usize] {
                continue;
            }
            let val = self.read_byte(entry.offset)?;
            dump[entry.offset as usize] = val;
            seen[entry.offset as usize] = true;
        }
        Ok((dump, false))
    }
}

enum WmiCommand {
    Read(u8),
    Write(u8, u8),
    ReadDump,
}

enum WmiReply {
    Byte(Result<u8>),
    Unit(Result<()>),
    Dump(Result<([u8; EC_MMIO_SIZE], bool)>),
}

struct ComGuard {
    should_uninit: bool,
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn map_wmi_err(context: &str, err: windows::core::Error) -> ControllerError {
    if err.code().0 == WBEM_E_ACCESS_DENIED {
        ControllerError::PermissionDenied(format!("{context}: {err}"))
    } else {
        ControllerError::Io(format!("{context}: {err}"))
    }
}

fn wmi_com_connect() -> Result<(ComGuard, IWbemServices)> {
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
        return Err(ControllerError::BackendUnavailable(format!(
            "CoInitializeEx failed: 0x{:08X}",
            hr.0 as u32
        )));
    }
    let guard = ComGuard {
        should_uninit: hr == S_OK || hr == S_FALSE,
    };

    if let Err(err) = unsafe {
        CoInitializeSecurity(
            PSECURITY_DESCRIPTOR::default(),
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        )
    } {
        if err.code() != RPC_E_TOO_LATE {
            return Err(ControllerError::BackendUnavailable(format!(
                "CoInitializeSecurity failed: {err}"
            )));
        }
    }

    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None::<&IUnknown>, CLSCTX_INPROC_SERVER) }.map_err(
            |err| {
                ControllerError::BackendUnavailable(format!("CoCreateInstance(WbemLocator): {err}"))
            },
        )?;

    let services = unsafe {
        locator.ConnectServer(
            &BSTR::from("root\\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None::<&IWbemContext>,
        )
    }
    .map_err(|err| {
        ControllerError::BackendUnavailable(format!("ConnectServer(root\\WMI): {err}"))
    })?;

    unsafe {
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .map_err(|err| ControllerError::BackendUnavailable(format!("CoSetProxyBlanket: {err}")))?;

    Ok((guard, services))
}

fn wmi_com_object_path(entry: WmiEntry) -> BSTR {
    BSTR::from(format!(
        "{}.InstanceName='ACPI\\\\PNP0C14\\\\0_{}'",
        entry.class_name, entry.instance
    ))
}

fn wmi_com_read_byte(services: &IWbemServices, offset: u8) -> Result<u8> {
    let entry = lookup_offset(offset).ok_or_else(|| {
        ControllerError::Unsupported(format!(
            "EC offset 0x{offset:02X} is not mapped by Bravo 17 DSDT WMI v1"
        ))
    })?;

    let mut instance: Option<IWbemClassObject> = None;
    unsafe {
        services.GetObject(
            &wmi_com_object_path(entry),
            WBEM_GENERIC_FLAG_TYPE(0),
            None::<&IWbemContext>,
            Some(&mut instance),
            None,
        )
    }
    .map_err(|err| map_wmi_err(&format!("WMI GetObject 0x{offset:02X}"), err))?;

    let obj = instance.ok_or_else(|| {
        ControllerError::Io(format!("WMI GetObject returned null for 0x{offset:02X}"))
    })?;

    let mut val = VARIANT::new();
    unsafe { obj.Get(property_wide(entry.property), 0, &mut val, None, None) }
        .map_err(|err| map_wmi_err(&format!("WMI Get 0x{offset:02X}"), err))?;

    let wide = u32::try_from(&val).map_err(|err| {
        ControllerError::Io(format!("WMI value conversion failed for 0x{offset:02X}: {err}"))
    })?;
    u8::try_from(wide).map_err(|_| {
        ControllerError::Io(format!(
            "WMI value out of byte range for 0x{offset:02X}: {wide}"
        ))
    })
}

fn wmi_com_write_byte(services: &IWbemServices, offset: u8, value: u8) -> Result<()> {
    if is_forbidden_g2(offset) || !is_write_allowed(offset) {
        return Err(ControllerError::DisallowedRegister(offset));
    }
    let entry = lookup_offset(offset).ok_or_else(|| {
        ControllerError::Unsupported(format!(
            "EC offset 0x{offset:02X} is not mapped by Bravo 17 DSDT WMI v1"
        ))
    })?;

    let mut instance: Option<IWbemClassObject> = None;
    unsafe {
        services.GetObject(
            &wmi_com_object_path(entry),
            WBEM_GENERIC_FLAG_TYPE(0),
            None::<&IWbemContext>,
            Some(&mut instance),
            None,
        )
    }
    .map_err(|err| map_wmi_err(&format!("WMI GetObject 0x{offset:02X}"), err))?;

    let obj = instance.ok_or_else(|| {
        ControllerError::Io(format!("WMI GetObject returned null for 0x{offset:02X}"))
    })?;

    let variant = VARIANT::from(value);
    unsafe { obj.Put(property_wide(entry.property), 0, &variant, 0) }
        .map_err(|err| map_wmi_err(&format!("WMI Put 0x{offset:02X}"), err))?;

    unsafe {
        services.PutInstance(
            &obj,
            WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_UPDATE_ONLY.0),
            None::<&IWbemContext>,
            None,
        )
    }
    .map_err(|err| map_wmi_err(&format!("WMI PutInstance 0x{offset:02X}"), err))
}

fn wmi_com_read_dump(services: &IWbemServices) -> Result<([u8; EC_MMIO_SIZE], bool)> {
    let mut dump = [0u8; EC_MMIO_SIZE];
    let mut seen = [false; EC_MMIO_SIZE];
    for entry in DSDT_MAP {
        if seen[entry.offset as usize] {
            continue;
        }
        let val = wmi_com_read_byte(services, entry.offset)?;
        dump[entry.offset as usize] = val;
        seen[entry.offset as usize] = true;
    }
    Ok((dump, false))
}

/// Direct root\WMI COM backend isolated on an MTA worker thread so callers on STA UI threads stay Send-safe.
pub struct WmiComBackend {
    tx: Option<mpsc::SyncSender<(WmiCommand, mpsc::SyncSender<WmiReply>)>>,
    worker: Option<JoinHandle<()>>,
}

impl WmiComBackend {
    pub fn open() -> Result<Self> {
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<(WmiCommand, mpsc::SyncSender<WmiReply>)>(1);

        let worker = thread::Builder::new()
            .name("bravo-wmi-com".to_string())
            .spawn(move || {
                let (_com_guard, services) = match wmi_com_connect() {
                    Ok(pair) => pair,
                    Err(err) => {
                        // Ignore send error if receiver already dropped after timeout/shutdown.
        if let Err(err) = init_tx.send(Err(err)) {
            eprintln!("Failed to deliver WMI COM init error: {err:?}");
        }
                        return;
                    }
                };

                if let Err(err) = wmi_com_read_byte(&services, EC_FW_OFFSET_START as u8) {
                    // Ignore send error if receiver already dropped after timeout/shutdown.
        if let Err(err) = init_tx.send(Err(err)) {
            eprintln!("Failed to deliver WMI COM init error: {err:?}");
        }
                    return;
                }

                if init_tx.send(Ok(())).is_err() {
                    return;
                }

                while let Ok((cmd, reply_tx)) = cmd_rx.recv() {
                    let reply = match cmd {
                        WmiCommand::Read(offset) => {
                            WmiReply::Byte(wmi_com_read_byte(&services, offset))
                        }
                        WmiCommand::Write(offset, value) => {
                            WmiReply::Unit(wmi_com_write_byte(&services, offset, value))
                        }
                        WmiCommand::ReadDump => WmiReply::Dump(wmi_com_read_dump(&services)),
                    };
                    if reply_tx.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|err| {
                ControllerError::System(format!("Failed to spawn WMI COM worker thread: {err}"))
            })?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Some(cmd_tx),
                worker: Some(worker),
            }),
            Ok(Err(err)) => {
                if let Err(join_err) = worker.join() {
                    eprintln!("WMI COM worker thread panicked during init cleanup: {join_err:?}");
                }
                Err(err)
            }
            Err(_) => {
                if let Err(join_err) = worker.join() {
                    eprintln!("WMI COM worker thread panicked before reporting init: {join_err:?}");
                }
                Err(ControllerError::BackendUnavailable(
                    "WMI COM worker terminated during initialization".to_string(),
                ))
            }
        }
    }

    fn send(&self, cmd: WmiCommand) -> Result<WmiReply> {
        let tx = self.tx.as_ref().ok_or_else(|| {
            ControllerError::BackendUnavailable("WMI COM worker channel closed".to_string())
        })?;
        let (reply_tx, reply_rx) = mpsc::sync_channel::<WmiReply>(1);
        tx.send((cmd, reply_tx)).map_err(|_| {
            ControllerError::BackendUnavailable("WMI COM worker channel closed".to_string())
        })?;
        reply_rx.recv().map_err(|_| {
            ControllerError::BackendUnavailable("WMI COM worker disconnected".to_string())
        })
    }
}

impl Drop for WmiComBackend {
    fn drop(&mut self) {
        // Drop sender before joining so the worker exits recv() without deadlocking on a full channel.
        drop(self.tx.take());
        if let Some(worker) = self.worker.take() {
            if let Err(err) = worker.join() {
                eprintln!("WMI COM worker thread panicked on shutdown: {err:?}");
            }
        }
    }
}

impl EcBackend for WmiComBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::WmiCom
    }

    fn supports_offset(&self, offset: u8) -> bool {
        lookup_offset(offset).is_some()
    }

    fn read_byte(&mut self, offset: u8) -> Result<u8> {
        match self.send(WmiCommand::Read(offset))? {
            WmiReply::Byte(res) => res,
            _ => Err(ControllerError::System("Unexpected WMI COM reply".to_string())),
        }
    }

    fn write_byte(&mut self, offset: u8, value: u8) -> Result<()> {
        match self.send(WmiCommand::Write(offset, value))? {
            WmiReply::Unit(res) => res,
            _ => Err(ControllerError::System("Unexpected WMI COM reply".to_string())),
        }
    }

    fn read_dump(&mut self) -> Result<([u8; EC_MMIO_SIZE], bool)> {
        match self.send(WmiCommand::ReadDump)? {
            WmiReply::Dump(res) => res,
            _ => Err(ControllerError::System("Unexpected WMI COM reply".to_string())),
        }
    }
}
