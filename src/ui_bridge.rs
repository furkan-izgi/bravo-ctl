use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver, SyncSender},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, NaiveDateTime, Timelike};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel, Weak};

use crate::analytics;
use crate::controller::{self, BravoController};
use crate::fan_art::DualFanAnimator;
use crate::ipc::current_ipc_pipe_name;
use crate::mcp::{self, McpUiNotify};
use crate::model::{
    AuditEntry, CurvePoints, CustomProfile, FanMode, Scenario, TelemetrySample, TelemetrySnapshot,
};
use crate::osd_vfx;
use crate::osd_win::OsdController;
use crate::system_win::{self, SystemEvent};
use crate::telemetry_store::{self, TelemetryStore, RING_CAPACITY};
use crate::tray::{TrayAction, TrayManager};
use crate::{
    AiActionRow, AnalysisFindingRow, AppWindow, AuditLogRow, CurvePointItem, CustomProfileItem,
    HexByteCell, HexRow, TelemetrySessionRow,
};

const CURVE_VIEWBOX_W: f32 = 100.0;
const CURVE_VIEWBOX_H: f32 = 100.0;
const HISTORY_VIEWBOX_W: f32 = 58.0;
const HISTORY_VIEWBOX_H: f32 = 26.0;
const HISTORY_WIDE_W: f32 = 220.0;
const HISTORY_WIDE_H: f32 = 28.0;
pub const BENTO_HIST_W: f32 = 420.0;
pub const BENTO_HIST_H: f32 = 190.0;
const HISTORY_MIN_TEMP_C: f32 = 25.0;
const HISTORY_MAX_TEMP_C: f32 = 100.0;
const HISTORY_CAPACITY: usize = 60;
const TELEMETRY_POLL_MS: u64 = 1000;
const FAN_ANIM_TICK_MS: u64 = 40;
const CURVE_POINTS_COUNT: usize = 7;
const HW_PT7_INDEX: usize = 6;
const MIN_UNLOCKED_TEMP_C: u8 = 10;
const MAX_TEMP_C: u8 = 100;
const MAX_SPEED_PCT: u8 = 100;
const MAX_AUDIT_ROWS: usize = 200;
const EC_DUMP_LEN: usize = 256;
const HEX_ROW_WIDTH: usize = 16;
const CHART_MAX_POINTS: usize = 120;
const PASSIVE_OSD_SUPPRESS_MS: u64 = 2500;
const MCP_ACTIVE_TTL_SECS: u64 = 15;
const ANALYSIS_REFRESH_EVERY_TICKS: u64 = 5;
const LIVE_ANALYSIS_WARMUP_SAMPLES: usize = 20;
const MAX_SAFE_SESSION_ID_LEN: usize = 160;
const CREATE_NO_WINDOW_FLAG: u32 = 0x0800_0000;
const TOAST_AUTO_DISMISS_INFO_MS: u64 = 4_000;
const TOAST_AUTO_DISMISS_ALERT_MS: u64 = 10_000;
const TOAST_COPY_EXTEND_MS: u64 = 2_500;
const TOAST_COPY_FEEDBACK_MS: u64 = 1_800;
const TOAST_HOVER_RESUME_MIN_MS: u64 = 1_800;

pub type TrayHolder = Rc<RefCell<Option<TrayManager>>>;

pub struct UiTimers {
    _telemetry: Timer,
    _fan_anim: Timer,
    _tray_promote: Timer,
}

struct DraftState {
    cpu_curve: CurvePoints,
    gpu_curve: CurvePoints,
    curve_dirty: bool,
    cpu_history: VecDeque<u8>,
    gpu_history: VecDeque<u8>,
    cpu_peak_temp: u8,
    cpu_peak_rpm: u32,
    gpu_peak_temp: u8,
    gpu_peak_rpm: u32,
    live_cpu_rpm: u32,
    live_gpu_rpm: u32,
    live_cooler_boost: bool,
    last_kb_backlight: u8,
    last_cooler_boost: bool,
    seen_first_poll: bool,
    last_local_mutation_at: Option<Instant>,
    chart_window_idx: i32,
    poll_tick: u64,
    mcp_active_until: Option<Instant>,
    inspected_session_id: String,
    was_active_console: bool,
    was_visible_unminimized: bool,
    last_rendered_tab: i32,
}

struct ToastState {
    seq: u64,
    hovered: bool,
    deadline: Option<Instant>,
    paused_remaining_ms: u64,
}

impl ToastState {
    const fn new() -> Self {
        Self {
            seq: 0,
            hovered: false,
            deadline: None,
            paused_remaining_ms: 0,
        }
    }
}

struct TrayUiSlot {
    ui_weak: Weak<AppWindow>,
    shared: Arc<SharedState>,
    tray_holder: TrayHolder,
    tray_rx: Rc<RefCell<Receiver<TrayAction>>>,
}

thread_local! {
    static TRAY_UI_SLOT: RefCell<Option<TrayUiSlot>> = const { RefCell::new(None) };
    static TOAST_STATE: RefCell<ToastState> = const { RefCell::new(ToastState::new()) };
    static TOAST_DISMISS_TIMER: RefCell<Timer> = RefCell::new(Timer::default());
    static TOAST_COPY_TIMER: RefCell<Timer> = RefCell::new(Timer::default());
}

pub struct SharedState {
    pub controller: Mutex<BravoController>,
    pub store: Arc<TelemetryStore>,
    osd: Mutex<Option<OsdController>>,
    draft: Mutex<DraftState>,
    hotkeys_enabled: Arc<AtomicBool>,
    osd_enabled: Arc<AtomicBool>,
    fan_animation_enabled: Arc<AtomicBool>,
    screenshot_mode: AtomicBool,
    watcher_hwnd_raw: Mutex<Option<Arc<AtomicUsize>>>,
}

impl SharedState {
    pub fn new(mut controller: BravoController, enable_osd: bool) -> Arc<Self> {
        let (cpu_curve, gpu_curve) = match controller.read_curves() {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("[ui-bridge] initial curve read failed, using defaults: {err}");
                (CurvePoints::factory_cpu(), CurvePoints::factory_gpu())
            }
        };
        let hotkeys_flag = Arc::new(AtomicBool::new(controller.store.config.hotkeys_enabled));
        let osd_flag = Arc::new(AtomicBool::new(controller.store.config.osd_enabled));
        let fan_anim_flag = Arc::new(AtomicBool::new(controller.store.config.fan_animation_enabled));
        let osd = if enable_osd {
            match OsdController::spawn() {
                Ok(ctrl) => Some(ctrl),
                Err(err) => {
                    eprintln!("[osd] VFX OSD başlatılamadı: {err}");
                    None
                }
            }
        } else {
            None
        };

        Arc::new(Self {
            controller: Mutex::new(controller),
            store: Arc::new(TelemetryStore::new()),
            osd: Mutex::new(osd),
            draft: Mutex::new(DraftState {
                cpu_curve,
                gpu_curve,
                curve_dirty: false,
                cpu_history: VecDeque::with_capacity(HISTORY_CAPACITY),
                gpu_history: VecDeque::with_capacity(HISTORY_CAPACITY),
                cpu_peak_temp: 0,
                cpu_peak_rpm: 0,
                gpu_peak_temp: 0,
                gpu_peak_rpm: 0,
                live_cpu_rpm: 0,
                live_gpu_rpm: 0,
                live_cooler_boost: false,
                last_kb_backlight: 0,
                last_cooler_boost: false,
                seen_first_poll: false,
                last_local_mutation_at: None,
                chart_window_idx: 0,
                poll_tick: 0,
                mcp_active_until: None,
                inspected_session_id: String::new(),
                was_active_console: true,
                was_visible_unminimized: false,
                last_rendered_tab: -1,
            }),
            hotkeys_enabled: hotkeys_flag,
            osd_enabled: osd_flag,
            fan_animation_enabled: fan_anim_flag,
            screenshot_mode: AtomicBool::new(false),
            watcher_hwnd_raw: Mutex::new(None),
        })
    }

    pub fn set_system_event_hwnd(&self, hwnd_raw: Arc<AtomicUsize>) {
        *self
            .watcher_hwnd_raw
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(hwnd_raw);
    }

    pub fn notify_hotkeys_changed(&self) {
        let raw = self
            .watcher_hwnd_raw
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|a| a.load(Ordering::Acquire))
            .unwrap_or(0);
        system_win::post_sync_hotkeys_raw(raw);
    }

    pub fn shutdown_osd(&self) {
        self.osd.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

pub fn hotkeys_enabled_flag(shared: &Arc<SharedState>) -> Arc<AtomicBool> {
    Arc::clone(&shared.hotkeys_enabled)
}

pub fn build_curve_svg_paths(curve: &CurvePoints, w: f32, h: f32) -> (String, String) {
    if w <= 0.0 || h <= 0.0 {
        return (String::new(), String::new());
    }

    let mut pts: Vec<(f32, f32)> = Vec::with_capacity(CURVE_POINTS_COUNT + 2);
    for idx in 0..curve.temps.len() {
        let x = (f32::from(curve.temps[idx].min(MAX_TEMP_C)) / f32::from(MAX_TEMP_C)) * w;
        let y = (1.0 - f32::from(curve.speeds[idx].min(MAX_SPEED_PCT)) / f32::from(MAX_SPEED_PCT)) * h;
        pts.push((x, y));
    }

    if pts.is_empty() {
        return (String::new(), String::new());
    }

    // Extend flat horizontal segments across 0°C and 100°C so the visual curve spans the full chart.
    if pts[0].0 > 0.0 {
        pts.insert(0, (0.0, pts[0].1));
    }
    if let Some(&last) = pts.last() {
        if last.0 < w {
            pts.push((w, last.1));
        }
    }

    let mut line = String::with_capacity(pts.len() * 18);
    for (idx, &(x, y)) in pts.iter().enumerate() {
        if idx == 0 {
            let _ = write!(line, "M {:.2} {:.2}", x, y);
        } else {
            let _ = write!(line, " L {:.2} {:.2}", x, y);
        }
    }

    let mut fill = String::with_capacity(line.len() + 40);
    fill.push_str(&line);
    let _ = write!(fill, " L {:.2} {:.2} L 0.00 {:.2} Z", w, h, h);

    (line, fill)
}

pub fn build_history_svg_path(values: &[u8], w: f32, h: f32, min_v: f32, max_v: f32) -> String {
    if values.is_empty() || w <= 0.0 || h <= 0.0 {
        return String::new();
    }

    let span = (max_v - min_v).max(1.0);
    let norm_y = |raw: u8| -> f32 {
        let clamped = f32::from(raw).clamp(min_v, max_v);
        (1.0 - (clamped - min_v) / span) * h
    };

    if values.len() == 1 {
        let y = norm_y(values[0]);
        return format!("M 0.00 {y:.2} L {w:.2} {y:.2}");
    }

    let step = w / ((values.len() - 1) as f32);
    let mut path = String::with_capacity(values.len() * 18);
    for (idx, &val) in values.iter().enumerate() {
        let x = step * (idx as f32);
        let y = norm_y(val);
        if idx == 0 {
            let _ = write!(path, "M {:.2} {:.2}", x, y);
        } else {
            let _ = write!(path, " L {:.2} {:.2}", x, y);
        }
    }
    path
}

pub fn build_history_svg_area(
    values: &[u8],
    w: f32,
    h: f32,
    min_v: f32,
    max_v: f32,
) -> (String, String, f32) {
    if values.is_empty() || w <= 0.0 || h <= 0.0 {
        return (String::new(), String::new(), 0.5);
    }

    let span = (max_v - min_v).max(1.0);
    let norm_y = |raw: u8| -> f32 {
        let clamped = f32::from(raw).clamp(min_v, max_v);
        (1.0 - (clamped - min_v) / span) * h
    };

    let last_y = norm_y(values[values.len() - 1]);
    let last_y_frac = (last_y / h).clamp(0.0, 1.0);

    if values.len() == 1 {
        return (String::new(), String::new(), last_y_frac);
    }

    let line = if values.len() == 2 {
        let y0 = norm_y(values[0]);
        let y1 = norm_y(values[1]);
        format!("M 0.00 {y0:.2} L {w:.2} {y1:.2}")
    } else {
        let n = values.len();
        let step = w / ((n - 1) as f32);
        let pts: Vec<(f32, f32)> = values
            .iter()
            .enumerate()
            .map(|(idx, &val)| (step * (idx as f32), norm_y(val)))
            .collect();

        let mut path = String::with_capacity(n * 42);
        let _ = write!(path, "M {:.2} {:.2}", pts[0].0, pts[0].1);
        for i in 0..(n - 1) {
            let p0 = pts[i.saturating_sub(1)];
            let p1 = pts[i];
            let p2 = pts[i + 1];
            let p3 = pts[(i + 2).min(n - 1)];

            let c1x = (p1.0 + (p2.0 - p0.0) / 6.0).clamp(0.0, w);
            let c1y = (p1.1 + (p2.1 - p0.1) / 6.0).clamp(0.0, h);
            let c2x = (p2.0 - (p3.0 - p1.0) / 6.0).clamp(0.0, w);
            let c2y = (p2.1 - (p3.1 - p1.1) / 6.0).clamp(0.0, h);

            let _ = write!(
                path,
                " C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2}",
                c1x, c1y, c2x, c2y, p2.0, p2.1
            );
        }
        path
    };

    let mut fill = String::with_capacity(line.len() + 40);
    fill.push_str(&line);
    let _ = write!(fill, " L {:.2} {:.2} L 0.00 {:.2} Z", w, h, h);

    (line, fill, last_y_frac)
}

pub fn hex_cell_kind(offset: u8) -> i32 {
    match offset {
        0x68..=0x79 => 1,                                 // CPU telemetry & curve
        0x80..=0x90 => 2,                                 // GPU telemetry & curve
        0x2E | 0x98 | 0xBF | 0xEF | 0xF2 | 0xF3 | 0xF4 => 3, // Control registers
        0xCA..=0xCD => 4,                                 // Fan tachometer counters (green)
        0xA0..=0xBB => 5,                                 // Firmware signature & metadata (silver)
        0x30 | 0x38..=0x4D => 6,                          // Battery telemetry
        0xD2 | 0xD4 | 0xD7 => 7,                          // Forbidden G2 registers
        _ => 0,
    }
}

pub fn clamp_curve_point(
    curve: &mut CurvePoints,
    index: usize,
    new_temp: u8,
    new_speed: u8,
    monotonic_lock: bool,
    unlock_temps: bool,
) {
    if index >= CURVE_POINTS_COUNT {
        return;
    }

    let clamped_speed = new_speed.min(MAX_SPEED_PCT);
    curve.speeds[index] = clamped_speed;

    if unlock_temps {
        let min_temp = if index == 0 {
            MIN_UNLOCKED_TEMP_C
        } else {
            curve.temps[index - 1]
                .saturating_add(1)
                .max(MIN_UNLOCKED_TEMP_C)
        };
        let max_temp = if index + 1 == CURVE_POINTS_COUNT {
            MAX_TEMP_C
        } else {
            curve.temps[index + 1].saturating_sub(1).min(MAX_TEMP_C)
        };
        let upper = max_temp.max(min_temp);
        curve.temps[index] = new_temp.clamp(min_temp, upper);
    }

    if monotonic_lock {
        for i in (0..index).rev() {
            if curve.speeds[i] > curve.speeds[i + 1] {
                curve.speeds[i] = curve.speeds[i + 1];
            }
        }
        for i in (index + 1)..CURVE_POINTS_COUNT {
            if curve.speeds[i] < curve.speeds[i - 1] {
                curve.speeds[i] = curve.speeds[i - 1];
            }
        }
    }
}

pub fn create_tray_dispatcher(
    ui_weak: Weak<AppWindow>,
    shared: Arc<SharedState>,
    tray_holder: TrayHolder,
    tray_rx: Rc<RefCell<Receiver<TrayAction>>>,
) -> impl Fn() + Send + Sync + 'static {
    TRAY_UI_SLOT.with(|cell| {
        *cell.borrow_mut() = Some(TrayUiSlot {
            ui_weak,
            shared,
            tray_holder,
            tray_rx,
        });
    });

    move || {
        if let Err(err) = slint::invoke_from_event_loop(drain_tray_actions) {
            eprintln!("[tray] invoke_from_event_loop failed: {err}");
        }
    }
}

