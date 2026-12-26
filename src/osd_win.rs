use std::f32::consts::TAU;
use std::ffi::c_void;
use std::ptr;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
    RegisterClassExW, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    UpdateLayeredWindow, HWND_TOPMOST, MSG, PM_REMOVE, SPI_GETWORKAREA, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ULW_ALPHA, WM_DESTROY,
    WNDCLASSEXW, WNDCLASS_STYLES, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::model::Scenario;
use crate::osd_vfx::{
    render_osd_boost_frame_rgba, render_osd_info_frame_rgba, render_osd_scenario_frame_rgba,
    scenario_to_osd_slot, write_bgra_premultiplied, OsdBoostState, OsdInfoState, OsdScenarioState,
    SCENARIO_OSD_H, SCENARIO_OSD_W,
};

const OSD_CLASS_NAME: PCWSTR = w!("BravoCtlOsdVfxClass");
const OSD_WINDOW_NAME: PCWSTR = w!("BravoCtl OSD");
const OSD_BOTTOM_MARGIN_PX: i32 = 40;

const FRAME_INTERVAL: Duration = Duration::from_millis(16);
const DISPLAY_DURATION_SEC: f32 = 1.8;
const ENTER_DURATION_SEC: f32 = 0.17;
const EXIT_DURATION_SEC: f32 = 0.14;
const ENTER_SLIDE_PX: f32 = 7.0;
const EXIT_SLIDE_PX: f32 = 5.0;

const BOOST_SPIN_DURATION_SEC: f32 = 0.42;
const BOOST_SPIN_BURST_RAD: f32 = TAU / 3.0; // 120 deg crystalline detent burst

const SPRING_STIFFNESS_K: f32 = 340.0;
const SPRING_SUBSTEPS: usize = 4;
const MAX_FRAME_DT_SEC: f32 = 0.05;

#[derive(Clone, Debug)]
pub enum OsdCommand {
    ShowScenario {
        target: Scenario,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        cooler_boost: bool,
        source_badge: String,
    },
    ShowCoolerBoost {
        enabled: bool,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        source_badge: String,
    },
    ShowInfo {
        title: String,
        subtitle: String,
        accent_rgb: (u8, u8, u8),
        source_badge: String,
    },
    Shutdown,
}

