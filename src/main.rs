#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analytics;
mod cli;
mod controller;
mod driver;
mod ec;
mod fan_art;
mod ipc;
mod mcp;
mod model;
mod osd_vfx;
mod osd_win;
mod profiles;
mod system_win;
mod telemetry_store;
mod tray;
mod ui_bridge;

slint::include_modules!();

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use clap::Parser;
use slint::{ComponentHandle, Timer, TimerMode};

use crate::controller::BravoController;
use crate::tray::{TrayAction, TrayManager};
use crate::ui_bridge::SharedState;

const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\BravoCtl_SingleInstance";
const SCREENSHOT_TICK_MS: u64 = 320;
const SCREENSHOT_FILES: [(i32, &str); 5] = [
    (0, "tab_0_genel.png"),
    (1, "tab_1_egriler.png"),
    (2, "tab_2_donanim.png"),
    (3, "tab_3_ai.png"),
    (4, "tab_4_tani.png"),
];

fn main() {
    #[cfg(target_os = "windows")]
    attach_parent_console_if_cli();

    let args = cli::CliArgs::parse();

    if let Some(command) = args.command {
        if let Err(err) = cli::run_cli(command, args.dry_run, args.json) {
            eprintln!("Hata: {err}");
            std::process::exit(1);
        }
        return;
    }

    let is_screenshot_mode = args.screenshot_dir.is_some();
    install_panic_and_lifecycle_logger();

    #[cfg(target_os = "windows")]
    let _instance_guard = if !is_screenshot_mode {
        match acquire_single_instance() {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                if !args.minimized {
                    activate_existing_instance();
                }
                return;
            }
            Err(err) => {
                append_runtime_log(&format!(
                    "Single-instance mutex warning (pid={}): {err}",
                    std::process::id()
                ));
                eprintln!("[main] single-instance mutex warning: {err}");
                None
            }
        }
    } else {
        None
    };

    if let Err(err) = run_gui(args.dry_run, args.minimized, args.screenshot_dir) {
        if !is_screenshot_mode {
            append_runtime_log(&format!(
                "GUI fatal startup/runtime error (pid={}): {err}",
                std::process::id()
            ));
        }
        eprintln!("BravoCtl başlatılamadı: {err}");
        std::process::exit(1);
    }
}

