use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GENERIC_READ, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE};
use winreg::RegKey;

use crate::model::{ControllerError, Result};

pub const KERNCORE_FILENAME: &str = "KernCoreLib64.Sys";
pub const MSIAPCFG_FILENAME: &str = "msiapcfg.dll";
pub const KERNCORE_SHA256: &str =
    "a3c71d0d687f41ebf3970e7e799cd8c4784557ac50d9728b62f4273f9627cffc";
pub const MSIAPCFG_SHA256: &str =
    "d02e23490f28d7636b13d8b2a8a830c00afdc2ba8747cece9ad9a6dd95fe301f";
pub const STANDALONE_DRIVER_DIR: &str = r"C:\ProgramData\BravoCtl\driver";
pub const SYSWOW64_MOF_PATH: &str = r"C:\Windows\SysWOW64\msiapcfg.dll";
pub const LEGACY_MSI_KERNCORE_PATH: &str =
    r"C:\Program Files (x86)\MSI\MSI NBFoundation Service\KernCoreLib64.Sys";
pub const WMI_ACPI_MOF_VALUE: &str = r"%windir%\sysWOW64\msiapcfg.dll";
pub const WINIO_SERVICE_NAME: &str = "WINIO";
pub const MSI_BLOAT_SERVICES: &[&str] = &[
    "MSI_Central_Service",
    "MSI Foundation Service",
    "MSI Sendevsvc",
    "Micro Star SCM",
    "MSI_Companion_Service",
    "Mystic_Light_Service",
    "LightKeeperService",
    "MSIO",
    "EneTechIo",
    "NTIOLib",
];

const SERVICES_ROOT_KEY: &str = r"SYSTEM\CurrentControlSet\Services";
const WINIO_SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\WINIO";
const WMI_ACPI_SERVICE_KEY: &str = r"SYSTEM\CurrentControlSet\Services\WmiAcpi";
const SC_EXIT_SERVICE_ALREADY_RUNNING: i32 = 1056;
const SC_EXIT_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const SC_EXIT_SERVICE_NOT_ACTIVE: i32 = 1062;
const SERVICE_SETTLE_DELAY_MS: u64 = 250;

const WINIO_DEVICE_PATH_UTF16: &[u16] = &[
    b'\\' as u16,
    b'\\' as u16,
    b'.' as u16,
    b'\\' as u16,
    b'W' as u16,
    b'I' as u16,
    b'N' as u16,
    b'I' as u16,
    b'O' as u16,
    0,
];

const SHA256_INIT_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

#[derive(Clone, Debug, Serialize)]
pub struct DriverStatusReport {
    pub winio_registered: bool,
    pub winio_running: bool,
    pub winio_image_path: Option<String>,
    pub winio_start_type: Option<u32>,
    pub is_standalone: bool,
    pub standalone_file_present: bool,
    pub standalone_hash_ok: bool,
    pub msiapcfg_present: bool,
    pub msiapcfg_hash_ok: bool,
    pub wmi_mof_path: Option<String>,
    pub wmi_mof_ok: bool,
    pub msi_bloat_services_present: Vec<String>,
}

impl DriverStatusReport {
    pub fn short_label(&self) -> &'static str {
        if !self.winio_running {
            "WINIO · Kapalı"
        } else if self.is_standalone {
            "WINIO · Bağımsız"
        } else {
            "WINIO · MSI Yolu"
        }
    }

    pub fn mof_label(&self) -> &'static str {
        if !self.msiapcfg_present {
            "MOF · Eksik"
        } else if self.msiapcfg_hash_ok && self.wmi_mof_ok {
            "MOF · Doğrulandı"
        } else {
            "MOF · Uyarı"
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DriverActionReport {
    pub action: String,
    pub dry_run: bool,
    pub success: bool,
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            if let Err(err) = unsafe { CloseHandle(self.0) } {
                eprintln!("[driver] CloseHandle failed: {err}");
            }
        }
    }
}

