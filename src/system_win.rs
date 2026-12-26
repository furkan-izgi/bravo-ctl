use std::collections::HashMap;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use windows::core::{w, BSTR, GUID, HRESULT, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, LocalFree, BOOL, ERROR_ACCESS_DENIED,
    ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE, HINSTANCE, HLOCAL, HWND, LPARAM, LRESULT,
    RPC_E_CHANGED_MODE, S_FALSE, S_OK, TRUE, WPARAM,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Power::{
    PowerGetActiveScheme, PowerReadACValueIndex, PowerSetActiveScheme, PowerWriteACValueIndex,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcessToken,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_S_TIMEDOUT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VIRTUAL_KEY, VK_F24, VK_F7, VK_F8,
    VK_LCONTROL, VK_LWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumWindows, GetMessageW, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, UnregisterClassW, GWLP_USERDATA, HWND_MESSAGE,
    MSG, PBT_APMRESUMEAUTOMATIC, SW_RESTORE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_DESTROY,
    WM_HOTKEY, WM_POWERBROADCAST, WNDCLASSW,
};
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

use crate::model::{BatteryTelemetry, ControllerError, Result};

pub const GUID_PROCESSOR_SETTINGS_SUBGROUP: GUID =
    GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
pub const GUID_PROCESSOR_IDLE_DISABLE: GUID =
    GUID::from_u128(0x5d76a2ca_e8c0_402f_a133_2158492d58ad);

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const E_ACCESSDENIED_HR: i32 = 0x8007_0005_u32 as i32;
const WBEM_E_ACCESS_DENIED_HR: i32 = 0x8004_1003_u32 as i32;

const LOW_LATENCY_PERMISSION_MSG: &str = "Düşük gecikme ayarı için Yönetici yetkisi gerekebilir";
const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NOTIFY_ICON_SETTINGS_PATH: &str = r"Control Panel\NotifyIconSettings";
const AUTOSTART_VALUE_NAME: &str = "BravoCtl";
pub const AUTOSTART_TASK_NAME: &str = r"\BravoCtl";
const SYSTEM_WIDE_EXE_PATH: &str = r"C:\Program Files\BravoCtl\bravo-ctl.exe";
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;
const ASFW_ANY_PID: u32 = 0xFFFF_FFFF;

const HOTKEY_ID_COOLER_BOOST: i32 = 1;
const HOTKEY_ID_CYCLE_SCENARIO: i32 = 2;
const WM_APP_SHUTDOWN: u32 = WM_APP + 1;
const WM_APP_SYNC_HOTKEYS: u32 = WM_APP + 2;
const MAX_WMI_RESULTS: usize = 16;

const CF_UNICODETEXT: u32 = 13;

const MSI_EVT_CODE_COOLER_BOOST: u8 = 4;
const MSI_EVT_CODE_WEBCAM_LOCK: u8 = 15;
const MSI_EVT_CODE_SHIFTING_SPEED: u8 = 29;
const MSI_EVT_CODE_WEBCAM: u8 = 87;
const MSI_EVT_CODE_ECO: u8 = 121;
const MSI_EVT_DEBOUNCE: Duration = Duration::from_millis(180);
const MSI_EVT_POLL_TIMEOUT_MS: i32 = 250;
const MSI_EVT_MAX_RECONNECTS: u32 = 12;
const WMI_QUERY_TIMEOUT_MS: i32 = 1_500;
const NO_ACTIVE_CONSOLE_SESSION: u32 = 0xFFFF_FFFF;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;
const PEARL_USE_LIGHT_MODE: u32 = 0;
const PEARL_BORDER_COLORREF: u32 = 0x00DC_E1E2; // #E2E1DC in 0x00BBGGRR
const PEARL_CAPTION_COLORREF: u32 = 0x00EE_F2F3; // #F3F2EE Editorial Pearl in 0x00BBGGRR
const PEARL_TEXT_COLORREF: u32 = 0x0014_1211; // #111214 Ink Primary in 0x00BBGGRR
const MAIN_WINDOW_TITLE: &str = "BravoCtl";

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
    fn WTSGetActiveConsoleSessionId() -> u32;
}

pub fn current_session_id() -> Option<u32> {
    let mut sid = 0u32;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) };
    if ok != 0 {
        Some(sid)
    } else {
        None
    }
}

/// Returns `true` when this process belongs to the active physical console session.
/// During Windows Fast User Switching, disconnected background sessions return `false`
/// so they yield physical EC polling and global hardware-key mutations to the active user.
pub fn is_active_console_session() -> bool {
    match current_session_id() {
        Some(my_sid) => {
            let active_sid = unsafe { WTSGetActiveConsoleSessionId() };
            active_sid != NO_ACTIVE_CONSOLE_SESSION && my_sid == active_sid
        }
        None => true,
    }
}

pub fn current_process_user_sid_string() -> Result<String> {
    struct TokenGuard(HANDLE);
    impl Drop for TokenGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct PwstrGuard(PWSTR);
    impl Drop for PwstrGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(HLOCAL(self.0 .0.cast()));
                }
            }
        }
    }

    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(|err| {
        ControllerError::System(format!("Süreç belirteci açılamadı (OpenProcessToken): {err}"))
    })?;
    let _token_guard = TokenGuard(token);

    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 || needed > 4096 {
        return Err(ControllerError::System(format!(
            "Geçersiz TokenUser arabellek boyutu ({needed})"
        )));
    }

    let mut aligned_buf = vec![0u64; (needed as usize + 7) / 8];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(aligned_buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(|err| {
        ControllerError::System(format!("TokenUser bilgisi okunamadı: {err}"))
    })?;

    let token_user = unsafe { &*(aligned_buf.as_ptr() as *const TOKEN_USER) };
    let mut sid_pwstr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }.map_err(|err| {
        ControllerError::System(format!("Kullanıcı SID dizesine dönüştürülemedi: {err}"))
    })?;
    let sid_guard = PwstrGuard(sid_pwstr);

    let sid = unsafe { sid_guard.0.to_string() }.map_err(|err| {
        ControllerError::System(format!("Kullanıcı SID UTF-16 çözümlenemedi: {err}"))
    })?;
    if !sid.starts_with("S-1-") {
        return Err(ControllerError::System(format!(
            "Beklenmeyen kullanıcı SID biçimi: {sid}"
        )));
    }
    Ok(sid)
}

pub struct LocalUserSecurityDescriptor(PSECURITY_DESCRIPTOR);

impl LocalUserSecurityDescriptor {
    /// Builds a DACL granting `GA` to `SYSTEM` and `BUILTIN\Administrators` plus `user_access`
    /// (e.g. `"GA"` or `"GRGW"`) strictly to the current user's `TokenUser` SID (shared across
    /// elevated and unelevated tokens of the same user, while excluding other local accounts).
    pub fn for_sddl_access(user_access: &str) -> Result<Self> {
        let sid = current_process_user_sid_string()?;
        let sddl = format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;{user_access};;;{sid})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR::from_raw(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(|err| {
            ControllerError::System(format!("SDDL güvenlik tanımlayıcısı oluşturulamadı: {err}"))
        })?;
        if sd.0.is_null() {
            return Err(ControllerError::System(
                "SDDL güvenlik tanımlayıcısı boş işaretçi döndürdü".to_string(),
            ));
        }
        Ok(Self(sd))
    }

    pub fn security_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0 .0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for LocalUserSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0 .0));
            }
        }
    }
}