fn run_gui(
    dry_run: bool,
    minimized: bool,
    screenshot_dir: Option<PathBuf>,
) -> Result<(), String> {
    let is_screenshot_mode = screenshot_dir.is_some();
    if !is_screenshot_mode {
        append_runtime_log(&format!(
            "GUI start (pid={}, minimized_arg={}, dry_run={})",
            std::process::id(),
            minimized,
            dry_run
        ));
    }
    let controller = BravoController::open(dry_run)
        .map_err(|err| format!("Denetleyici açılamadı: {err}"))?;
    let shared = SharedState::new(controller, !is_screenshot_mode);

    let ui = AppWindow::new().map_err(|err| format!("Slint penceresi oluşturulamadı: {err}"))?;

    let (tray_tx, tray_rx) = mpsc::channel::<TrayAction>();
    let tray_rx = Rc::new(RefCell::new(tray_rx));

    let tray_holder: Rc<RefCell<Option<TrayManager>>> = Rc::new(RefCell::new(None));
    if !is_screenshot_mode {
        let tray_waker_ui = ui.as_weak();
        let tray_waker_tx_notifier = ui_bridge::create_tray_dispatcher(
            tray_waker_ui,
            Arc::clone(&shared),
            Rc::clone(&tray_holder),
            Rc::clone(&tray_rx),
        );

        match TrayManager::new_with_wake(tray_tx, tray_waker_tx_notifier) {
            Ok(manager) => {
                *tray_holder.borrow_mut() = Some(manager);
            }
            Err(err) => {
                ui_bridge::clear_tray_dispatcher();
                append_runtime_log(&format!("Tray initialization warning: {err}"));
                eprintln!("[tray] sistem tepsisi simgesi oluşturulamadı: {err}");
            }
        }
    }

    let _timers = ui_bridge::wire_ui(
        &ui,
        Arc::clone(&shared),
        Rc::clone(&tray_holder),
        is_screenshot_mode,
    );

    let (_sys_events, _msi_events, _ipc_server) = if !is_screenshot_mode {
        let hotkeys_flag = ui_bridge::hotkeys_enabled_flag(&shared);
        let (sys_tx, sys_rx) = mpsc::channel::<system_win::SystemEvent>();
        let msi_handle = match system_win::spawn_msi_event_watcher(sys_tx.clone()) {
            Ok(handle) => Some(handle),
            Err(err) => {
                eprintln!("[msi-events] MSI_Event dinleyici başlatılamadı: {err}");
                None
            }
        };
        let sys_handle = match system_win::spawn_system_event_watcher(sys_tx, hotkeys_flag) {
            Ok(handle) => {
                shared.set_system_event_hwnd(handle.raw_hwnd_handle());
                let ui_weak = ui.as_weak();
                let shared_sys = Arc::clone(&shared);
                let _reader = std::thread::Builder::new()
                    .name("bravo-sys-events".to_string())
                    .spawn(move || {
                        while let Ok(event) = sys_rx.recv() {
                            let ui_weak_inner = ui_weak.clone();
                            let shared_inner = Arc::clone(&shared_sys);
                            if let Err(err) = slint::invoke_from_event_loop(move || {
                                if let Some(app) = ui_weak_inner.upgrade() {
                                    ui_bridge::handle_system_event(&app, &shared_inner, event);
                                }
                            }) {
                                eprintln!("[sys-events] event loop dispatch failed: {err}");
                                break;
                            }
                        }
                    });
                Some(handle)
            }
            Err(err) => {
                append_runtime_log(&format!("System event watcher failed: {err}"));
                eprintln!("[sys-events] watcher başlatılamadı: {err}");
                None
            }
        };

        let ipc_ui_weak = ui.as_weak();
        let ipc_shared = Arc::clone(&shared);
        let ipc_handle = match ipc::IpcServerHandle::spawn(move |method, params| {
            ui_bridge::handle_ipc_rpc(&ipc_shared, &ipc_ui_weak, method, params)
        }) {
            Ok(handle) => Some(handle),
            Err(err) => {
                append_runtime_log(&format!("Named pipe server failed: {err}"));
                eprintln!("[ipc] Named pipe sunucusu başlatılamadı: {err}");
                None
            }
        };

        (sys_handle, msi_handle, ipc_handle)
    } else {
        (None, None, None)
    };

    let screenshot_error: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let screenshot_timer = if let Some(dir) = screenshot_dir {
        fs::create_dir_all(&dir).map_err(|err| {
            format!(
                "Ekran görüntüsü klasörü oluşturulamadı ({}): {err}",
                dir.display()
            )
        })?;
        // Collect a few real live samples so the overview spline and analytics tab render real curves.
        for sample_idx in 0..4 {
            ui_bridge::refresh_telemetry_full(&ui, &shared, &tray_holder);
            if sample_idx < 3 {
                std::thread::sleep(Duration::from_millis(220));
            }
        }
        ui.set_active_tab(0);
        ui.show()
            .map_err(|err| format!("Pencere gösterilemedi: {err}"))?;
        ui.window().request_redraw();

        let timer = Timer::default();
        let step = Rc::new(Cell::new(0usize));
        let ui_weak = ui.as_weak();
        let shared_shot = Arc::clone(&shared);
        let err_slot = Rc::clone(&screenshot_error);
        timer.start(
            TimerMode::Repeated,
            Duration::from_millis(SCREENSHOT_TICK_MS),
            move || {
                let Some(app) = ui_weak.upgrade() else {
                    let _ = slint::quit_event_loop();
                    return;
                };

                let current = step.get();
                if current == 0 {
                    app.window().request_redraw();
                    step.set(1);
                    return;
                }

                let idx = current - 1;
                if let Some(&(_tab_id, file_name)) = SCREENSHOT_FILES.get(idx) {
                    let out_path = dir.join(file_name);
                    if let Err(err) = capture_window_png(&app, &out_path) {
                        *err_slot.borrow_mut() = Some(err);
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    println!("[screenshot] saved {}", out_path.display());

                    if let Some(&(next_tab, _)) = SCREENSHOT_FILES.get(idx + 1) {
                        if next_tab == 3 {
                            ui_bridge::sync_ai_panel(&app, &shared_shot, true);
                        }
                        app.set_active_tab(next_tab);
                        app.window().request_redraw();
                        step.set(current + 1);
                    } else {
                        app.set_active_tab(0);
                        app.window().set_size(slint::LogicalSize::new(1920.0, 1017.0));
                        app.window().request_redraw();
                        step.set(current + 1);
                    }
                } else if idx == SCREENSHOT_FILES.len() {
                    let full_path = dir.join("tab_0_genel_1080p.png");
                    if let Err(err) = capture_window_png(&app, &full_path) {
                        *err_slot.borrow_mut() = Some(err);
                    } else {
                        println!("[screenshot] saved {}", full_path.display());
                    }
                    if let Err(err) = capture_osd_preview_pngs(&app, &dir) {
                        *err_slot.borrow_mut() = Some(err);
                    }
                    let _ = slint::quit_event_loop();
                } else {
                    let _ = slint::quit_event_loop();
                }
            },
        );
        Some(timer)
    } else {
        let start_hidden = minimized
            || shared
                .controller
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .store
                .config
                .start_in_tray;
        let has_tray = tray_holder.borrow().is_some();
        if !(start_hidden && has_tray) {
            ui_bridge::refresh_telemetry_full(&ui, &shared, &tray_holder);
            ui.show()
                .map_err(|err| format!("Pencere gösterilemedi: {err}"))?;
            system_win::apply_pearl_titlebar_for_current_process();
            system_win::bring_main_window_to_front();
            Timer::single_shot(Duration::from_millis(32), || {
                system_win::apply_pearl_titlebar_for_current_process();
                system_win::bring_main_window_to_front();
            });
        }
        None
    };

    let run_result = slint::run_event_loop_until_quit();
    if !is_screenshot_mode {
        append_runtime_log(&format!(
            "GUI event loop exited (pid={}, ok={})",
            std::process::id(),
            run_result.is_ok()
        ));
    }
    drop(screenshot_timer);
    drop(_ipc_server);
    drop(_msi_events);
    drop(_sys_events);
    drop(_timers);
    shared.shutdown_osd();
    ui_bridge::clear_tray_dispatcher();
    tray_holder.borrow_mut().take();

    if !is_screenshot_mode {
        if let Err(err) = shared
            .controller
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_exit()
        {
            eprintln!("BravoCtl: çıkış sırasında geri yükleme hatası: {err}");
        }
    }

    run_result.map_err(|err| format!("Olay döngüsü hatası: {err}"))?;

    if let Some(err) = screenshot_error.borrow_mut().take() {
        return Err(err);
    }

    Ok(())
}

fn capture_osd_preview_pngs(app: &AppWindow, dir: &Path) -> Result<(), String> {
    let scenario = match app.get_active_scenario() {
        0 => crate::model::Scenario::Extreme,
        1 => crate::model::Scenario::Balanced,
        2 => crate::model::Scenario::Silent,
        3 => crate::model::Scenario::SuperBattery,
        _ => crate::model::Scenario::User,
    };
    let cpu_temp = app.get_cpu_temp().clamp(0, 120) as u8;
    let gpu_temp = app.get_gpu_temp().clamp(0, 120) as u8;
    let cpu_rpm = app.get_cpu_rpm().max(0) as u32;
    let gpu_rpm = app.get_gpu_rpm().max(0) as u32;
    let target_slot = crate::osd_vfx::scenario_to_osd_slot(scenario) as f32;

    let scenario_state = crate::osd_vfx::OsdScenarioState {
        target: scenario,
        from_slot: (target_slot - 1.0).rem_euclid(5.0),
        spring_pos: target_slot,
        cpu_temp,
        gpu_temp,
        cpu_rpm,
        gpu_rpm,
        cooler_boost: app.get_cooler_boost(),
        source_badge: "Fn+F7".to_string(),
        progress: 0.28,
        anim_age_sec: 0.56,
        turbine_angle_cpu: 0.45,
        turbine_angle_gpu: -0.32,
    };
    let (sw, sh, srgba) = crate::osd_vfx::render_osd_scenario_frame_rgba(&scenario_state);
    let spng = encode_png_rgba(sw, sh, &srgba)?;
    let spath = dir.join("osd_scenario.png");
    fs::write(&spath, spng)
        .map_err(|err| format!("OSD senaryo PNG yazılamadı ({}): {err}", spath.display()))?;
    println!("[screenshot] saved {}", spath.display());

    let boost_state = crate::osd_vfx::OsdBoostState {
        enabled: true,
        cpu_temp,
        gpu_temp,
        cpu_rpm: cpu_rpm.max(5820),
        gpu_rpm: gpu_rpm.max(5440),
        source_badge: "Boost Tuşu".to_string(),
        progress: 0.24,
        anim_age_sec: 0.56,
        turbine_angle: 0.68,
    };
    let (bw, bh, brgba) = crate::osd_vfx::render_osd_boost_frame_rgba(&boost_state);
    let bpng = encode_png_rgba(bw, bh, &brgba)?;
    let bpath = dir.join("osd_cooler_boost.png");
    fs::write(&bpath, bpng)
        .map_err(|err| format!("OSD boost PNG yazılamadı ({}): {err}", bpath.display()))?;
    println!("[screenshot] saved {}", bpath.display());

    let off_boost_state = crate::osd_vfx::OsdBoostState {
        enabled: false,
        cpu_temp,
        gpu_temp,
        cpu_rpm,
        gpu_rpm,
        source_badge: String::new(),
        progress: 0.0,
        anim_age_sec: 0.56,
        turbine_angle: 0.0,
    };
    let (ow, oh, orgba) = crate::osd_vfx::render_osd_boost_frame_rgba(&off_boost_state);
    let opng = encode_png_rgba(ow, oh, &orgba)?;
    let opath = dir.join("osd_cooler_boost_off.png");
    fs::write(&opath, opng)
        .map_err(|err| format!("OSD kapalı boost PNG yazılamadı ({}): {err}", opath.display()))?;
    println!("[screenshot] saved {}", opath.display());

    let info_state = crate::osd_vfx::OsdInfoState {
        title: "Pil Şarj Sınırı".to_string(),
        subtitle: "Maksimum %80".to_string(),
        accent_rgb: (84, 194, 138),
        source_badge: String::new(),
        progress: 0.26,
        anim_age_sec: 0.56,
    };
    let (iw, ih, irgba) = crate::osd_vfx::render_osd_info_frame_rgba(&info_state);
    let ipng = encode_png_rgba(iw, ih, &irgba)?;
    let ipath = dir.join("osd_info.png");
    fs::write(&ipath, ipng)
        .map_err(|err| format!("OSD info PNG yazılamadı ({}): {err}", ipath.display()))?;
    println!("[screenshot] saved {}", ipath.display());
    Ok(())
}

fn capture_window_png(app: &AppWindow, path: &Path) -> Result<(), String> {
    let buffer = app
        .window()
        .take_snapshot()
        .map_err(|err| format!("take_snapshot başarısız ({}): {err}", path.display()))?;
    let width = buffer.width();
    let height = buffer.height();
    let png = encode_png_rgba(width, height, buffer.as_bytes())?;
    fs::write(path, png)
        .map_err(|err| format!("PNG yazılamadı ({}): {err}", path.display()))
}

pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err("PNG dimensions must be non-zero".to_string());
    }
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "PNG width overflow".to_string())?;
    let expected = row_bytes
        .checked_mul(height as usize)
        .ok_or_else(|| "PNG size overflow".to_string())?;
    if rgba.len() != expected {
        return Err(format!(
            "RGBA buffer length mismatch: expected {expected}, got {}",
            rgba.len()
        ));
    }

    let raw_len = (row_bytes + 1) * (height as usize);
    let mut raw = Vec::with_capacity(raw_len);
    for row in 0..(height as usize) {
        raw.push(0u8); // Filter type: None
        let start = row * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    let zlib = zlib_store(&raw);

    let mut out = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // Bit depth
    ihdr[9] = 6; // Color type: RGBA
    ihdr[10] = 0; // Compression: deflate
    ihdr[11] = 0; // Filter: adaptive
    ihdr[12] = 0; // Interlace: none
    write_png_chunk(&mut out, b"IHDR", &ihdr);
    write_png_chunk(&mut out, b"IDAT", &zlib);
    write_png_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn zlib_store(raw: &[u8]) -> Vec<u8> {
    const MAX_BLOCK: usize = 65_535;
    let block_count = (raw.len() + MAX_BLOCK - 1) / MAX_BLOCK;
    let mut out = Vec::with_capacity(2 + raw.len() + block_count * 5 + 4);
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: no dict, check bits valid

    let mut offset = 0usize;
    while offset < raw.len() {
        let end = (offset + MAX_BLOCK).min(raw.len());
        let chunk = &raw[offset..end];
        let is_final = end == raw.len();
        out.push(if is_final { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
        offset = end;
    }

    let adler = adler32(raw);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    let len = data.len() as u32;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);

    let mut crc = crc32_update(0xFFFF_FFFF, chunk_type);
    crc = crc32_update(crc, data) ^ 0xFFFF_FFFF;
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

const MAX_RUNTIME_LOG_BYTES: u64 = 64 * 1024;

fn runtime_log_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join("BravoCtl").join("runtime.log"))
}

fn append_runtime_log(event: &str) {
    let Some(path) = runtime_log_path() else {
        return;
    };
    append_runtime_log_to(&path, event);
}

fn append_runtime_log_to(path: &Path, event: &str) {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() > MAX_RUNTIME_LOG_BYTES {
            let prev = path.with_extension("log.prev");
            let _ = fs::remove_file(&prev);
            let _ = fs::rename(path, &prev);
        }
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(file, "[{ts}] {event}");
    }
}