struct ResolvedDriverSources {
    kerncore_src: PathBuf,
    msiapcfg_src: PathBuf,
}

struct ScOutput {
    code: i32,
    text: String,
}

pub fn sha256_hex(data: &[u8]) -> String {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = SHA256_INIT_STATE;
    let mut schedule = [0u32; 64];

    for block in padded.chunks_exact(64) {
        for (idx, word) in schedule.iter_mut().take(16).enumerate() {
            let off = idx * 4;
            *word = u32::from_be_bytes([
                block[off],
                block[off + 1],
                block[off + 2],
                block[off + 3],
            ]);
        }
        for idx in 16..64 {
            let w15 = schedule[idx - 15];
            let w2 = schedule[idx - 2];
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            schedule[idx] = schedule[idx - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[idx - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for idx in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[idx])
                .wrapping_add(schedule[idx]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(|err| {
        ControllerError::Io(format!("Dosya okunamadı ({}): {err}", path.display()))
    })?;
    Ok(sha256_hex(&bytes))
}

pub fn normalize_service_image_path(raw: &str) -> String {
    let mut normalized = raw.trim().replace('/', "\\");
    loop {
        let trimmed = normalized.trim_matches('"').trim();
        let next = if let Some(rest) = trimmed.strip_prefix(r"\??\") {
            rest
        } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
            rest
        } else if trimmed.len() != normalized.len() {
            trimmed
        } else {
            break;
        };
        normalized = next.to_string();
    }
    normalized.to_ascii_lowercase()
}

pub fn is_standalone_winio_path(raw: &str) -> bool {
    let expected = format!(r"{STANDALONE_DRIVER_DIR}\{KERNCORE_FILENAME}");
    normalize_service_image_path(raw) == normalize_service_image_path(&expected)
}

fn is_expected_wmi_mof_path(raw: &str) -> bool {
    let norm = normalize_service_image_path(raw);
    norm == normalize_service_image_path(WMI_ACPI_MOF_VALUE)
        || norm == normalize_service_image_path(SYSWOW64_MOF_PATH)
}

fn verify_existing_file_hash(path: &Path, expected_sha256: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    match sha256_file(path) {
        Ok(actual) => actual.eq_ignore_ascii_case(expected_sha256),
        Err(err) => {
            eprintln!("[driver] SHA-256 read warning ({}): {err}", path.display());
            false
        }
    }
}

fn verify_file_hash_strict(path: &Path, expected_sha256: &str, label: &str) -> Result<String> {
    let actual = sha256_file(path)?;
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(ControllerError::Config(format!(
            "{label} SHA-256 doğrulaması başarısız ({}): beklenen {expected_sha256}, bulunan {actual}",
            path.display()
        )));
    }
    Ok(actual)
}

fn probe_winio_device_openable() -> bool {
    let handle_result = unsafe {
        CreateFileW(
            PCWSTR::from_raw(WINIO_DEVICE_PATH_UTF16.as_ptr()),
            GENERIC_READ.0,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            HANDLE(ptr::null_mut()),
        )
    };
    match handle_result {
        Ok(handle) => {
            let _guard = OwnedHandle(handle);
            true
        }
        // ERROR_ACCESS_DENIED confirms the \\.\WINIO device object is loaded even without elevation.
        Err(err) => err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0),
    }
}

fn list_present_msi_bloat_services(hklm: &RegKey) -> Vec<String> {
    let mut present = Vec::new();
    for service in MSI_BLOAT_SERVICES {
        let key_path = format!(r"{SERVICES_ROOT_KEY}\{service}");
        if hklm.open_subkey_with_flags(&key_path, KEY_READ).is_ok() {
            present.push((*service).to_string());
        }
    }
    present
}

pub fn inspect_driver_status() -> DriverStatusReport {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let winio_key = hklm.open_subkey_with_flags(WINIO_SERVICE_KEY, KEY_READ).ok();
    let winio_registered = winio_key.is_some();
    let winio_image_path = winio_key
        .as_ref()
        .and_then(|key| key.get_value::<String, _>("ImagePath").ok());
    let winio_start_type = winio_key
        .as_ref()
        .and_then(|key| key.get_value::<u32, _>("Start").ok());
    let is_standalone = winio_image_path
        .as_deref()
        .map(is_standalone_winio_path)
        .unwrap_or(false);

    let winio_running = probe_winio_device_openable();

    let standalone_path = Path::new(STANDALONE_DRIVER_DIR).join(KERNCORE_FILENAME);
    let standalone_file_present = standalone_path.is_file();
    let standalone_hash_ok =
        standalone_file_present && verify_existing_file_hash(&standalone_path, KERNCORE_SHA256);

    let msiapcfg_path = Path::new(SYSWOW64_MOF_PATH);
    let msiapcfg_present = msiapcfg_path.is_file();
    let msiapcfg_hash_ok =
        msiapcfg_present && verify_existing_file_hash(msiapcfg_path, MSIAPCFG_SHA256);

    let wmi_mof_path = hklm
        .open_subkey_with_flags(WMI_ACPI_SERVICE_KEY, KEY_READ)
        .ok()
        .and_then(|key| key.get_value::<String, _>("MofImagePath").ok());
    let wmi_mof_ok = wmi_mof_path
        .as_deref()
        .map(is_expected_wmi_mof_path)
        .unwrap_or(false);

    let msi_bloat_services_present = list_present_msi_bloat_services(&hklm);

    DriverStatusReport {
        winio_registered,
        winio_running,
        winio_image_path,
        winio_start_type,
        is_standalone,
        standalone_file_present,
        standalone_hash_ok,
        msiapcfg_present,
        msiapcfg_hash_ok,
        wmi_mof_path,
        wmi_mof_ok,
        msi_bloat_services_present,
    }
}

fn candidate_driver_paths(
    source_dir: Option<&Path>,
    filename: &str,
    fallback_path: &Path,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = source_dir {
        candidates.push(dir.join(filename));
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join("driver").join(filename));
            if let Some(parent_dir) = exe_dir.parent() {
                candidates.push(parent_dir.join("driver").join(filename));
            }
        }
    }
    candidates.push(Path::new(STANDALONE_DRIVER_DIR).join(filename));
    candidates.push(fallback_path.to_path_buf());
    candidates
}