static WINDOW_CLASS_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    ResumeAutomatic,
    HotkeyCoolerBoost,
    HotkeyCycleScenario,
    HardwareFnF7Cycle,
    HardwareCoolerBoostKey,
    HardwareEcoKey,
    HardwareWebcamKey,
}

pub fn decode_msi_event_code(raw: u32) -> Option<SystemEvent> {
    match (raw & 0xFF) as u8 {
        MSI_EVT_CODE_SHIFTING_SPEED => Some(SystemEvent::HardwareFnF7Cycle),
        MSI_EVT_CODE_COOLER_BOOST => Some(SystemEvent::HardwareCoolerBoostKey),
        MSI_EVT_CODE_ECO => Some(SystemEvent::HardwareEcoKey),
        MSI_EVT_CODE_WEBCAM | MSI_EVT_CODE_WEBCAM_LOCK => Some(SystemEvent::HardwareWebcamKey),
        _ => None,
    }
}

struct ActiveSchemeGuard(*mut GUID);

impl Drop for ActiveSchemeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0.cast()));
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self> {
        let hr: HRESULT = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            return Ok(Self {
                should_uninit: true,
            });
        }
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self {
                should_uninit: false,
            });
        }
        Err(ControllerError::System(format!(
            "COM başlatılamadı (HRESULT 0x{:08X})",
            hr.0 as u32
        )))
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn active_power_scheme() -> Result<ActiveSchemeGuard> {
    let mut ptr: *mut GUID = std::ptr::null_mut();
    let err = unsafe { PowerGetActiveScheme(None, &mut ptr) };
    if err != ERROR_SUCCESS {
        return Err(map_power_error("Aktif güç planı okunamadı", err.0));
    }
    if ptr.is_null() {
        return Err(ControllerError::System(
            "Aktif güç planı GUID işaretçisi boş döndü".to_string(),
        ));
    }
    Ok(ActiveSchemeGuard(ptr))
}

fn map_power_error(action: &str, code: u32) -> ControllerError {
    if code == ERROR_ACCESS_DENIED.0 {
        ControllerError::PermissionDenied(LOW_LATENCY_PERMISSION_MSG.to_string())
    } else {
        ControllerError::System(format!("{action} (Win32 hata {code})"))
    }
}

fn map_wmi_error(action: &str, err: windows::core::Error) -> ControllerError {
    let hr = err.code().0;
    if hr == E_ACCESSDENIED_HR || hr == WBEM_E_ACCESS_DENIED_HR {
        ControllerError::PermissionDenied(format!("{action}: erişim reddedildi (Yönetici yetkisi gerekebilir)"))
    } else {
        ControllerError::System(format!("{action}: {err} (0x{:08X})", hr as u32))
    }
}

pub fn read_low_latency() -> Result<bool> {
    let scheme = active_power_scheme()?;
    let mut value: u32 = 0;
    let err = unsafe {
        PowerReadACValueIndex(
            None,
            Some(scheme.0),
            Some(&GUID_PROCESSOR_SETTINGS_SUBGROUP),
            Some(&GUID_PROCESSOR_IDLE_DISABLE),
            &mut value,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(map_power_error("İşlemci boşta kalma (C-State) değeri okunamadı", err.0));
    }
    Ok(value != 0)
}

pub fn set_low_latency(enabled: bool, dry_run: bool) -> Result<()> {
    if dry_run {
        return Ok(());
    }

    let scheme = active_power_scheme()?;
    let target = u32::from(enabled);

    let write_err = unsafe {
        PowerWriteACValueIndex(
            None,
            scheme.0,
            Some(&GUID_PROCESSOR_SETTINGS_SUBGROUP),
            Some(&GUID_PROCESSOR_IDLE_DISABLE),
            target,
        )
    };
    if write_err != ERROR_SUCCESS {
        return Err(map_power_error(
            "Düşük gecikme (AC işlemci C-State) yazılamadı",
            write_err.0,
        ));
    }

    let apply_err = unsafe { PowerSetActiveScheme(None, Some(scheme.0)) };
    if apply_err != ERROR_SUCCESS {
        return Err(map_power_error(
            "Aktif güç planı yenilenemedi",
            apply_err.0,
        ));
    }

    Ok(())
}

fn keyboard_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let flags = if key_up {
        KEYEVENTF_KEYUP
    } else {
        Default::default()
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn toggle_touchpad() -> Result<()> {
    let inputs = [
        keyboard_input(VK_LCONTROL, false),
        keyboard_input(VK_LWIN, false),
        keyboard_input(VK_F24, false),
        keyboard_input(VK_F24, true),
        keyboard_input(VK_LWIN, true),
        keyboard_input(VK_LCONTROL, true),
    ];

    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        let code = unsafe { GetLastError().0 };
        return Err(ControllerError::System(format!(
            "Touchpad kısayolu (Ctrl+Win+F24) gönderilemedi ({sent}/{} olay, Win32 hata {code})",
            inputs.len()
        )));
    }
    Ok(())
}

fn connect_root_wmi_services() -> Result<IWbemServices> {
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
            .map_err(|err| map_wmi_error("IWbemLocator oluşturulamadı", err))?;

    let services = unsafe {
        locator.ConnectServer(
            &BSTR::from(r"root\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )
    }
    .map_err(|err| map_wmi_error(r"root\WMI bağlantısı kurulamadı", err))?;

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
    .map_err(|err| map_wmi_error("WMI güvenlik vekili ayarlanamadı", err))?;

    Ok(services)
}

fn connect_root_wmi() -> Result<(ComGuard, IWbemServices)> {
    let com = ComGuard::init()?;
    let services = connect_root_wmi_services()?;
    Ok((com, services))
}

fn open_msi_event_stream() -> Result<(IWbemServices, IEnumWbemClassObject)> {
    let services = connect_root_wmi_services()?;
    let enumerator = unsafe {
        services.ExecNotificationQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM MSI_Event"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .map_err(|err| map_wmi_error("MSI_Event WMI aboneliği açılamadı", err))?;
    Ok((services, enumerator))
}

fn query_wmi_objects(services: &IWbemServices, wql: &str) -> Result<Vec<IWbemClassObject>> {
    let enumerator = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(wql),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .map_err(|err| map_wmi_error(&format!("WMI sorgusu başarısız ({wql})"), err))?;

    let mut objects = Vec::new();
    while objects.len() < MAX_WMI_RESULTS {
        let mut batch: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        let hr = unsafe { enumerator.Next(WMI_QUERY_TIMEOUT_MS, &mut batch, &mut returned) };
        if hr.is_err() || hr.0 == WBEM_S_TIMEDOUT.0 || returned == 0 {
            break;
        }
        if let Some(obj) = batch[0].take() {
            objects.push(obj);
        }
    }
    Ok(objects)
}

fn get_wmi_variant(obj: &IWbemClassObject, name: PCWSTR) -> Option<VARIANT> {
    let mut val = VARIANT::new();
    let res = unsafe { obj.Get(name, 0, &mut val, None, None) };
    if res.is_ok() {
        Some(val)
    } else {
        None
    }
}

fn get_wmi_u32(obj: &IWbemClassObject, name: PCWSTR) -> Option<u32> {
    let val = get_wmi_variant(obj, name)?;
    u32::try_from(&val).ok()
}

fn get_wmi_bool(obj: &IWbemClassObject, name: PCWSTR) -> Option<bool> {
    let val = get_wmi_variant(obj, name)?;
    bool::try_from(&val).ok()
}

fn get_wmi_bstr(obj: &IWbemClassObject, name: PCWSTR) -> Option<String> {
    let val = get_wmi_variant(obj, name)?;
    BSTR::try_from(&val).ok().map(|b| b.to_string())
}

pub fn read_brightness() -> Option<u8> {
    let (_com, services) = match connect_root_wmi() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("BravoCtl: parlaklık okumak için WMI açılamadı: {err}");
            return None;
        }
    };

    let objects = match query_wmi_objects(
        &services,
        "SELECT CurrentBrightness FROM WmiMonitorBrightness",
    ) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("BravoCtl: ekran parlaklığı okunamadı: {err}");
            return None;
        }
    };

    let first = objects.first()?;
    get_wmi_u32(first, w!("CurrentBrightness")).map(|v| v.min(100) as u8)
}