pub fn clear_tray_dispatcher() {
    TRAY_UI_SLOT.with(|cell| {
        cell.borrow_mut().take();
    });
}

fn current_ui_tray_holder() -> TrayHolder {
    TRAY_UI_SLOT
        .with(|cell| cell.borrow().as_ref().map(|slot| Rc::clone(&slot.tray_holder)))
        .unwrap_or_else(|| Rc::new(RefCell::new(None)))
}

fn drain_tray_actions() {
    let context = TRAY_UI_SLOT.with(|cell| {
        let slot_ref = cell.borrow();
        let slot = slot_ref.as_ref()?;
        let actions: Vec<TrayAction> = {
            let rx = slot.tray_rx.borrow();
            std::iter::from_fn(|| rx.try_recv().ok()).collect()
        };
        if actions.is_empty() {
            return None;
        }
        let app = slot.ui_weak.upgrade()?;
        Some((
            app,
            Arc::clone(&slot.shared),
            Rc::clone(&slot.tray_holder),
            actions,
        ))
    });

    if let Some((app, shared, tray_holder, actions)) = context {
        for action in actions {
            handle_tray_action(&app, &shared, &tray_holder, action);
        }
    }
}

pub fn wire_ui(
    ui: &AppWindow,
    shared: Arc<SharedState>,
    tray_holder: TrayHolder,
    is_screenshot_mode: bool,
) -> UiTimers {
    shared
        .screenshot_mode
        .store(is_screenshot_mode, Ordering::Release);
    sync_preferences_to_ui(ui, &shared, is_screenshot_mode);
    sync_driver_status_to_ui(ui);

    if !is_screenshot_mode {
        let tray_close = Rc::clone(&tray_holder);
        ui.window().on_close_requested(move || {
            if tray_close.borrow().is_some() {
                CloseRequestResponse::HideWindow
            } else {
                let _ = slint::quit_event_loop();
                CloseRequestResponse::HideWindow
            }
        });
    }

    let animator = Rc::new(RefCell::new(DualFanAnimator::new()));

    wire_scenario_and_fan_callbacks(ui, &shared, &tray_holder);
    wire_hardware_callbacks(ui, &shared, &tray_holder);
    wire_curve_and_profile_callbacks(ui, &shared, &tray_holder);
    wire_system_callbacks(ui, &shared, &tray_holder);
    wire_ai_and_osd_callbacks(ui, &shared, &tray_holder, &animator);
    wire_diagnostics_callbacks(ui, &shared);
    wire_toast_callbacks(ui);

    refresh_telemetry(ui, &shared, &tray_holder);
    let (init_cpu_rpm, init_gpu_rpm, init_boost) = {
        let draft = lock_draft(&shared);
        (draft.live_cpu_rpm, draft.live_gpu_rpm, draft.live_cooler_boost)
    };
    ui.set_dual_fan_img(animator.borrow_mut().reset_to_static(
        init_cpu_rpm,
        init_gpu_rpm,
        init_boost,
    ));
    ui.set_ambient_bg_img(crate::fan_art::generate_editorial_ambient_bg());

    let telemetry_timer = Timer::default();
    let ui_weak = ui.as_weak();
    let shared_poll = Arc::clone(&shared);
    let tray_poll = Rc::clone(&tray_holder);
    telemetry_timer.start(
        TimerMode::Repeated,
        Duration::from_millis(TELEMETRY_POLL_MS),
        move || {
            if let Some(app) = ui_weak.upgrade() {
                refresh_telemetry(&app, &shared_poll, &tray_poll);
            }
        },
    );

    let fan_anim_timer = Timer::default();
    let anim_ui_weak = ui.as_weak();
    let anim_shared = Arc::clone(&shared);
    let anim_state = Rc::clone(&animator);
    let anim_flag = Arc::clone(&shared.fan_animation_enabled);
    let last_frame = Rc::new(RefCell::new(Instant::now()));
    let last_static_sig = Rc::new(Cell::new((true, true, false)));
    fan_anim_timer.start(
        TimerMode::Repeated,
        Duration::from_millis(FAN_ANIM_TICK_MS),
        move || {
            if is_screenshot_mode {
                return;
            }
            let Some(app) = anim_ui_weak.upgrade() else {
                return;
            };
            let visible_now = app.window().is_visible() && !app.window().is_minimized();
            let just_restored = {
                let mut draft = lock_draft(&anim_shared);
                let prev = draft.was_visible_unminimized;
                draft.was_visible_unminimized = visible_now;
                !prev && visible_now
            };
            if just_restored {
                let tray = current_ui_tray_holder();
                refresh_telemetry_full(&app, &anim_shared, &tray);
            }
            if !visible_now || app.get_active_tab() != 0 {
                return;
            }
            let (cpu_rpm, gpu_rpm, boost) = {
                let draft = lock_draft(&anim_shared);
                (draft.live_cpu_rpm, draft.live_gpu_rpm, draft.live_cooler_boost)
            };
            if !anim_flag.load(Ordering::Acquire) {
                let sig = (cpu_rpm == 0, gpu_rpm == 0, boost);
                if last_static_sig.get() != sig {
                    last_static_sig.set(sig);
                    let frame = anim_state.borrow_mut().reset_to_static(cpu_rpm, gpu_rpm, boost);
                    app.set_dual_fan_img(frame);
                }
                return;
            }
            let now = Instant::now();
            let dt = {
                let mut prev = last_frame.borrow_mut();
                let elapsed = now.duration_since(*prev).as_secs_f32().clamp(0.008, 0.12);
                *prev = now;
                elapsed
            };
            let frame = anim_state.borrow_mut().step_frame(dt, cpu_rpm, gpu_rpm, boost);
            app.set_dual_fan_img(frame);
        },
    );

    UiTimers {
        _telemetry: telemetry_timer,
        _fan_anim: fan_anim_timer,
        _tray_promote: {
            let promote_timer = Timer::default();
            if !is_screenshot_mode {
                promote_timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(600),
                    || {
                        system_win::ensure_tray_icon_promoted(false);
                    },
                );
            }
            promote_timer
        },
    }
}