fn resolve_and_verify_sources(source_dir: Option<&Path>) -> Result<ResolvedDriverSources> {
    let kerncore_candidates =
        candidate_driver_paths(source_dir, KERNCORE_FILENAME, Path::new(LEGACY_MSI_KERNCORE_PATH));
    let msiapcfg_candidates =
        candidate_driver_paths(source_dir, MSIAPCFG_FILENAME, Path::new(SYSWOW64_MOF_PATH));

    let kerncore_src = kerncore_candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            ControllerError::Config(format!(
                "{KERNCORE_FILENAME} bulunamadı (--source-dir ile sürücü klasörünü belirtin)"
            ))
        })?;
    let msiapcfg_src = msiapcfg_candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            ControllerError::Config(format!(
                "{MSIAPCFG_FILENAME} bulunamadı (--source-dir ile sürücü klasörünü belirtin)"
            ))
        })?;

    verify_file_hash_strict(&kerncore_src, KERNCORE_SHA256, KERNCORE_FILENAME)?;
    verify_file_hash_strict(&msiapcfg_src, MSIAPCFG_SHA256, MSIAPCFG_FILENAME)?;

    Ok(ResolvedDriverSources {
        kerncore_src,
        msiapcfg_src,
    })
}

fn is_process_elevated() -> Result<bool> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(|err| {
        ControllerError::System(format!("Süreç erişim belirteci açılamadı: {err}"))
    })?;
    let _guard = OwnedHandle(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_len: u32 = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
    }
    .map_err(|err| ControllerError::System(format!("Yükseltme (UAC) bilgisi okunamadı: {err}")))?;

    Ok(elevation.TokenIsElevated != 0)
}