fn install_panic_and_lifecycle_logger() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        append_runtime_log(&format!(
            "PANIC (pid={}) at {loc}: {payload}",
            std::process::id()
        ));
        default_hook(info);
    }));
}

#[cfg(target_os = "windows")]
fn attach_parent_console_if_cli() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.is_empty() {
        return;
    }
    // Pure GUI launch flags (e.g. autostart `--minimized`) and piped MCP stdio
    // must never attach to a parent console.
    let is_gui_only = raw_args.iter().all(|a| a == "--minimized");
    let is_mcp = raw_args.iter().any(|a| a == "mcp");
    if is_gui_only || is_mcp {
        return;
    }

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const FILE_TYPE_UNKNOWN: u32 = 0x0000;
    const FILE_TYPE_CHAR: u32 = 0x0002;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn SetStdHandle(n_std_handle: u32, h_handle: isize) -> i32;
        fn GetFileType(h_file: isize) -> u32;
    }

    let is_redirected = |handle: isize| -> bool {
        if handle == 0 || handle == -1 {
            return false;
        }
        let ft = unsafe { GetFileType(handle) };
        ft != FILE_TYPE_UNKNOWN && ft != FILE_TYPE_CHAR
    };

    unsafe {
        // Preserve already-redirected stdout/stderr pipes or files (e.g. `bravo-ctl status --json | ...`)
        // because AttachConsole overwrites process standard handles with the parent console screen buffer.
        let orig_out = GetStdHandle(STD_OUTPUT_HANDLE);
        let orig_err = GetStdHandle(STD_ERROR_HANDLE);
        let keep_out = is_redirected(orig_out);
        let keep_err = is_redirected(orig_err);

        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            if keep_out {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, orig_out);
            }
            if keep_err {
                let _ = SetStdHandle(STD_ERROR_HANDLE, orig_err);
            }
        }
    }
}