fn set_dwm_u32(hwnd: HWND, attribute: u32, value: u32) {
    unsafe {
        // Non-zero HRESULTs are expected on Windows 10 for Win11-only caption/border/text attrs.
        let _ = DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&value as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}

#[repr(C)]
struct PidTidFilter {
    pid: u32,
    tid: u32,
}

unsafe extern "system" fn apply_pearl_titlebar_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let filter = unsafe { &*(lparam.0 as *const PidTidFilter) };
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    // Never call GetWindowTextW on windows owned by background worker threads (e.g. bravo-osd-vfx),
    // because intra-process cross-thread GetWindowTextW sends a synchronous WM_GETTEXT that deadlocks
    // when the worker thread is parked on an mpsc channel.
    if pid != filter.pid || tid != filter.tid {
        return TRUE;
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return TRUE;
    }

    let mut title_buf = [0u16; 64];
    let len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    if len <= 0 {
        return TRUE;
    }
    let is_main_window = MAIN_WINDOW_TITLE
        .encode_utf16()
        .eq(title_buf[..len as usize].iter().copied());
    if !is_main_window {
        return TRUE;
    }

    set_dwm_u32(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, PEARL_USE_LIGHT_MODE);
    set_dwm_u32(hwnd, DWMWA_BORDER_COLOR, PEARL_BORDER_COLORREF);
    set_dwm_u32(hwnd, DWMWA_CAPTION_COLOR, PEARL_CAPTION_COLORREF);
    set_dwm_u32(hwnd, DWMWA_TEXT_COLOR, PEARL_TEXT_COLORREF);
    BOOL(0)
}

/// Applies the Editorial Pearl DWM caption/border attributes to the visible main window
/// owned by the calling UI thread. Must be called from the Slint UI thread.
pub fn apply_pearl_titlebar_for_current_process() {
    let filter = PidTidFilter {
        pid: unsafe { GetCurrentProcessId() },
        tid: unsafe { GetCurrentThreadId() },
    };
    let _ = unsafe {
        EnumWindows(
            Some(apply_pearl_titlebar_enum_proc),
            LPARAM((&filter as *const PidTidFilter) as isize),
        )
    };
}

pub fn allow_any_foreground_window() {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY_PID);
    }
}

unsafe extern "system" fn focus_main_window_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let filter = unsafe { &*(lparam.0 as *const PidTidFilter) };
    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != filter.pid || tid != filter.tid {
        return TRUE;
    }
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return TRUE;
    }

    let mut title_buf = [0u16; 64];
    let len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    if len <= 0 {
        return TRUE;
    }
    let is_main_window = MAIN_WINDOW_TITLE
        .encode_utf16()
        .eq(title_buf[..len as usize].iter().copied());
    if !is_main_window {
        return TRUE;
    }

    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    BOOL(0)
}

/// Restores (if iconic) and focuses the visible main window owned by the calling UI thread.
/// Must be called from the Slint UI thread.
pub fn bring_main_window_to_front() {
    let filter = PidTidFilter {
        pid: unsafe { GetCurrentProcessId() },
        tid: unsafe { GetCurrentThreadId() },
    };
    let _ = unsafe {
        EnumWindows(
            Some(focus_main_window_enum_proc),
            LPARAM((&filter as *const PidTidFilter) as isize),
        )
    };
}

/// Ensures Windows 11 pins the BravoCtl tray icon directly on the taskbar
/// (`IsPromoted = 1`) rather than burying it inside the `^` overflow chevron.
/// When `force_overwrite` is `false`, any explicit user setting is preserved.
pub fn ensure_tray_icon_promoted(force_overwrite: bool) {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(parent) = hkcu.open_subkey_with_flags(NOTIFY_ICON_SETTINGS_PATH, KEY_READ) else {
        return;
    };

    for sub_name in parent.enum_keys().flatten() {
        let sub_path = format!(r"{NOTIFY_ICON_SETTINGS_PATH}\{sub_name}");
        let Ok(ro_key) = hkcu.open_subkey_with_flags(&sub_path, KEY_READ) else {
            continue;
        };

        let exe_matches = ro_key
            .get_value::<String, _>("ExecutablePath")
            .map(|p| {
                let lower = p.to_ascii_lowercase();
                lower.ends_with(r"\bravo-ctl.exe") || lower.ends_with("/bravo-ctl.exe")
            })
            .unwrap_or(false);
        let tooltip_matches = ro_key
            .get_value::<String, _>("InitialTooltip")
            .map(|t| t.starts_with("BravoCtl"))
            .unwrap_or(false);

        if !exe_matches && !tooltip_matches {
            continue;
        }

        let already_set = ro_key.get_value::<u32, _>("IsPromoted").is_ok();
        if already_set && !force_overwrite {
            continue;
        }

        if let Ok(rw_key) = hkcu.open_subkey_with_flags(&sub_path, KEY_SET_VALUE) {
            let _ = rw_key.set_value("IsPromoted", &1u32);
        }
    }
}

fn build_wmi_brightness_variants(pct: u8) -> (VARIANT, VARIANT) {
    // WMI Automation expects VT_I4 for CIM_UINT32 Timeout to avoid WBEM_E_TYPE_MISMATCH (0x80041005).
    (VARIANT::from(1i32), VARIANT::from(pct))
}

pub fn set_brightness(pct: u8, dry_run: bool) -> Result<()> {
    if pct > 100 {
        return Err(ControllerError::Config(format!(
            "Ekran parlaklığı 0–100 aralığında olmalıdır (girilen: {pct})"
        )));
    }
    if dry_run {
        return Ok(());
    }

    let (_com, services) = connect_root_wmi()?;
    let mut class_obj: Option<IWbemClassObject> = None;
    unsafe {
        services.GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class_obj),
            None,
        )
    }
    .map_err(|err| map_wmi_error("WmiMonitorBrightnessMethods sınıfı bulunamadı", err))?;

    let class_obj = class_obj.ok_or_else(|| {
        ControllerError::Unsupported(
            "Bu ekranda WMI parlaklık kontrolü desteklenmiyor".to_string(),
        )
    })?;

    let mut in_sig: Option<IWbemClassObject> = None;
    let mut out_sig: Option<IWbemClassObject> = None;
    unsafe { class_obj.GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, &mut out_sig) }
        .map_err(|err| map_wmi_error("WmiSetBrightness metot imzası alınamadı", err))?;

    let in_sig = in_sig.ok_or_else(|| {
        ControllerError::Unsupported(
            "WmiSetBrightness giriş parametreleri bulunamadı".to_string(),
        )
    })?;

    let in_params = unsafe { in_sig.SpawnInstance(0) }
        .map_err(|err| map_wmi_error("WmiSetBrightness parametre nesnesi oluşturulamadı", err))?;

    let (timeout_val, brightness_val) = build_wmi_brightness_variants(pct);
    unsafe { in_params.Put(w!("Timeout"), 0, &timeout_val, 0) }
        .map_err(|err| map_wmi_error("Timeout parametresi atanamadı", err))?;
    unsafe { in_params.Put(w!("Brightness"), 0, &brightness_val, 0) }
        .map_err(|err| map_wmi_error("Brightness parametresi atanamadı", err))?;

    let instances = query_wmi_objects(&services, "SELECT * FROM WmiMonitorBrightnessMethods")?;
    if instances.is_empty() {
        return Err(ControllerError::Unsupported(
            "WMI parlaklık ayarı destekleyen dahili panel bulunamadı".to_string(),
        ));
    }

    let mut updated = 0usize;
    for instance in &instances {
        let Some(path) = get_wmi_bstr(instance, w!("__PATH")) else {
            continue;
        };
        unsafe {
            services.ExecMethod(
                &BSTR::from(path.as_str()),
                &BSTR::from("WmiSetBrightness"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &in_params,
                None,
                None,
            )
        }
        .map_err(|err| map_wmi_error("WmiSetBrightness çağrısı başarısız", err))?;
        updated += 1;
    }

    if updated == 0 {
        return Err(ControllerError::Unsupported(
            "WmiMonitorBrightnessMethods nesne yolu (__PATH) alınamadı".to_string(),
        ));
    }

    Ok(())
}