fn elevated_command_hint(subcommand: &str, source_dir: Option<&Path>) -> String {
    let exe_display = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "bravo-ctl.exe".to_string());
    let extra = match source_dir {
        Some(dir) => format!(" --source-dir '{}'", dir.display()),
        None => String::new(),
    };
    format!(
        "Start-Process powershell -Verb RunAs -ArgumentList \"-NoExit -Command `\"& '{exe_display}' {subcommand}{extra}`\"\""
    )
}

fn ensure_elevated(subcommand: &str, source_dir: Option<&Path>) -> Result<()> {
    if is_process_elevated()? {
        return Ok(());
    }
    let hint = elevated_command_hint(subcommand, source_dir);
    Err(ControllerError::PermissionDenied(format!(
        "Bu işlem için Yönetici (UAC) yetkisi gerekiyor. Yönetici PowerShell ile çalıştırın:\n  {hint}"
    )))
}

fn run_sc(args: &[&str]) -> Result<ScOutput> {
    let mut cmd = Command::new("sc.exe");
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().map_err(|err| {
        ControllerError::System(format!("sc.exe çalıştırılamadı ({args:?}): {err}"))
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout} {stderr}").trim().replace(['\r', '\n'], " ");
    let code = output.status.code().unwrap_or(-1);
    Ok(ScOutput {
        code,
        text: combined,
    })
}

fn paths_match_ignoring_case(left: &Path, right: &Path) -> bool {
    normalize_service_image_path(&left.to_string_lossy())
        == normalize_service_image_path(&right.to_string_lossy())
}

fn ensure_verified_copy(
    src: &Path,
    dst: &Path,
    expected_sha256: &str,
    label: &str,
) -> Result<bool> {
    if dst.is_file() && verify_existing_file_hash(dst, expected_sha256) {
        return Ok(false);
    }
    if !paths_match_ignoring_case(src, dst) {
        fs::copy(src, dst).map_err(|err| {
            ControllerError::Io(format!(
                "{label} kopyalanamadı ({} -> {}): {err}",
                src.display(),
                dst.display()
            ))
        })?;
    }
    verify_file_hash_strict(dst, expected_sha256, label)?;
    Ok(true)
}

fn build_install_plan_steps(
    sources: &ResolvedDriverSources,
    status: &DriverStatusReport,
) -> Vec<String> {
    let target_kerncore = Path::new(STANDALONE_DRIVER_DIR).join(KERNCORE_FILENAME);
    let target_msiapcfg = Path::new(STANDALONE_DRIVER_DIR).join(MSIAPCFG_FILENAME);
    let mut steps = vec![
        format!(
            "SHA-256 doğrulandı: {} ({KERNCORE_SHA256})",
            sources.kerncore_src.display()
        ),
        format!(
            "SHA-256 doğrulandı: {} ({MSIAPCFG_SHA256})",
            sources.msiapcfg_src.display()
        ),
        format!("Klasör hazırla: {STANDALONE_DRIVER_DIR}"),
        format!(
            "Dosya kopyala/doğrula: {} -> {}",
            sources.kerncore_src.display(),
            target_kerncore.display()
        ),
        format!(
            "Dosya kopyala/doğrula: {} -> {}",
            sources.msiapcfg_src.display(),
            target_msiapcfg.display()
        ),
    ];

    if status.msiapcfg_present && status.msiapcfg_hash_ok {
        steps.push(format!(
            "Korunacak (hash geçerli): {SYSWOW64_MOF_PATH}"
        ));
    } else {
        steps.push(format!(
            "Geri yükle: {} -> {SYSWOW64_MOF_PATH}",
            sources.msiapcfg_src.display()
        ));
    }

    if status.wmi_mof_ok {
        steps.push(format!(
            "Kayıt defteri zaten doğru: {WMI_ACPI_SERVICE_KEY}\\MofImagePath"
        ));
    } else {
        steps.push(format!(
            "Kayıt defteri ayarla: {WMI_ACPI_SERVICE_KEY}\\MofImagePath = {WMI_ACPI_MOF_VALUE}"
        ));
    }

    let sc_verb = if status.winio_registered {
        "config"
    } else {
        "create"
    };
    steps.push(format!(
        "Servis durdur (çalışıyorsa): sc.exe stop {WINIO_SERVICE_NAME}"
    ));
    steps.push(format!(
        "Servis yapılandır: sc.exe {sc_verb} {WINIO_SERVICE_NAME} type= kernel start= auto error= normal binPath= \"{}\"",
        target_kerncore.display()
    ));
    steps.push(format!(
        "Servis başlat ve \\\\.\\WINIO doğrula: sc.exe start {WINIO_SERVICE_NAME}"
    ));
    steps
}

pub fn install_standalone_driver(
    source_dir: Option<&Path>,
    dry_run: bool,
) -> Result<DriverActionReport> {
    let sources = resolve_and_verify_sources(source_dir)?;
    let initial_status = inspect_driver_status();

    if dry_run {
        return Ok(DriverActionReport {
            action: "driver-install".to_string(),
            dry_run: true,
            success: true,
            steps: build_install_plan_steps(&sources, &initial_status),
            warnings: Vec::new(),
        });
    }

    ensure_elevated("driver-install", source_dir)?;

    let mut steps = Vec::new();
    let mut warnings = Vec::new();

    steps.push(format!(
        "SHA-256 doğrulandı: {}",
        sources.kerncore_src.display()
    ));
    steps.push(format!(
        "SHA-256 doğrulandı: {}",
        sources.msiapcfg_src.display()
    ));

    let standalone_dir = Path::new(STANDALONE_DRIVER_DIR);
    fs::create_dir_all(standalone_dir).map_err(|err| {
        ControllerError::Io(format!(
            "Bağımsız sürücü klasörü oluşturulamadı ({STANDALONE_DRIVER_DIR}): {err}"
        ))
    })?;
    steps.push(format!("Klasör hazırlandı: {STANDALONE_DRIVER_DIR}"));

    let target_kerncore = standalone_dir.join(KERNCORE_FILENAME);
    let target_msiapcfg = standalone_dir.join(MSIAPCFG_FILENAME);
    let need_kerncore_write =
        !(target_kerncore.is_file() && verify_existing_file_hash(&target_kerncore, KERNCORE_SHA256));

    // Stop WINIO before overwriting an image file it may currently map in kernel memory.
    let stop_out = run_sc(&["stop", WINIO_SERVICE_NAME])?;
    if stop_out.code == 0 {
        steps.push(format!("Çalışan {WINIO_SERVICE_NAME} servisi durduruldu."));
        thread::sleep(Duration::from_millis(SERVICE_SETTLE_DELAY_MS));
    } else if stop_out.code == SC_EXIT_SERVICE_NOT_ACTIVE
        || stop_out.code == SC_EXIT_SERVICE_DOES_NOT_EXIST
    {
        steps.push(format!(
            "{WINIO_SERVICE_NAME} durdurulmadı (zaten durmuş veya kayıtlı değil)."
        ));
    } else {
        warnings.push(format!(
            "sc.exe stop {WINIO_SERVICE_NAME} kod {}: {}",
            stop_out.code, stop_out.text
        ));
    }

    if need_kerncore_write {
        ensure_verified_copy(
            &sources.kerncore_src,
            &target_kerncore,
            KERNCORE_SHA256,
            KERNCORE_FILENAME,
        )?;
        steps.push(format!(
            "Kopyalandı ve doğrulandı: {}",
            target_kerncore.display()
        ));
    } else {
        steps.push(format!(
            "Zaten mevcut ve SHA-256 doğrulandı: {}",
            target_kerncore.display()
        ));
    }

    if ensure_verified_copy(
        &sources.msiapcfg_src,
        &target_msiapcfg,
        MSIAPCFG_SHA256,
        MSIAPCFG_FILENAME,
    )? {
        steps.push(format!(
            "Kopyalandı ve doğrulandı: {}",
            target_msiapcfg.display()
        ));
    } else {
        steps.push(format!(
            "Zaten mevcut ve SHA-256 doğrulandı: {}",
            target_msiapcfg.display()
        ));
    }

    let syswow64_path = Path::new(SYSWOW64_MOF_PATH);
    if ensure_verified_copy(
        &sources.msiapcfg_src,
        syswow64_path,
        MSIAPCFG_SHA256,
        MSIAPCFG_FILENAME,
    )? {
        steps.push(format!("Geri yüklendi ve doğrulandı: {SYSWOW64_MOF_PATH}"));
    } else {
        steps.push(format!("Korundu (SHA-256 doğrulandı): {SYSWOW64_MOF_PATH}"));
    }

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let current_mof = hklm
        .open_subkey_with_flags(WMI_ACPI_SERVICE_KEY, KEY_READ)
        .ok()
        .and_then(|key| key.get_value::<String, _>("MofImagePath").ok());
    if current_mof
        .as_deref()
        .map(is_expected_wmi_mof_path)
        .unwrap_or(false)
    {
        steps.push(format!(
            "Kayıt defteri zaten doğru: {WMI_ACPI_SERVICE_KEY}\\MofImagePath"
        ));
    } else {
        let wmi_key = hklm
            .open_subkey_with_flags(WMI_ACPI_SERVICE_KEY, KEY_SET_VALUE)
            .map_err(|err| {
                ControllerError::Io(format!("{WMI_ACPI_SERVICE_KEY} açılamadı: {err}"))
            })?;
        wmi_key
            .set_value("MofImagePath", &WMI_ACPI_MOF_VALUE)
            .map_err(|err| {
                ControllerError::Io(format!(
                    "{WMI_ACPI_SERVICE_KEY}\\MofImagePath yazılamadı: {err}"
                ))
            })?;
        steps.push(format!(
            "Ayarlandı: {WMI_ACPI_SERVICE_KEY}\\MofImagePath = {WMI_ACPI_MOF_VALUE}"
        ));
    }

    let bin_path = target_kerncore.to_string_lossy().into_owned();
    let sc_verb = if hklm
        .open_subkey_with_flags(WINIO_SERVICE_KEY, KEY_READ)
        .is_ok()
    {
        "config"
    } else {
        "create"
    };
    let config_out = run_sc(&[
        sc_verb,
        WINIO_SERVICE_NAME,
        "type=",
        "kernel",
        "start=",
        "auto",
        "error=",
        "normal",
        "binPath=",
        &bin_path,
    ])?;
    if config_out.code != 0 {
        return Err(ControllerError::System(format!(
            "sc.exe {sc_verb} {WINIO_SERVICE_NAME} başarısız (kod {}): {}",
            config_out.code, config_out.text
        )));
    }
    steps.push(format!(
        "{WINIO_SERVICE_NAME} servisi '{sc_verb}' ile bağımsız yola ayarlandı (Start=Auto)."
    ));

    let start_out = run_sc(&["start", WINIO_SERVICE_NAME])?;
    if start_out.code == 0 {
        steps.push(format!("{WINIO_SERVICE_NAME} servisi başlatıldı."));
    } else if start_out.code == SC_EXIT_SERVICE_ALREADY_RUNNING {
        warnings.push(format!("{WINIO_SERVICE_NAME} servisi zaten çalışıyordu."));
    } else {
        return Err(ControllerError::System(format!(
            "sc.exe start {WINIO_SERVICE_NAME} başarısız (kod {}): {}",
            start_out.code, start_out.text
        )));
    }

    thread::sleep(Duration::from_millis(SERVICE_SETTLE_DELAY_MS));
    if !probe_winio_device_openable() {
        return Err(ControllerError::System(
            r"WINIO başlatıldı ancak \\.\WINIO aygıtı açılamadı.".to_string(),
        ));
    }
    steps.push(r"Doğrulandı: \\.\WINIO aygıtı canlı olarak erişilebilir.".to_string());

    Ok(DriverActionReport {
        action: "driver-install".to_string(),
        dry_run: false,
        success: true,
        steps,
        warnings,
    })
}

pub fn uninstall_standalone_driver(dry_run: bool) -> Result<DriverActionReport> {
    if dry_run {
        return Ok(DriverActionReport {
            action: "driver-uninstall".to_string(),
            dry_run: true,
            success: true,
            steps: vec![
                format!("Servis durdur: sc.exe stop {WINIO_SERVICE_NAME}"),
                format!("Servis sil: sc.exe delete {WINIO_SERVICE_NAME}"),
                format!("Klasör sil: {STANDALONE_DRIVER_DIR}"),
                format!("Korunacak: {SYSWOW64_MOF_PATH} ve {WMI_ACPI_SERVICE_KEY}\\MofImagePath"),
            ],
            warnings: Vec::new(),
        });
    }

    ensure_elevated("driver-uninstall", None)?;

    let mut steps = Vec::new();
    let mut warnings = Vec::new();

    let stop_out = run_sc(&["stop", WINIO_SERVICE_NAME])?;
    if stop_out.code == 0 {
        steps.push(format!("{WINIO_SERVICE_NAME} servisi durduruldu."));
        thread::sleep(Duration::from_millis(SERVICE_SETTLE_DELAY_MS));
    } else if stop_out.code == SC_EXIT_SERVICE_NOT_ACTIVE
        || stop_out.code == SC_EXIT_SERVICE_DOES_NOT_EXIST
    {
        steps.push(format!(
            "{WINIO_SERVICE_NAME} zaten durmuş veya kayıtlı değildi."
        ));
    } else {
        warnings.push(format!(
            "sc.exe stop {WINIO_SERVICE_NAME} kod {}: {}",
            stop_out.code, stop_out.text
        ));
    }

    let del_out = run_sc(&["delete", WINIO_SERVICE_NAME])?;
    if del_out.code == 0 {
        steps.push(format!("{WINIO_SERVICE_NAME} servisi silindi."));
    } else if del_out.code == SC_EXIT_SERVICE_DOES_NOT_EXIST {
        warnings.push(format!("{WINIO_SERVICE_NAME} servisi zaten yoktu."));
    } else {
        return Err(ControllerError::System(format!(
            "sc.exe delete {WINIO_SERVICE_NAME} başarısız (kod {}): {}",
            del_out.code, del_out.text
        )));
    }

    let standalone_dir = Path::new(STANDALONE_DRIVER_DIR);
    if standalone_dir.exists() {
        fs::remove_dir_all(standalone_dir).map_err(|err| {
            ControllerError::Io(format!(
                "Bağımsız sürücü klasörü silinemedi ({STANDALONE_DRIVER_DIR}): {err}"
            ))
        })?;
        steps.push(format!("Klasör silindi: {STANDALONE_DRIVER_DIR}"));
    } else {
        steps.push(format!("Klasör zaten yoktu: {STANDALONE_DRIVER_DIR}"));
    }

    steps.push(format!(
        "Korundu (WmiAcpi için gerekli): {SYSWOW64_MOF_PATH}"
    ));

    Ok(DriverActionReport {
        action: "driver-uninstall".to_string(),
        dry_run: false,
        success: true,
        steps,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn normalize_and_standalone_path_detection() {
        let cases = [
            (r"\??\C:\ProgramData\BravoCtl\driver\KernCoreLib64.Sys", true),
            (r#""\??\c:/programdata/bravoctl/driver/kerncorelib64.sys""#, true),
            (r#"\??\"C:\PROGRAMDATA\BRAVOCTL\DRIVER\KERNCORELIB64.SYS""#, true),
            (r"\\?\C:\ProgramData\BravoCtl\driver\KernCoreLib64.sys", true),
            (
                r"\??\C:\Program Files (x86)\MSI\MSI NBFoundation Service\KernCoreLib64.sys",
                false,
            ),
            ("", false),
        ];

        for (raw, expected) in cases {
            assert_eq!(
                is_standalone_winio_path(raw),
                expected,
                "unexpected result for '{raw}' (normalized='{}')",
                normalize_service_image_path(raw)
            );
        }

        assert_eq!(
            normalize_service_image_path(r#"\??\"C:/Temp/KernCoreLib64.SYS""#),
            r"c:\temp\kerncorelib64.sys"
        );
    }

    #[test]
    fn inspect_driver_status_non_admin_smoke_and_labels() {
        let report = inspect_driver_status();
        assert!(matches!(
            report.short_label(),
            "WINIO · Bağımsız" | "WINIO · MSI Yolu" | "WINIO · Kapalı"
        ));
        assert!(matches!(
            report.mof_label(),
            "MOF · Doğrulandı" | "MOF · Uyarı" | "MOF · Eksik"
        ));

        let standalone_running = DriverStatusReport {
            winio_registered: true,
            winio_running: true,
            winio_image_path: Some(r"\??\C:\ProgramData\BravoCtl\driver\KernCoreLib64.Sys".into()),
            winio_start_type: Some(2),
            is_standalone: true,
            standalone_file_present: true,
            standalone_hash_ok: true,
            msiapcfg_present: true,
            msiapcfg_hash_ok: true,
            wmi_mof_path: Some(WMI_ACPI_MOF_VALUE.into()),
            wmi_mof_ok: true,
            msi_bloat_services_present: Vec::new(),
        };
        assert_eq!(standalone_running.short_label(), "WINIO · Bağımsız");
        assert_eq!(standalone_running.mof_label(), "MOF · Doğrulandı");

        let legacy_running = DriverStatusReport {
            is_standalone: false,
            msiapcfg_hash_ok: false,
            ..standalone_running.clone()
        };
        assert_eq!(legacy_running.short_label(), "WINIO · MSI Yolu");
        assert_eq!(legacy_running.mof_label(), "MOF · Uyarı");

        let stopped_missing = DriverStatusReport {
            winio_running: false,
            msiapcfg_present: false,
            ..standalone_running
        };
        assert_eq!(stopped_missing.short_label(), "WINIO · Kapalı");
        assert_eq!(stopped_missing.mof_label(), "MOF · Eksik");
    }

    #[test]
    fn install_dry_run_verifies_staged_driver_files() {
        let staged_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("driver");
        let report = install_standalone_driver(Some(&staged_dir), true)
            .expect("dry-run install should succeed against staged driver files");
        assert_eq!(report.action, "driver-install");
        assert!(report.dry_run);
        assert!(report.success);
        assert!(!report.steps.is_empty());

        let uninstall_report =
            uninstall_standalone_driver(true).expect("dry-run uninstall should succeed");
        assert_eq!(uninstall_report.action, "driver-uninstall");
        assert!(uninstall_report.dry_run);
        assert!(uninstall_report.success);
    }

    #[test]
    fn install_dry_run_rejects_mismatched_sha256() {
        let temp_dir = std::env::temp_dir().join(format!(
            "bravo_ctl_driver_bad_hash_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        fs::write(temp_dir.join(KERNCORE_FILENAME), b"tampered-sys").expect("write bad sys");
        fs::write(temp_dir.join(MSIAPCFG_FILENAME), b"tampered-dll").expect("write bad dll");

        let err = install_standalone_driver(Some(&temp_dir), true)
            .expect_err("tampered files must be rejected");
        assert!(matches!(err, ControllerError::Config(_)));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