struct OsdControllerInner {
    tx: Sender<OsdCommand>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for OsdControllerInner {
    fn drop(&mut self) {
        if let Err(err) = self.tx.send(OsdCommand::Shutdown) {
            eprintln!("[bravo-osd-win] Failed to send shutdown command to OSD thread: {err}");
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                if let Err(panic_payload) = handle.join() {
                    eprintln!("[bravo-osd-win] OSD thread terminated abnormally: {panic_payload:?}");
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct OsdController {
    inner: Arc<OsdControllerInner>,
}

impl OsdController {
    pub fn spawn() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<OsdCommand>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);

        let handle = thread::Builder::new()
            .name("bravo-osd-vfx".to_string())
            .spawn(move || osd_thread_main(rx, ready_tx))
            .map_err(|err| format!("Failed to spawn bravo-osd-vfx thread: {err}"))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                inner: Arc::new(OsdControllerInner {
                    tx,
                    worker: Mutex::new(Some(handle)),
                }),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(err) => {
                let _ = handle.join();
                Err(format!("OSD initialization channel closed prematurely: {err}"))
            }
        }
    }

    pub fn send(&self, cmd: OsdCommand) {
        if let Err(err) = self.inner.tx.send(cmd) {
            eprintln!("[bravo-osd-win] Failed to enqueue OSD command (thread disconnected): {err}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_scenario(
        &self,
        target: Scenario,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        cooler_boost: bool,
        source_badge: impl Into<String>,
    ) {
        self.send(OsdCommand::ShowScenario {
            target,
            cpu_temp,
            gpu_temp,
            cpu_rpm,
            gpu_rpm,
            cooler_boost,
            source_badge: source_badge.into(),
        });
    }

    pub fn show_cooler_boost(
        &self,
        enabled: bool,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        source_badge: impl Into<String>,
    ) {
        self.send(OsdCommand::ShowCoolerBoost {
            enabled,
            cpu_temp,
            gpu_temp,
            cpu_rpm,
            gpu_rpm,
            source_badge: source_badge.into(),
        });
    }

    pub fn show_info(
        &self,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        accent_rgb: (u8, u8, u8),
        source_badge: impl Into<String>,
    ) {
        self.send(OsdCommand::ShowInfo {
            title: title.into(),
            subtitle: subtitle.into(),
            accent_rgb,
            source_badge: source_badge.into(),
        });
    }
}

enum ActiveOsd {
    Scenario {
        target: Scenario,
        from_slot: f32,
        spring_pos: f32,
        spring_vel: f32,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        cooler_boost: bool,
        source_badge: String,
    },
    Boost {
        enabled: bool,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        source_badge: String,
        base_angle: f32,
        turbine_angle: f32,
        spin_elapsed: f32,
    },
    Info {
        title: String,
        subtitle: String,
        accent_rgb: (u8, u8, u8),
        source_badge: String,
    },
}

impl ActiveOsd {
    fn is_settled(&self) -> bool {
        match self {
            Self::Info { .. } => true,
            Self::Boost {
                enabled,
                spin_elapsed,
                ..
            } => !*enabled || *spin_elapsed >= BOOST_SPIN_DURATION_SEC,
            Self::Scenario {
                target,
                spring_pos,
                spring_vel,
                ..
            } => {
                let goal = scenario_to_osd_slot(*target) as f32;
                (*spring_pos - goal).abs() < 0.0005 && *spring_vel == 0.0
            }
        }
    }

    fn advance(&mut self, dt: f32) {
        match self {
            Self::Scenario {
                target,
                spring_pos,
                spring_vel,
                ..
            } => {
                let goal = scenario_to_osd_slot(*target) as f32;
                let damping = 2.0 * SPRING_STIFFNESS_K.sqrt();
                let sub_dt = dt / SPRING_SUBSTEPS as f32;
                for _ in 0..SPRING_SUBSTEPS {
                    let accel =
                        -SPRING_STIFFNESS_K * (*spring_pos - goal) - damping * (*spring_vel);
                    *spring_vel += accel * sub_dt;
                    *spring_pos += *spring_vel * sub_dt;
                }
                if (*spring_pos - goal).abs() < 0.002 && spring_vel.abs() < 0.02 {
                    *spring_pos = goal;
                    *spring_vel = 0.0;
                }
            }
            Self::Boost {
                enabled,
                base_angle,
                turbine_angle,
                spin_elapsed,
                ..
            } => {
                if *enabled && *spin_elapsed < BOOST_SPIN_DURATION_SEC {
                    *spin_elapsed = (*spin_elapsed + dt.max(0.0)).min(BOOST_SPIN_DURATION_SEC);
                    let t = (*spin_elapsed / BOOST_SPIN_DURATION_SEC).clamp(0.0, 1.0);
                    let ease_out = 1.0 - (1.0 - t).powi(4);
                    *turbine_angle = (*base_angle + BOOST_SPIN_BURST_RAD * ease_out).rem_euclid(TAU);
                }
            }
            Self::Info { .. } => {}
        }
    }

    fn render(&self, progress: f32, anim_age_sec: f32) -> (u32, u32, Vec<u8>) {
        match self {
            Self::Scenario {
                target,
                from_slot,
                spring_pos,
                cpu_temp,
                gpu_temp,
                cpu_rpm,
                gpu_rpm,
                cooler_boost,
                source_badge,
                ..
            } => render_osd_scenario_frame_rgba(&OsdScenarioState {
                target: *target,
                from_slot: *from_slot,
                spring_pos: *spring_pos,
                cpu_temp: *cpu_temp,
                gpu_temp: *gpu_temp,
                cpu_rpm: *cpu_rpm,
                gpu_rpm: *gpu_rpm,
                cooler_boost: *cooler_boost,
                source_badge: source_badge.clone(),
                progress,
                anim_age_sec,
                turbine_angle_cpu: 0.0,
                turbine_angle_gpu: 0.0,
            }),
            Self::Boost {
                enabled,
                cpu_temp,
                gpu_temp,
                cpu_rpm,
                gpu_rpm,
                source_badge,
                turbine_angle,
                ..
            } => render_osd_boost_frame_rgba(&OsdBoostState {
                enabled: *enabled,
                cpu_temp: *cpu_temp,
                gpu_temp: *gpu_temp,
                cpu_rpm: *cpu_rpm,
                gpu_rpm: *gpu_rpm,
                source_badge: source_badge.clone(),
                progress,
                anim_age_sec,
                turbine_angle: *turbine_angle,
            }),
            Self::Info {
                title,
                subtitle,
                accent_rgb,
                source_badge,
            } => render_osd_info_frame_rgba(&OsdInfoState {
                title: title.clone(),
                subtitle: subtitle.clone(),
                accent_rgb: *accent_rgb,
                source_badge: source_badge.clone(),
                progress,
                anim_age_sec,
            }),
        }
    }
}

struct OsdRuntime {
    active: Option<ActiveOsd>,
    is_visible: bool,
    enter_elapsed_sec: f32,
    anim_age_sec: f32,
    dismiss_elapsed_sec: f32,
    last_tick: Instant,
    cached_rgba: Option<(u32, u32, Vec<u8>)>,
    cached_work_area: Option<RECT>,
    last_presented_alpha: f32,
    last_presented_slide: i32,
}

impl OsdRuntime {
    fn new() -> Self {
        Self {
            active: None,
            is_visible: false,
            enter_elapsed_sec: 0.0,
            anim_age_sec: 0.0,
            dismiss_elapsed_sec: 0.0,
            last_tick: Instant::now(),
            cached_rgba: None,
            cached_work_area: None,
            last_presented_alpha: -1.0,
            last_presented_slide: i32::MIN,
        }
    }

    fn clear_cache(&mut self) {
        self.cached_rgba = None;
        self.last_presented_alpha = -1.0;
        self.last_presented_slide = i32::MIN;
        if !self.is_visible {
            self.cached_work_area = None;
        }
    }

    fn apply_command(&mut self, cmd: OsdCommand) -> bool {
        match cmd {
            OsdCommand::Shutdown => return true,
            OsdCommand::ShowScenario {
                target,
                cpu_temp,
                gpu_temp,
                cpu_rpm,
                gpu_rpm,
                cooler_boost,
                source_badge,
            } => {
                let was_showing_scenario = matches!(self.active, Some(ActiveOsd::Scenario { .. }));
                if let Some(ActiveOsd::Scenario {
                    target: cur_target,
                    from_slot,
                    spring_pos,
                    cpu_temp: cur_cpu_t,
                    gpu_temp: cur_gpu_t,
                    cpu_rpm: cur_cpu_rpm,
                    gpu_rpm: cur_gpu_rpm,
                    cooler_boost: cur_cb,
                    source_badge: cur_badge,
                    ..
                }) = &mut self.active
                {
                    *from_slot = *spring_pos;
                    *cur_target = target;
                    *cur_cpu_t = cpu_temp;
                    *cur_gpu_t = gpu_temp;
                    *cur_cpu_rpm = cpu_rpm;
                    *cur_gpu_rpm = gpu_rpm;
                    *cur_cb = cooler_boost;
                    *cur_badge = source_badge;
                } else {
                    let initial_slot = scenario_to_osd_slot(target) as f32;
                    self.active = Some(ActiveOsd::Scenario {
                        target,
                        from_slot: initial_slot,
                        spring_pos: initial_slot,
                        spring_vel: 0.0,
                        cpu_temp,
                        gpu_temp,
                        cpu_rpm,
                        gpu_rpm,
                        cooler_boost,
                        source_badge,
                    });
                }
                self.anim_age_sec = 0.0;
                self.dismiss_elapsed_sec = 0.0;
                if !was_showing_scenario {
                    self.enter_elapsed_sec = 0.0;
                } else {
                    // Keep the dock open without blinking on rapid Fn+F7 cycling
                    self.enter_elapsed_sec = self.enter_elapsed_sec.max(ENTER_DURATION_SEC);
                }
                self.last_tick = Instant::now();
            }
            OsdCommand::ShowCoolerBoost {
                enabled,
                cpu_temp,
                gpu_temp,
                cpu_rpm,
                gpu_rpm,
                source_badge,
            } => {
                let prev_angle = match &self.active {
                    Some(ActiveOsd::Boost { turbine_angle, .. }) => *turbine_angle,
                    _ => 0.0,
                };
                let was_showing_boost = matches!(self.active, Some(ActiveOsd::Boost { .. }));
                let spin_elapsed = if enabled { 0.0 } else { BOOST_SPIN_DURATION_SEC };
                let base_angle = if enabled { prev_angle } else { 0.0 };
                self.active = Some(ActiveOsd::Boost {
                    enabled,
                    cpu_temp,
                    gpu_temp,
                    cpu_rpm,
                    gpu_rpm,
                    source_badge,
                    base_angle,
                    turbine_angle: base_angle,
                    spin_elapsed,
                });
                self.anim_age_sec = 0.0;
                self.dismiss_elapsed_sec = 0.0;
                if !was_showing_boost {
                    self.enter_elapsed_sec = 0.0;
                } else {
                    self.enter_elapsed_sec = self.enter_elapsed_sec.max(ENTER_DURATION_SEC);
                }
                self.last_tick = Instant::now();
            }
            OsdCommand::ShowInfo {
                title,
                subtitle,
                accent_rgb,
                source_badge,
            } => {
                let was_showing_info = matches!(self.active, Some(ActiveOsd::Info { .. }));
                self.active = Some(ActiveOsd::Info {
                    title,
                    subtitle,
                    accent_rgb,
                    source_badge,
                });
                self.anim_age_sec = 0.0;
                self.dismiss_elapsed_sec = 0.0;
                if !was_showing_info {
                    self.enter_elapsed_sec = 0.0;
                } else {
                    self.enter_elapsed_sec = self.enter_elapsed_sec.max(ENTER_DURATION_SEC);
                }
                self.last_tick = Instant::now();
            }
        }
        self.clear_cache();
        false
    }

    fn compute_envelope(&self) -> (f32, i32, f32) {
        let enter_t = (self.enter_elapsed_sec / ENTER_DURATION_SEC).clamp(0.0, 1.0);
        let enter_ease = 1.0 - (1.0 - enter_t).powi(4);

        let exit_start = (DISPLAY_DURATION_SEC - EXIT_DURATION_SEC).max(0.0);
        let (exit_alpha, exit_slide) = if self.dismiss_elapsed_sec > exit_start {
            let t = ((self.dismiss_elapsed_sec - exit_start) / EXIT_DURATION_SEC).clamp(0.0, 1.0);
            let ease_in = t * t * t;
            (1.0 - ease_in, ease_in * EXIT_SLIDE_PX)
        } else {
            (1.0, 0.0)
        };

        let global_alpha = (enter_ease * exit_alpha).clamp(0.0, 1.0);
        let slide_y = ((1.0 - enter_ease) * ENTER_SLIDE_PX + exit_slide).round() as i32;
        let progress = (1.0 - self.dismiss_elapsed_sec / DISPLAY_DURATION_SEC).clamp(0.0, 1.0);
        (global_alpha, slide_y, progress)
    }
}

struct LayeredWindow {
    hwnd: HWND,
    hdc_mem: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl LayeredWindow {
    fn create() -> Result<Self, String> {
        unsafe {
            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|err| format!("GetModuleHandleW failed for OSD window: {err}"))?;
            let hinstance: HINSTANCE = module.into();

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: WNDCLASS_STYLES(0),
                lpfnWndProc: Some(osd_wnd_proc),
                hInstance: hinstance,
                lpszClassName: OSD_CLASS_NAME,
                ..Default::default()
            };
            let atom = RegisterClassExW(&wc);
            if atom == 0 {
                let last_err = windows::core::Error::from_win32();
                if last_err.code().0 != 0x8007_0582_u32 as i32 {
                    return Err(format!("RegisterClassExW failed for OSD window: {last_err}"));
                }
            }

            let ex_style = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(
                ex_style,
                OSD_CLASS_NAME,
                OSD_WINDOW_NAME,
                WS_POPUP,
                0,
                0,
                SCENARIO_OSD_W as i32,
                SCENARIO_OSD_H as i32,
                HWND::default(),
                windows::Win32::UI::WindowsAndMessaging::HMENU::default(),
                hinstance,
                None,
            )
            .map_err(|err| format!("CreateWindowExW failed for OSD window: {err}"))?;

            let hdc_mem = CreateCompatibleDC(HDC::default());
            if hdc_mem.0.is_null() {
                let _ = DestroyWindow(hwnd);
                return Err("CreateCompatibleDC failed for OSD layered surface".to_string());
            }

            let mut win = Self {
                hwnd,
                hdc_mem,
                bitmap: HBITMAP(ptr::null_mut()),
                old_obj: HGDIOBJ(ptr::null_mut()),
                bits: ptr::null_mut(),
                width: 0,
                height: 0,
            };
            if let Err(err) = win.ensure_surface(SCENARIO_OSD_W, SCENARIO_OSD_H) {
                drop(win);
                return Err(err);
            }
            Ok(win)
        }
    }

    fn ensure_surface(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.width == width && self.height == height && !self.bitmap.0.is_null() {
            return Ok(());
        }

        self.release_bitmap();

        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut raw_bits: *mut c_void = ptr::null_mut();
            let bitmap = CreateDIBSection(
                self.hdc_mem,
                &bmi,
                DIB_RGB_COLORS,
                &mut raw_bits,
                None,
                0,
            )
            .map_err(|err| {
                format!("CreateDIBSection failed for OSD surface ({width}x{height}): {err}")
            })?;
            if bitmap.0.is_null() || raw_bits.is_null() {
                if !bitmap.0.is_null() {
                    let _ = DeleteObject(bitmap);
                }
                return Err(format!(
                    "CreateDIBSection returned null buffer ({width}x{height})"
                ));
            }

            let old = SelectObject(self.hdc_mem, bitmap);
            if self.old_obj.0.is_null() {
                self.old_obj = old;
            }
            self.bitmap = bitmap;
            self.bits = raw_bits.cast::<u8>();
            self.width = width;
            self.height = height;
            Ok(())
        }
    }

    fn release_bitmap(&mut self) {
        unsafe {
            if !self.bitmap.0.is_null() {
                if !self.old_obj.0.is_null() {
                    let _ = SelectObject(self.hdc_mem, self.old_obj);
                    self.old_obj = HGDIOBJ(ptr::null_mut());
                }
                let _ = DeleteObject(self.bitmap);
                self.bitmap = HBITMAP(ptr::null_mut());
            }
            self.bits = ptr::null_mut();
            self.width = 0;
            self.height = 0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        global_alpha: f32,
        slide_y: i32,
        work_area: RECT,
        needs_show: bool,
    ) -> Result<(), String> {
        self.ensure_surface(width, height)?;

        let byte_len = (width * height * 4) as usize;
        let out_bgra = unsafe { std::slice::from_raw_parts_mut(self.bits, byte_len) };
        write_bgra_premultiplied(rgba, out_bgra, global_alpha);

        let (x, y) = compute_osd_position_in(work_area, width as i32, height as i32, slide_y);
        let pt_dst = POINT { x, y };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: width as i32,
            cy: height as i32,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        unsafe {
            let _ = GdiFlush();
            UpdateLayeredWindow(
                self.hwnd,
                HDC::default(),
                Some(&pt_dst),
                Some(&size),
                self.hdc_mem,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|err| format!("UpdateLayeredWindow failed: {err}"))?;

            if needs_show {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
                .map_err(|err| format!("SetWindowPos failed while showing OSD: {err}"))?;
            }
        }
        Ok(())
    }

    fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for LayeredWindow {
    fn drop(&mut self) {
        self.release_bitmap();
        unsafe {
            if !self.hdc_mem.0.is_null() {
                let _ = DeleteDC(self.hdc_mem);
                self.hdc_mem = HDC(ptr::null_mut());
            }
            if !self.hwnd.0.is_null() {
                if let Err(err) = DestroyWindow(self.hwnd) {
                    eprintln!("[bravo-osd-win] DestroyWindow failed for OSD window: {err}");
                }
                self.hwnd = HWND(ptr::null_mut());
            }
        }
    }
}

fn osd_thread_main(rx: mpsc::Receiver<OsdCommand>, ready_tx: mpsc::SyncSender<Result<(), String>>) {
    let mut window = match LayeredWindow::create() {
        Ok(win) => {
            let _ = ready_tx.send(Ok(()));
            win
        }
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let mut runtime = OsdRuntime::new();
    let mut next_deadline: Option<Instant> = None;
    let exit_start = (DISPLAY_DURATION_SEC - EXIT_DURATION_SEC).max(0.0);

    loop {
        let mut woke_from_hold = false;
        let mut got_command = false;

        if runtime.active.is_none() {
            if runtime.is_visible {
                window.hide();
                runtime.is_visible = false;
            }
            runtime.clear_cache();
            pump_messages();

            // 0% CPU while idle: block until the next OSD command arrives
            match rx.recv() {
                Ok(cmd) => {
                    if runtime.apply_command(cmd) {
                        break;
                    }
                    got_command = true;
                    next_deadline = Some(Instant::now());
                }
                Err(_) => break,
            }
        } else {
            let can_hold_sleep = runtime.enter_elapsed_sec >= ENTER_DURATION_SEC
                && runtime.dismiss_elapsed_sec < exit_start
                && runtime.active.as_ref().is_some_and(ActiveOsd::is_settled)
                && runtime.is_visible
                && runtime.cached_rgba.is_some();

            if can_hold_sleep {
                let remaining =
                    Duration::from_secs_f32((exit_start - runtime.dismiss_elapsed_sec).max(0.0));
                // 0% CPU during steady hold: block until fade-out begins or a new command arrives
                match rx.recv_timeout(remaining) {
                    Ok(cmd) => {
                        if runtime.apply_command(cmd) {
                            break;
                        }
                        got_command = true;
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        woke_from_hold = true;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                next_deadline = Some(Instant::now());
            } else {
                let deadline = next_deadline.unwrap_or_else(Instant::now);
                let wait_for = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait_for) {
                    Ok(cmd) => {
                        if runtime.apply_command(cmd) {
                            break;
                        }
                        got_command = true;
                        next_deadline = Some(Instant::now());
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        }

        // Drain any burst of rapid queued commands so only the newest target drives this frame
        let mut should_exit = false;
        while let Ok(cmd) = rx.try_recv() {
            if runtime.apply_command(cmd) {
                should_exit = true;
                break;
            }
            got_command = true;
            next_deadline = Some(Instant::now());
        }
        if should_exit {
            break;
        }

        pump_messages();

        let now = Instant::now();
        let raw_dt = now.duration_since(runtime.last_tick).as_secs_f32();
        let dt = if woke_from_hold && !got_command {
            raw_dt.max(0.0)
        } else {
            raw_dt.clamp(0.0, MAX_FRAME_DT_SEC)
        };
        runtime.last_tick = now;

        runtime.enter_elapsed_sec += dt;
        runtime.anim_age_sec += dt;
        runtime.dismiss_elapsed_sec += dt;

        if runtime.dismiss_elapsed_sec >= DISPLAY_DURATION_SEC {
            runtime.active = None;
            if runtime.is_visible {
                window.hide();
                runtime.is_visible = false;
            }
            runtime.clear_cache();
            next_deadline = None;
            continue;
        }

        if runtime.active.is_some() {
            let (global_alpha, slide_y, progress) = runtime.compute_envelope();
            let anim_age_sec = runtime.anim_age_sec;
            let mut rendered_new = false;
            {
                let active = runtime.active.as_mut().expect("active checked");
                if !active.is_settled() {
                    active.advance(dt);
                    runtime.cached_rgba = Some(active.render(progress, anim_age_sec));
                    rendered_new = true;
                } else if runtime.cached_rgba.is_none() {
                    runtime.cached_rgba = Some(active.render(progress, anim_age_sec));
                    rendered_new = true;
                }
            }

            let needs_show = !runtime.is_visible;
            let skip_present = !needs_show
                && !rendered_new
                && (global_alpha - runtime.last_presented_alpha).abs() < 0.002
                && slide_y == runtime.last_presented_slide;

            if !skip_present {
                let work_area = *runtime.cached_work_area.get_or_insert_with(query_work_area);
                let (w, h, rgba) = runtime.cached_rgba.as_ref().expect("rgba cached");
                match window.present(rgba, *w, *h, global_alpha, slide_y, work_area, needs_show) {
                    Ok(()) => {
                        runtime.is_visible = true;
                        runtime.last_presented_alpha = global_alpha;
                        runtime.last_presented_slide = slide_y;
                    }
                    Err(err) => {
                        eprintln!("[bravo-osd-win] {err}");
                        runtime.active = None;
                        if runtime.is_visible {
                            window.hide();
                            runtime.is_visible = false;
                        }
                        runtime.clear_cache();
                        next_deadline = None;
                        continue;
                    }
                }
            }

            let base_deadline = next_deadline.unwrap_or(now);
            next_deadline = Some((base_deadline + FRAME_INTERVAL).max(Instant::now()));
        }
    }

    if runtime.is_visible {
        window.hide();
    }
}

fn query_work_area() -> RECT {
    let mut work = RECT::default();
    let res = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if let Err(err) = res {
        eprintln!("[bravo-osd-win] SPI_GETWORKAREA failed ({err}); falling back to 1920x1080.");
        return RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
    }
    work
}

fn compute_osd_position_in(work: RECT, width: i32, height: i32, slide_y: i32) -> (i32, i32) {
    let work_w = work.right - work.left;
    let x = work.left + (work_w - width) / 2;
    let y = work.bottom - height - OSD_BOTTOM_MARGIN_PX + slide_y;
    (x, y)
}

fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn osd_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boost_spin_burst_animates_for_042s_and_settles_to_zero_cpu_hold() {
        let mut runtime = OsdRuntime::new();
        assert!(!runtime.apply_command(OsdCommand::ShowCoolerBoost {
            enabled: true,
            cpu_temp: 78,
            gpu_temp: 44,
            cpu_rpm: 6400,
            gpu_rpm: 6100,
            source_badge: "Boost Tuşu".to_string(),
        }));

        let active = runtime.active.as_mut().expect("boost active");
        assert!(
            !active.is_settled(),
            "enabled Cooler Boost must animate its spin burst before settling"
        );

        // Advance halfway (0.21s): quartic ease-out 1 - (1 - 0.5)^4 = 0.9375 of 120 deg burst.
        active.advance(0.21);
        assert!(!active.is_settled());
        if let ActiveOsd::Boost { turbine_angle, .. } = active {
            assert!(
                *turbine_angle > BOOST_SPIN_BURST_RAD * 0.90
                    && *turbine_angle < BOOST_SPIN_BURST_RAD,
                "expected strong quartic ease-out spin angle at t=0.21s, got {turbine_angle:.3}"
            );
        } else {
            panic!("expected ActiveOsd::Boost");
        }

        // Complete the 0.42s burst and confirm steady-state 0% CPU settle.
        active.advance(0.22);
        assert!(
            active.is_settled(),
            "Cooler Boost must settle after 0.42s so steady hold uses 0% CPU"
        );
        if let ActiveOsd::Boost { turbine_angle, .. } = active {
            assert!(
                (*turbine_angle - BOOST_SPIN_BURST_RAD).abs() < 1e-4,
                "settled spin angle should land at 120 deg (2pi/3), got {turbine_angle:.4}"
            );
        }

        // Turning Cooler Boost OFF settles immediately without unnecessary spin frames.
        assert!(!runtime.apply_command(OsdCommand::ShowCoolerBoost {
            enabled: false,
            cpu_temp: 52,
            gpu_temp: 40,
            cpu_rpm: 2600,
            gpu_rpm: 2400,
            source_badge: "Boost Tuşu".to_string(),
        }));
        assert!(runtime.active.as_ref().unwrap().is_settled());
    }

    #[test]
    fn envelope_uses_snappy_quartic_enter_017s_and_asymmetric_exit_014s() {
        assert!((ENTER_DURATION_SEC - 0.17).abs() < 1e-6);
        assert!((EXIT_DURATION_SEC - 0.14).abs() < 1e-6);

        let mut rt = OsdRuntime::new();
        rt.enter_elapsed_sec = 0.085; // 50% of 0.17s enter
        rt.dismiss_elapsed_sec = 0.085;
        let (alpha_mid_enter, slide_mid_enter, _) = rt.compute_envelope();
        assert!(
            alpha_mid_enter > 0.93,
            "quartic ease-out should reach >93% alpha halfway through enter, got {alpha_mid_enter:.3}"
        );
        assert!(slide_mid_enter <= 1);

        // Steady hold window [0.17s .. 1.66s]
        rt.enter_elapsed_sec = 0.50;
        rt.dismiss_elapsed_sec = 1.00;
        let (alpha_hold, slide_hold, _) = rt.compute_envelope();
        assert!((alpha_hold - 1.0).abs() < 1e-6);
        assert_eq!(slide_hold, 0);

        // Halfway through 0.14s exit ([1.66s .. 1.80s] -> 1.73s)
        rt.dismiss_elapsed_sec = DISPLAY_DURATION_SEC - EXIT_DURATION_SEC * 0.5;
        let (alpha_mid_exit, slide_mid_exit, _) = rt.compute_envelope();
        assert!((alpha_mid_exit - 0.875).abs() < 0.01);
        assert!(slide_mid_exit >= 0);
    }

    #[test]
    fn scenario_spring_converges_smoothly_across_slots() {
        let mut rt = OsdRuntime::new();
        rt.apply_command(OsdCommand::ShowScenario {
            target: Scenario::Silent,
            cpu_temp: 60,
            gpu_temp: 45,
            cpu_rpm: 3100,
            gpu_rpm: 2800,
            cooler_boost: false,
            source_badge: "Fn+F7".to_string(),
        });
        rt.apply_command(OsdCommand::ShowScenario {
            target: Scenario::User,
            cpu_temp: 62,
            gpu_temp: 46,
            cpu_rpm: 5900,
            gpu_rpm: 5700,
            cooler_boost: true,
            source_badge: "Fn+F7".to_string(),
        });

        let active = rt.active.as_mut().expect("scenario active");
        assert!(!active.is_settled());
        let mut prev_pos = 0.0f32;
        for _ in 0..45 {
            active.advance(0.016);
            if let ActiveOsd::Scenario { spring_pos, .. } = active {
                assert!(
                    *spring_pos >= prev_pos - 1e-4 && *spring_pos <= 3.001,
                    "critically damped spring must not oscillate past target: prev={prev_pos}, cur={spring_pos}"
                );
                prev_pos = *spring_pos;
            }
        }
        assert!(active.is_settled());
    }
}