fn mw_to_ma(power_mw: u32, voltage_mv: u32) -> i16 {
    if voltage_mv == 0 || power_mw == 0 {
        return 0;
    }
    ((u64::from(power_mw) * 1000) / u64::from(voltage_mv)).min(i16::MAX as u64) as i16
}

fn mwh_to_mah(energy_mwh: u32, voltage_mv: u32) -> u16 {
    if voltage_mv == 0 || energy_mwh == 0 {
        return 0;
    }
    ((u64::from(energy_mwh) * 1000) / u64::from(voltage_mv)).min(u16::MAX as u64) as u16
}

pub fn read_windows_battery() -> BatteryTelemetry {
    let mut telemetry = BatteryTelemetry::default();
    let (_com, services) = match connect_root_wmi() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("BravoCtl: Windows pil telemetrisi için WMI açılamadı: {err}");
            return telemetry;
        }
    };

    let mut remaining_mwh = 0u32;
    let mut full_mwh = 0u32;
    let mut design_mwh = 0u32;

    if let Ok(statuses) = query_wmi_objects(&services, "SELECT * FROM BatteryStatus") {
        if let Some(status) = statuses.first() {
            telemetry.ac_online = get_wmi_bool(status, w!("PowerOnline")).unwrap_or(false);
            let charging = get_wmi_bool(status, w!("Charging")).unwrap_or(false);
            let discharging = get_wmi_bool(status, w!("Discharging")).unwrap_or(false);
            let voltage_mv = get_wmi_u32(status, w!("Voltage")).unwrap_or(0);
            telemetry.voltage_mv = voltage_mv.min(u16::MAX as u32) as u16;
            remaining_mwh = get_wmi_u32(status, w!("RemainingCapacity")).unwrap_or(0);

            let charge_mw = get_wmi_u32(status, w!("ChargeRate")).unwrap_or(0);
            let discharge_mw = get_wmi_u32(status, w!("DischargeRate")).unwrap_or(0);
            telemetry.is_charging = telemetry.ac_online && charging;
            if charging && charge_mw > 0 {
                telemetry.current_ma = mw_to_ma(charge_mw, voltage_mv);
                telemetry.power_watts = charge_mw as f32 / 1000.0;
            } else if discharging && discharge_mw > 0 {
                telemetry.current_ma = -mw_to_ma(discharge_mw, voltage_mv);
                telemetry.power_watts = discharge_mw as f32 / 1000.0;
            }
        }
    }

    if let Ok(full_list) =
        query_wmi_objects(&services, "SELECT FullChargedCapacity FROM BatteryFullChargedCapacity")
    {
        if let Some(full) = full_list.first() {
            full_mwh = get_wmi_u32(full, w!("FullChargedCapacity")).unwrap_or(0);
        }
    }

    if let Ok(static_list) =
        query_wmi_objects(&services, "SELECT DesignedCapacity FROM BatteryStaticData")
    {
        if let Some(static_info) = static_list.first() {
            design_mwh = get_wmi_u32(static_info, w!("DesignedCapacity")).unwrap_or(0);
        }
    }

    if full_mwh > 0 {
        let pct = ((u64::from(remaining_mwh) * 100) / u64::from(full_mwh)).min(100);
        telemetry.soc_pct = pct as u8;
    }

    let voltage_u32 = u32::from(telemetry.voltage_mv);
    telemetry.remaining_mah = mwh_to_mah(remaining_mwh, voltage_u32);
    telemetry.full_charge_mah = mwh_to_mah(full_mwh, voltage_u32);
    telemetry.design_mah = mwh_to_mah(design_mwh, voltage_u32);
    if design_mwh > 0 {
        telemetry.health_pct = (full_mwh as f32 / design_mwh as f32) * 100.0;
    }
    telemetry
}

pub fn format_autostart_command(exe_path: &Path) -> String {
    format!("\"{}\" --minimized", exe_path.display())
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn build_autostart_task_xml(exe_path: &Path) -> String {
    let cmd = xml_escape(&exe_path.to_string_lossy());
    let work_dir = exe_path
        .parent()
        .map(|p| xml_escape(&p.to_string_lossy()))
        .unwrap_or_default();

    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Author>BravoCtl</Author>
    <Description>MSI Bravo 17 A4DDR Fan &amp; Hardware Controller Autostart</Description>
    <URI>\BravoCtl</URI>
    <SecurityDescriptor>D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)</SecurityDescriptor>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <GroupId>S-1-5-32-545</GroupId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>3</Count>
    </RestartOnFailure>
  </Settings>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>{cmd}</Command>
      <Arguments>--minimized</Arguments>
      <WorkingDirectory>{work_dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// Parses `schtasks /Query /XML` output and checks whether the task itself is enabled.
/// Note: Task Scheduler omits `<Enabled>` inside `<Settings>` when using the schema default (`true`).
pub fn is_task_xml_enabled(raw_xml: &str) -> bool {
    let cleaned: String = raw_xml.chars().filter(|&c| c != '\0').collect();
    if !cleaned.contains("<Task") {
        return false;
    }
    let lower = cleaned.to_ascii_lowercase();
    if let (Some(start), Some(end)) = (lower.find("<settings>"), lower.find("</settings>")) {
        if start < end {
            let settings_compact: String = lower[start..end]
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect();
            if settings_compact.contains("<enabled>false</enabled>") {
                return false;
            }
        }
    }
    true
}

fn query_autostart_task_enabled() -> Option<bool> {
    let output = Command::new("schtasks.exe")
        .args(["/Query", "/TN", AUTOSTART_TASK_NAME, "/XML"])
        .creation_flags(CREATE_NO_WINDOW_FLAG)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let xml = String::from_utf8_lossy(&output.stdout);
    Some(is_task_xml_enabled(&xml))
}

fn is_hkcu_run_autostart_enabled() -> bool {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hkcu.open_subkey_with_flags(RUN_KEY_PATH, KEY_READ) else {
        return false;
    };
    matches!(key.get_value::<String, _>(AUTOSTART_VALUE_NAME), Ok(val) if !val.trim().is_empty())
}

fn delete_hkcu_run_autostart_best_effort() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey_with_flags(RUN_KEY_PATH, KEY_SET_VALUE) {
        let _ = key.delete_value(AUTOSTART_VALUE_NAME);
    }
}

fn set_hkcu_run_autostart(enabled: bool) -> Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey_with_flags(RUN_KEY_PATH, KEY_SET_VALUE)
        .map_err(|err| {
            ControllerError::Io(format!(
                "Otomatik başlatma kayıt defteri anahtarı açılamadı: {err}"
            ))
        })?;

    if enabled {
        let exe_path = preferred_autostart_exe_path()?;
        let command = format_autostart_command(&exe_path);
        key.set_value(AUTOSTART_VALUE_NAME, &command)
            .map_err(|err| {
                ControllerError::Io(format!("Otomatik başlatma kaydı yazılamadı: {err}"))
            })?;
    } else {
        match key.delete_value(AUTOSTART_VALUE_NAME) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(ControllerError::Io(format!(
                    "Otomatik başlatma kaydı silinemedi: {err}"
                )));
            }
        }
    }
    Ok(())
}