fn wire_scenario_and_fan_callbacks(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_select_scenario(move |idx| {
            let Some(app) = ui_weak.upgrade() else { return };
            let scenario = ui_index_to_scenario(idx);
            let res = lock_ctrl(&shared).set_scenario(scenario);
            finish_action(&app, &shared, &tray, res, &format!("Senaryo: {}", scenario.label_tr()));
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_select_fan_mode(move |idx| {
            let Some(app) = ui_weak.upgrade() else { return };
            let mode = FanMode::from_index(idx.max(0) as u8).unwrap_or(FanMode::Auto);
            let res = if mode == FanMode::CoolerBoost {
                lock_ctrl(&shared).set_cooler_boost(true)
            } else {
                lock_ctrl(&shared).set_fan_mode(mode)
            };
            finish_action(&app, &shared, &tray, res, &format!("Fan modu: {}", mode.label_tr()));
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_toggle_cooler_boost(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).set_cooler_boost(enabled);
            let label = if enabled {
                "Cooler Boost açıldı"
            } else {
                "Cooler Boost kapatıldı"
            };
            finish_action(&app, &shared, &tray, res, label);
        });
    }
}

fn wire_hardware_callbacks(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_set_battery_limit(move |pct| {
            let Some(app) = ui_weak.upgrade() else { return };
            let prev_ui_limit = app.get_battery_limit().clamp(50, 100) as u8;
            let (clamped, res) = {
                let mut ctrl = lock_ctrl(&shared);
                let target = if pct <= 0 {
                    ctrl.store.effective_custom_battery_limit()
                } else {
                    pct.clamp(50, 100) as u8
                };
                if target == 100 && (50..=99).contains(&prev_ui_limit) {
                    let persist = !ctrl.is_dry_run();
                    let _ = ctrl.store.record_battery_limit(prev_ui_limit, persist);
                }
                let r = ctrl.set_battery_limit(target);
                if r.is_ok() && (50..=99).contains(&target) {
                    let persist = !ctrl.is_dry_run();
                    let _ = ctrl.store.record_battery_limit(target, persist);
                }
                (target, r)
            };
            finish_action(&app, &shared, &tray, res, &format!("Pil şarj sınırı: %{clamped}"));
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_toggle_low_latency(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).set_low_latency(enabled);
            let label = if enabled {
                "Düşük Gecikme aktif (CPU Idle kapatıldı)"
            } else {
                "Düşük Gecikme kapalı (CPU Idle normale döndü)"
            };
            finish_action(&app, &shared, &tray, res, label);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_set_kb_backlight(move |level| {
            let Some(app) = ui_weak.upgrade() else { return };
            let clamped = level.clamp(0, 3) as u8;
            let res = lock_ctrl(&shared).set_kb_backlight(clamped);
            finish_action(&app, &shared, &tray, res, &format!("Klavye aydınlatma: {clamped}/3"));
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_toggle_win_fn(move |swapped| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).set_win_fn_swap(swapped);
            let label = if swapped {
                "Win / Fn tuş takası açıldı"
            } else {
                "Win / Fn tuş takası kapatıldı"
            };
            finish_action(&app, &shared, &tray, res, label);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_toggle_webcam(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).set_webcam(enabled);
            let label = if enabled {
                "Web kamerası etkinleştirildi"
            } else {
                "Web kamerası kapatıldı"
            };
            finish_action(&app, &shared, &tray, res, label);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_toggle_panel_od(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).set_panel_od(enabled);
            let label = if enabled {
                "Panel OverDrive açıldı"
            } else {
                "Panel OverDrive kapatıldı"
            };
            finish_action(&app, &shared, &tray, res, label);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_trigger_touchpad_toggle(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared).toggle_touchpad();
            finish_action(&app, &shared, &tray, res, "Touchpad değiştirme tuşu gönderildi");
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_set_brightness(move |pct| {
            let Some(app) = ui_weak.upgrade() else { return };
            let clamped = pct.clamp(0, 100) as u8;
            let res = lock_ctrl(&shared).set_brightness(clamped);
            finish_action(&app, &shared, &tray, res, &format!("Ekran parlaklığı: %{clamped}"));
        });
    }
}

fn wire_curve_and_profile_callbacks(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_update_curve_point(move |target, idx, temp, speed| {
            let Some(app) = ui_weak.upgrade() else { return };
            let index = if idx >= 0 { idx as usize } else { return };
            let monotonic_lock = app.get_monotonic_lock();
            let unlock_temps = app.get_unlock_temps();
            let t = temp.clamp(0, 100) as u8;
            let s = speed.clamp(0, 100) as u8;

            let (cpu, gpu) = {
                let mut draft = lock_draft(&shared);
                let curve = if target == 1 {
                    &mut draft.gpu_curve
                } else {
                    &mut draft.cpu_curve
                };
                clamp_curve_point(curve, index, t, s, monotonic_lock, unlock_temps);
                draft.curve_dirty = true;
                (draft.cpu_curve, draft.gpu_curve)
            };

            apply_curves_to_ui(&app, &cpu, &gpu, true);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_apply_curves(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let (cpu, gpu) = {
                let draft = lock_draft(&shared);
                (draft.cpu_curve, draft.gpu_curve)
            };
            let res = lock_ctrl(&shared).apply_curves(&cpu, &gpu, true);
            if res.is_ok() {
                lock_draft(&shared).curve_dirty = false;
                app.set_curve_dirty(false);
            }
            finish_action(&app, &shared, &tray, res, "Özel fan eğrileri EC'ye yazıldı");
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_revert_curves(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            match lock_ctrl(&shared).read_curves() {
                Ok((cpu, gpu)) => {
                    {
                        let mut draft = lock_draft(&shared);
                        draft.cpu_curve = cpu;
                        draft.gpu_curve = gpu;
                        draft.curve_dirty = false;
                    }
                    apply_curves_to_ui(&app, &cpu, &gpu, false);
                    set_banner(&app, "Kaydedilmemiş eğri değişiklikleri geri alındı", false, false);
                }
                Err(err) => {
                    set_banner(&app, &format!("Eğriler geri okunamadı: {err}"), true, false);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_reset_factory_curves(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            match lock_ctrl(&shared).reset_factory_curves() {
                Ok((cpu, gpu)) => {
                    {
                        let mut draft = lock_draft(&shared);
                        draft.cpu_curve = cpu;
                        draft.gpu_curve = gpu;
                        draft.curve_dirty = false;
                    }
                    apply_curves_to_ui(&app, &cpu, &gpu, false);
                    set_banner(&app, "Fabrika fan eğrileri yüklendi", false, false);
                    refresh_telemetry(&app, &shared, &tray);
                }
                Err(err) => {
                    set_banner(&app, &format!("Fabrika eğrileri yüklenemedi: {err}"), true, false);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_apply_custom_profile(move |id| {
            let Some(app) = ui_weak.upgrade() else { return };
            let (display_name, res, curves_opt) = {
                let mut ctrl = lock_ctrl(&shared);
                let found = ctrl
                    .store
                    .find_profile_by_name_or_id(id.as_str())
                    .cloned();
                let label = found
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| id.to_string());
                let r = ctrl.apply_custom_profile(id.as_str());
                let curves = if r.is_ok() {
                    if ctrl.is_dry_run() {
                        if let Some(ref p) = found {
                            ctrl.store.config.active_profile_id = Some(p.id.clone());
                        }
                    }
                    ctrl.read_curves().ok()
                } else {
                    None
                };
                (label, r, curves)
            };
            if let Some((cpu, gpu)) = curves_opt {
                let mut draft = lock_draft(&shared);
                draft.cpu_curve = cpu;
                draft.gpu_curve = gpu;
                draft.curve_dirty = false;
                app.set_curve_dirty(false);
            }
            finish_action(
                &app,
                &shared,
                &tray,
                res,
                &format!("Profil uygulandı: {display_name}"),
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_save_custom_profile(move |name| {
            let Some(app) = ui_weak.upgrade() else { return };
            let trimmed = name.trim();
            if trimmed.is_empty() {
                set_banner(&app, "Profil adı boş olamaz", false, true);
                return;
            }
            let (cpu, gpu) = {
                let draft = lock_draft(&shared);
                (draft.cpu_curve, draft.gpu_curve)
            };
            let save_and_apply = {
                let mut ctrl = lock_ctrl(&shared);
                match ctrl.save_custom_profile(trimmed, cpu, gpu) {
                    Ok(saved) => match ctrl.apply_custom_profile(&saved.id) {
                        Ok(()) => {
                            if ctrl.is_dry_run() {
                                ctrl.store.config.active_profile_id = Some(saved.id.clone());
                            }
                            Ok(saved)
                        }
                        Err(err) => Err(err),
                    },
                    Err(err) => Err(err),
                }
            };
            match save_and_apply {
                Ok(saved) => {
                    {
                        let mut draft = lock_draft(&shared);
                        draft.cpu_curve = saved.cpu_curve;
                        draft.gpu_curve = saved.gpu_curve;
                        draft.curve_dirty = false;
                    }
                    app.set_curve_dirty(false);
                    app.set_profile_name_draft(SharedString::new());
                    sync_profiles_to_ui(&app, &shared);
                    finish_action(
                        &app,
                        &shared,
                        &tray,
                        Ok(()),
                        &format!("Profil kaydedildi ve EC'ye uygulandı: {}", saved.name),
                    );
                }
                Err(err) => {
                    sync_profiles_to_ui(&app, &shared);
                    finish_action(&app, &shared, &tray, Err(err), "");
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_delete_custom_profile(move |id| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = lock_ctrl(&shared)
                .delete_custom_profile(id.as_str())
                .map(|_| ());
            if res.is_ok() {
                sync_profiles_to_ui(&app, &shared);
            }
            finish_action(&app, &shared, &tray, res, "Profil silindi");
        });
    }
}

fn wire_system_callbacks(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_restore_on_resume(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.restore_on_resume = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => app.set_restore_on_resume(enabled),
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_hotkeys(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            shared.hotkeys_enabled.store(enabled, Ordering::SeqCst);
            shared.notify_hotkeys_changed();
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.hotkeys_enabled = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => app.set_hotkeys_enabled(enabled),
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_start_in_tray(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.start_in_tray = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => app.set_start_in_tray(enabled),
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_restore_idle_on_exit(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.restore_idle_on_exit = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => app.set_restore_idle_on_exit(enabled),
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_autostart(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            match system_win::set_autostart(enabled) {
                Ok(()) => {
                    app.set_autostart_enabled(system_win::is_autostart_enabled());
                    let msg = if enabled {
                        "Windows başlangıcına eklendi"
                    } else {
                        "Windows başlangıcından kaldırıldı"
                    };
                    set_banner(&app, msg, false, false);
                }
                Err(err) => {
                    app.set_autostart_enabled(system_win::is_autostart_enabled());
                    set_banner(&app, &format!("Otomatik başlatma güncellenemedi: {err}"), true, false);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_refresh_now(move || {
            if let Some(app) = ui_weak.upgrade() {
                sync_driver_status_to_ui(&app);
                refresh_telemetry(&app, &shared, &tray);
                sync_ai_panel(&app, &shared, true);
                set_banner(&app, "Telemetri yenilendi", false, false);
            }
        });
    }
}

fn wire_ai_and_osd_callbacks(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
    animator: &Rc<RefCell<DualFanAnimator>>,
) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_select_chart_window(move |idx| {
            let Some(app) = ui_weak.upgrade() else { return };
            let clamped = idx.clamp(0, 3);
            lock_draft(&shared).chart_window_idx = clamped;
            app.set_chart_window_idx(clamped);
            refresh_chart_from_ring(&app, &shared);
            let _ = &tray;
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_preview_osd(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let scenario = ui_index_to_scenario(app.get_active_scenario());
            show_scenario_osd_force(
                &shared,
                scenario,
                app.get_cpu_temp().clamp(0, 120) as u8,
                app.get_gpu_temp().clamp(0, 120) as u8,
                app.get_cpu_rpm().max(0) as u32,
                app.get_gpu_rpm().max(0) as u32,
                app.get_cooler_boost(),
                "Önizleme",
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_osd_enabled(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            shared.osd_enabled.store(enabled, Ordering::Release);
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.osd_enabled = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => {
                    app.set_osd_enabled(enabled);
                    let msg = if enabled {
                        "Ekran göstergesi (OSD) etkinleştirildi"
                    } else {
                        "Ekran göstergesi (OSD) kapatıldı"
                    };
                    set_banner(&app, msg, false, false);
                }
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_toggle_ai_allow_writes(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.ai_allow_writes = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => {
                    app.set_ai_allow_writes(enabled);
                    let msg = if enabled {
                        "AI donanım yazma izni açıldı (güvenlik koruması aktif)"
                    } else {
                        "AI yazma izni kapatıldı — yalnızca okuma ve analiz izinli"
                    };
                    set_banner(&app, msg, false, !enabled);
                }
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let anim = Rc::clone(animator);
        ui.on_toggle_fan_animation(move |enabled| {
            let Some(app) = ui_weak.upgrade() else { return };
            shared.fan_animation_enabled.store(enabled, Ordering::Release);
            if !enabled {
                let (cpu_rpm, gpu_rpm, boost) = {
                    let draft = lock_draft(&shared);
                    (draft.live_cpu_rpm, draft.live_gpu_rpm, draft.live_cooler_boost)
                };
                app.set_dual_fan_img(anim.borrow_mut().reset_to_static(cpu_rpm, gpu_rpm, boost));
            }
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                ctrl.store.config.fan_animation_enabled = enabled;
                ctrl.store.save()
            };
            match res {
                Ok(()) => app.set_fan_animation_enabled(enabled),
                Err(err) => set_banner(&app, &format!("Ayar kaydedilemedi: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_start_recording(move |duration_sec| {
            let Some(app) = ui_weak.upgrade() else { return };
            let dur = duration_sec.max(0) as u64;
            let scenario_label = ui_index_to_scenario(app.get_active_scenario()).label_tr();
            let dur_label = format_duration_tr(dur);
            let auto_label = format!("{scenario_label} · {dur_label}");
            match shared.store.start_recording(dur, 1000, Some(auto_label)) {
                Ok(meta) => {
                    set_banner(
                        &app,
                        &format!("Telemetri kaydı başlatıldı: {}", meta.label),
                        false,
                        false,
                    );
                    sync_ai_panel(&app, &shared, true);
                }
                Err(err) => set_banner(&app, &format!("Kayıt başlatılamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_stop_recording(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            match shared.store.stop_recording() {
                Ok(Some(meta)) => {
                    set_banner(
                        &app,
                        &format!("Kayıt durduruldu: {} ({} örnek)", meta.label, meta.sample_count),
                        false,
                        false,
                    );
                    sync_ai_panel(&app, &shared, true);
                }
                Ok(None) => set_banner(&app, "Aktif kayıt yok", false, true),
                Err(err) => set_banner(&app, &format!("Kayıt durdurulamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_refresh_analysis(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            sync_ai_panel(&app, &shared, true);
            set_banner(&app, "Termal analiz güncellendi", false, false);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        let tray = Rc::clone(tray_holder);
        ui.on_rollback_ai_change(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            mark_local_mutation(&shared);
            let res = {
                let mut ctrl = lock_ctrl(&shared);
                mcp::dispatch_local_rpc(
                    &mut ctrl,
                    &shared.store,
                    "bravo_rollback_last_ai_change",
                    &serde_json::json!({}),
                    None,
                )
            };
            match res {
                Ok(_) => {
                    lock_draft(&shared).curve_dirty = false;
                    refresh_telemetry(&app, &shared, &tray);
                    sync_ai_panel(&app, &shared, true);
                    set_banner(&app, "Son AI değişikliği geri alındı", false, false);
                    show_info_osd(
                        &shared,
                        "Geri Alma Tamamlandı",
                        "Son AI değişikliği önceki duruma döndürüldü",
                        (86, 180, 211),
                        "Geri Al",
                    );
                }
                Err(err) => set_banner(&app, &format!("Geri alma başarısız: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_copy_mcp_config(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(err) => {
                    set_banner(&app, &format!("Uygulama yolu alınamadı: {err}"), true, false);
                    return;
                }
            };
            let snippet = system_win::mcp_config_json(&exe);
            match system_win::copy_text_to_clipboard(&snippet) {
                Ok(()) => set_banner(&app, "MCP JSON yapılandırması panoya kopyalandı", false, false),
                Err(err) => set_banner(&app, &format!("Panoya kopyalanamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_copy_mcp_command(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let current = app.get_mcp_exe_command().to_string();
            let cmd = if current.trim().is_empty() || current == "bravo-ctl.exe mcp" {
                std::env::current_exe()
                    .map(|p| format_mcp_exe_command(&p))
                    .unwrap_or(current)
            } else {
                current
            };
            match system_win::copy_text_to_clipboard(&cmd) {
                Ok(()) => set_banner(&app, "MCP komutu panoya kopyalandı", false, false),
                Err(err) => set_banner(&app, &format!("Panoya kopyalanamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_install_antigravity_mcp(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(err) => {
                    set_banner(&app, &format!("Uygulama yolu alınamadı: {err}"), true, false);
                    return;
                }
            };
            match system_win::install_antigravity_mcp_config(&exe, None) {
                Ok(path) => set_banner(
                    &app,
                    &format!("Antigravity MCP yapılandırmasına eklendi ({})", path.display()),
                    false,
                    false,
                ),
                Err(err) => set_banner(&app, &format!("MCP kurulumu başarısız: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_select_session(move |session_id| {
            let Some(app) = ui_weak.upgrade() else { return };
            let trimmed = session_id.trim();
            if trimmed.is_empty() {
                lock_draft(&shared).inspected_session_id.clear();
                app.set_inspected_session_id(SharedString::new());
                refresh_chart_from_ring(&app, &shared);
                sync_ai_panel(&app, &shared, true);
                set_banner(&app, "Canlı halka tampon analizine dönüldü", false, false);
                return;
            }
            match shared.store.load_session_samples(trimmed) {
                Ok((meta, _samples)) => {
                    lock_draft(&shared).inspected_session_id = meta.session_id.clone();
                    app.set_inspected_session_id(meta.session_id.into());
                    refresh_chart_from_ring(&app, &shared);
                    sync_ai_panel(&app, &shared, true);
                    set_banner(
                        &app,
                        &format!("Oturum inceleniyor: {} ({} örnek)", meta.label, meta.sample_count),
                        false,
                        false,
                    );
                }
                Err(err) => {
                    set_banner(&app, &format!("Oturum yüklenemedi: {err}"), true, false);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_delete_session(move |session_id| {
            let Some(app) = ui_weak.upgrade() else { return };
            let trimmed = session_id.trim();
            if !is_safe_session_id(trimmed) {
                set_banner(&app, "Geçersiz oturum kimliği", true, false);
                return;
            }
            if let Some(active) = shared.store.active_recording() {
                if active.session_id == trimmed {
                    set_banner(
                        &app,
                        "Aktif kayıt oturumu silinemez — önce kaydı durdurun",
                        false,
                        true,
                    );
                    return;
                }
            }

            let base_dir = shared
                .store
                .list_sessions()
                .ok()
                .and_then(|list| {
                    list.into_iter()
                        .find(|s| s.session_id == trimmed)
                        .and_then(|s| Path::new(&s.file_path).parent().map(Path::to_path_buf))
                })
                .unwrap_or_else(telemetry_store::sessions_dir);

            let jsonl_path = base_dir.join(format!("{trimmed}.jsonl"));
            let meta_path = base_dir.join(format!("{trimmed}.meta.json"));
            let mut removed_any = false;

            for target in [&jsonl_path, &meta_path] {
                match fs::remove_file(target) {
                    Ok(()) => removed_any = true,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        set_banner(
                            &app,
                            &format!("Oturum dosyası silinemedi ({}): {err}", target.display()),
                            true,
                            false,
                        );
                        return;
                    }
                }
            }

            let was_inspected = {
                let mut draft = lock_draft(&shared);
                if draft.inspected_session_id == trimmed {
                    draft.inspected_session_id.clear();
                    true
                } else {
                    false
                }
            };
            if was_inspected || app.get_inspected_session_id().as_str() == trimmed {
                app.set_inspected_session_id(SharedString::new());
            }

            refresh_chart_from_ring(&app, &shared);
            sync_ai_panel(&app, &shared, true);
            if removed_any {
                set_banner(&app, "Kayıt oturumu silindi", false, false);
            } else {
                set_banner(&app, "Oturum dosyaları zaten kaldırılmış", false, true);
            }
        });
    }
}

fn wire_diagnostics_callbacks(ui: &AppWindow, shared: &Arc<SharedState>) {
    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_copy_ec_dump(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let dump_res = lock_ctrl(&shared).snapshot().map(|s| s.raw_ec);
            match dump_res {
                Ok(Some(raw)) if !raw.is_empty() => {
                    let formatted = controller::format_hex_dump(&raw);
                    match system_win::copy_text_to_clipboard(&formatted) {
                        Ok(()) => set_banner(
                            &app,
                            "256-bayt EC RAM dökümü panoya kopyalandı",
                            false,
                            false,
                        ),
                        Err(err) => {
                            set_banner(&app, &format!("Panoya kopyalanamadı: {err}"), true, false)
                        }
                    }
                }
                Ok(_) => set_banner(&app, "EC RAM dökümü mevcut değil", false, true),
                Err(err) => set_banner(&app, &format!("EC RAM okunamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_copy_audit_log(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let entries = lock_ctrl(&shared).audit_log();
            let formatted = format_audit_log_clipboard(&entries);
            match system_win::copy_text_to_clipboard(&formatted) {
                Ok(()) => set_banner(
                    &app,
                    "Donanım yazma günlüğü panoya kopyalandı",
                    false,
                    false,
                ),
                Err(err) => set_banner(&app, &format!("Panoya kopyalanamadı: {err}"), true, false),
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let shared = Arc::clone(shared);
        ui.on_restart_as_admin(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let is_dry_run = lock_ctrl(&shared).is_dry_run();
            match spawn_elevated_relaunch(is_dry_run) {
                Ok(()) => {
                    let _ = slint::quit_event_loop();
                }
                Err(err) => {
                    set_banner(
                        &app,
                        &format!("Yönetici olarak yeniden başlatılamadı: {err}"),
                        true,
                        false,
                    );
                }
            }
        });
    }
}

fn wire_toast_callbacks(ui: &AppWindow) {
    {
        let ui_weak = ui.as_weak();
        ui.on_set_toast_hovered(move |hovered| {
            let Some(app) = ui_weak.upgrade() else { return };
            if !app.get_status_visible() {
                TOAST_STATE.with(|cell| cell.borrow_mut().hovered = hovered);
                if hovered {
                    TOAST_DISMISS_TIMER.with(|cell| cell.borrow().stop());
                }
                return;
            }

            let resume_opt = TOAST_STATE.with(|cell| {
                let mut st = cell.borrow_mut();
                if st.hovered == hovered {
                    return None;
                }
                st.hovered = hovered;
                if hovered {
                    let rem = st
                        .deadline
                        .map(|dl| dl.saturating_duration_since(Instant::now()).as_millis() as u64)
                        .unwrap_or(st.paused_remaining_ms);
                    st.paused_remaining_ms = compute_hover_resume_ms(rem);
                    st.deadline = None;
                    Some((st.seq, 0u64))
                } else {
                    let resume_ms = compute_hover_resume_ms(st.paused_remaining_ms);
                    st.paused_remaining_ms = resume_ms;
                    st.deadline = Some(Instant::now() + Duration::from_millis(resume_ms));
                    Some((st.seq, resume_ms))
                }
            });

            if let Some((seq, resume_ms)) = resume_opt {
                if hovered {
                    TOAST_DISMISS_TIMER.with(|cell| cell.borrow().stop());
                } else {
                    schedule_toast_dismiss_timer(app.as_weak(), seq, resume_ms);
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_copy_status_message(move || {
            let Some(app) = ui_weak.upgrade() else { return };
            let text = app.get_status_banner().to_string();
            if text.is_empty() {
                return;
            }
            match system_win::copy_text_to_clipboard(&text) {
                Ok(()) => {
                    app.set_status_copied(true);
                    let (seq, schedule_ms_opt) = TOAST_STATE.with(|cell| {
                        let mut st = cell.borrow_mut();
                        if st.hovered {
                            st.paused_remaining_ms =
                                compute_copy_dismiss_ms(st.paused_remaining_ms);
                            (st.seq, None)
                        } else {
                            let rem = st
                                .deadline
                                .map(|dl| {
                                    dl.saturating_duration_since(Instant::now()).as_millis() as u64
                                })
                                .unwrap_or(0);
                            let next_ms = compute_copy_dismiss_ms(rem);
                            st.paused_remaining_ms = next_ms;
                            st.deadline = Some(Instant::now() + Duration::from_millis(next_ms));
                            (st.seq, Some(next_ms))
                        }
                    });

                    if let Some(next_ms) = schedule_ms_opt {
                        schedule_toast_dismiss_timer(app.as_weak(), seq, next_ms);
                    }

                    let copy_weak = app.as_weak();
                    TOAST_COPY_TIMER.with(|cell| {
                        cell.borrow().start(
                            TimerMode::SingleShot,
                            Duration::from_millis(TOAST_COPY_FEEDBACK_MS),
                            move || {
                                let matches_seq =
                                    TOAST_STATE.with(|c| c.borrow().seq == seq);
                                if matches_seq {
                                    if let Some(target) = copy_weak.upgrade() {
                                        target.set_status_copied(false);
                                    }
                                }
                            },
                        );
                    });
                }
                Err(err) => {
                    eprintln!("[toast] clipboard copy failed: {err}");
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_dismiss_status_message(move || {
            TOAST_STATE.with(|cell| {
                let mut st = cell.borrow_mut();
                st.seq = st.seq.wrapping_add(1);
                st.hovered = false;
                st.deadline = None;
                st.paused_remaining_ms = 0;
            });
            TOAST_COPY_TIMER.with(|cell| cell.borrow().stop());
            TOAST_DISMISS_TIMER.with(|cell| cell.borrow().stop());
            if let Some(app) = ui_weak.upgrade() {
                app.set_status_visible(false);
            }
        });
    }
}

pub fn show_and_focus_window(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
) {
    show_and_focus_window_with_ack(ui, shared, tray_holder, None);
}

fn show_and_focus_window_with_ack(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
    done_tx: Option<SyncSender<()>>,
) {
    sync_driver_status_to_ui(ui);
    refresh_telemetry_full(ui, shared, tray_holder);
    sync_ai_panel(ui, shared, true);
    if let Err(err) = ui.show() {
        eprintln!("[ui] failed to show window: {err}");
    }
    ui.window().set_minimized(false);
    lock_draft(shared).was_visible_unminimized = true;
    system_win::apply_pearl_titlebar_for_current_process();
    system_win::bring_main_window_to_front();
    ui.window().request_redraw();
    Timer::single_shot(Duration::from_millis(32), move || {
        system_win::apply_pearl_titlebar_for_current_process();
        system_win::bring_main_window_to_front();
        if let Some(tx) = done_tx {
            let _ = tx.send(());
        }
    });
}

pub fn handle_ipc_rpc(
    shared: &Arc<SharedState>,
    ui_weak: &Weak<AppWindow>,
    method: &str,
    params: serde_json::Value,
) -> std::result::Result<serde_json::Value, String> {
    if method == "bravo_show_window" {
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let ui_show = ui_weak.clone();
        let shared_show = Arc::clone(shared);
        slint::invoke_from_event_loop(move || {
            if let Some(app) = ui_show.upgrade() {
                let tray = current_ui_tray_holder();
                show_and_focus_window_with_ack(&app, &shared_show, &tray, Some(done_tx));
            } else {
                let _ = done_tx.send(());
            }
        })
        .map_err(|err| format!("Pencere gösterme isteği olay döngüsüne iletilemedi: {err}"))?;
        // Keep the RPC open until the 32ms post-paint SetForegroundWindow completes so the
        // second instance retains its Windows foreground activation grant before exiting.
        let _ = done_rx.recv_timeout(Duration::from_millis(250));
        return Ok(serde_json::json!({ "shown": true }));
    }

    lock_draft(shared).mcp_active_until = Some(Instant::now() + Duration::from_secs(MCP_ACTIVE_TTL_SECS));

    let is_mutation = matches!(
        method,
        "bravo_set_scenario"
            | "bravo_set_fan_mode"
            | "bravo_set_cooler_boost"
            | "bravo_set_fan_curve"
            | "bravo_set_hardware"
            | "bravo_manage_profiles"
            | "bravo_rollback_last_ai_change"
    );
    let clears_curve_dirty = matches!(
        method,
        "bravo_set_fan_curve" | "bravo_manage_profiles" | "bravo_rollback_last_ai_change"
    );
    if is_mutation {
        mark_local_mutation(shared);
    }

    let notify_ui = ui_weak.clone();
    let notify_shared = Arc::clone(shared);
    let notifier = move |ev: McpUiNotify| {
        let ui_inner = notify_ui.clone();
        let shared_inner = Arc::clone(&notify_shared);
        if let Err(err) = slint::invoke_from_event_loop(move || {
            let Some(app) = ui_inner.upgrade() else { return };
            let tray = current_ui_tray_holder();
            match ev {
                McpUiNotify::RefreshOnly | McpUiNotify::RecordingChanged => {
                    refresh_telemetry(&app, &shared_inner, &tray);
                    sync_ai_panel(&app, &shared_inner, true);
                }
                McpUiNotify::ShowScenario { target, source } => {
                    refresh_telemetry(&app, &shared_inner, &tray);
                    sync_ai_panel(&app, &shared_inner, true);
                    show_scenario_osd(
                        &shared_inner,
                        target,
                        app.get_cpu_temp().clamp(0, 120) as u8,
                        app.get_gpu_temp().clamp(0, 120) as u8,
                        app.get_cpu_rpm().max(0) as u32,
                        app.get_gpu_rpm().max(0) as u32,
                        app.get_cooler_boost(),
                        &source,
                    );
                }
                McpUiNotify::ShowCoolerBoost { enabled, source } => {
                    refresh_telemetry(&app, &shared_inner, &tray);
                    sync_ai_panel(&app, &shared_inner, true);
                    show_boost_osd(
                        &shared_inner,
                        enabled,
                        app.get_cpu_temp().clamp(0, 120) as u8,
                        app.get_gpu_temp().clamp(0, 120) as u8,
                        app.get_cpu_rpm().max(0) as u32,
                        app.get_gpu_rpm().max(0) as u32,
                        &source,
                    );
                }
                McpUiNotify::ShowInfo {
                    title,
                    subtitle,
                    source,
                } => {
                    refresh_telemetry(&app, &shared_inner, &tray);
                    sync_ai_panel(&app, &shared_inner, true);
                    show_info_osd(&shared_inner, &title, &subtitle, (196, 202, 214), &source);
                }
            }
        }) {
            eprintln!("[ipc] invoke_from_event_loop failed: {err}");
        }
    };

    let result = mcp::dispatch_shared_rpc(
        &shared.controller,
        &shared.store,
        method,
        &params,
        Some(&notifier),
    );
    if clears_curve_dirty && result.is_ok() {
        lock_draft(shared).curve_dirty = false;
    }

    let ui_sync = ui_weak.clone();
    let shared_sync = Arc::clone(shared);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = ui_sync.upgrade() {
            sync_ai_panel(&app, &shared_sync, false);
        }
    });

    result
}

pub fn handle_tray_action(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
    action: TrayAction,
) {
    let is_background = !ui.window().is_visible() || ui.window().is_minimized();
    match action {
        TrayAction::ToggleWindow => {
            if ui.window().is_visible() && !ui.window().is_minimized() {
                if let Err(err) = ui.hide() {
                    eprintln!("[tray] failed to hide window: {err}");
                }
            } else {
                show_and_focus_window(ui, shared, tray_holder);
            }
        }
        TrayAction::SetScenarioExtreme
        | TrayAction::SetScenarioBalanced
        | TrayAction::SetScenarioSilent
        | TrayAction::SetScenarioSuperBattery
        | TrayAction::SetScenarioUser => {
            let target = match action {
                TrayAction::SetScenarioExtreme => Scenario::Extreme,
                TrayAction::SetScenarioBalanced => Scenario::Balanced,
                TrayAction::SetScenarioSilent => Scenario::Silent,
                TrayAction::SetScenarioSuperBattery => Scenario::SuperBattery,
                TrayAction::SetScenarioUser => Scenario::User,
                _ => Scenario::Balanced,
            };
            let res = lock_ctrl(shared).set_scenario(target);
            let err_opt = res.as_ref().err().map(ToString::to_string);
            finish_action(
                ui,
                shared,
                tray_holder,
                res,
                &format!("Senaryo: {}", target.label_tr()),
            );
            if is_background {
                if let Some(err_msg) = err_opt {
                    show_info_osd(shared, "Senaryo Engellendi", &err_msg, (232, 116, 106), "Tepsi");
                } else {
                    show_scenario_osd(
                        shared,
                        target,
                        ui.get_cpu_temp().clamp(0, 120) as u8,
                        ui.get_gpu_temp().clamp(0, 120) as u8,
                        ui.get_cpu_rpm().max(0) as u32,
                        ui.get_gpu_rpm().max(0) as u32,
                        ui.get_cooler_boost(),
                        "Tepsi",
                    );
                }
            }
        }
        TrayAction::ToggleCoolerBoost => {
            let next = !ui.get_cooler_boost();
            let res = lock_ctrl(shared).set_cooler_boost(next);
            let err_opt = res.as_ref().err().map(ToString::to_string);
            let msg = if next {
                "Cooler Boost açıldı"
            } else {
                "Cooler Boost kapatıldı"
            };
            finish_action(ui, shared, tray_holder, res, msg);
            if is_background {
                if let Some(err_msg) = err_opt {
                    show_info_osd(
                        shared,
                        "Cooler Boost Koruması",
                        &err_msg,
                        (232, 116, 106),
                        "Tepsi",
                    );
                } else {
                    show_boost_osd(
                        shared,
                        ui.get_cooler_boost(),
                        ui.get_cpu_temp().clamp(0, 120) as u8,
                        ui.get_gpu_temp().clamp(0, 120) as u8,
                        ui.get_cpu_rpm().max(0) as u32,
                        ui.get_gpu_rpm().max(0) as u32,
                        "Tepsi",
                    );
                }
            }
        }
        TrayAction::ToggleLowLatency => {
            let next = !ui.get_low_latency();
            let res = lock_ctrl(shared).set_low_latency(next);
            let err_opt = res.as_ref().err().map(ToString::to_string);
            let msg = if next {
                "Düşük Gecikme açıldı"
            } else {
                "Düşük Gecikme kapatıldı"
            };
            finish_action(ui, shared, tray_holder, res, msg);
            if is_background {
                if let Some(err_msg) = err_opt {
                    show_info_osd(shared, "Düşük Gecikme", &err_msg, (232, 116, 106), "Tepsi");
                } else {
                    let sub = if next {
                        "Açık — CPU Idle kapatıldı"
                    } else {
                        "Kapalı — CPU Idle etkin"
                    };
                    let accent = if next { (84, 194, 138) } else { (196, 202, 214) };
                    show_info_osd(shared, "Düşük Gecikme", sub, accent, "Tepsi");
                }
            }
        }
        TrayAction::SetBatteryLimit(pct) => {
            let res = {
                let mut ctrl = lock_ctrl(shared);
                let r = ctrl.set_battery_limit(pct);
                if r.is_ok() && (50..=99).contains(&pct) {
                    let persist = !ctrl.is_dry_run();
                    let _ = ctrl.store.record_battery_limit(pct, persist);
                }
                r
            };
            let err_opt = res.as_ref().err().map(ToString::to_string);
            finish_action(ui, shared, tray_holder, res, &format!("Pil şarj sınırı: %{pct}"));
            if is_background {
                if let Some(err_msg) = err_opt {
                    show_info_osd(shared, "Pil Limiti", &err_msg, (232, 116, 106), "Tepsi");
                } else {
                    let sub = if pct < 100 {
                        format!("Maksimum şarj sınırı %{pct} (koruma etkin)")
                    } else {
                        "Tam şarj modu (%100)".to_string()
                    };
                    show_info_osd(shared, "Pil Limiti", &sub, (181, 196, 82), "Tepsi");
                }
            }
        }
        TrayAction::Quit => {
            if let Err(err) = slint::quit_event_loop() {
                eprintln!("[tray] quit_event_loop failed: {err}");
            }
        }
    }
}

pub fn handle_system_event(ui: &AppWindow, shared: &Arc<SharedState>, event: SystemEvent) {
    let tray = current_ui_tray_holder();
    match event {
        SystemEvent::ResumeAutomatic => {
            mark_local_mutation(shared);
            if let Err(err) = lock_ctrl(shared).restore_after_resume() {
                set_banner(ui, &format!("Uyku sonrası geri yükleme başarısız: {err}"), true, false);
            } else {
                set_banner(ui, "Uyku sonrası ayarlar geri yüklendi", false, false);
            }
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HotkeyCoolerBoost => {
            mark_local_mutation(shared);
            let next = !ui.get_cooler_boost();
            if let Err(err) = lock_ctrl(shared).set_cooler_boost(next) {
                set_banner(ui, &format!("Kısayol Cooler Boost hatası: {err}"), true, false);
                return;
            }
            ui.set_cooler_boost(next);
            show_boost_osd(
                shared,
                next,
                ui.get_cpu_temp().clamp(0, 120) as u8,
                ui.get_gpu_temp().clamp(0, 120) as u8,
                ui.get_cpu_rpm().max(0) as u32,
                ui.get_gpu_rpm().max(0) as u32,
                "Ctrl+Alt+F8",
            );
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HotkeyCycleScenario => {
            mark_local_mutation(shared);
            let current = ui_index_to_scenario(ui.get_active_scenario());
            let next_scenario = osd_vfx::next_osd_scenario(current);
            if let Err(err) = lock_ctrl(shared).set_scenario(next_scenario) {
                set_banner(ui, &format!("Kısayol senaryo hatası: {err}"), true, false);
                return;
            }
            let cb_now = resolve_cooler_boost_after_scenario(shared, ui, current, next_scenario);
            ui.set_active_scenario(scenario_to_ui_index(next_scenario));
            ui.set_cooler_boost(cb_now);
            show_scenario_osd(
                shared,
                next_scenario,
                ui.get_cpu_temp().clamp(0, 120) as u8,
                ui.get_gpu_temp().clamp(0, 120) as u8,
                ui.get_cpu_rpm().max(0) as u32,
                ui.get_gpu_rpm().max(0) as u32,
                cb_now,
                "Ctrl+Alt+F7",
            );
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HardwareFnF7Cycle => {
            mark_local_mutation(shared);
            let current = ui_index_to_scenario(ui.get_active_scenario());
            let next_scenario = osd_vfx::next_osd_scenario(current);
            if let Err(err) = lock_ctrl(shared).set_scenario(next_scenario) {
                set_banner(ui, &format!("Fn+F7 senaryo hatası: {err}"), true, false);
                return;
            }
            let cb_now = resolve_cooler_boost_after_scenario(shared, ui, current, next_scenario);
            ui.set_active_scenario(scenario_to_ui_index(next_scenario));
            ui.set_cooler_boost(cb_now);
            show_scenario_osd(
                shared,
                next_scenario,
                ui.get_cpu_temp().clamp(0, 120) as u8,
                ui.get_gpu_temp().clamp(0, 120) as u8,
                ui.get_cpu_rpm().max(0) as u32,
                ui.get_gpu_rpm().max(0) as u32,
                cb_now,
                "Fn+F7",
            );
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HardwareCoolerBoostKey => {
            // EC firmware already flips 0x98 bit 7 in hardware — observe state without toggling back!
            mark_local_mutation(shared);
            let cb_now = lock_ctrl(shared)
                .is_cooler_boost_active()
                .unwrap_or_else(|_| ui.get_cooler_boost());
            ui.set_cooler_boost(cb_now);
            show_boost_osd(
                shared,
                cb_now,
                ui.get_cpu_temp().clamp(0, 120) as u8,
                ui.get_gpu_temp().clamp(0, 120) as u8,
                ui.get_cpu_rpm().max(0) as u32,
                ui.get_gpu_rpm().max(0) as u32,
                "Boost Tuşu",
            );
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HardwareEcoKey => {
            mark_local_mutation(shared);
            let current = ui_index_to_scenario(ui.get_active_scenario());
            if let Err(err) = lock_ctrl(shared).set_scenario(Scenario::SuperBattery) {
                set_banner(ui, &format!("Fn+ECO hatası: {err}"), true, false);
                return;
            }
            let cb_now =
                resolve_cooler_boost_after_scenario(shared, ui, current, Scenario::SuperBattery);
            ui.set_active_scenario(scenario_to_ui_index(Scenario::SuperBattery));
            ui.set_cooler_boost(cb_now);
            show_scenario_osd(
                shared,
                Scenario::SuperBattery,
                ui.get_cpu_temp().clamp(0, 120) as u8,
                ui.get_gpu_temp().clamp(0, 120) as u8,
                ui.get_cpu_rpm().max(0) as u32,
                ui.get_gpu_rpm().max(0) as u32,
                cb_now,
                "Fn+ECO",
            );
            refresh_telemetry(ui, shared, &tray);
        }
        SystemEvent::HardwareWebcamKey => {
            mark_local_mutation(shared);
            refresh_telemetry(ui, shared, &tray);
            let enabled = ui.get_webcam_enabled();
            let sub = if enabled { "Kamera etkinleştirildi" } else { "Kamera devre dışı" };
            let accent = if enabled { (62, 180, 137) } else { (224, 145, 50) };
            show_info_osd(shared, "Web Kamerası", sub, accent, "Fn+Kamera");
        }
    }
}

pub fn refresh_telemetry(ui: &AppWindow, shared: &Arc<SharedState>, tray_holder: &TrayHolder) {
    refresh_telemetry_inner(ui, shared, tray_holder, false);
}

pub fn refresh_telemetry_full(ui: &AppWindow, shared: &Arc<SharedState>, tray_holder: &TrayHolder) {
    refresh_telemetry_inner(ui, shared, tray_holder, true);
}

fn refresh_telemetry_inner(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
    force_full_ui: bool,
) {
    let active_console = force_full_ui || system_win::is_active_console_session();
    if !active_console {
        lock_draft(shared).was_active_console = false;
        return;
    }

    let visible_now = ui.window().is_visible() && !ui.window().is_minimized();
    let active_tab = ui.get_active_tab();
    let (became_active_console, became_visible, tab_changed) = {
        let mut draft = lock_draft(shared);
        let console_woke = !draft.was_active_console;
        let vis_woke = !draft.was_visible_unminimized && visible_now;
        let tab_flipped = visible_now && draft.last_rendered_tab != active_tab;
        draft.was_active_console = true;
        draft.was_visible_unminimized = visible_now;
        if visible_now || force_full_ui {
            draft.last_rendered_tab = active_tab;
        }
        (console_woke, vis_woke, tab_flipped)
    };

    let render_full_ui = force_full_ui || visible_now;
    let render_all_tabs = force_full_ui || became_active_console || became_visible || tab_changed;
    let render_hardware_tab = render_full_ui && (render_all_tabs || active_tab == 2);
    let render_diagnostics_tab = render_full_ui && (render_all_tabs || active_tab == 4);

    let (snapshot_res, audit_entries) = {
        let mut ctrl = lock_ctrl(shared);
        let snap = ctrl.snapshot();
        let audit = if render_diagnostics_tab {
            ctrl.audit_log()
        } else {
            Vec::new()
        };
        (snap, audit)
    };

    let snap = match snapshot_res {
        Ok(s) => s,
        Err(err) => {
            if render_full_ui {
                set_banner(ui, &format!("Telemetri okuma hatası: {err}"), true, false);
            }
            return;
        }
    };

    let low_latency_state = if render_full_ui {
        sync_windows_controls_to_ui(ui, render_hardware_tab)
    } else {
        let ll = system_win::read_low_latency().unwrap_or(false);
        ui.set_low_latency(ll);
        ll
    };
    let sample = telemetry_store::sample_from_snapshot(&snap, low_latency_state);
    if let Some(finished_meta) = shared.store.push_sample(sample) {
        if render_full_ui {
            set_banner(
                ui,
                &format!(
                    "Süreli kayıt tamamlandı: {} ({} örnek)",
                    finished_meta.label, finished_meta.sample_count
                ),
                false,
                false,
            );
        }
        show_info_osd(
            shared,
            "Kayıt Tamamlandı",
            &format!("{} · {} örnek kaydedildi", finished_meta.label, finished_meta.sample_count),
            (62, 180, 137),
            "Otomatik",
        );
    }

    let (
        svg_paths,
        cpu_peak_temp,
        cpu_peak_rpm,
        gpu_peak_temp,
        gpu_peak_rpm,
        cpu_curve,
        gpu_curve,
        curve_dirty,
        passive_kb_change,
        passive_cb_change,
        poll_tick,
    ) = {
        let mut draft = lock_draft(shared);
        draft.poll_tick = draft.poll_tick.wrapping_add(1);
        let passive_allowed = draft.seen_first_poll
            && draft
                .last_local_mutation_at
                .map(|t| t.elapsed() >= Duration::from_millis(PASSIVE_OSD_SUPPRESS_MS))
                .unwrap_or(true);

        let kb_changed = (passive_allowed && snap.kb_backlight != draft.last_kb_backlight)
            .then_some(snap.kb_backlight);
        let cb_changed = (passive_allowed && snap.cooler_boost != draft.last_cooler_boost)
            .then_some(snap.cooler_boost);

        draft.seen_first_poll = true;
        draft.last_kb_backlight = snap.kb_backlight;
        draft.last_cooler_boost = snap.cooler_boost;
        draft.live_cpu_rpm = snap.cpu_rpm;
        draft.live_gpu_rpm = snap.gpu_rpm;
        draft.live_cooler_boost = snap.cooler_boost;

        push_history(&mut draft.cpu_history, snap.cpu_temp_c);
        push_history(&mut draft.gpu_history, snap.gpu_temp_c);
        draft.cpu_peak_temp = draft.cpu_peak_temp.max(snap.cpu_temp_c);
        draft.cpu_peak_rpm = draft.cpu_peak_rpm.max(snap.cpu_rpm);
        draft.gpu_peak_temp = draft.gpu_peak_temp.max(snap.gpu_temp_c);
        draft.gpu_peak_rpm = draft.gpu_peak_rpm.max(snap.gpu_rpm);

        // Preserve user's unsaved curve sliders while curve_dirty is true.
        if !draft.curve_dirty {
            draft.cpu_curve = snap.cpu_curve;
            draft.gpu_curve = snap.gpu_curve;
        }

        let paths = if render_full_ui {
            let cpu_slice: Vec<u8> = draft.cpu_history.iter().copied().collect();
            let gpu_slice: Vec<u8> = draft.gpu_history.iter().copied().collect();
            let cpu_h = build_history_svg_path(
                &cpu_slice,
                HISTORY_VIEWBOX_W,
                HISTORY_VIEWBOX_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            let gpu_h = build_history_svg_path(
                &gpu_slice,
                HISTORY_VIEWBOX_W,
                HISTORY_VIEWBOX_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            let cpu_w = build_history_svg_path(
                &cpu_slice,
                HISTORY_WIDE_W,
                HISTORY_WIDE_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            let gpu_w = build_history_svg_path(
                &gpu_slice,
                HISTORY_WIDE_W,
                HISTORY_WIDE_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            let cpu_a = build_history_svg_area(
                &cpu_slice,
                BENTO_HIST_W,
                BENTO_HIST_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            let gpu_a = build_history_svg_area(
                &gpu_slice,
                BENTO_HIST_W,
                BENTO_HIST_H,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            Some((cpu_h, gpu_h, cpu_w, gpu_w, cpu_a, gpu_a))
        } else {
            None
        };

        (
            paths,
            draft.cpu_peak_temp,
            draft.cpu_peak_rpm,
            draft.gpu_peak_temp,
            draft.gpu_peak_rpm,
            draft.cpu_curve,
            draft.gpu_curve,
            draft.curve_dirty,
            kb_changed,
            cb_changed,
            draft.poll_tick,
        )
    };

    if let Some(level) = passive_kb_change {
        let sub = if level == 0 {
            "Kapalı (0/3)".to_string()
        } else {
            format!("Seviye {level} / 3")
        };
        show_info_osd(shared, "Klavye Işığı", &sub, (224, 145, 50), "EC");
    }
    if let Some(cb_on) = passive_cb_change {
        show_boost_osd(
            shared,
            cb_on,
            snap.cpu_temp_c,
            snap.gpu_temp_c,
            snap.cpu_rpm,
            snap.gpu_rpm,
            "EC",
        );
    }

    if let Some((cpu_hist_path, gpu_hist_path, cpu_wide_path, gpu_wide_path, cpu_area, gpu_area)) =
        svg_paths
    {
        refresh_chart_from_ring(ui, shared);

        apply_snapshot_to_ui(ui, &snap, &cpu_hist_path, &gpu_hist_path, render_diagnostics_tab);
        ui.set_cpu_wide_history_path(cpu_wide_path.into());
        ui.set_gpu_wide_history_path(gpu_wide_path.into());
        ui.set_cpu_hist_line(cpu_area.0.into());
        ui.set_cpu_hist_fill(cpu_area.1.into());
        ui.set_cpu_hist_last_y_frac(cpu_area.2);
        ui.set_gpu_hist_line(gpu_area.0.into());
        ui.set_gpu_hist_fill(gpu_area.1.into());
        ui.set_gpu_hist_last_y_frac(gpu_area.2);
        ui.set_cpu_peak_temp(i32::from(cpu_peak_temp));
        ui.set_cpu_peak_rpm(cpu_peak_rpm as i32);
        ui.set_gpu_peak_temp(i32::from(gpu_peak_temp));
        ui.set_gpu_peak_rpm(gpu_peak_rpm as i32);
        apply_curves_to_ui(ui, &cpu_curve, &gpu_curve, curve_dirty);
        sync_profiles_to_ui(ui, shared);
        if render_diagnostics_tab {
            sync_audit_to_ui(ui, &audit_entries);
        }

        let should_run_analysis = poll_tick == 1
            || render_all_tabs
            || active_tab == 3
            || poll_tick % ANALYSIS_REFRESH_EVERY_TICKS == 0;
        sync_ai_panel(ui, shared, should_run_analysis);
    } else {
        // Keep scalar state fresh for global hotkeys, Fn+F7 OSDs, and tray actions with zero heap churn.
        ui.set_active_scenario(scenario_to_ui_index(snap.scenario));
        ui.set_active_fan_mode(fan_mode_to_ui_index(snap.fan_mode, snap.cooler_boost));
        ui.set_cooler_boost(snap.cooler_boost);
        ui.set_cpu_temp(i32::from(snap.cpu_temp_c));
        ui.set_cpu_duty(i32::from(snap.cpu_duty_pct));
        ui.set_cpu_rpm(snap.cpu_rpm as i32);
        ui.set_gpu_temp(i32::from(snap.gpu_temp_c));
        ui.set_gpu_duty(i32::from(snap.gpu_duty_pct));
        ui.set_gpu_rpm(snap.gpu_rpm as i32);
        ui.set_battery_limit(i32::from(snap.battery_limit_pct));
        ui.set_webcam_enabled(snap.webcam_enabled);
    }

    if let Some(tray) = tray_holder.borrow().as_ref() {
        tray.update_tooltip(
            snap.cpu_temp_c,
            snap.gpu_temp_c,
            snap.cpu_rpm,
            snap.gpu_rpm,
            snap.scenario.label_tr(),
        );
        tray.update_checks(
            snap.scenario,
            snap.cooler_boost,
            low_latency_state,
            snap.battery_limit_pct,
        );
    }
}

fn chart_window_seconds(idx: i32) -> u64 {
    match idx {
        1 => 300,
        2 => 900,
        3 => 3600,
        _ => 60,
    }
}

pub fn compute_sample_x_fractions(samples: &[TelemetrySample], window_secs: u64) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    if samples.len() == 1 {
        return vec![1.0];
    }
    let window_ms = (window_secs.max(1) as f64) * 1000.0;
    let newest_ms = samples
        .iter()
        .map(|s| s.epoch_ms)
        .max()
        .unwrap_or(samples[samples.len() - 1].epoch_ms);

    samples
        .iter()
        .map(|s| {
            let age_ms = (newest_ms - s.epoch_ms).max(0) as f64;
            (1.0 - (age_ms / window_ms)).clamp(0.0, 1.0) as f32
        })
        .collect()
}

fn refresh_chart_from_ring(ui: &AppWindow, shared: &Arc<SharedState>) {
    let (window_idx, inspected_id) = {
        let draft = lock_draft(shared);
        (draft.chart_window_idx, draft.inspected_session_id.clone())
    };

    if ui.get_active_tab() == 3 && !inspected_id.is_empty() {
        if let Ok((_meta, sess_samples)) = shared.store.load_session_samples(&inspected_id) {
            let cpu_temps: Vec<u8> = sess_samples.iter().map(|s| s.cpu_temp_c).collect();
            let gpu_temps: Vec<u8> = sess_samples.iter().map(|s| s.gpu_temp_c).collect();
            let hist_img = crate::fan_art::generate_history_chart_image(
                &cpu_temps,
                &gpu_temps,
                HISTORY_MIN_TEMP_C,
                HISTORY_MAX_TEMP_C,
            );
            ui.set_hist_chart_img(hist_img);
            return;
        }
    }

    let window_secs = chart_window_seconds(window_idx);
    let samples = shared.store.query_ring(window_secs, CHART_MAX_POINTS);
    let cpu_temps: Vec<u8> = samples.iter().map(|s| s.cpu_temp_c).collect();
    let gpu_temps: Vec<u8> = samples.iter().map(|s| s.gpu_temp_c).collect();
    let x_fractions = compute_sample_x_fractions(&samples, window_secs);

    let hist_img = crate::fan_art::generate_history_chart_image_timed(
        &cpu_temps,
        &gpu_temps,
        Some(&x_fractions),
        HISTORY_MIN_TEMP_C,
        HISTORY_MAX_TEMP_C,
    );
    ui.set_hist_chart_img(hist_img);

    let last_y_frac = |values: &[u8]| -> f32 {
        values
            .last()
            .map(|&v| {
                let c = f32::from(v).clamp(HISTORY_MIN_TEMP_C, HISTORY_MAX_TEMP_C);
                (1.0 - (c - HISTORY_MIN_TEMP_C) / (HISTORY_MAX_TEMP_C - HISTORY_MIN_TEMP_C))
                    .clamp(0.0, 1.0)
            })
            .unwrap_or(0.5)
    };
    ui.set_cpu_hist_last_y_frac(last_y_frac(&cpu_temps));
    ui.set_gpu_hist_last_y_frac(last_y_frac(&gpu_temps));

    if samples.len() >= 2 {
        let cpu_sum: u32 = cpu_temps.iter().map(|&v| u32::from(v)).sum();
        let gpu_sum: u32 = gpu_temps.iter().map(|&v| u32::from(v)).sum();
        let count = samples.len() as f32;
        let cpu_avg = cpu_sum as f32 / count;
        let gpu_avg = gpu_sum as f32 / count;
        let cpu_max = cpu_temps.iter().copied().max().unwrap_or(0);
        let gpu_max = gpu_temps.iter().copied().max().unwrap_or(0);
        ui.set_chart_summary_text(
            format!(
                "CPU Ort {cpu_avg:.0}°C / Zirve {cpu_max}°C · GPU Ort {gpu_avg:.0}°C / Zirve {gpu_max}°C"
            )
            .into(),
        );

        let last = &samples[samples.len() - 1];
        let cutoff = last.epoch_ms - 30_000;
        let baseline = samples
            .iter()
            .find(|s| s.epoch_ms >= cutoff)
            .unwrap_or(&samples[0]);
        ui.set_cpu_trend_delta(i32::from(last.cpu_temp_c) - i32::from(baseline.cpu_temp_c));
        ui.set_gpu_trend_delta(i32::from(last.gpu_temp_c) - i32::from(baseline.gpu_temp_c));
    } else {
        ui.set_chart_summary_text(SharedString::new());
        ui.set_cpu_trend_delta(0);
        ui.set_gpu_trend_delta(0);
    }
}

pub fn sync_ai_panel(ui: &AppWindow, shared: &Arc<SharedState>, run_analysis: bool) {
    let ring_count = shared.store.ring_len();
    ui.set_ring_sample_count(ring_count as i32);
    ui.set_ring_capacity(RING_CAPACITY as i32);
    ui.set_ipc_pipe_name(current_ipc_pipe_name().into());

    if shared.screenshot_mode.load(Ordering::Acquire) {
        ui.set_mcp_exe_command(
            format_mcp_exe_command(Path::new(r"C:\Program Files\BravoCtl\bravo-ctl.exe")).into(),
        );
    } else if let Ok(exe) = std::env::current_exe() {
        ui.set_mcp_exe_command(format_mcp_exe_command(&exe).into());
    }

    let (mcp_connected, mut inspected_id, cpu_curve, gpu_curve) = {
        let draft = lock_draft(shared);
        let connected = draft
            .mcp_active_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false);
        (
            connected,
            draft.inspected_session_id.clone(),
            draft.cpu_curve,
            draft.gpu_curve,
        )
    };
    ui.set_mcp_connected(mcp_connected);

    let active_rec = shared.store.active_recording();
    if let Some(meta) = active_rec {
        ui.set_is_recording(true);
        ui.set_recording_label(meta.label.into());
        ui.set_recording_samples(meta.sample_count as i32);
        let elapsed_secs = DateTime::parse_from_rfc3339(&meta.started_at)
            .map(|dt| (chrono::Utc::now() - dt.with_timezone(&chrono::Utc)).num_seconds().max(0))
            .unwrap_or(0);
        let text = if meta.duration_sec > 0 {
            format!("{elapsed_secs} / {} sn · {} örnek", meta.duration_sec, meta.sample_count)
        } else {
            format!("{elapsed_secs} sn · {} örnek", meta.sample_count)
        };
        ui.set_recording_elapsed_text(text.into());
    } else {
        ui.set_is_recording(false);
        ui.set_recording_label(SharedString::new());
        ui.set_recording_elapsed_text(SharedString::new());
        ui.set_recording_samples(0);
    }

    let rollback_summary = shared.store.rollback_summary();
    ui.set_can_rollback_ai(rollback_summary.is_some());
    ui.set_rollback_summary(rollback_summary.unwrap_or_default().into());

    let ai_rows: Vec<AiActionRow> = shared
        .store
        .ai_action_log()
        .into_iter()
        .map(|e| AiActionRow {
            time: normalize_hms_timestamp(&e.timestamp).into(),
            tool: e.tool.into(),
            summary: e.summary.replace("Low-Latency", "Düşük Gecikme").into(),
            status: translate_status_tr(&e.status).into(),
            reversible: e.reversible,
        })
        .collect();
    ui.set_ai_action_rows(ModelRc::new(VecModel::from(ai_rows)));

    if !run_analysis {
        return;
    }

    if let Ok(sessions) = shared.store.list_sessions() {
        let rows: Vec<TelemetrySessionRow> = sessions
            .into_iter()
            .take(20)
            .map(|s| TelemetrySessionRow {
                id: s.session_id.into(),
                label: s.label.into(),
                meta: format_session_meta_tr(&s.started_at, s.duration_sec).into(),
                samples: s.sample_count as i32,
                active: s.active,
            })
            .collect();
        ui.set_telemetry_sessions(ModelRc::new(VecModel::from(rows)));
    }

    let samples = if !inspected_id.is_empty() {
        match shared.store.load_session_samples(&inspected_id) {
            Ok((_meta, loaded)) => loaded,
            Err(_) => {
                lock_draft(shared).inspected_session_id.clear();
                inspected_id.clear();
                ui.set_inspected_session_id(SharedString::new());
                shared.store.query_ring(300, 600)
            }
        }
    } else {
        shared.store.query_ring(300, 600)
    };

    let is_live_ring = inspected_id.is_empty();
    let is_warmup = is_live_ring && samples.len() < LIVE_ANALYSIS_WARMUP_SAMPLES;
    let mut report = analytics::analyze_samples(&samples, Some(&cpu_curve), Some(&gpu_curve));

    if is_warmup {
        let mut suppressed_warns = 0i32;
        report.findings.retain(|f| {
            let is_sustained =
                f.code.ends_with("_sustained_high_temp") || f.title_tr.contains("sürekli");
            if is_sustained {
                if f.severity == "warn" {
                    suppressed_warns += 1;
                }
                false
            } else {
                true
            }
        });
        if samples.is_empty() {
            report.overall_health_score = 100;
            report.findings.clear();
        } else if suppressed_warns > 0 {
            report.overall_health_score =
                (i32::from(report.overall_health_score) + suppressed_warns * 10).clamp(0, 100) as u8;
        }
        report.verdict_tr = format!(
            "Ön veri toplanıyor ({}/{LIVE_ANALYSIS_WARMUP_SAMPLES} sn)...",
            samples.len()
        );
    }

    ui.set_health_score(i32::from(report.overall_health_score));
    ui.set_analysis_verdict(report.verdict_tr.into());

    if report.sample_count == 0 {
        ui.set_analysis_cpu_stat("-".into());
        ui.set_analysis_gpu_stat("-".into());
        ui.set_analysis_power_stat("-".into());
        ui.set_analysis_hunting_stat("-".into());
    } else {
        ui.set_analysis_cpu_stat(
            format!("{:.0}°C / {:.0}°C", report.cpu.temp_avg_c, report.cpu.temp_p95_c).into(),
        );
        ui.set_analysis_gpu_stat(
            format!("{:.0}°C / {:.0}°C", report.gpu.temp_avg_c, report.gpu.temp_p95_c).into(),
        );
        let on_ac = report.power.ac_ratio_pct >= 99.5;
        ui.set_analysis_power_stat(format_battery_watts(on_ac, report.power.avg_watts).into());
        ui.set_analysis_hunting_stat(
            format!(
                "{}/100",
                report.cpu.hunting_score.max(report.gpu.hunting_score)
            )
            .into(),
        );
    }

    let finding_rows: Vec<AnalysisFindingRow> = report
        .findings
        .into_iter()
        .map(|f| AnalysisFindingRow {
            severity: f.severity.into(),
            title: f.title_tr.into(),
            detail: f.detail_tr.into(),
            recommendation: f.recommendation_tr.into(),
        })
        .collect();
    ui.set_analysis_findings(ModelRc::new(VecModel::from(finding_rows)));
}

fn apply_snapshot_to_ui(
    ui: &AppWindow,
    snap: &TelemetrySnapshot,
    cpu_hist_path: &str,
    gpu_hist_path: &str,
    include_hex_dump: bool,
) {
    let clean_backend = match snap.backend {
        crate::model::BackendKind::WinIo | crate::model::BackendKind::DryRunWinIo => "WINIO MMIO",
        crate::model::BackendKind::WmiPipe
        | crate::model::BackendKind::WmiCom
        | crate::model::BackendKind::DryRunWmi => "WMI Köprüsü",
        crate::model::BackendKind::DryRunSnapshot => "EC Okuma",
    };
    ui.set_backend_label(clean_backend.into());
    ui.set_ec_fw_version(snap.ec_fw_version.clone().into());
    ui.set_ec_verified(snap.signature_ok);
    ui.set_mmio_available(snap.backend.supports_mmio());
    ui.set_has_full_dump(snap.has_full_dump);
    ui.set_safety_summary(build_safety_summary(snap).into());

    ui.set_active_scenario(scenario_to_ui_index(snap.scenario));
    ui.set_active_fan_mode(fan_mode_to_ui_index(snap.fan_mode, snap.cooler_boost));
    ui.set_cooler_boost(snap.cooler_boost);
    ui.set_shift_hex(format!("0x{:02X}", snap.shift_raw).into());
    ui.set_fan_mode_hex(format!("0x{:02X}", snap.fan_mode_raw).into());

    ui.set_cpu_temp(i32::from(snap.cpu_temp_c));
    ui.set_cpu_duty(i32::from(snap.cpu_duty_pct));
    ui.set_cpu_rpm(snap.cpu_rpm as i32);
    ui.set_gpu_temp(i32::from(snap.gpu_temp_c));
    ui.set_gpu_duty(i32::from(snap.gpu_duty_pct));
    ui.set_gpu_rpm(snap.gpu_rpm as i32);
    ui.set_cpu_temp_history_path(cpu_hist_path.into());
    ui.set_gpu_temp_history_path(gpu_hist_path.into());

    let cpu_x = (f32::from(snap.cpu_temp_c) / 100.0).clamp(0.0, 1.0);
    let cpu_y = (1.0 - f32::from(snap.cpu_duty_pct) / 100.0).clamp(0.0, 1.0);
    let gpu_x = (f32::from(snap.gpu_temp_c) / 100.0).clamp(0.0, 1.0);
    let gpu_y = (1.0 - f32::from(snap.gpu_duty_pct) / 100.0).clamp(0.0, 1.0);
    ui.set_live_cpu_x_frac(cpu_x);
    ui.set_live_cpu_y_frac(cpu_y);
    ui.set_live_gpu_x_frac(gpu_x);
    ui.set_live_gpu_y_frac(gpu_y);
    ui.set_mini_cpu_dot_x(cpu_x);
    ui.set_mini_cpu_dot_y(cpu_y);
    ui.set_mini_gpu_dot_x(gpu_x);
    ui.set_mini_gpu_dot_y(gpu_y);

    let bat = &snap.battery;
    let limit_pct = snap.battery_limit_pct;
    ui.set_battery_limit(i32::from(limit_pct));
    ui.set_battery_limit_available(snap.backend.supports_mmio() || snap.dry_run);
    ui.set_battery_soc(i32::from(bat.soc_pct));
    ui.set_battery_mv(i32::from(bat.voltage_mv));
    ui.set_battery_ma(i32::from(bat.current_ma));
    ui.set_battery_w(format_battery_watts(bat.ac_online, bat.power_watts).into());
    ui.set_battery_mah(
        format!(
            "{} / {} mAh (Tam {})",
            bat.remaining_mah, bat.design_mah, bat.full_charge_mah
        )
        .into(),
    );
    ui.set_battery_health(format!("%{:.1}", bat.health_pct).into());
    ui.set_battery_temp(format!("{:.1}°C", bat.temp_c).into());
    ui.set_battery_ac(bat.ac_online);
    let state_text = if bat.is_charging {
        "Şarj Oluyor"
    } else if bat.ac_online {
        "Adaptörde"
    } else {
        "Pilde"
    };
    ui.set_battery_state_text(state_text.into());

    ui.set_kb_backlight(i32::from(snap.kb_backlight));
    ui.set_win_fn_swapped(snap.win_fn_swap);
    ui.set_win_fn_available(snap.backend.supports_mmio() || snap.dry_run);
    ui.set_webcam_enabled(snap.webcam_enabled);
    ui.set_webcam_supported(snap.webcam_supported);
    ui.set_panel_od_enabled(snap.panel_od);

    if include_hex_dump {
        if let Some(raw) = snap.raw_ec.as_deref() {
            if raw.len() == EC_DUMP_LEN {
                ui.set_ec_hex_rows(build_hex_rows(raw));
            }
        }
    }
}

fn apply_curves_to_ui(ui: &AppWindow, cpu: &CurvePoints, gpu: &CurvePoints, dirty: bool) {
    let (cpu_line, cpu_fill) = build_curve_svg_paths(cpu, CURVE_VIEWBOX_W, CURVE_VIEWBOX_H);
    let (gpu_line, gpu_fill) = build_curve_svg_paths(gpu, CURVE_VIEWBOX_W, CURVE_VIEWBOX_H);

    ui.set_curve_dirty(dirty);
    ui.set_cpu_curve_points(curve_to_model(cpu));
    ui.set_gpu_curve_points(curve_to_model(gpu));
    ui.set_cpu_curve_line(cpu_line.clone().into());
    ui.set_cpu_curve_fill(cpu_fill.into());
    ui.set_gpu_curve_line(gpu_line.clone().into());
    ui.set_gpu_curve_fill(gpu_fill.into());
    ui.set_mini_cpu_line(cpu_line.into());
    ui.set_mini_gpu_line(gpu_line.into());
}

fn curve_to_model(curve: &CurvePoints) -> ModelRc<CurvePointItem> {
    let items: Vec<CurvePointItem> = (0..curve.temps.len())
        .map(|idx| {
            let t = curve.temps[idx].min(MAX_TEMP_C);
            let s = curve.speeds[idx].min(MAX_SPEED_PCT);
            CurvePointItem {
                index: idx as i32,
                temp: i32::from(t),
                speed: i32::from(s),
                x_frac: (f32::from(t) / f32::from(MAX_TEMP_C)).clamp(0.0, 1.0),
                y_frac: (1.0 - f32::from(s) / f32::from(MAX_SPEED_PCT)).clamp(0.0, 1.0),
                is_hw_pt7: idx == HW_PT7_INDEX,
            }
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

fn build_hex_rows(raw: &[u8]) -> ModelRc<HexRow> {
    let mut rows = Vec::with_capacity(EC_DUMP_LEN / HEX_ROW_WIDTH);
    for row_idx in 0..(EC_DUMP_LEN / HEX_ROW_WIDTH) {
        let base = row_idx * HEX_ROW_WIDTH;
        let mut cells = Vec::with_capacity(HEX_ROW_WIDTH);
        let mut ascii = String::with_capacity(HEX_ROW_WIDTH);
        for col in 0..HEX_ROW_WIDTH {
            let offset = (base + col) as u8;
            let byte = raw[base + col];
            cells.push(HexByteCell {
                value: format!("{byte:02X}").into(),
                kind: hex_cell_kind(offset),
            });
            let ch = if (0x20..=0x7E).contains(&byte) {
                byte as char
            } else {
                '.'
            };
            ascii.push(ch);
        }
        rows.push(HexRow {
            addr: format!("0x{base:02X}").into(),
            cells: ModelRc::new(VecModel::from(cells)),
            ascii: ascii.into(),
        });
    }
    ModelRc::new(VecModel::from(rows))
}

fn sync_driver_status_to_ui(ui: &AppWindow) {
    let report = crate::driver::inspect_driver_status();
    ui.set_driver_standalone(report.is_standalone);
    ui.set_driver_status_label(report.short_label().into());
    let mof_label = report.mof_label();
    let clean_mof = mof_label.strip_prefix("MOF · ").unwrap_or(mof_label);
    ui.set_wmi_mof_status(clean_mof.into());
}

fn sync_preferences_to_ui(ui: &AppWindow, shared: &Arc<SharedState>, is_screenshot_mode: bool) {
    let (restore_resume, hotkeys, start_tray, restore_idle, osd_en, ai_writes, fan_anim) = {
        let ctrl = lock_ctrl(shared);
        let cfg = &ctrl.store.config;
        (
            cfg.restore_on_resume,
            cfg.hotkeys_enabled,
            cfg.start_in_tray,
            cfg.restore_idle_on_exit,
            cfg.osd_enabled,
            cfg.ai_allow_writes,
            cfg.fan_animation_enabled,
        )
    };
    ui.set_restore_on_resume(restore_resume);
    ui.set_hotkeys_enabled(hotkeys);
    ui.set_start_in_tray(start_tray);
    ui.set_restore_idle_on_exit(restore_idle);
    ui.set_osd_enabled(osd_en);
    ui.set_ai_allow_writes(ai_writes);
    ui.set_fan_animation_enabled(fan_anim);
    ui.set_autostart_enabled(system_win::is_autostart_enabled());
    if is_screenshot_mode {
        ui.set_mcp_exe_command(
            format_mcp_exe_command(Path::new(r"C:\Program Files\BravoCtl\bravo-ctl.exe")).into(),
        );
    } else if let Ok(exe) = std::env::current_exe() {
        ui.set_mcp_exe_command(format_mcp_exe_command(&exe).into());
    }
}

fn sync_profiles_to_ui(ui: &AppWindow, shared: &Arc<SharedState>) {
    let (profiles, active_id): (Vec<CustomProfile>, Option<String>) = {
        let ctrl = lock_ctrl(shared);
        (
            ctrl.store.config.custom_profiles.clone(),
            ctrl.store.config.active_profile_id.clone(),
        )
    };
    let active_str = active_id.unwrap_or_default();
    let items: Vec<CustomProfileItem> = profiles
        .into_iter()
        .map(|p| {
            let is_active = !active_str.is_empty() && p.id == active_str;
            let subtitle = format!(
                "{} · CPU Pt7 %{} / GPU Pt7 %{}",
                p.scenario.label_tr(),
                p.cpu_curve.speeds[HW_PT7_INDEX],
                p.gpu_curve.speeds[HW_PT7_INDEX]
            );
            CustomProfileItem {
                id: p.id.into(),
                name: p.name.into(),
                subtitle: subtitle.into(),
                active: is_active,
            }
        })
        .collect();
    ui.set_active_profile_id(active_str.into());
    ui.set_custom_profiles(ModelRc::new(VecModel::from(items)));
}

fn sync_audit_to_ui(ui: &AppWindow, entries: &[AuditEntry]) {
    let rows: Vec<AuditLogRow> = entries
        .iter()
        .rev()
        .take(MAX_AUDIT_ROWS)
        .map(|e| AuditLogRow {
            time: normalize_hms_timestamp(&e.timestamp).into(),
            backend: e.backend.clone().into(),
            reg: format!("0x{:02X}", e.offset).into(),
            delta: format!("0x{:02X} → 0x{:02X}", e.old_val, e.new_val).into(),
            status: translate_status_tr(&e.status).into(),
            note: e.note.replace("Low-Latency", "Düşük Gecikme").into(),
        })
        .collect();
    ui.set_audit_rows(ModelRc::new(VecModel::from(rows)));
}

fn format_mcp_exe_command(exe: &Path) -> String {
    let full = exe.display().to_string();
    if full.contains(' ') {
        format!("\"{full}\" mcp")
    } else {
        format!("{full} mcp")
    }
}

fn format_battery_watts(ac_online: bool, power_watts: f32) -> String {
    if ac_online && power_watts < 0.05 {
        "0.0 W (Adaptörde)".to_string()
    } else {
        format!("{:.1} W", power_watts)
    }
}

fn format_duration_tr(dur_sec: u64) -> String {
    if dur_sec == 0 {
        "Süresiz".to_string()
    } else if dur_sec % 3600 == 0 {
        format!("{} sa", dur_sec / 3600)
    } else if dur_sec % 60 == 0 {
        format!("{} dk", dur_sec / 60)
    } else {
        format!("{dur_sec} sn")
    }
}

fn tr_month_short(month: u32) -> &'static str {
    match month {
        1 => "Oca",
        2 => "Şub",
        3 => "Mar",
        4 => "Nis",
        5 => "May",
        6 => "Haz",
        7 => "Tem",
        8 => "Ağu",
        9 => "Eyl",
        10 => "Eki",
        11 => "Kas",
        12 => "Ara",
        _ => "?",
    }
}

fn format_session_meta_tr(started_at: &str, duration_sec: u64) -> String {
    let trimmed = started_at.trim();
    let date_part = if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        let local = dt.with_timezone(&Local);
        format!(
            "{} {} {:02}:{:02}",
            local.day(),
            tr_month_short(local.month()),
            local.hour(),
            local.minute()
        )
    } else if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        format!(
            "{} {} {:02}:{:02}",
            naive.day(),
            tr_month_short(naive.month()),
            naive.hour(),
            naive.minute()
        )
    } else {
        trimmed.to_string()
    };

    let dur_part = format_duration_tr(duration_sec);
    format!("{date_part} · {dur_part}")
}

fn normalize_hms_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt.with_timezone(&Local).format("%H:%M:%S").to_string();
    }
    let token = trimmed.rsplit(' ').next().unwrap_or(trimmed);
    let bytes = token.as_bytes();
    if bytes.len() >= 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes[..8].iter().all(|b| b.is_ascii_digit() || *b == b':')
    {
        return token[..8].to_string();
    }
    trimmed.to_string()
}

fn translate_status_tr(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "BLOCKED" | "ENGEL" => "ENGELLENDİ".to_string(),
        "DRY-RUN" | "SIM" => "SİMÜLASYON".to_string(),
        "ERROR" | "ERR" => "HATA".to_string(),
        "MISMATCH" => "UYUMSUZ".to_string(),
        "UNSUPPORTED" => "DESTEK YOK".to_string(),
        "OK" => "TAMAM".to_string(),
        _ => raw.trim().to_string(),
    }
}

fn is_safe_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= MAX_SAFE_SESSION_ID_LEN
        && session_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn format_audit_log_clipboard(entries: &[AuditEntry]) -> String {
    if entries.is_empty() {
        return "BravoCtl Donanım Yazma Günlüğü — Henüz kayıt yok".to_string();
    }
    let mut out = String::with_capacity(entries.len() * 96 + 96);
    let _ = writeln!(
        out,
        "SAAT     | ARAYÜZ           | YAZMAÇ | DEĞİŞİM       | DURUM      | AÇIKLAMA"
    );
    let _ = writeln!(
        out,
        "─────────┼──────────────────┼────────┼───────────────┼────────────┼────────────────────────"
    );
    for e in entries.iter().rev() {
        let time = normalize_hms_timestamp(&e.timestamp);
        let status = translate_status_tr(&e.status);
        let note = e.note.replace("Low-Latency", "Düşük Gecikme");
        let _ = writeln!(
            out,
            "{:<8} | {:<16} | 0x{:02X}   | 0x{:02X} -> 0x{:02X} | {:<10} | {}",
            time, e.backend, e.offset, e.old_val, e.new_val, status, note
        );
    }
    out
}

fn spawn_elevated_relaunch(dry_run: bool) -> std::result::Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| format!("Uygulama yolu alınamadı: {err}"))?;
    let escaped_exe = exe.display().to_string().replace('\'', "''");
    let pid = std::process::id();
    let args_clause = if dry_run {
        " -ArgumentList '--dry-run'"
    } else {
        ""
    };
    // Wait for the current process to release the single-instance mutex before elevating
    // bravo-ctl.exe, and re-open unelevated if the user declines the UAC prompt.
    let ps_script = format!(
        "Wait-Process -Id {pid} -Timeout 5 -ErrorAction SilentlyContinue; \
         try {{ Start-Process -FilePath '{escaped_exe}'{args_clause} -Verb RunAs -ErrorAction Stop }} \
         catch {{ Start-Process -FilePath '{escaped_exe}'{args_clause} }}"
    );

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &ps_script,
    ]);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW_FLAG);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("PowerShell yükseltme başlatıcısı çalıştırılamadı: {err}"))
}

fn compute_hover_resume_ms(remaining_ms: u64) -> u64 {
    remaining_ms.max(TOAST_HOVER_RESUME_MIN_MS)
}

fn compute_copy_dismiss_ms(remaining_ms: u64) -> u64 {
    remaining_ms.max(TOAST_COPY_EXTEND_MS)
}

fn schedule_toast_dismiss_timer(ui_weak: Weak<AppWindow>, seq: u64, delay_ms: u64) {
    TOAST_DISMISS_TIMER.with(|cell| {
        cell.borrow().start(
            TimerMode::SingleShot,
            Duration::from_millis(delay_ms),
            move || {
                let should_dismiss = TOAST_STATE.with(|c| {
                    let mut st = c.borrow_mut();
                    if st.seq == seq && !st.hovered {
                        st.deadline = None;
                        st.paused_remaining_ms = 0;
                        true
                    } else {
                        false
                    }
                });
                if should_dismiss {
                    if let Some(app) = ui_weak.upgrade() {
                        app.set_status_visible(false);
                    }
                }
            },
        );
    });
}

fn sync_windows_controls_to_ui(ui: &AppWindow, poll_brightness: bool) -> bool {
    let low_latency = match system_win::read_low_latency() {
        Ok(enabled) => {
            ui.set_low_latency(enabled);
            let status = if enabled {
                "Aktif — CPU Idle kapalı (düşük gecikme)"
            } else {
                "Normal — CPU Idle etkin"
            };
            ui.set_low_latency_status(status.into());
            enabled
        }
        Err(err) => {
            ui.set_low_latency_status(format!("Okunamadı: {err}").into());
            false
        }
    };

    if poll_brightness {
        match system_win::read_brightness() {
            Some(pct) => {
                ui.set_brightness_pct(i32::from(pct));
                ui.set_brightness_available(true);
            }
            None => {
                ui.set_brightness_available(false);
            }
        }
    }

    low_latency
}

fn build_safety_summary(snap: &TelemetrySnapshot) -> &'static str {
    if snap.signature_ok {
        "EC imzası doğrulandı (17FKEMS1) — beyaz liste ve 90°C koruma aktif"
    } else {
        "EC imzası doğrulanamadı — güvenlik gereği yazma işlemleri engellenir"
    }
}

fn scenario_to_ui_index(scenario: Scenario) -> i32 {
    i32::from(scenario.as_index()) - 1
}

fn ui_index_to_scenario(idx: i32) -> Scenario {
    match idx {
        0 => Scenario::Extreme,
        1 => Scenario::Balanced,
        2 => Scenario::Silent,
        3 => Scenario::SuperBattery,
        4 => Scenario::User,
        _ => Scenario::Balanced,
    }
}

fn fan_mode_to_ui_index(mode: FanMode, cooler_boost: bool) -> i32 {
    if cooler_boost {
        3
    } else {
        i32::from(mode.as_index())
    }
}

fn push_history(buf: &mut VecDeque<u8>, sample: u8) {
    if buf.len() == HISTORY_CAPACITY {
        buf.pop_front();
    }
    buf.push_back(sample);
}

fn resolve_cooler_boost_after_scenario(
    shared: &Arc<SharedState>,
    ui: &AppWindow,
    current: Scenario,
    next_scenario: Scenario,
) -> bool {
    if next_scenario == Scenario::User {
        true
    } else if current == Scenario::User {
        lock_ctrl(shared)
            .is_cooler_boost_active()
            .unwrap_or_else(|_| ui.get_cooler_boost())
    } else {
        ui.get_cooler_boost()
    }
}

fn mark_local_mutation(shared: &Arc<SharedState>) {
    lock_draft(shared).last_local_mutation_at = Some(Instant::now());
}

fn show_scenario_osd(
    shared: &Arc<SharedState>,
    target: Scenario,
    cpu_temp: u8,
    gpu_temp: u8,
    cpu_rpm: u32,
    gpu_rpm: u32,
    cooler_boost: bool,
    source: &str,
) {
    if !shared.osd_enabled.load(Ordering::Acquire) {
        return;
    }
    show_scenario_osd_force(
        shared,
        target,
        cpu_temp,
        gpu_temp,
        cpu_rpm,
        gpu_rpm,
        cooler_boost,
        source,
    );
}

#[allow(clippy::too_many_arguments)]
fn show_scenario_osd_force(
    shared: &Arc<SharedState>,
    target: Scenario,
    cpu_temp: u8,
    gpu_temp: u8,
    cpu_rpm: u32,
    gpu_rpm: u32,
    cooler_boost: bool,
    source: &str,
) {
    if let Some(osd) = shared.osd.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        osd.show_scenario(target, cpu_temp, gpu_temp, cpu_rpm, gpu_rpm, cooler_boost, source);
    }
}

fn show_boost_osd(
    shared: &Arc<SharedState>,
    enabled: bool,
    cpu_temp: u8,
    gpu_temp: u8,
    cpu_rpm: u32,
    gpu_rpm: u32,
    source: &str,
) {
    if !shared.osd_enabled.load(Ordering::Acquire) {
        return;
    }
    if let Some(osd) = shared.osd.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        osd.show_cooler_boost(enabled, cpu_temp, gpu_temp, cpu_rpm, gpu_rpm, source);
    }
}

fn show_info_osd(
    shared: &Arc<SharedState>,
    title: &str,
    subtitle: &str,
    accent_rgb: (u8, u8, u8),
    source: &str,
) {
    if !shared.osd_enabled.load(Ordering::Acquire) {
        return;
    }
    if let Some(osd) = shared.osd.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        osd.show_info(title, subtitle, accent_rgb, source);
    }
}

fn finish_action(
    ui: &AppWindow,
    shared: &Arc<SharedState>,
    tray_holder: &TrayHolder,
    result: crate::model::Result<()>,
    ok_message: &str,
) {
    mark_local_mutation(shared);
    match result {
        Ok(()) => set_banner(ui, ok_message, false, false),
        Err(err) => set_banner(ui, &err.to_string(), true, false),
    }
    refresh_telemetry(ui, shared, tray_holder);
}

fn set_banner(ui: &AppWindow, message: &str, is_error: bool, is_warning: bool) {
    ui.set_status_banner(message.into());
    ui.set_status_is_error(is_error);
    ui.set_status_is_warning(is_warning);
    ui.set_status_copied(false);
    ui.set_status_visible(!message.is_empty());

    TOAST_COPY_TIMER.with(|cell| cell.borrow().stop());

    if message.is_empty() {
        TOAST_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.seq = st.seq.wrapping_add(1);
            st.deadline = None;
            st.paused_remaining_ms = 0;
        });
        TOAST_DISMISS_TIMER.with(|cell| cell.borrow().stop());
        return;
    }

    let delay_ms = if is_error || is_warning {
        TOAST_AUTO_DISMISS_ALERT_MS
    } else {
        TOAST_AUTO_DISMISS_INFO_MS
    };

    let (seq, is_hovered) = TOAST_STATE.with(|cell| {
        let mut st = cell.borrow_mut();
        st.seq = st.seq.wrapping_add(1);
        st.paused_remaining_ms = delay_ms;
        if st.hovered {
            st.deadline = None;
        } else {
            st.deadline = Some(Instant::now() + Duration::from_millis(delay_ms));
        }
        (st.seq, st.hovered)
    });

    if is_hovered {
        TOAST_DISMISS_TIMER.with(|cell| cell.borrow().stop());
    } else {
        schedule_toast_dismiss_timer(ui.as_weak(), seq, delay_ms);
    }
}

fn lock_ctrl(shared: &Arc<SharedState>) -> std::sync::MutexGuard<'_, BravoController> {
    shared.controller.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock_draft(shared: &Arc<SharedState>) -> std::sync::MutexGuard<'_, DraftState> {
    shared.draft.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_svg_paths_span_full_viewbox_and_close_fill() {
        let curve = CurvePoints {
            temps: [10, 52, 59, 66, 73, 79, 85],
            speeds: [40, 45, 50, 55, 65, 70, 80],
        };
        let (line, fill) = build_curve_svg_paths(&curve, 100.0, 100.0);
        assert!(line.starts_with("M 0.00 60.00"));
        assert!(line.contains("L 85.00 20.00"));
        assert!(line.ends_with("L 100.00 20.00"));
        assert!(fill.starts_with(&line));
        assert!(fill.ends_with("L 100.00 100.00 L 0.00 100.00 Z"));
    }

    #[test]
    fn history_svg_path_handles_empty_single_and_multiple_samples() {
        assert_eq!(build_history_svg_path(&[], 100.0, 100.0, 25.0, 100.0), "");
        assert_eq!(
            build_history_svg_path(&[100], 100.0, 100.0, 25.0, 100.0),
            "M 0.00 0.00 L 100.00 0.00"
        );
        let multi = build_history_svg_path(&[25, 62, 100], 100.0, 100.0, 25.0, 100.0);
        assert!(multi.starts_with("M 0.00 100.00"));
        assert!(multi.ends_with("L 100.00 0.00"));
    }

    #[test]
    fn history_svg_area_handles_empty_single_two_and_smooth_curves() {
        let (empty_l, empty_f, empty_y) = build_history_svg_area(&[], 420.0, 190.0, 25.0, 100.0);
        assert_eq!(empty_l, "");
        assert_eq!(empty_f, "");
        assert!((empty_y - 0.5).abs() < 0.001);

        let (one_l, one_f, one_y) = build_history_svg_area(&[100], 420.0, 190.0, 25.0, 100.0);
        assert_eq!(one_l, "");
        assert_eq!(one_f, "");
        assert!((one_y - 0.0).abs() < 0.001);

        let (two_l, two_f, two_y) = build_history_svg_area(&[25, 100], 420.0, 190.0, 25.0, 100.0);
        assert_eq!(two_l, "M 0.00 190.00 L 420.00 0.00");
        assert!(two_f.ends_with("L 420.00 190.00 L 0.00 190.00 Z"));
        assert!((two_y - 0.0).abs() < 0.001);

        // Extreme swing verifies cubic Bezier segments and vertical control-point clamping.
        let (smooth_l, smooth_f, smooth_y) =
            build_history_svg_area(&[25, 100, 25, 100], 420.0, 190.0, 25.0, 100.0);
        assert!(smooth_l.starts_with("M 0.00 190.00 C "));
        assert!(smooth_l.ends_with("420.00 0.00"));
        assert!(smooth_f.starts_with(&smooth_l));
        assert!(smooth_f.ends_with("L 420.00 190.00 L 0.00 190.00 Z"));
        assert!((smooth_y - 0.0).abs() < 0.001);
        for token in smooth_l.split_whitespace() {
            if let Ok(val) = token.parse::<f32>() {
                assert!((0.0..=420.0).contains(&val), "out-of-bounds svg coord {val}");
            }
        }
    }

    #[test]
    fn hex_cell_kind_matches_ms17fk_map() {
        assert_eq!(hex_cell_kind(0x68), 1);
        assert_eq!(hex_cell_kind(0x79), 1);
        assert_eq!(hex_cell_kind(0x80), 2);
        assert_eq!(hex_cell_kind(0x90), 2);
        for ctrl in [0x2E, 0x98, 0xBF, 0xEF, 0xF2, 0xF3, 0xF4] {
            assert_eq!(hex_cell_kind(ctrl), 3);
        }
        assert_eq!(hex_cell_kind(0xCA), 4);
        assert_eq!(hex_cell_kind(0xCD), 4);
        assert_eq!(hex_cell_kind(0xA0), 5);
        assert_eq!(hex_cell_kind(0xBB), 5);
        assert_eq!(hex_cell_kind(0x30), 6);
        assert_eq!(hex_cell_kind(0x38), 6);
        assert_eq!(hex_cell_kind(0x4D), 6);
        for forbidden in [0xD2, 0xD4, 0xD7] {
            assert_eq!(hex_cell_kind(forbidden), 7);
        }
        assert_eq!(hex_cell_kind(0x00), 0);
        assert_eq!(hex_cell_kind(0xFF), 0);
    }

    #[test]
    fn clamp_curve_point_enforces_monotonic_speeds_and_temp_bounds() {
        let mut curve = CurvePoints::factory_cpu();
        clamp_curve_point(&mut curve, 2, 10, 90, true, false);
        assert_eq!(curve.temps[2], 59); // locked temp
        assert_eq!(curve.speeds[2], 90);
        assert_eq!(curve.speeds[3], 90);
        assert_eq!(curve.speeds[6], 90);

        clamp_curve_point(&mut curve, 2, 50, 30, true, true);
        assert_eq!(curve.temps[2], 53); // min = prev(52) + 1
        assert_eq!(curve.speeds[0], 30);
        assert_eq!(curve.speeds[1], 30);
        assert_eq!(curve.speeds[2], 30);
    }

    fn make_timed_sample(epoch_ms: i64, cpu: u8, gpu: u8) -> TelemetrySample {
        TelemetrySample {
            epoch_ms,
            timestamp: "18:20:00".to_string(),
            cpu_temp_c: cpu,
            gpu_temp_c: gpu,
            cpu_duty_pct: 50,
            gpu_duty_pct: 45,
            cpu_rpm: 3000,
            gpu_rpm: 2700,
            scenario: Scenario::Balanced,
            fan_mode: FanMode::Auto,
            cooler_boost: false,
            battery_soc: 80,
            battery_power_w: 0.0,
            battery_temp_c: 30.0,
            battery_ac: true,
            low_latency: false,
        }
    }

    #[test]
    fn sample_x_fractions_anchor_partial_window_to_right_edge() {
        // 12 seconds of samples inside a 60s window -> [0.80 .. 1.00]
        let samples = vec![
            make_timed_sample(100_000, 52, 44),
            make_timed_sample(106_000, 55, 45),
            make_timed_sample(112_000, 58, 46),
        ];
        let fracs = compute_sample_x_fractions(&samples, 60);
        assert_eq!(fracs.len(), 3);
        assert!((fracs[0] - 0.80).abs() < 0.0001);
        assert!((fracs[1] - 0.90).abs() < 0.0001);
        assert!((fracs[2] - 1.00).abs() < 0.0001);

        // Full 60s window spans [0.00 .. 1.00]
        let full = vec![
            make_timed_sample(100_000, 50, 42),
            make_timed_sample(160_000, 60, 48),
        ];
        let full_fracs = compute_sample_x_fractions(&full, 60);
        assert!((full_fracs[0] - 0.0).abs() < 0.0001);
        assert!((full_fracs[1] - 1.0).abs() < 0.0001);
    }

    #[test]
    fn microcopy_and_timestamp_helpers_format_turkish_cleanly() {
        assert_eq!(normalize_hms_timestamp("18:42:05.819"), "18:42:05");
        assert_eq!(normalize_hms_timestamp("2026-12-24 09:07:03.120"), "09:07:03");
        assert_eq!(normalize_hms_timestamp("14:15:16"), "14:15:16");

        assert_eq!(translate_status_tr("BLOCKED"), "ENGELLENDİ");
        assert_eq!(translate_status_tr("DRY-RUN"), "SİMÜLASYON");
        assert_eq!(translate_status_tr("OK"), "TAMAM");
        assert_eq!(translate_status_tr("ERROR"), "HATA");
        assert_eq!(translate_status_tr("REDDEDİLDİ"), "REDDEDİLDİ");

        assert_eq!(format_battery_watts(true, 0.0), "0.0 W (Adaptörde)");
        assert_eq!(format_battery_watts(true, 18.4), "18.4 W");
        assert_eq!(format_battery_watts(false, 0.0), "0.0 W");

        assert_eq!(format_duration_tr(30), "30 sn");
        assert_eq!(format_duration_tr(120), "2 dk");
        assert_eq!(format_duration_tr(900), "15 dk");
        assert_eq!(
            format_session_meta_tr("2026-12-24 18:20:45", 30),
            "24 Ara 18:20 · 30 sn"
        );

        assert_eq!(
            format_mcp_exe_command(Path::new(r"C:\Program Files\BravoCtl\bravo-ctl.exe")),
            r#""C:\Program Files\BravoCtl\bravo-ctl.exe" mcp"#
        );
        assert_eq!(
            format_mcp_exe_command(Path::new(r"C:\Tools\bravo-ctl.exe")),
            r"C:\Tools\bravo-ctl.exe mcp"
        );
    }

    #[test]
    fn toast_timer_helpers_preserve_long_alert_durations_and_session_id_safety() {
        assert_eq!(compute_copy_dismiss_ms(8_400), 8_400);
        assert_eq!(compute_copy_dismiss_ms(1_100), TOAST_COPY_EXTEND_MS);
        assert_eq!(compute_hover_resume_ms(450), TOAST_HOVER_RESUME_MIN_MS);
        assert_eq!(compute_hover_resume_ms(6_200), 6_200);

        assert!(is_safe_session_id("session_20261226_182000_dengeli-2-dk"));
        assert!(!is_safe_session_id(""));
        assert!(!is_safe_session_id("../escape"));
        assert!(!is_safe_session_id("bad\\path"));
    }
}