#[cfg(target_os = "windows")]
struct SingleInstanceGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn is_existing_instance_mutex_error(hresult: windows::core::HRESULT) -> bool {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
    hresult == ERROR_ACCESS_DENIED.to_hresult() || hresult == ERROR_ALREADY_EXISTS.to_hresult()
}

#[cfg(target_os = "windows")]
fn acquire_single_instance() -> Result<Option<SingleInstanceGuard>, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let name = HSTRING::from(SINGLE_INSTANCE_MUTEX_NAME);
    let sd_opt = system_win::LocalUserSecurityDescriptor::for_sddl_access("GA").ok();
    let sa_opt = sd_opt.as_ref().map(|sd| sd.security_attributes());
    let sa_ptr = sa_opt.as_ref().map(|sa| sa as *const _);

    let handle = match unsafe { CreateMutexW(sa_ptr, false, &name) } {
        Ok(h) => h,
        Err(err) if is_existing_instance_mutex_error(err.code()) => {
            return Ok(None);
        }
        Err(err) => return Err(format!("CreateMutexW failed: {err}")),
    };
    let last_err = unsafe { GetLastError() };
    if last_err == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        return Ok(None);
    }
    Ok(Some(SingleInstanceGuard { handle }))
}

#[cfg(target_os = "windows")]
fn activate_existing_instance() {
    system_win::allow_any_foreground_window();
    // Never call raw ShowWindow(SW_RESTORE) across processes on a Slint winit HWND that started hidden,
    // because bypassing Slint's WindowAdapter::set_visible(true) maps an unpainted white surface.
    let _ = ipc::call_gui_ipc("bravo_show_window", &serde_json::json!({}));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_png_rgba_produces_valid_signature_and_chunks() {
        let pixels = [255u8, 0, 0, 255, 0, 255, 0, 255];
        let png = encode_png_rgba(2, 1, &pixels).expect("encode 2x1 png");
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 2);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 1);
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        let iend_crc = u32::from_be_bytes([
            png[png.len() - 4],
            png[png.len() - 3],
            png[png.len() - 2],
            png[png.len() - 1],
        ]);
        assert_eq!(iend_crc, 0xAE42_6082);
    }

    #[test]
    fn encode_png_rgba_rejects_bad_dimensions_or_length() {
        assert!(encode_png_rgba(0, 1, &[]).is_err());
        assert!(encode_png_rgba(2, 2, &[0u8; 4]).is_err());
    }

    #[test]
    fn runtime_log_rotates_cleanly_at_64kb_with_turkish_utf8() {
        let dir = std::env::temp_dir().join(format!("bravo_rtlog_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_path = dir.join("runtime.log");
        let seed = "ğüşiöçĞÜŞİÖÇ ".repeat(4000); // > 64 KB multi-byte UTF-8
        fs::create_dir_all(&dir).expect("create test dir");
        fs::write(&log_path, seed.as_bytes()).expect("write seed");
        assert!(fs::metadata(&log_path).expect("meta").len() > MAX_RUNTIME_LOG_BYTES);

        append_runtime_log_to(&log_path, "Yeni satır — Türkçe UTF-8 testi");
        let prev_path = log_path.with_extension("log.prev");
        assert!(prev_path.is_file(), "expected rotated runtime.log.prev");
        let fresh = fs::read_to_string(&log_path).expect("valid utf8 after rotation");
        assert!(fresh.contains("Yeni satır — Türkçe UTF-8 testi"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn existing_instance_mutex_error_treats_access_denied_as_running_instance() {
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INVALID_NAME};
        assert!(is_existing_instance_mutex_error(ERROR_ACCESS_DENIED.to_hresult()));
        assert!(is_existing_instance_mutex_error(ERROR_ALREADY_EXISTS.to_hresult()));
        assert!(!is_existing_instance_mutex_error(ERROR_INVALID_NAME.to_hresult()));
    }
}