fn preferred_autostart_exe_path() -> Result<PathBuf> {
    let system_wide = Path::new(SYSTEM_WIDE_EXE_PATH);
    if system_wide.is_file() {
        return Ok(system_wide.to_path_buf());
    }
    std::env::current_exe().map_err(|err| {
        ControllerError::Io(format!("Çalıştırılabilir dosya yolu alınamadı: {err}"))
    })
}

fn is_current_process_elevated() -> bool {
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(token);
    }
    ok && elevation.TokenIsElevated != 0
}

pub fn is_autostart_enabled() -> bool {
    if query_autostart_task_enabled() == Some(true) {
        // Self-heal legacy per-user HKCU\...\Run duplicates (including previously unloaded user hives).
        delete_hkcu_run_autostart_best_effort();
        return true;
    }
    is_hkcu_run_autostart_enabled()
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    if let Some(task_enabled) = query_autostart_task_enabled() {
        if task_enabled == enabled {
            if enabled {
                delete_hkcu_run_autostart_best_effort();
            } else {
                set_hkcu_run_autostart(false)?;
            }
            return Ok(());
        }

        let flag = if enabled { "/ENABLE" } else { "/DISABLE" };
        let out = Command::new("schtasks.exe")
            .args(["/Change", "/TN", AUTOSTART_TASK_NAME, flag])
            .creation_flags(CREATE_NO_WINDOW_FLAG)
            .output()
            .map_err(|err| {
                ControllerError::Io(format!("Görev Zamanlayıcı çalıştırılamadı: {err}"))
            })?;

        if out.status.success() {
            delete_hkcu_run_autostart_best_effort();
            return Ok(());
        }

        if enabled {
            return set_hkcu_run_autostart(true);
        }

        delete_hkcu_run_autostart_best_effort();
        return Err(ControllerError::PermissionDenied(
            "Sistem genelindeki '\\BravoCtl' başlangıç görevini kapatmak için Yönetici yetkisi gerekir"
                .to_string(),
        ));
    }

    // Security & multi-user invariant: only register a system-wide `HighestAvailable` + `BUILTIN\Users`
    // scheduled task against the admin-protected `C:\Program Files\BravoCtl\bravo-ctl.exe` binary.
    let system_wide_exe = Path::new(SYSTEM_WIDE_EXE_PATH);
    if enabled && is_current_process_elevated() && system_wide_exe.is_file() {
        let xml = build_autostart_task_xml(system_wide_exe);
        let install_dir = system_wide_exe
            .parent()
            .unwrap_or_else(|| Path::new(r"C:\Program Files\BravoCtl"));
        let seq = WINDOW_CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
        let xml_path = install_dir.join(format!(
            "bravo_ctl_task_{}_{}.xml",
            std::process::id(),
            seq
        ));
        let mut utf16_bytes = Vec::with_capacity(2 + xml.len() * 2);
        utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
        for unit in xml.encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let write_res = {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&xml_path)
                .and_then(|mut f| f.write_all(&utf16_bytes))
        };
        if let Err(err) = write_res {
            return Err(ControllerError::Io(format!(
                "Geçici Görev Zamanlayıcı XML dosyası yazılamadı ({}): {err}",
                xml_path.display()
            )));
        }

        let out = Command::new("schtasks.exe")
            .args([
                "/Create",
                "/TN",
                AUTOSTART_TASK_NAME,
                "/XML",
                &xml_path.to_string_lossy(),
                "/F",
            ])
            .creation_flags(CREATE_NO_WINDOW_FLAG)
            .output();
        let _ = std::fs::remove_file(&xml_path);

        match out {
            Ok(res) if res.status.success() => {
                delete_hkcu_run_autostart_best_effort();
                return Ok(());
            }
            Ok(res) => {
                let stderr = String::from_utf8_lossy(&res.stderr);
                eprintln!(
                    "BravoCtl: schtasks /Create başarısız oldu (kod {:?}): {}",
                    res.status.code(),
                    stderr.trim()
                );
            }
            Err(err) => {
                eprintln!("BravoCtl: schtasks /Create çalıştırılamadı: {err}");
            }
        }
    }

    set_hkcu_run_autostart(enabled)
}

struct WatcherState {
    tx: mpsc::Sender<SystemEvent>,
    hotkeys_enabled: Arc<AtomicBool>,
    cb_registered: bool,
    sc_registered: bool,
}

impl WatcherState {
    fn sync_hotkeys(&mut self, hwnd: HWND) {
        let should_register = self.hotkeys_enabled.load(Ordering::Acquire);
        if should_register {
            let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
            if !self.cb_registered {
                match unsafe { RegisterHotKey(hwnd, HOTKEY_ID_COOLER_BOOST, mods, u32::from(VK_F8.0)) } {
                    Ok(()) => self.cb_registered = true,
                    Err(err) => eprintln!("BravoCtl: Ctrl+Alt+F8 kısayolu kaydedilemedi: {err}"),
                }
            }
            if !self.sc_registered {
                match unsafe { RegisterHotKey(hwnd, HOTKEY_ID_CYCLE_SCENARIO, mods, u32::from(VK_F7.0)) } {
                    Ok(()) => self.sc_registered = true,
                    Err(err) => eprintln!("BravoCtl: Ctrl+Alt+F7 kısayolu kaydedilemedi: {err}"),
                }
            }
        } else {
            self.unregister_all(hwnd);
        }
    }

    fn unregister_all(&mut self, hwnd: HWND) {
        if self.cb_registered {
            let _ = unsafe { UnregisterHotKey(hwnd, HOTKEY_ID_COOLER_BOOST) };
            self.cb_registered = false;
        }
        if self.sc_registered {
            let _ = unsafe { UnregisterHotKey(hwnd, HOTKEY_ID_CYCLE_SCENARIO) };
            self.sc_registered = false;
        }
    }
}

pub struct SystemEventHandle {
    hwnd_raw: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

pub fn post_sync_hotkeys_raw(raw: usize) {
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    if let Err(err) = unsafe { PostMessageW(hwnd, WM_APP_SYNC_HOTKEYS, WPARAM(0), LPARAM(0)) } {
        eprintln!("BravoCtl: kısayol senkronizasyon iletisi gönderilemedi: {err}");
    }
}

impl SystemEventHandle {
    pub fn raw_hwnd_handle(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.hwnd_raw)
    }
}

impl Drop for SystemEventHandle {
    fn drop(&mut self) {
        let raw = self.hwnd_raw.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            if let Err(err) = unsafe { PostMessageW(hwnd, WM_APP_SHUTDOWN, WPARAM(0), LPARAM(0)) } {
                eprintln!("BravoCtl: sistem olay penceresine kapatma iletisi gönderilemedi: {err}");
            }
        }
        if let Some(handle) = self.thread.take() {
            if let Err(_) = handle.join() {
                eprintln!("BravoCtl: sistem olay dinleyici iş parçacığı beklenirken panic oluştu");
            }
        }
    }
}

unsafe extern "system" fn watcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WatcherState };

    match msg {
        WM_POWERBROADCAST => {
            let event = wparam.0 as u32;
            if event == PBT_APMRESUMEAUTOMATIC && !state_ptr.is_null() && is_active_console_session()
            {
                let state = unsafe { &*state_ptr };
                if let Err(err) = state.tx.send(SystemEvent::ResumeAutomatic) {
                    eprintln!("BravoCtl: uyanma olayı iletilemedi: {err}");
                }
            }
            LRESULT(1)
        }
        WM_HOTKEY => {
            if !state_ptr.is_null() {
                let state = unsafe { &*state_ptr };
                if state.hotkeys_enabled.load(Ordering::Acquire) {
                    let event = match wparam.0 as i32 {
                        HOTKEY_ID_COOLER_BOOST => Some(SystemEvent::HotkeyCoolerBoost),
                        HOTKEY_ID_CYCLE_SCENARIO => Some(SystemEvent::HotkeyCycleScenario),
                        _ => None,
                    };
                    if let Some(ev) = event {
                        if let Err(err) = state.tx.send(ev) {
                            eprintln!("BravoCtl: kısayol olayı iletilemedi: {err}");
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_SYNC_HOTKEYS => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                state.sync_hotkeys(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_SHUTDOWN => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            if !state_ptr.is_null() {
                let state = unsafe { &mut *state_ptr };
                state.unregister_all(hwnd);
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn spawn_system_event_watcher(
    tx: mpsc::Sender<SystemEvent>,
    hotkeys_enabled: Arc<AtomicBool>,
) -> Result<SystemEventHandle> {
    let hwnd_raw = Arc::new(AtomicUsize::new(0));
    let hwnd_raw_thread = Arc::clone(&hwnd_raw);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

    let thread = thread::Builder::new()
        .name("bravo-system-events".to_string())
        .spawn(move || {
            let seq = WINDOW_CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
            let class_name: Vec<u16> = format!("BravoCtlSystemEvents_{}_{}\0", std::process::id(), seq)
                .encode_utf16()
                .collect();
            let class_pcwstr = PCWSTR::from_raw(class_name.as_ptr());

            let hmodule = match unsafe { GetModuleHandleW(None) } {
                Ok(m) => m,
                Err(err) => {
                    let _ = ready_tx.send(Err(ControllerError::System(format!(
                        "Modül tutamacı alınamadı: {err}"
                    ))));
                    return;
                }
            };

            let hinstance = HINSTANCE(hmodule.0);

            let wc = WNDCLASSW {
                lpfnWndProc: Some(watcher_wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_pcwstr,
                ..Default::default()
            };

            let atom = unsafe { RegisterClassW(&wc) };
            let registered_class = if atom != 0 {
                true
            } else {
                let err = unsafe { GetLastError() };
                if err != ERROR_CLASS_ALREADY_EXISTS {
                    let _ = ready_tx.send(Err(ControllerError::System(format!(
                        "Sistem olay pencere sınıfı kaydedilemedi (Win32 hata {})",
                        err.0
                    ))));
                    return;
                }
                false
            };

            let hwnd = match unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class_pcwstr,
                    w!("BravoCtlEventSink"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    hinstance,
                    None,
                )
            } {
                Ok(h) => h,
                Err(err) => {
                    if registered_class {
                        let _ = unsafe { UnregisterClassW(class_pcwstr, hinstance) };
                    }
                    let _ = ready_tx.send(Err(ControllerError::System(format!(
                        "Gizli sistem olay penceresi oluşturulamadı: {err}"
                    ))));
                    return;
                }
            };

            let state_box = Box::new(WatcherState {
                tx,
                hotkeys_enabled,
                cb_registered: false,
                sc_registered: false,
            });
            let state_ptr = Box::into_raw(state_box);

            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                (*state_ptr).sync_hotkeys(hwnd);
            }

            hwnd_raw_thread.store(hwnd.0 as usize, Ordering::Release);
            let _ = ready_tx.send(Ok(()));

            let mut msg = MSG::default();
            loop {
                let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if ret.0 <= 0 {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            hwnd_raw_thread.store(0, Ordering::Release);
            unsafe {
                (*state_ptr).unregister_all(hwnd);
                let _ = Box::from_raw(state_ptr);
                if registered_class {
                    let _ = UnregisterClassW(class_pcwstr, hinstance);
                }
            }
        })
        .map_err(|err| {
            ControllerError::Io(format!(
                "Sistem olay dinleyici iş parçacığı başlatılamadı: {err}"
            ))
        })?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(SystemEventHandle {
            hwnd_raw,
            thread: Some(thread),
        }),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            let _ = thread.join();
            Err(ControllerError::System(
                "Sistem olay dinleyici başlatma sonucu alınamadı".to_string(),
            ))
        }
    }
}

pub struct MsiEventHandle {
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for MsiEventHandle {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            if handle.join().is_err() {
                eprintln!("BravoCtl: MSI_Event dinleyici iş parçacığı beklenirken panic oluştu");
            }
        }
    }
}

pub fn spawn_msi_event_watcher(tx: mpsc::Sender<SystemEvent>) -> Result<MsiEventHandle> {
    let running = Arc::new(AtomicBool::new(true));
    let running_thread = Arc::clone(&running);
    let (ready_tx, ready_rx) = mpsc::channel::<Result<()>>();

    let thread = thread::Builder::new()
        .name("bravo-msi-events".to_string())
        .spawn(move || {
            let _com = match ComGuard::init() {
                Ok(guard) => guard,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };

            let (mut _services, mut enumerator) = match open_msi_event_stream() {
                Ok(pair) => pair,
                Err(err) => {
                    let _ = ready_tx.send(Err(err));
                    return;
                }
            };

            let _ = ready_tx.send(Ok(()));

            let mut last_seen: HashMap<u8, Instant> = HashMap::new();
            let mut reconnects = 0u32;

            while running_thread.load(Ordering::Acquire) {
                let mut batch: [Option<IWbemClassObject>; 1] = [None];
                let mut returned = 0u32;
                let hr = unsafe { enumerator.Next(MSI_EVT_POLL_TIMEOUT_MS, &mut batch, &mut returned) };

                if hr.0 == WBEM_S_TIMEDOUT.0 || (hr.is_ok() && returned == 0) {
                    continue;
                }

                if hr.is_err() {
                    eprintln!(
                        "BravoCtl: MSI_Event bildirim akışı hata verdi (HRESULT 0x{:08X})",
                        hr.0 as u32
                    );
                    if !running_thread.load(Ordering::Acquire) {
                        break;
                    }
                    if reconnects >= MSI_EVT_MAX_RECONNECTS {
                        break;
                    }
                    reconnects += 1;
                    let backoff_steps = (1u32 << reconnects.saturating_sub(1).min(3)).saturating_mul(5);
                    for _ in 0..backoff_steps {
                        if !running_thread.load(Ordering::Acquire) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                    match open_msi_event_stream() {
                        Ok((new_services, new_enumerator)) => {
                            _services = new_services;
                            enumerator = new_enumerator;
                            eprintln!("BravoCtl: MSI_Event aboneliği yeniden kuruldu");
                            continue;
                        }
                        Err(err) => {
                            eprintln!("BravoCtl: MSI_Event yeniden bağlanamadı: {err}");
                            continue;
                        }
                    }
                }

                reconnects = 0;

                if !is_active_console_session() {
                    continue;
                }

                let Some(obj) = batch[0].take() else {
                    continue;
                };
                let Some(raw) = get_wmi_u32(&obj, w!("MSIEvt")) else {
                    eprintln!("BravoCtl: MSI_Event nesnesinde MSIEvt alanı okunamadı");
                    continue;
                };
                let Some(event) = decode_msi_event_code(raw) else {
                    continue;
                };

                let code = (raw & 0xFF) as u8;
                let now = Instant::now();
                if let Some(&prev) = last_seen.get(&code) {
                    if now.duration_since(prev) < MSI_EVT_DEBOUNCE {
                        continue;
                    }
                }
                last_seen.insert(code, now);

                if let Err(err) = tx.send(event) {
                    eprintln!("BravoCtl: MSI_Event olayı iletilemedi: {err}");
                    break;
                }
            }
        })
        .map_err(|err| {
            ControllerError::Io(format!(
                "MSI_Event dinleyici iş parçacığı başlatılamadı: {err}"
            ))
        })?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(MsiEventHandle {
            running,
            thread: Some(thread),
        }),
        Ok(Err(err)) => {
            running.store(false, Ordering::Release);
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            running.store(false, Ordering::Release);
            let _ = thread.join();
            Err(ControllerError::System(
                "MSI_Event dinleyici başlatma sonucu alınamadı".to_string(),
            ))
        }
    }
}

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        if let Err(err) = unsafe { CloseClipboard() } {
            eprintln!("BravoCtl: pano kapatılamadı: {err}");
        }
    }
}

pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len().checked_mul(size_of::<u16>()).ok_or_else(|| {
        ControllerError::System("Pano metin boyutu taşma oluşturdu".to_string())
    })?;

    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }.map_err(|err| {
        ControllerError::System(format!("Pano belleği ayrılamadı: {err}"))
    })?;

    let dst = unsafe { GlobalLock(hmem) } as *mut u16;
    if dst.is_null() {
        let lock_err = unsafe { GetLastError().0 };
        if let Err(err) = unsafe { GlobalFree(hmem) } {
            eprintln!("BravoCtl: pano belleği serbest bırakılamadı: {err}");
        }
        return Err(ControllerError::System(format!(
            "Pano belleği kilitlenemedi (Win32 hata {lock_err})"
        )));
    }

    unsafe {
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
    }

    if let Err(err) = unsafe { GlobalUnlock(hmem) } {
        if err.code().0 != 0 {
            if let Err(free_err) = unsafe { GlobalFree(hmem) } {
                eprintln!("BravoCtl: pano belleği serbest bırakılamadı: {free_err}");
            }
            return Err(ControllerError::System(format!(
                "Pano belleği kilidi açılamadı: {err}"
            )));
        }
    }

    let mut open_err = None;
    for attempt in 0..5 {
        match unsafe { OpenClipboard(HWND::default()) } {
            Ok(()) => {
                open_err = None;
                break;
            }
            Err(err) => {
                open_err = Some(err);
                if attempt < 4 {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    if let Some(err) = open_err {
        if let Err(free_err) = unsafe { GlobalFree(hmem) } {
            eprintln!("BravoCtl: pano belleği serbest bırakılamadı: {free_err}");
        }
        return Err(ControllerError::System(format!("Pano açılamadı: {err}")));
    }
    let _clipboard = ClipboardGuard;

    if let Err(err) = unsafe { EmptyClipboard() } {
        if let Err(free_err) = unsafe { GlobalFree(hmem) } {
            eprintln!("BravoCtl: pano belleği serbest bırakılamadı: {free_err}");
        }
        return Err(ControllerError::System(format!("Pano temizlenemedi: {err}")));
    }

    if let Err(err) = unsafe { SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)) } {
        if let Err(free_err) = unsafe { GlobalFree(hmem) } {
            eprintln!("BravoCtl: pano belleği serbest bırakılamadı: {free_err}");
        }
        return Err(ControllerError::System(format!(
            "Pano metni yazılamadı: {err}"
        )));
    }

    Ok(())
}

fn bravo_ctl_mcp_entry(exe_path: &Path) -> Value {
    json!({
        "command": exe_path.to_string_lossy(),
        "args": ["mcp"],
        "disabled": false
    })
}

pub fn mcp_config_json(exe_path: &Path) -> String {
    let payload = json!({
        "mcpServers": {
            "bravo-ctl": bravo_ctl_mcp_entry(exe_path)
        }
    });
    serde_json::to_string_pretty(&payload).expect("MCP JSON serialization is infallible")
}

pub fn install_antigravity_mcp_config(
    exe_path: &Path,
    config_path: Option<&Path>,
) -> Result<PathBuf> {
    let target_path = match config_path {
        Some(path) => path.to_path_buf(),
        None => {
            let profile = std::env::var_os("USERPROFILE").ok_or_else(|| {
                ControllerError::Config(
                    "USERPROFILE ortam değişkeni bulunamadı; mcp_config.json yolu belirlenemedi"
                        .to_string(),
                )
            })?;
            PathBuf::from(profile)
                .join(".gemini")
                .join("antigravity")
                .join("mcp_config.json")
        }
    };

    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            ControllerError::Config(format!(
                "Geçersiz MCP yapılandırma dosya adı: {}",
                target_path.display()
            ))
        })?;

    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| {
                ControllerError::Io(format!(
                    "MCP yapılandırma klasörü oluşturulamadı ({}): {err}",
                    parent.display()
                ))
            })?;
        }
    }

    let mut root_value = if target_path.exists() {
        let raw = std::fs::read_to_string(&target_path).map_err(|err| {
            ControllerError::Io(format!(
                "Mevcut MCP yapılandırması okunamadı ({}): {err}",
                target_path.display()
            ))
        })?;

        let backup_path = target_path.with_file_name(format!("{file_name}.bak"));
        std::fs::copy(&target_path, &backup_path).map_err(|err| {
            ControllerError::Io(format!(
                "MCP yapılandırma yedeği oluşturulamadı ({}): {err}",
                backup_path.display()
            ))
        })?;

        if raw.trim().is_empty() {
            Value::Object(Map::new())
        } else {
            serde_json::from_str::<Value>(&raw).map_err(|err| {
                ControllerError::Config(format!(
                    "Mevcut MCP yapılandırması geçersiz JSON ({}): {err}",
                    target_path.display()
                ))
            })?
        }
    } else {
        Value::Object(Map::new())
    };

    let root_obj = root_value.as_object_mut().ok_or_else(|| {
        ControllerError::Config(format!(
            "MCP yapılandırma kökü JSON nesnesi olmalıdır: {}",
            target_path.display()
        ))
    })?;

    let servers_slot = root_obj
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if servers_slot.is_null() {
        *servers_slot = Value::Object(Map::new());
    }
    let servers_obj = servers_slot.as_object_mut().ok_or_else(|| {
        ControllerError::Config(format!(
            "mcpServers alanı JSON nesnesi olmalıdır: {}",
            target_path.display()
        ))
    })?;

    servers_obj.insert("bravo-ctl".to_string(), bravo_ctl_mcp_entry(exe_path));

    let mut serialized = serde_json::to_string_pretty(&root_value).map_err(|err| {
        ControllerError::Config(format!("MCP yapılandırması JSON olarak üretilemedi: {err}"))
    })?;
    serialized.push('\n');

    let tmp_path = target_path.with_file_name(format!("{file_name}.tmp.{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp_path).map_err(|err| {
            ControllerError::Io(format!(
                "Geçici MCP yapılandırma dosyası oluşturulamadı ({}): {err}",
                tmp_path.display()
            ))
        })?;
        file.write_all(serialized.as_bytes()).map_err(|err| {
            let _ = std::fs::remove_file(&tmp_path);
            ControllerError::Io(format!(
                "Geçici MCP yapılandırma dosyası yazılamadı ({}): {err}",
                tmp_path.display()
            ))
        })?;
        file.sync_all().map_err(|err| {
            let _ = std::fs::remove_file(&tmp_path);
            ControllerError::Io(format!(
                "Geçici MCP yapılandırma dosyası diske aktarılamadı ({}): {err}",
                tmp_path.display()
            ))
        })?;
    }

    if let Err(err) = std::fs::rename(&tmp_path, &target_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ControllerError::Io(format!(
            "MCP yapılandırması atomik olarak güncellenemedi ({}): {err}",
            target_path.display()
        )));
    }

    Ok(target_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Variant::{VT_I4, VT_UI1};

    #[test]
    fn wmi_brightness_variants_use_i4_timeout_and_ui1_brightness() {
        let (timeout_val, brightness_val) = build_wmi_brightness_variants(75);
        let raw_timeout = timeout_val.as_raw();
        let raw_brightness = brightness_val.as_raw();
        unsafe {
            assert_eq!(raw_timeout.Anonymous.Anonymous.vt, VT_I4.0);
            assert_eq!(raw_timeout.Anonymous.Anonymous.Anonymous.lVal, 1);
            assert_eq!(raw_brightness.Anonymous.Anonymous.vt, VT_UI1.0);
            assert_eq!(raw_brightness.Anonymous.Anonymous.Anonymous.bVal, 75);
        }
    }

    #[test]
    fn autostart_command_quotes_path_and_adds_minimized_flag() {
        let cmd = format_autostart_command(Path::new(r"C:\Program Files\BravoCtl\bravo-ctl.exe"));
        assert_eq!(cmd, r#""C:\Program Files\BravoCtl\bravo-ctl.exe" --minimized"#);
    }

    #[test]
    fn task_xml_enabled_parser_handles_omitted_true_false_and_triggers() {
        let omitted_settings_enabled = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3">
  <Settings><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries></Settings>
  <Triggers><LogonTrigger><Enabled>false</Enabled></LogonTrigger></Triggers>
</Task>"#;
        assert!(is_task_xml_enabled(omitted_settings_enabled));

        let explicit_true = build_autostart_task_xml(Path::new(r"C:\Program Files\BravoCtl\bravo-ctl.exe"));
        assert!(is_task_xml_enabled(&explicit_true));
        assert!(explicit_true.contains("<MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>"));
        assert!(explicit_true.contains("<SecurityDescriptor>D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)</SecurityDescriptor>"));
        assert!(explicit_true.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(explicit_true.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(explicit_true.contains("<StopOnIdleEnd>false</StopOnIdleEnd>"));
        assert!(explicit_true.contains("<Count>3</Count>"));
        assert!(explicit_true.contains("<GroupId>S-1-5-32-545</GroupId>"));

        let escaped = build_autostart_task_xml(Path::new(r"C:\Apps\R&D's <Bravo>\bravo-ctl.exe"));
        assert!(escaped.contains("R&amp;D&apos;s &lt;Bravo&gt;"));

        let sid = current_process_user_sid_string().expect("read current user SID");
        assert!(sid.starts_with("S-1-5-"));
        let sd = LocalUserSecurityDescriptor::for_sddl_access("GRGW").expect("create user SDDL");
        assert!(!sd.security_attributes().lpSecurityDescriptor.is_null());

        let explicit_false = r#"<Task><Settings><Enabled>false</Enabled></Settings></Task>"#;
        assert!(!is_task_xml_enabled(explicit_false));

        assert!(!is_task_xml_enabled("ERROR: The system cannot find the file specified."));
    }

    #[test]
    fn power_unit_conversions_handle_zero_voltage() {
        assert_eq!(mw_to_ma(15_000, 0), 0);
        assert_eq!(mwh_to_mah(50_000, 0), 0);
        assert_eq!(mw_to_ma(15_000, 15_000), 1_000);
        assert_eq!(mwh_to_mah(45_000, 11_400), 3_947);
    }

    #[test]
    fn decode_msi_event_code_maps_known_codes_and_masks_high_bits() {
        assert_eq!(decode_msi_event_code(29), Some(SystemEvent::HardwareFnF7Cycle));
        assert_eq!(
            decode_msi_event_code(0x0100 | 29),
            Some(SystemEvent::HardwareFnF7Cycle)
        );
        assert_eq!(
            decode_msi_event_code(4),
            Some(SystemEvent::HardwareCoolerBoostKey)
        );
        assert_eq!(
            decode_msi_event_code(0x8004),
            Some(SystemEvent::HardwareCoolerBoostKey)
        );
        assert_eq!(decode_msi_event_code(121), Some(SystemEvent::HardwareEcoKey));
        assert_eq!(decode_msi_event_code(87), Some(SystemEvent::HardwareWebcamKey));
        assert_eq!(decode_msi_event_code(15), Some(SystemEvent::HardwareWebcamKey));
        assert_eq!(decode_msi_event_code(0), None);
        assert_eq!(decode_msi_event_code(99), None);
        assert_eq!(decode_msi_event_code(255), None);
    }

    #[test]
    fn install_antigravity_mcp_config_preserves_existing_and_creates_backup() {
        let unique = format!(
            "bravo_ctl_mcp_test_{}_{}",
            std::process::id(),
            WINDOW_CLASS_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let temp_dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&temp_dir).expect("create temp test dir");
        let cfg_path = temp_dir.join("mcp_config.json");
        let original = r#"{
  "extraFlag": true,
  "mcpServers": {
    "existing-server": {
      "command": "C:\\Tools\\existing.exe",
      "args": ["serve"],
      "disabled": false
    }
  }
}
"#;
        std::fs::write(&cfg_path, original).expect("seed mcp config");

        let exe_path = Path::new(r"C:\Apps\BravoCtl\bravo-ctl.exe");
        let snippet: Value =
            serde_json::from_str(&mcp_config_json(exe_path)).expect("valid snippet json");
        assert_eq!(snippet["mcpServers"]["bravo-ctl"]["args"], json!(["mcp"]));
        assert_eq!(snippet["mcpServers"]["bravo-ctl"]["disabled"], json!(false));

        let returned = install_antigravity_mcp_config(exe_path, Some(&cfg_path))
            .expect("install mcp config");
        assert_eq!(returned, cfg_path);

        let backup_path = temp_dir.join("mcp_config.json.bak");
        assert!(backup_path.exists(), "expected backup file beside config");
        let backup_text = std::fs::read_to_string(&backup_path).expect("read backup");
        assert_eq!(backup_text, original);

        let updated_text = std::fs::read_to_string(&cfg_path).expect("read updated config");
        let updated: Value = serde_json::from_str(&updated_text).expect("parse updated json");
        assert_eq!(updated["extraFlag"], json!(true));
        assert_eq!(
            updated["mcpServers"]["existing-server"]["command"],
            json!(r"C:\Tools\existing.exe")
        );
        assert_eq!(
            updated["mcpServers"]["bravo-ctl"]["command"],
            json!(r"C:\Apps\BravoCtl\bravo-ctl.exe")
        );
        assert_eq!(updated["mcpServers"]["bravo-ctl"]["args"], json!(["mcp"]));
        assert_eq!(updated["mcpServers"]["bravo-ctl"]["disabled"], json!(false));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
