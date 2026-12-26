use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AddFontMemResourceEx, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC,
    DeleteObject, ExtTextOutW, GdiFlush, GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS,
    ETO_CLIPPED, FF_DONTCARE, FW_BOLD, FW_MEDIUM, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT,
    HGDIOBJ, OPAQUE, OUT_TT_PRECIS, TEXTMETRICW,
};

use crate::model::Scenario;

// Ultra-minimalist discrete (ayrık) floating HUD geometry:
// Zero outer wrapper boxes, pure transparent air gaps between tiles, flat matte surfaces.
pub const SCENARIO_OSD_W: u32 = 606;
pub const SCENARIO_OSD_H: u32 = 104;

pub const BOOST_OSD_W: u32 = 308;
pub const BOOST_OSD_H: u32 = 80;

pub const INFO_OSD_W: u32 = 344;
pub const INFO_OSD_H: u32 = 80;

const OUTER_MARGIN: f32 = 12.0;

// 5 discrete 102x80 scenario tiles separated by 18px pure-transparent air gaps:
// 12 + 5*102 + 4*18 + 12 = 606, 12 + 80 + 12 = 104.
const TILE_COUNT: usize = 5;
const SCENARIO_TILE_START_X: f32 = OUTER_MARGIN;
const SCENARIO_TILE_W: f32 = 102.0;
const SCENARIO_TILE_HW: f32 = 51.0;
const SCENARIO_TILE_GAP: f32 = 18.0;
const SCENARIO_TILE_CY: f32 = 52.0;
const SCENARIO_TILE_HH: f32 = 40.0;
const SCENARIO_TILE_R: f32 = 16.0;

// Symmetrical 18.5px top/bottom internal padding inside each 80px-tall tile.
const SCENARIO_ICON_CY: f32 = 41.0;
const SCENARIO_LABEL_CY: f32 = 69.0;

// Discrete 2-tile Cooler Boost & Info capsules (56x56 icon tile + 14px air gap + right label tile):
// Boost: 12 + 56 + 14 + 214 + 12 = 308, 12 + 56 + 12 = 80.
// Info:  12 + 56 + 14 + 250 + 12 = 344, 12 + 56 + 12 = 80.
const COMPACT_CY: f32 = 40.0;
const COMPACT_HH: f32 = 28.0;
const COMPACT_R: f32 = 15.0;

const ICON_TILE_CX: f32 = 40.0;
const ICON_TILE_HW: f32 = 28.0;

const BOOST_BODY_CX: f32 = 189.0;
const BOOST_BODY_HW: f32 = 107.0;
const BOOST_TEXT_LEFT_X: f32 = 100.0;
const BOOST_TEXT_RIGHT_X: f32 = 278.0;

const INFO_BODY_CX: f32 = 207.0;
const INFO_BODY_HW: f32 = 125.0;
const INFO_TEXT_LEFT_X: f32 = 100.0;
const INFO_TEXT_RIGHT_X: f32 = 314.0;
const INFO_TWO_LINE_TOP_CY: f32 = 31.5;
const INFO_TWO_LINE_BOT_CY: f32 = 49.0;

const ICON_SCALE: f32 = 1.25;

// Editorial Minimalist Palette (Warm Pearl #F5F4F0 + Deep Matte Ink #131519)
const WHITE: Rgb = Rgb::new(255.0, 255.0, 255.0);
const COLOR_DARK_TILE: Rgb = Rgb::new(19.0, 21.0, 25.0); // #131519
const COLOR_PEARL_TILE: Rgb = Rgb::new(245.0, 244.0, 240.0); // #F5F4F0
const COLOR_PEARL_BORDER: Rgb = Rgb::new(28.0, 30.0, 36.0); // crisp subtle edge over light wallpapers

const COLOR_DARK_INK: Rgb = Rgb::new(17.0, 18.0, 20.0); // #111214 (17.1:1 AAA over #F5F4F0)
const COLOR_LIGHT_INK: Rgb = Rgb::new(245.0, 246.0, 248.0); // #F5F6F8
const COLOR_MUTED_INK: Rgb = Rgb::new(168.0, 174.0, 186.0); // #A8AEBA (5.2:1 AA even over #FFFFFF)
const COLOR_SIGNAL_CORAL: Rgb = Rgb::new(196.0, 52.0, 43.0); // #C4342B crisp Braun signal red (5.0:1 AA on pearl)
const COLOR_DOT_CORAL: Rgb = Rgb::new(236.0, 112.0, 102.0); // #EC7066 status dot on dark matte

const MATTE_DITHER_AMP: f32 = 0.25;
const BAYER_4X4: [f32; 16] = [
    0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0,
];

#[derive(Clone, Copy)]
struct MatteTileStyle {
    fill_rgb: Rgb,
    fill_alpha: f32,
    border_rgb: Rgb,
    border_alpha: f32,
}

const STYLE_INACTIVE_SCENARIO: MatteTileStyle = MatteTileStyle {
    fill_rgb: COLOR_DARK_TILE,
    fill_alpha: 0.84,
    border_rgb: WHITE,
    border_alpha: 0.12,
};

const STYLE_ACTIVE_PEARL: MatteTileStyle = MatteTileStyle {
    fill_rgb: COLOR_PEARL_TILE,
    fill_alpha: 0.97,
    border_rgb: COLOR_PEARL_BORDER,
    border_alpha: 0.20,
};

const STYLE_DARK_CAPSULE: MatteTileStyle = MatteTileStyle {
    fill_rgb: COLOR_DARK_TILE,
    fill_alpha: 0.88,
    border_rgb: WHITE,
    border_alpha: 0.14,
};

impl MatteTileStyle {
    fn lerp(self, other: Self, t: f32) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            fill_rgb: self.fill_rgb.lerp(other.fill_rgb, k),
            fill_alpha: self.fill_alpha + (other.fill_alpha - self.fill_alpha) * k,
            border_rgb: self.border_rgb.lerp(other.border_rgb, k),
            border_alpha: self.border_alpha + (other.border_alpha - self.border_alpha) * k,
        }
    }
}

const TEXT_SUPERSAMPLE: i32 = 3;
const TEXT_SCRATCH_W: u32 = 2304;
const TEXT_SCRATCH_H: u32 = 192;

const FONT_IBM_PLEX_REGULAR: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf");
const FONT_IBM_PLEX_MEDIUM: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Medium.ttf");
const FONT_IBM_PLEX_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf");
const FONT_IBM_PLEX_BOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexSans-Bold.ttf");
const FONT_JB_MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf");
const FONT_JB_MONO_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf");
const FONT_JB_MONO_BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");

const BUNDLED_FONT_BUFFERS: [&[u8]; 7] = [
    FONT_IBM_PLEX_REGULAR,
    FONT_IBM_PLEX_MEDIUM,
    FONT_IBM_PLEX_SEMIBOLD,
    FONT_IBM_PLEX_BOLD,
    FONT_JB_MONO_MEDIUM,
    FONT_JB_MONO_SEMIBOLD,
    FONT_JB_MONO_BOLD,
];

static BUNDLED_FONTS_MASK: OnceLock<u8> = OnceLock::new();
static GDI_FALLBACK_LOGGED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static TEXT_RASTERIZER: RefCell<Option<TextRasterizer>> = const { RefCell::new(None) };
    static TEXT_RASTERIZER_FAILED: RefCell<bool> = const { RefCell::new(false) };
}

#[derive(Clone, Copy, Debug)]
struct Rgb {
    r: f32,
    g: f32,
    b: f32,
}

impl Rgb {
    const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    fn lerp(self, other: Self, t: f32) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * k,
            g: self.g + (other.g - self.g) * k,
            b: self.b + (other.b - self.b) * k,
        }
    }

    fn offset(self, delta: f32) -> Self {
        Self {
            r: self.r + delta,
            g: self.g + delta,
            b: self.b + delta,
        }
    }
}

struct ScenarioOsdMeta {
    scenario: Scenario,
    label: &'static str,
}

const SCENARIO_OSD_SLOTS: [ScenarioOsdMeta; TILE_COUNT] = [
    ScenarioOsdMeta {
        scenario: Scenario::Silent,
        label: "Sessiz",
    },
    ScenarioOsdMeta {
        scenario: Scenario::Balanced,
        label: "Dengeli",
    },
    ScenarioOsdMeta {
        scenario: Scenario::Extreme,
        label: "Performans",
    },
    ScenarioOsdMeta {
        scenario: Scenario::User,
        label: "Özel",
    },
    ScenarioOsdMeta {
        scenario: Scenario::SuperBattery,
        label: "Süper Pil",
    },
];

pub fn scenario_to_osd_slot(s: Scenario) -> usize {
    match s {
        Scenario::Silent => 0,
        Scenario::Balanced => 1,
        Scenario::Extreme => 2,
        Scenario::User => 3,
        Scenario::SuperBattery => 4,
    }
}

pub fn next_osd_scenario(current: Scenario) -> Scenario {
    let next_idx = (scenario_to_osd_slot(current) + 1) % TILE_COUNT;
    SCENARIO_OSD_SLOTS[next_idx].scenario
}

#[derive(Clone, Debug)]
pub struct OsdScenarioState {
    #[allow(dead_code)]
    pub target: Scenario,
    #[allow(dead_code)]
    pub from_slot: f32,
    pub spring_pos: f32,
    #[allow(dead_code)]
    pub cpu_temp: u8,
    #[allow(dead_code)]
    pub gpu_temp: u8,
    #[allow(dead_code)]
    pub cpu_rpm: u32,
    #[allow(dead_code)]
    pub gpu_rpm: u32,
    #[allow(dead_code)]
    pub cooler_boost: bool,
    #[allow(dead_code)]
    pub source_badge: String,
    #[allow(dead_code)]
    pub progress: f32,
    #[allow(dead_code)]
    pub anim_age_sec: f32,
    #[allow(dead_code)]
    pub turbine_angle_cpu: f32,
    #[allow(dead_code)]
    pub turbine_angle_gpu: f32,
}

#[derive(Clone, Debug)]
pub struct OsdBoostState {
    pub enabled: bool,
    #[allow(dead_code)]
    pub cpu_temp: u8,
    #[allow(dead_code)]
    pub gpu_temp: u8,
    #[allow(dead_code)]
    pub cpu_rpm: u32,
    #[allow(dead_code)]
    pub gpu_rpm: u32,
    #[allow(dead_code)]
    pub source_badge: String,
    #[allow(dead_code)]
    pub progress: f32,
    #[allow(dead_code)]
    pub anim_age_sec: f32,
    pub turbine_angle: f32,
}

#[derive(Clone, Debug)]
pub struct OsdInfoState {
    pub title: String,
    pub subtitle: String,
    #[allow(dead_code)]
    pub accent_rgb: (u8, u8, u8),
    #[allow(dead_code)]
    pub source_badge: String,
    #[allow(dead_code)]
    pub progress: f32,
    #[allow(dead_code)]
    pub anim_age_sec: f32,
}

pub fn write_bgra_premultiplied(rgba: &[u8], out_bgra: &mut [u8], global_alpha: f32) {
    let alpha_scale = global_alpha.clamp(0.0, 1.0);
    let scale = (alpha_scale * 256.0).round() as u32;
    let pixel_count = (rgba.len() / 4).min(out_bgra.len() / 4);
    for idx in 0..pixel_count {
        let off = idx * 4;
        let straight_a = ((u32::from(rgba[off + 3]) * scale + 128) >> 8).min(255);
        out_bgra[off] = ((u32::from(rgba[off + 2]) * straight_a + 127) / 255) as u8;
        out_bgra[off + 1] = ((u32::from(rgba[off + 1]) * straight_a + 127) / 255) as u8;
        out_bgra[off + 2] = ((u32::from(rgba[off]) * straight_a + 127) / 255) as u8;
        out_bgra[off + 3] = straight_a as u8;
    }
}

/// Renders 5 completely discrete (ayrık), horizontally aligned minimalist tiles.
/// Inactive tiles are quiet flat dark matte (#131519); the active mode tile inverts
/// cleanly to Warm Pearl (#F5F4F0) with deep #111214 ink for instant peripheral recognition.
pub fn render_osd_scenario_frame_rgba(state: &OsdScenarioState) -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(SCENARIO_OSD_W, SCENARIO_OSD_H);
    let spring_clamped = state.spring_pos.clamp(0.0, (TILE_COUNT - 1) as f32);

    let mut active_weights = [0.0f32; TILE_COUNT];
    for (slot, weight) in active_weights.iter_mut().enumerate() {
        let prox = (1.0 - (slot as f32 - spring_clamped).abs()).clamp(0.0, 1.0);
        // Decisive smoothstep polarity curve prevents mid-grey ink/fill crossover during spring travel.
        let shaped = smoothstep(0.22, 0.88, prox);
        *weight = shaped;

        let cx = tile_center_x(slot as f32);
        let style = STYLE_INACTIVE_SCENARIO.lerp(STYLE_ACTIVE_PEARL, shaped);
        draw_matte_tile(
            &mut canvas,
            cx,
            SCENARIO_TILE_CY,
            SCENARIO_TILE_HW,
            SCENARIO_TILE_HH,
            SCENARIO_TILE_R,
            style,
        );

        let ink = COLOR_MUTED_INK.lerp(COLOR_DARK_INK, shaped);
        draw_scenario_icon(
            &mut canvas,
            SCENARIO_OSD_SLOTS[slot].scenario,
            cx,
            SCENARIO_ICON_CY,
            ink,
            1.0,
        );
    }

    with_text_rasterizer(|tr| {
        let label_spec = FontSpec::new_tenths(FontKind::SansSemiBold, 130);
        for (slot, meta) in SCENARIO_OSD_SLOTS.iter().enumerate() {
            let cx = tile_center_x(slot as f32);
            let ink = COLOR_MUTED_INK.lerp(COLOR_DARK_INK, active_weights[slot]);
            tr.draw_centered(
                &mut canvas,
                meta.label,
                cx,
                SCENARIO_LABEL_CY,
                label_spec,
                ink,
                1.0,
            );
        }
    });

    (SCENARIO_OSD_W, SCENARIO_OSD_H, canvas.data)
}

/// Renders Cooler Boost as two discrete, cleanly separated 56px-tall matte tiles:
/// [ 56x56 Snowflake Icon Tile ]  (14px air gap)  [ Cooler Boost      ● Açık / ○ Kapalı ]
pub fn render_osd_boost_frame_rgba(state: &OsdBoostState) -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(BOOST_OSD_W, BOOST_OSD_H);

    let (icon_tile_style, icon_col) = if state.enabled {
        (STYLE_ACTIVE_PEARL, COLOR_SIGNAL_CORAL)
    } else {
        (STYLE_INACTIVE_SCENARIO, COLOR_MUTED_INK)
    };

    draw_matte_tile(
        &mut canvas,
        ICON_TILE_CX,
        COMPACT_CY,
        ICON_TILE_HW,
        COMPACT_HH,
        COMPACT_R,
        icon_tile_style,
    );

    draw_boost_snowflake_icon(
        &mut canvas,
        ICON_TILE_CX,
        COMPACT_CY,
        state.turbine_angle,
        icon_col,
        1.0,
    );

    draw_matte_tile(
        &mut canvas,
        BOOST_BODY_CX,
        COMPACT_CY,
        BOOST_BODY_HW,
        COMPACT_HH,
        COMPACT_R,
        STYLE_DARK_CAPSULE,
    );

    with_text_rasterizer(|tr| {
        let title_spec = FontSpec::new_tenths(FontKind::SansSemiBold, 140);
        tr.draw_left(
            &mut canvas,
            "Cooler Boost",
            BOOST_TEXT_LEFT_X,
            COMPACT_CY,
            title_spec,
            COLOR_LIGHT_INK,
            1.0,
        );

        let status_spec = FontSpec::new_tenths(FontKind::SansSemiBold, 128);
        let status_label = if state.enabled { "Açık" } else { "Kapalı" };
        let status_fg = if state.enabled {
            COLOR_LIGHT_INK
        } else {
            COLOR_MUTED_INK
        };
        let status_w = tr.draw_right(
            &mut canvas,
            status_label,
            BOOST_TEXT_RIGHT_X,
            COMPACT_CY,
            status_spec,
            status_fg,
            1.0,
        );

        let dot_cx = BOOST_TEXT_RIGHT_X - status_w - 8.5;
        if state.enabled {
            draw_filled_dot(&mut canvas, dot_cx, COMPACT_CY, 3.0, COLOR_DOT_CORAL, 1.0);
        } else {
            draw_ring_dot(
                &mut canvas,
                dot_cx,
                COMPACT_CY,
                2.8,
                0.9,
                COLOR_MUTED_INK,
                0.92,
            );
        }
    });

    (BOOST_OSD_W, BOOST_OSD_H, canvas.data)
}

/// Renders brief hardware notifications as two discrete 56px-tall matte tiles:
/// [ 56x56 Pearl Icon Tile ]  (14px air gap)  [ Title (+ optional compact subtitle) ]
pub fn render_osd_info_frame_rgba(state: &OsdInfoState) -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(INFO_OSD_W, INFO_OSD_H);

    draw_matte_tile(
        &mut canvas,
        ICON_TILE_CX,
        COMPACT_CY,
        ICON_TILE_HW,
        COMPACT_HH,
        COMPACT_R,
        STYLE_ACTIVE_PEARL,
    );

    draw_info_icon(
        &mut canvas,
        &state.title,
        &state.subtitle,
        ICON_TILE_CX,
        COMPACT_CY,
        COLOR_DARK_INK,
    );

    draw_matte_tile(
        &mut canvas,
        INFO_BODY_CX,
        COMPACT_CY,
        INFO_BODY_HW,
        COMPACT_HH,
        COMPACT_R,
        STYLE_DARK_CAPSULE,
    );

    with_text_rasterizer(|tr| {
        let max_w = (INFO_TEXT_RIGHT_X - INFO_TEXT_LEFT_X).max(40.0);
        let sub_trimmed = state.subtitle.trim();
        if sub_trimmed.is_empty() {
            let title_spec = FontSpec::new_tenths(FontKind::SansSemiBold, 140);
            let fitted = tr.fit_text(state.title.trim(), title_spec, max_w);
            tr.draw_left(
                &mut canvas,
                &fitted,
                INFO_TEXT_LEFT_X,
                COMPACT_CY,
                title_spec,
                COLOR_LIGHT_INK,
                1.0,
            );
        } else {
            let title_spec = FontSpec::new_tenths(FontKind::SansSemiBold, 135);
            let sub_spec = FontSpec::new_tenths(FontKind::SansMedium, 118);
            let fitted_title = tr.fit_text(state.title.trim(), title_spec, max_w);
            let fitted_sub = tr.fit_text(sub_trimmed, sub_spec, max_w);
            tr.draw_left(
                &mut canvas,
                &fitted_title,
                INFO_TEXT_LEFT_X,
                INFO_TWO_LINE_TOP_CY,
                title_spec,
                COLOR_LIGHT_INK,
                1.0,
            );
            tr.draw_left(
                &mut canvas,
                &fitted_sub,
                INFO_TEXT_LEFT_X,
                INFO_TWO_LINE_BOT_CY,
                sub_spec,
                COLOR_MUTED_INK,
                1.0,
            );
        }
    });

    (INFO_OSD_W, INFO_OSD_H, canvas.data)
}

struct Canvas {
    w: u32,
    h: u32,
    data: Vec<u8>,
}

impl Canvas {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            data: vec![0u8; (w * h * 4) as usize],
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, src: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let src_a = alpha.clamp(0.0, 1.0);
        if src_a <= 0.0005 {
            return;
        }
        let off = ((y as u32 * self.w + x as u32) * 4) as usize;
        let dst_a = f32::from(self.data[off + 3]) / 255.0;
        let out_a = src_a + dst_a * (1.0 - src_a);
        if out_a <= 0.0005 {
            return;
        }
        let inv_out = 1.0 / out_a;
        let dst_weight = dst_a * (1.0 - src_a);
        let r = (src.r * src_a + f32::from(self.data[off]) * dst_weight) * inv_out;
        let g = (src.g * src_a + f32::from(self.data[off + 1]) * dst_weight) * inv_out;
        let b = (src.b * src_a + f32::from(self.data[off + 2]) * dst_weight) * inv_out;
        self.data[off] = r.clamp(0.0, 255.0).round() as u8;
        self.data[off + 1] = g.clamp(0.0, 255.0).round() as u8;
        self.data[off + 2] = b.clamp(0.0, 255.0).round() as u8;
        self.data[off + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
    }
}

fn draw_matte_tile(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    hw: f32,
    hh: f32,
    radius: f32,
    style: MatteTileStyle,
) {
    let x0 = ((cx - hw).floor() as i32 - 2).max(0);
    let x1 = ((cx + hw).ceil() as i32 + 2).min(canvas.w as i32 - 1);
    let y0 = ((cy - hh).floor() as i32 - 2).max(0);
    let y1 = ((cy + hh).ceil() as i32 + 2).min(canvas.h as i32 - 1);

    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        let dy = py - cy;
        let bayer_row = (y as usize & 3) * 4;

        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let dx = px - cx;
            let d = sd_rounded_box(dx, dy, hw, hh, radius);
            if d >= 0.5 {
                continue;
            }
            let cov = (1.0 - smoothstep(-0.5, 0.5, d)).clamp(0.0, 1.0);
            if cov <= 0.001 {
                continue;
            }

            let dither = ((BAYER_4X4[bayer_row + (x as usize & 3)] / 15.0) - 0.5)
                * (2.0 * MATTE_DITHER_AMP);
            canvas.blend(x, y, style.fill_rgb.offset(dither), style.fill_alpha * cov);

            if style.border_alpha > 0.001 {
                let rim_mask = (1.0 - smoothstep(-0.15, 0.35, d)) * smoothstep(-1.35, -0.75, d);
                if rim_mask > 0.001 {
                    canvas.blend(x, y, style.border_rgb, style.border_alpha * rim_mask * cov);
                }
            }
        }
    }
}

fn draw_filled_dot(canvas: &mut Canvas, cx: f32, cy: f32, radius: f32, color: Rgb, alpha: f32) {
    let pad = radius.ceil() as i32 + 2;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(canvas.w as i32 - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(canvas.h as i32 - 1);

    for y in y0..=y1 {
        let py = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let px = x as f32 + 0.5 - cx;
            let d = sd_circle(px, py, radius);
            if d >= 0.5 {
                continue;
            }
            let cov = (1.0 - smoothstep(-0.5, 0.5, d)).clamp(0.0, 1.0);
            if cov > 0.001 {
                canvas.blend(x, y, color, cov * alpha);
            }
        }
    }
}

fn draw_ring_dot(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    radius: f32,
    stroke_hw: f32,
    color: Rgb,
    alpha: f32,
) {
    let pad = (radius + stroke_hw).ceil() as i32 + 2;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(canvas.w as i32 - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(canvas.h as i32 - 1);

    for y in y0..=y1 {
        let py = y as f32 + 0.5 - cy;
        for x in x0..=x1 {
            let px = x as f32 + 0.5 - cx;
            let d = sd_circle(px, py, radius).abs();
            let cov = (1.0 - smoothstep(stroke_hw - 0.45, stroke_hw + 0.45, d)).clamp(0.0, 1.0);
            if cov > 0.001 {
                canvas.blend(x, y, color, cov * alpha);
            }
        }
    }
}

fn draw_scenario_icon(
    canvas: &mut Canvas,
    scenario: Scenario,
    cx: f32,
    cy: f32,
    col: Rgb,
    alpha: f32,
) {
    let pad = 18i32;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(canvas.w as i32 - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(canvas.h as i32 - 1);
    let stroke_hw = 0.90;
    let inv_scale = 1.0 / ICON_SCALE;

    for y in y0..=y1 {
        let py = (y as f32 + 0.5 - cy) * inv_scale;
        for x in x0..=x1 {
            let px = (x as f32 + 0.5 - cx) * inv_scale;
            let d = match scenario {
                Scenario::Silent => sd_icon_mute_speaker(px, py),
                Scenario::Balanced => sd_icon_laminar(px, py),
                Scenario::Extreme => sd_icon_dial_needle(px, py),
                Scenario::User => sd_icon_faders(px, py),
                Scenario::SuperBattery => sd_icon_battery_cell(px, py),
            } * ICON_SCALE;
            let cov = 1.0 - smoothstep(stroke_hw - 0.45, stroke_hw + 0.45, d);
            if cov > 0.001 {
                canvas.blend(x, y, col, cov * alpha);
            }
        }
    }
}

fn draw_boost_snowflake_icon(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    angle_rad: f32,
    col: Rgb,
    alpha: f32,
) {
    let pad = 18i32;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(canvas.w as i32 - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(canvas.h as i32 - 1);
    let stroke_hw = 0.94;
    let inv_scale = 1.0 / ICON_SCALE;
    let (sin_a, cos_a) = (-angle_rad).sin_cos();

    for y in y0..=y1 {
        let py = (y as f32 + 0.5 - cy) * inv_scale;
        for x in x0..=x1 {
            let px = (x as f32 + 0.5 - cx) * inv_scale;
            let rx = px * cos_a - py * sin_a;
            let ry = px * sin_a + py * cos_a;
            let d = sd_icon_snowflake(rx, ry) * ICON_SCALE;
            let cov = 1.0 - smoothstep(stroke_hw - 0.45, stroke_hw + 0.45, d);
            if cov > 0.001 {
                canvas.blend(x, y, col, cov * alpha);
            }
        }
    }
}

fn draw_info_icon(canvas: &mut Canvas, title: &str, subtitle: &str, cx: f32, cy: f32, col: Rgb) {
    let key = format!("{title} {subtitle}").to_lowercase();
    let kind = if key.contains("kamera") || key.contains("webcam") {
        InfoIconKind::Camera
    } else if key.contains("klavye")
        || key.contains("backlight")
        || key.contains("ışık")
        || key.contains("isik")
    {
        InfoIconKind::Keyboard
    } else if key.contains("pil")
        || key.contains("batarya")
        || key.contains("şarj")
        || key.contains("sarj")
        || key.contains("limit")
    {
        InfoIconKind::Battery
    } else if key.contains("ai")
        || key.contains("eğri")
        || key.contains("egri")
        || key.contains("akıllı")
    {
        InfoIconKind::Curve
    } else if key.contains("fan")
        || key.contains("soğut")
        || key.contains("sogut")
        || key.contains("rpm")
    {
        InfoIconKind::Rotor
    } else {
        InfoIconKind::Shield
    };

    let pad = 18i32;
    let x0 = (cx.floor() as i32 - pad).max(0);
    let x1 = (cx.ceil() as i32 + pad).min(canvas.w as i32 - 1);
    let y0 = (cy.floor() as i32 - pad).max(0);
    let y1 = (cy.ceil() as i32 + pad).min(canvas.h as i32 - 1);
    let stroke_hw = 0.90;
    let inv_scale = 1.0 / ICON_SCALE;

    for y in y0..=y1 {
        let py = (y as f32 + 0.5 - cy) * inv_scale;
        for x in x0..=x1 {
            let px = (x as f32 + 0.5 - cx) * inv_scale;
            let d = match kind {
                InfoIconKind::Camera => sd_icon_camera(px, py),
                InfoIconKind::Keyboard => sd_icon_keyboard(px, py),
                InfoIconKind::Battery => sd_icon_battery_cell(px, py),
                InfoIconKind::Curve => sd_icon_curve(px, py),
                InfoIconKind::Rotor => sd_icon_mini_rotor(px, py),
                InfoIconKind::Shield => sd_icon_shield(px, py),
            } * ICON_SCALE;
            let cov = 1.0 - smoothstep(stroke_hw - 0.45, stroke_hw + 0.45, d);
            if cov > 0.001 {
                canvas.blend(x, y, col, cov);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum InfoIconKind {
    Camera,
    Keyboard,
    Battery,
    Curve,
    Rotor,
    Shield,
}

fn sd_icon_mute_speaker(px: f32, py: f32) -> f32 {
    let body = sd_segment(px, py, -8.5, -2.8, -5.0, -2.8)
        .min(sd_segment(px, py, -8.5, 2.8, -5.0, 2.8))
        .min(sd_segment(px, py, -8.5, -2.8, -8.5, 2.8));
    let cone = sd_segment(px, py, -5.0, -2.8, -0.2, -7.2)
        .min(sd_segment(px, py, -5.0, 2.8, -0.2, 7.2))
        .min(sd_segment(px, py, -0.2, -7.2, -0.2, 7.2));
    let cross = sd_segment(px, py, 3.6, -2.8, 9.0, 2.8)
        .min(sd_segment(px, py, 3.6, 2.8, 9.0, -2.8));
    body.min(cone).min(cross)
}

fn sd_icon_laminar(px: f32, py: f32) -> f32 {
    let l1 = sd_segment(px, py, -9.0, -4.6, 5.2, -4.6);
    let l2 = sd_segment(px, py, -9.5, 0.0, 9.5, 0.0);
    let l3 = sd_segment(px, py, -5.2, 4.6, 9.0, 4.6);
    let chev =
        sd_segment(px, py, 6.8, -2.4, 9.5, 0.0).min(sd_segment(px, py, 6.8, 2.4, 9.5, 0.0));
    l1.min(l2).min(l3).min(chev)
}

fn sd_icon_dial_needle(px: f32, py: f32) -> f32 {
    let cy = 1.8;
    let arc = sd_arc_small(px, py - cy, 8.8, 145.0, 250.0);
    let t_l = sd_segment(px, py, -7.2, -2.2, -5.8, -1.4);
    let t_m = sd_segment(px, py, 0.0, -7.0, 0.0, -5.4);
    let t_r = sd_segment(px, py, 7.2, -2.2, 5.8, -1.4);
    let needle = sd_segment(px, py, 0.0, cy, 5.2, -3.3);
    let hub = sd_circle(px, py - cy, 1.6).abs();
    arc.min(t_l).min(t_m).min(t_r).min(needle).min(hub)
}

fn sd_icon_faders(px: f32, py: f32) -> f32 {
    let cols = [(-6.8_f32, -2.4_f32), (0.0_f32, 2.6_f32), (6.8_f32, -3.6_f32)];
    let mut d = f32::INFINITY;
    for &(sx, ky) in &cols {
        let knob_r = 2.1;
        let top_seg = if ky - knob_r > -7.8 {
            sd_segment(px, py, sx, -7.8, sx, ky - knob_r)
        } else {
            f32::INFINITY
        };
        let bot_seg = if ky + knob_r < 7.8 {
            sd_segment(px, py, sx, ky + knob_r, sx, 7.8)
        } else {
            f32::INFINITY
        };
        let knob = sd_rounded_box(px - sx, py - ky, 2.4, 1.6, 0.7).abs();
        d = d.min(top_seg).min(bot_seg).min(knob);
    }
    d
}

fn sd_icon_battery_cell(px: f32, py: f32) -> f32 {
    let shell = sd_rounded_box(px + 1.0, py, 8.8, 5.4, 1.6).abs();
    let tip = sd_segment(px, py, 9.8, -2.0, 9.8, 2.0);
    let c1 = sd_segment(px, py, -5.6, -2.6, -5.6, 2.6);
    let c2 = sd_segment(px, py, -1.8, -2.6, -1.8, 2.6);
    let c3 = sd_segment(px, py, 2.0, -2.6, 2.0, 2.6);
    shell.min(tip).min(c1).min(c2).min(c3)
}

fn sd_icon_camera(px: f32, py: f32) -> f32 {
    let body = sd_rounded_box(px, py - 1.0, 9.4, 6.0, 1.8).abs();
    let bump = sd_segment(px, py, -3.8, -5.0, -2.2, -7.2)
        .min(sd_segment(px, py, -2.2, -7.2, 2.2, -7.2))
        .min(sd_segment(px, py, 2.2, -7.2, 3.8, -5.0));
    let lens = sd_circle(px, py - 1.0, 3.1).abs();
    body.min(bump).min(lens)
}

fn sd_icon_keyboard(px: f32, py: f32) -> f32 {
    let oy = py - 1.4;
    let frame = sd_rounded_box(px, oy - 1.2, 9.8, 5.8, 1.6).abs();
    let keys = sd_segment(px, oy, -6.0, -1.2, -4.0, -1.2)
        .min(sd_segment(px, oy, -1.0, -1.2, 1.0, -1.2))
        .min(sd_segment(px, oy, 4.0, -1.2, 6.0, -1.2))
        .min(sd_segment(px, oy, -4.5, 2.4, 4.5, 2.4));
    let rays = sd_segment(px, oy, 0.0, -7.4, 0.0, -9.6)
        .min(sd_segment(px, oy, -4.8, -7.0, -6.4, -8.6))
        .min(sd_segment(px, oy, 4.8, -7.0, 6.4, -8.6));
    frame.min(keys).min(rays)
}

fn sd_icon_curve(px: f32, py: f32) -> f32 {
    let axes = sd_segment(px, py, -8.2, -7.0, -8.2, 6.8)
        .min(sd_segment(px, py, -8.2, 6.8, 8.6, 6.8));
    let path = sd_segment(px, py, -6.6, 4.4, -2.0, 3.2)
        .min(sd_segment(px, py, -2.0, 3.2, 2.6, -1.2))
        .min(sd_segment(px, py, 2.6, -1.2, 7.6, -6.2));
    let n1 = sd_circle(px + 2.0, py - 3.2, 1.4).abs();
    let n2 = sd_circle(px - 2.6, py + 1.2, 1.4).abs();
    axes.min(path).min(n1).min(n2)
}

fn sd_icon_snowflake(px: f32, py: f32) -> f32 {
    const ARM_LEN: f32 = 8.2;
    const BRANCH_R: f32 = 5.0;
    const BRANCH_LEN: f32 = 2.5;
    const BRANCH_ANGLE: f32 = 0.78;
    let mut d = f32::INFINITY;
    for i in 0..6 {
        let angle = (i as f32) * (TAU / 6.0) - FRAC_PI_2;
        let ux = angle.cos();
        let uy = angle.sin();
        d = d.min(sd_segment(px, py, 0.0, 0.0, ux * ARM_LEN, uy * ARM_LEN));
        let bx = ux * BRANCH_R;
        let by = uy * BRANCH_R;
        let left_a = angle - BRANCH_ANGLE;
        let right_a = angle + BRANCH_ANGLE;
        d = d.min(sd_segment(
            px,
            py,
            bx,
            by,
            bx + left_a.cos() * BRANCH_LEN,
            by + left_a.sin() * BRANCH_LEN,
        ));
        d = d.min(sd_segment(
            px,
            py,
            bx,
            by,
            bx + right_a.cos() * BRANCH_LEN,
            by + right_a.sin() * BRANCH_LEN,
        ));
    }
    d
}

fn sd_icon_mini_rotor(px: f32, py: f32) -> f32 {
    let ring = sd_circle(px, py, 8.8).abs();
    let hub = sd_circle(px, py, 2.2).abs();
    let mut blades = f32::INFINITY;
    for i in 0..5 {
        let a = (i as f32) * (TAU / 5.0);
        blades = blades.min(sd_segment(
            px,
            py,
            a.cos() * 2.2,
            a.sin() * 2.2,
            (a + 0.5).cos() * 7.8,
            (a + 0.5).sin() * 7.8,
        ));
    }
    ring.min(hub).min(blades)
}

fn sd_icon_shield(px: f32, py: f32) -> f32 {
    let outline = sd_segment(px, py, 0.0, -8.8, 7.4, -5.6)
        .min(sd_segment(px, py, 7.4, -5.6, 6.8, 1.6))
        .min(sd_segment(px, py, 6.8, 1.6, 0.0, 8.8))
        .min(sd_segment(px, py, 0.0, 8.8, -6.8, 1.6))
        .min(sd_segment(px, py, -6.8, 1.6, -7.4, -5.6))
        .min(sd_segment(px, py, -7.4, -5.6, 0.0, -8.8));
    let core = sd_circle(px, py, 1.8).abs();
    outline.min(core)
}

#[inline]
fn tile_center_x(slot_f: f32) -> f32 {
    SCENARIO_TILE_START_X + slot_f * (SCENARIO_TILE_W + SCENARIO_TILE_GAP) + SCENARIO_TILE_HW
}

fn sd_arc_small(dx: f32, dy: f32, radius: f32, start_deg: f32, span_deg: f32) -> f32 {
    let r = (dx * dx + dy * dy).sqrt();
    let mut deg = dy.atan2(dx).to_degrees();
    if deg < 0.0 {
        deg += 360.0;
    }
    let rel = (deg - start_deg).rem_euclid(360.0);
    if rel <= span_deg {
        (r - radius).abs()
    } else {
        let s = start_deg.to_radians();
        let e = (start_deg + span_deg).to_radians();
        let ds = ((dx - radius * s.cos()).powi(2) + (dy - radius * s.sin()).powi(2)).sqrt();
        let de = ((dx - radius * e.cos()).powi(2) + (dy - radius * e.sin()).powi(2)).sqrt();
        ds.min(de)
    }
}

fn sd_circle(dx: f32, dy: f32, radius: f32) -> f32 {
    (dx * dx + dy * dy).sqrt() - radius
}

fn sd_rounded_box(dx: f32, dy: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = dx.abs() - (half_w - radius);
    let qy = dy.abs() - (half_h - radius);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - radius
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = bax * bax + bay * bay;
    let h = if denom > 0.0001 {
        ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() < 0.0001 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FontKind {
    SansMedium,
    SansSemiBold,
    SansBold,
    MonoMedium,
    MonoSemiBold,
    MonoBold,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FontSpec {
    kind: FontKind,
    px_tenths: i32,
}

impl FontSpec {
    const fn new_tenths(kind: FontKind, px_tenths: i32) -> Self {
        Self { kind, px_tenths }
    }
}

struct CachedFont {
    spec: FontSpec,
    handle: HFONT,
}

struct CachedGlyphRun {
    width_px: f32,
    height_px: f32,
    box_w: i32,
    box_h: i32,
    pad_x: i32,
    optical_center_hi: f32,
    alpha_hi: Vec<u8>,
}

const GLYPH_CACHE_MAX_ENTRIES: usize = 128;

fn ensure_bundled_fonts_registered() -> u8 {
    *BUNDLED_FONTS_MASK.get_or_init(|| {
        let mut mask = 0u8;
        for (idx, bytes) in BUNDLED_FONT_BUFFERS.iter().enumerate() {
            let mut num_fonts: u32 = 0;
            let num_fonts_ptr: *mut u32 = &mut num_fonts;
            let handle = unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr().cast::<c_void>(),
                    bytes.len() as u32,
                    None,
                    num_fonts_ptr.cast_const(),
                )
            };
            let loaded_count = unsafe { ptr::read_volatile(num_fonts_ptr) };
            if !handle.0.is_null() && loaded_count > 0 {
                mask |= 1u8 << idx;
            } else {
                log_gdi_fallback(&format!(
                    "AddFontMemResourceEx failed for bundled font index {idx}"
                ));
            }
        }
        mask
    })
}

fn font_candidates(kind: FontKind, registered_mask: u8) -> (&'static str, i32, &'static str, i32) {
    match kind {
        FontKind::SansMedium => {
            if (registered_mask & (1 << 1)) != 0 {
                ("IBM Plex Sans Medm", FW_NORMAL.0 as i32, "Segoe UI", FW_NORMAL.0 as i32)
            } else if (registered_mask & (1 << 0)) != 0 {
                ("IBM Plex Sans", FW_NORMAL.0 as i32, "Segoe UI", FW_NORMAL.0 as i32)
            } else {
                ("Segoe UI", FW_NORMAL.0 as i32, "Segoe UI", FW_NORMAL.0 as i32)
            }
        }
        FontKind::SansSemiBold => {
            if (registered_mask & (1 << 2)) != 0 {
                ("IBM Plex Sans SmBld", FW_NORMAL.0 as i32, "Segoe UI", FW_SEMIBOLD.0 as i32)
            } else {
                ("Segoe UI", FW_SEMIBOLD.0 as i32, "Segoe UI", FW_SEMIBOLD.0 as i32)
            }
        }
        FontKind::SansBold => {
            if (registered_mask & (1 << 3)) != 0 {
                ("IBM Plex Sans", FW_BOLD.0 as i32, "Segoe UI", FW_BOLD.0 as i32)
            } else {
                ("Segoe UI", FW_BOLD.0 as i32, "Segoe UI", FW_BOLD.0 as i32)
            }
        }
        FontKind::MonoMedium => {
            if (registered_mask & (1 << 4)) != 0 {
                ("JetBrains Mono Medium", FW_NORMAL.0 as i32, "Cascadia Mono", FW_MEDIUM.0 as i32)
            } else {
                ("Cascadia Mono", FW_MEDIUM.0 as i32, "Consolas", FW_NORMAL.0 as i32)
            }
        }
        FontKind::MonoSemiBold => {
            if (registered_mask & (1 << 5)) != 0 {
                (
                    "JetBrains Mono SemiBold",
                    FW_NORMAL.0 as i32,
                    "Cascadia Mono",
                    FW_SEMIBOLD.0 as i32,
                )
            } else {
                ("Cascadia Mono", FW_SEMIBOLD.0 as i32, "Consolas", FW_BOLD.0 as i32)
            }
        }
        FontKind::MonoBold => {
            if (registered_mask & (1 << 6)) != 0 {
                ("JetBrains Mono", FW_BOLD.0 as i32, "Cascadia Mono", FW_BOLD.0 as i32)
            } else {
                ("Cascadia Mono", FW_BOLD.0 as i32, "Consolas", FW_BOLD.0 as i32)
            }
        }
    }
}

struct TextRasterizer {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    old_font: HGDIOBJ,
    bits: *mut u8,
    fonts: Vec<CachedFont>,
    glyph_cache: HashMap<(String, FontSpec), CachedGlyphRun>,
    registered_mask: u8,
}

impl TextRasterizer {
    fn new() -> Option<Self> {
        let registered_mask = ensure_bundled_fonts_registered();
        unsafe {
            let hdc = CreateCompatibleDC(HDC::default());
            if hdc.0.is_null() {
                log_gdi_fallback("CreateCompatibleDC failed while initializing OSD text rasterizer");
                return None;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: TEXT_SCRATCH_W as i32,
                    biHeight: -(TEXT_SCRATCH_H as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut raw_bits: *mut c_void = ptr::null_mut();
            let bitmap = match CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) {
                Ok(bmp) if !bmp.0.is_null() && !raw_bits.is_null() => bmp,
                Ok(_) => {
                    let _ = DeleteDC(hdc);
                    log_gdi_fallback("CreateDIBSection returned null bitmap or bits for OSD text");
                    return None;
                }
                Err(err) => {
                    let _ = DeleteDC(hdc);
                    log_gdi_fallback(&format!("CreateDIBSection failed for OSD text: {err}"));
                    return None;
                }
            };

            let old_bitmap = SelectObject(hdc, bitmap);
            let old_font = HGDIOBJ(ptr::null_mut());
            let _ = SetTextColor(hdc, COLORREF(0x00FF_FFFF));
            let _ = SetBkColor(hdc, COLORREF(0x0000_0000));
            let _ = SetBkMode(hdc, OPAQUE);

            Some(Self {
                hdc,
                bitmap,
                old_bitmap,
                old_font,
                bits: raw_bits.cast::<u8>(),
                fonts: Vec::new(),
                glyph_cache: HashMap::new(),
                registered_mask,
            })
        }
    }

    fn font_for(&mut self, spec: FontSpec) -> Option<HFONT> {
        if let Some(cached) = self.fonts.iter().find(|entry| entry.spec == spec) {
            return Some(cached.handle);
        }

        let (primary_face, primary_weight, fallback_face, fallback_weight) =
            font_candidates(spec.kind, self.registered_mask);
        let candidates = [
            (primary_face, primary_weight),
            (fallback_face, fallback_weight),
        ];
        let hi_px = (spec.px_tenths * TEXT_SUPERSAMPLE + 5) / 10;

        let handle = unsafe {
            let mut chosen: Option<HFONT> = None;
            for &(face, weight) in &candidates {
                let h = create_gdi_font(face, hi_px, weight);
                if h.0.is_null() {
                    continue;
                }
                let prev = SelectObject(self.hdc, h);
                let mut name_buf = [0u16; 64];
                let copied = GetTextFaceW(self.hdc, Some(&mut name_buf));
                let _ = SelectObject(self.hdc, prev);
                if copied > 0 {
                    let len = (copied as usize).min(name_buf.len());
                    let resolved = String::from_utf16_lossy(&name_buf[..len]);
                    let resolved = resolved.trim_end_matches('\0');
                    if resolved.eq_ignore_ascii_case(face) {
                        if let Some(prev_chosen) = chosen.replace(h) {
                            let _ = DeleteObject(prev_chosen);
                        }
                        break;
                    }
                }
                if chosen.is_none() {
                    chosen = Some(h);
                } else {
                    let _ = DeleteObject(h);
                }
            }
            chosen
        }?;

        self.fonts.push(CachedFont { spec, handle });
        Some(handle)
    }

    fn select_font(&mut self, spec: FontSpec) -> bool {
        let Some(font) = self.font_for(spec) else {
            return false;
        };
        unsafe {
            let prev = SelectObject(self.hdc, font);
            if self.old_font.0.is_null() {
                self.old_font = prev;
            }
        }
        true
    }

    fn rasterize_glyph_run(&mut self, text: &str, spec: FontSpec) -> Option<CachedGlyphRun> {
        if text.is_empty() || !self.select_font(spec) {
            return None;
        }

        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let mut tm = TEXTMETRICW::default();
        unsafe {
            if !GetTextExtentPoint32W(self.hdc, &utf16, &mut sz).as_bool() {
                return None;
            }
            let _ = GetTextMetricsW(self.hdc, &mut tm);
        }

        let pad_x = 9i32;
        let pad_y = 12i32;
        let box_w = (sz.cx + pad_x * 2).clamp(1, TEXT_SCRATCH_W as i32);
        let box_h = (sz.cy + pad_y * 2).clamp(1, TEXT_SCRATCH_H as i32);
        let row_stride = TEXT_SCRATCH_W as usize * 4;

        let mut alpha_hi = Vec::with_capacity((box_w * box_h) as usize);
        unsafe {
            for row in 0..(box_h as usize) {
                ptr::write_bytes(self.bits.add(row * row_stride), 0, box_w as usize * 4);
            }

            let clip = RECT {
                left: 0,
                top: 0,
                right: box_w,
                bottom: box_h,
            };
            let _ = ExtTextOutW(
                self.hdc,
                pad_x,
                pad_y,
                ETO_CLIPPED,
                Some(&clip),
                PCWSTR(utf16.as_ptr()),
                utf16.len() as u32,
                None,
            );
            let _ = GdiFlush();

            for sy in 0..(box_h as usize) {
                let row_ptr = self.bits.add(sy * row_stride);
                for sx in 0..(box_w as usize) {
                    let px_ptr = row_ptr.add(sx * 4);
                    let b = *px_ptr;
                    let g = *px_ptr.add(1);
                    let r = *px_ptr.add(2);
                    alpha_hi.push(r.max(g).max(b));
                }
            }
        }

        // True cap-height optical center (stripping tmInternalLeading diacritic headroom)
        // so single-line labels sit dead-center inside compact capsules.
        let clean_ascent = (tm.tmAscent - tm.tmInternalLeading).max(1) as f32;
        let cap_h_hi = (clean_ascent * 0.90).max(1.0);
        let baseline_hi = pad_y as f32 + tm.tmAscent as f32;
        let optical_center_hi = baseline_hi - cap_h_hi * 0.5;
        let inv = 1.0 / TEXT_SUPERSAMPLE as f32;

        Some(CachedGlyphRun {
            width_px: sz.cx as f32 * inv,
            height_px: sz.cy as f32 * inv,
            box_w,
            box_h,
            pad_x,
            optical_center_hi,
            alpha_hi,
        })
    }

    fn get_or_rasterize(&mut self, text: &str, spec: FontSpec) -> Option<&CachedGlyphRun> {
        if text.is_empty() {
            return None;
        }
        let key = (text.to_string(), spec);
        if !self.glyph_cache.contains_key(&key) {
            if self.glyph_cache.len() >= GLYPH_CACHE_MAX_ENTRIES {
                self.glyph_cache.clear();
            }
            let run = self.rasterize_glyph_run(text, spec)?;
            self.glyph_cache.insert(key.clone(), run);
        }
        self.glyph_cache.get(&key)
    }

    fn measure(&mut self, text: &str, spec: FontSpec) -> (f32, f32) {
        match self.get_or_rasterize(text, spec) {
            Some(run) => (run.width_px, run.height_px),
            None => (0.0, 0.0),
        }
    }

    fn fit_text(&mut self, text: &str, spec: FontSpec, max_width_px: f32) -> String {
        if text.is_empty() || self.measure(text, spec).0 <= max_width_px {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let mut keep = chars.len();
        while keep > 1 {
            keep -= 1;
            let mut candidate: String = chars[..keep].iter().collect();
            candidate.push('…');
            if self.measure(&candidate, spec).0 <= max_width_px {
                return candidate;
            }
        }
        "…".to_string()
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_centered(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        cx: f32,
        cy: f32,
        spec: FontSpec,
        color: Rgb,
        alpha: f32,
    ) -> f32 {
        let (w, _) = self.measure(text, spec);
        if w <= 0.0 {
            return 0.0;
        }
        self.draw_left(canvas, text, cx - w * 0.5, cy, spec, color, alpha)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_right(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        right_x: f32,
        cy: f32,
        spec: FontSpec,
        color: Rgb,
        alpha: f32,
    ) -> f32 {
        let (w, _) = self.measure(text, spec);
        if w <= 0.0 {
            return 0.0;
        }
        self.draw_left(canvas, text, right_x - w, cy, spec, color, alpha)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_left(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        left_x: f32,
        cy: f32,
        spec: FontSpec,
        color: Rgb,
        alpha: f32,
    ) -> f32 {
        if text.is_empty() || alpha <= 0.002 {
            return 0.0;
        }
        let Some(run) = self.get_or_rasterize(text, spec) else {
            return 0.0;
        };

        let dst_x0_hi = (left_x * TEXT_SUPERSAMPLE as f32 - run.pad_x as f32).round() as i32;
        let dst_y0_hi = (cy * TEXT_SUPERSAMPLE as f32 - run.optical_center_hi).round() as i32;

        let dx0 = dst_x0_hi.div_euclid(TEXT_SUPERSAMPLE).max(0);
        let dx1 = (dst_x0_hi + run.box_w - 1)
            .div_euclid(TEXT_SUPERSAMPLE)
            .min(canvas.w as i32 - 1);
        let dy0 = dst_y0_hi.div_euclid(TEXT_SUPERSAMPLE).max(0);
        let dy1 = (dst_y0_hi + run.box_h - 1)
            .div_euclid(TEXT_SUPERSAMPLE)
            .min(canvas.h as i32 - 1);

        let inv_norm = 1.0 / (9.0 * 255.0);
        let box_w = run.box_w;
        let box_h = run.box_h;
        let stride = box_w as usize;
        let alpha_hi = &run.alpha_hi;

        for dy in dy0..=dy1 {
            let hy_base = dy * TEXT_SUPERSAMPLE;
            for dx in dx0..=dx1 {
                let hx_base = dx * TEXT_SUPERSAMPLE;
                let mut sum = 0u32;
                for oy in 0..TEXT_SUPERSAMPLE {
                    let sy = hy_base + oy - dst_y0_hi;
                    if sy < 0 || sy >= box_h {
                        continue;
                    }
                    let row_off = sy as usize * stride;
                    for ox in 0..TEXT_SUPERSAMPLE {
                        let sx = hx_base + ox - dst_x0_hi;
                        if sx < 0 || sx >= box_w {
                            continue;
                        }
                        sum += u32::from(alpha_hi[row_off + sx as usize]);
                    }
                }
                if sum > 0 {
                    let cov = (sum as f32) * inv_norm;
                    canvas.blend(dx, dy, color, cov * alpha);
                }
            }
        }

        run.width_px
    }
}

impl Drop for TextRasterizer {
    fn drop(&mut self) {
        unsafe {
            if !self.old_font.0.is_null() {
                let _ = SelectObject(self.hdc, self.old_font);
            }
            if !self.old_bitmap.0.is_null() {
                let _ = SelectObject(self.hdc, self.old_bitmap);
            }
            if !self.bitmap.0.is_null() {
                let _ = DeleteObject(self.bitmap);
            }
            for cached in self.fonts.drain(..) {
                if !cached.handle.0.is_null() {
                    let _ = DeleteObject(cached.handle);
                }
            }
            if !self.hdc.0.is_null() {
                let _ = DeleteDC(self.hdc);
            }
        }
    }
}

unsafe fn create_gdi_font(face: &str, px_size: i32, weight: i32) -> HFONT {
    let wide: Vec<u16> = face.encode_utf16().chain(std::iter::once(0)).collect();
    CreateFontW(
        -px_size,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        u32::from(DEFAULT_CHARSET.0),
        u32::from(OUT_TT_PRECIS.0),
        u32::from(CLIP_DEFAULT_PRECIS.0),
        u32::from(ANTIALIASED_QUALITY.0),
        u32::from(DEFAULT_PITCH.0 | FF_DONTCARE.0),
        PCWSTR(wide.as_ptr()),
    )
}

fn with_text_rasterizer<R>(f: impl FnOnce(&mut TextRasterizer) -> R) -> Option<R> {
    TEXT_RASTERIZER_FAILED.with(|failed| {
        if *failed.borrow() {
            return None;
        }
        TEXT_RASTERIZER.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                match TextRasterizer::new() {
                    Some(tr) => *slot = Some(tr),
                    None => {
                        *failed.borrow_mut() = true;
                        return None;
                    }
                }
            }
            slot.as_mut().map(f)
        })
    })
}

fn log_gdi_fallback(msg: &str) {
    if !GDI_FALLBACK_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("[bravo-osd-vfx] {msg}; continuing with fallback.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scenario_state(target: Scenario, spring_pos: f32) -> OsdScenarioState {
        OsdScenarioState {
            target,
            from_slot: spring_pos,
            spring_pos,
            cpu_temp: 78,
            gpu_temp: 42,
            cpu_rpm: 6575,
            gpu_rpm: 6076,
            cooler_boost: false,
            source_badge: "Fn+F7".to_string(),
            progress: 0.72,
            anim_age_sec: 0.24,
            turbine_angle_cpu: 0.9,
            turbine_angle_gpu: 0.6,
        }
    }

    fn assert_all_perimeter_pixels_transparent(rgba: &[u8], w: u32, h: u32, label: &str) {
        for x in 0..w {
            let top_a = rgba[(x * 4 + 3) as usize];
            assert_eq!(top_a, 0, "{label}: top edge pixel ({x}, 0) has alpha={top_a}");
            let bot_a = rgba[(((h - 1) * w + x) * 4 + 3) as usize];
            assert_eq!(
                bot_a,
                0,
                "{label}: bottom edge pixel ({x}, {}) has alpha={bot_a}",
                h - 1
            );
        }
        for y in 0..h {
            let left_a = rgba[((y * w) * 4 + 3) as usize];
            assert_eq!(left_a, 0, "{label}: left edge pixel (0, {y}) has alpha={left_a}");
            let right_a = rgba[((y * w + (w - 1)) * 4 + 3) as usize];
            assert_eq!(
                right_a,
                0,
                "{label}: right edge pixel ({}, {y}) has alpha={right_a}",
                w - 1
            );
        }
    }

    fn assert_zero_exterior_outside_tiles(
        rgba: &[u8],
        w: u32,
        h: u32,
        tiles: &[(f32, f32, f32, f32, f32)],
        label: &str,
    ) {
        for y in 0..h {
            let py = y as f32 + 0.5;
            for x in 0..w {
                let px = x as f32 + 0.5;
                let mut min_d = f32::INFINITY;
                for &(cx, cy, hw, hh, r) in tiles {
                    min_d = min_d.min(sd_rounded_box(px - cx, py - cy, hw, hh, r));
                }
                if min_d >= 0.5 {
                    let a = rgba[((y * w + x) * 4 + 3) as usize];
                    assert_eq!(
                        a, 0,
                        "{label}: exterior pixel ({x},{y}) at min_d={min_d:.2} has alpha={a}"
                    );
                }
            }
        }
    }

    fn assert_horizontally_symmetric_margins(rgba: &[u8], w: u32, h: u32, label: &str) {
        let mid_y = h / 2;
        let left_first = (0..w)
            .find(|&x| rgba[((mid_y * w + x) * 4 + 3) as usize] > 0)
            .expect("left edge found");
        let right_last = (0..w)
            .rev()
            .find(|&x| rgba[((mid_y * w + x) * 4 + 3) as usize] > 0)
            .expect("right edge found");
        let left_margin = left_first as i32;
        let right_margin = (w - 1 - right_last) as i32;
        assert_eq!(
            left_margin, right_margin,
            "{label}: horizontal margins must match exactly (left={left_margin}, right={right_margin})"
        );
        assert_eq!(
            left_margin, 12,
            "{label}: expected crisp 12px outer perimeter margin, got {left_margin}px"
        );
    }

    fn srgb_luminance(rgb: Rgb) -> f32 {
        let lin = |c: f32| {
            let s = (c / 255.0).clamp(0.0, 1.0);
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
    }

    fn contrast_ratio(a: Rgb, b: Rgb) -> f32 {
        let la = srgb_luminance(a);
        let lb = srgb_luminance(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn scenario_osd_slot_cycle_covers_all_five_modes() {
        let mut seen = Vec::new();
        let mut cur = Scenario::Silent;
        for expected_slot in 0..5 {
            assert_eq!(scenario_to_osd_slot(cur), expected_slot);
            seen.push(cur);
            cur = next_osd_scenario(cur);
        }
        assert_eq!(cur, Scenario::Silent);
        assert_eq!(
            seen,
            vec![
                Scenario::Silent,
                Scenario::Balanced,
                Scenario::Extreme,
                Scenario::User,
                Scenario::SuperBattery,
            ]
        );
    }

    #[test]
    fn scenario_frame_renders_five_discrete_tiles_with_pure_air_gaps_and_pearl_polarity() {
        let (w, h, rgba) =
            render_osd_scenario_frame_rgba(&sample_scenario_state(Scenario::Extreme, 2.0));
        assert_eq!((w, h), (SCENARIO_OSD_W, SCENARIO_OSD_H));
        assert_eq!((w, h), (606, 104));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert_all_perimeter_pixels_transparent(&rgba, w, h, "scenario_discrete");
        assert_horizontally_symmetric_margins(&rgba, w, h, "scenario_discrete");

        let tiles: Vec<(f32, f32, f32, f32, f32)> = (0..TILE_COUNT)
            .map(|slot| {
                (
                    tile_center_x(slot as f32),
                    SCENARIO_TILE_CY,
                    SCENARIO_TILE_HW,
                    SCENARIO_TILE_HH,
                    SCENARIO_TILE_R,
                )
            })
            .collect();
        assert_zero_exterior_outside_tiles(&rgba, w, h, &tiles, "scenario_discrete");

        // All 4 inter-tile 18px air gaps must be 100% pure transparent (alpha == 0).
        for &gutter_x in &[123u32, 243, 363, 483] {
            for y in 0..h {
                let a = rgba[((y * w + gutter_x) * 4 + 3) as usize];
                assert_eq!(
                    a, 0,
                    "inter-tile air gap x={gutter_x}, y={y} must be completely transparent, got alpha={a}"
                );
            }
        }

        // Active tile (slot 2 = Performans, x=303) is Warm Pearl (#F5F4F0), inactive tiles are dark matte.
        let inactive_sample = &rgba[((22 * w + 63) * 4) as usize..((22 * w + 63) * 4 + 4) as usize];
        let active_sample = &rgba[((22 * w + 303) * 4) as usize..((22 * w + 303) * 4 + 4) as usize];
        assert!(
            inactive_sample[0] < 35 && inactive_sample[3] > 200,
            "inactive tile should be deep matte charcoal, got {inactive_sample:?}"
        );
        assert!(
            active_sample[0] > 235 && active_sample[1] > 235 && active_sample[3] > 240,
            "active tile should be crisp Warm Pearl, got {active_sample:?}"
        );
    }

    #[test]
    fn minimalist_palette_passes_wcag_contrast_over_both_white_and_dark_desktops() {
        let white_bg = Rgb::new(255.0, 255.0, 255.0);
        let dark_over_white = white_bg.lerp(COLOR_DARK_TILE, STYLE_INACTIVE_SCENARIO.fill_alpha);
        let pearl_over_white = white_bg.lerp(COLOR_PEARL_TILE, STYLE_ACTIVE_PEARL.fill_alpha);

        let active_ratio = contrast_ratio(COLOR_DARK_INK, pearl_over_white);
        assert!(
            active_ratio >= 15.0,
            "active dark ink over Warm Pearl must pass WCAG AAA, got {active_ratio:.2}:1"
        );

        let muted_ratio = contrast_ratio(COLOR_MUTED_INK, dark_over_white);
        assert!(
            muted_ratio >= 4.5,
            "inactive label contrast over pure white wallpaper too low: {muted_ratio:.2}:1"
        );

        let coral_on_pearl = contrast_ratio(COLOR_SIGNAL_CORAL, pearl_over_white);
        assert!(
            coral_on_pearl >= 4.5,
            "signal coral snowflake over Warm Pearl must pass WCAG AA: {coral_on_pearl:.2}:1"
        );
    }

    #[test]
    fn boost_and_info_frames_render_two_discrete_separated_tiles() {
        let base_boost = OsdBoostState {
            enabled: true,
            cpu_temp: 78,
            gpu_temp: 42,
            cpu_rpm: 6575,
            gpu_rpm: 6076,
            source_badge: "Fn+CoolerBoost".to_string(),
            progress: 0.85,
            anim_age_sec: 0.18,
            turbine_angle: 0.0,
        };
        let (bw, bh, boost_on) = render_osd_boost_frame_rgba(&base_boost);
        assert_eq!((bw, bh), (BOOST_OSD_W, BOOST_OSD_H));
        assert_eq!((bw, bh), (308, 80));
        assert_all_perimeter_pixels_transparent(&boost_on, bw, bh, "boost_on");
        assert_horizontally_symmetric_margins(&boost_on, bw, bh, "boost_on");

        let boost_tiles = [
            (ICON_TILE_CX, COMPACT_CY, ICON_TILE_HW, COMPACT_HH, COMPACT_R),
            (BOOST_BODY_CX, COMPACT_CY, BOOST_BODY_HW, COMPACT_HH, COMPACT_R),
        ];
        assert_zero_exterior_outside_tiles(&boost_on, bw, bh, &boost_tiles, "boost_on");

        // 14px air gap (x = 75) between left icon tile and right body tile must be 100% transparent.
        for y in 0..bh {
            let a = boost_on[((y * bw + 75) * 4 + 3) as usize];
            assert_eq!(a, 0, "boost 14px air gap at (75, {y}) must have alpha=0, got {a}");
        }

        // Rotating turbine_angle rotates pixels inside the left icon tile without touching the right tile.
        let mut rotated_boost = base_boost.clone();
        rotated_boost.turbine_angle = 0.42;
        let (_, _, boost_rot) = render_osd_boost_frame_rgba(&rotated_boost);
        let icon_diff = (18u32..62)
            .flat_map(|y| (18u32..62).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let off = ((y * bw + x) * 4) as usize;
                boost_on[off..off + 4] != boost_rot[off..off + 4]
            })
            .count();
        assert!(icon_diff > 60, "snowflake must rotate inside left tile (diff={icon_diff})");

        let body_diff = (14u32..66)
            .flat_map(|y| (84u32..294).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let off = ((y * bw + x) * 4) as usize;
                boost_on[off..off + 4] != boost_rot[off..off + 4]
            })
            .count();
        assert_eq!(body_diff, 0, "rotating snowflake must not alter right label tile");

        // OFF state check: left icon tile switches from Warm Pearl to dark matte.
        let (_, _, boost_off) = render_osd_boost_frame_rgba(&OsdBoostState {
            enabled: false,
            ..base_boost
        });
        assert_zero_exterior_outside_tiles(&boost_off, bw, bh, &boost_tiles, "boost_off");
        let on_icon_bg = boost_on[((18 * bw + 22) * 4) as usize];
        let off_icon_bg = boost_off[((18 * bw + 22) * 4) as usize];
        assert!(on_icon_bg > 230 && off_icon_bg < 35);

        // Info discrete 2-tile check.
        let (iw, ih, info) = render_osd_info_frame_rgba(&OsdInfoState {
            title: "Pil Şarj Sınırı".to_string(),
            subtitle: "Maksimum %80".to_string(),
            accent_rgb: (84, 194, 138),
            source_badge: String::new(),
            progress: 0.5,
            anim_age_sec: 0.14,
        });
        assert_eq!((iw, ih), (INFO_OSD_W, INFO_OSD_H));
        assert_eq!((iw, ih), (344, 80));
        assert_all_perimeter_pixels_transparent(&info, iw, ih, "info_osd");
        assert_horizontally_symmetric_margins(&info, iw, ih, "info_osd");
        let info_tiles = [
            (ICON_TILE_CX, COMPACT_CY, ICON_TILE_HW, COMPACT_HH, COMPACT_R),
            (INFO_BODY_CX, COMPACT_CY, INFO_BODY_HW, COMPACT_HH, COMPACT_R),
        ];
        assert_zero_exterior_outside_tiles(&info, iw, ih, &info_tiles, "info_osd");
        for y in 0..ih {
            let a = info[((y * iw + 75) * 4 + 3) as usize];
            assert_eq!(a, 0, "info 14px air gap at (75, {y}) must have alpha=0, got {a}");
        }
    }

    #[test]
    fn glyph_cache_produces_byte_identical_repeated_frames() {
        let scenario_state = sample_scenario_state(Scenario::User, 3.0);
        let (_, _, scen_first) = render_osd_scenario_frame_rgba(&scenario_state);
        let (_, _, scen_cached) = render_osd_scenario_frame_rgba(&scenario_state);
        assert_eq!(scen_first, scen_cached);

        let boost_state = OsdBoostState {
            enabled: true,
            cpu_temp: 76,
            gpu_temp: 44,
            cpu_rpm: 6100,
            gpu_rpm: 5900,
            source_badge: String::new(),
            progress: 0.75,
            anim_age_sec: 0.18,
            turbine_angle: 0.55,
        };
        let (_, _, boost_first) = render_osd_boost_frame_rgba(&boost_state);
        let (_, _, boost_cached) = render_osd_boost_frame_rgba(&boost_state);
        assert_eq!(boost_first, boost_cached);

        let info_state = OsdInfoState {
            title: "Pil Şarj Sınırı".to_string(),
            subtitle: "Maksimum %80".to_string(),
            accent_rgb: (84, 194, 138),
            source_badge: String::new(),
            progress: 0.65,
            anim_age_sec: 0.12,
        };
        let (_, _, info_first) = render_osd_info_frame_rgba(&info_state);
        let (_, _, info_cached) = render_osd_info_frame_rgba(&info_state);
        assert_eq!(info_first, info_cached);

        let cache_len = with_text_rasterizer(|tr| tr.glyph_cache.len()).unwrap_or(0);
        assert!(cache_len > 0, "expected glyph cache to store rasterized text runs");
    }

    #[test]
    fn turkish_glyphs_rasterize_cleanly_at_3x_supersample() {
        let mask = ensure_bundled_fonts_registered();
        assert_eq!(
            mask, 0b111_1111,
            "all 7 bundled TTF fonts should register via AddFontMemResourceEx (mask={mask:#b})"
        );
        let mut canvas = Canvas::new(360, 64);
        let drawn = with_text_rasterizer(|tr| {
            tr.draw_centered(
                &mut canvas,
                "ğüşiöç ĞÜŞİÖÇ · AKTİF",
                180.0,
                32.0,
                FontSpec::new_tenths(FontKind::SansSemiBold, 140),
                COLOR_LIGHT_INK,
                1.0,
            )
        });
        assert!(drawn.unwrap_or(0.0) > 60.0, "Turkish text run width should be positive");
        let lit_pixels = canvas
            .data
            .chunks_exact(4)
            .filter(|px| px[3] > 20)
            .count();
        assert!(lit_pixels > 200, "Turkish glyphs must produce crisp anti-aliased pixels");
    }

    #[test]
    fn premultiplied_bgra_scales_and_swaps_channels() {
        let rgba = [200u8, 100, 50, 255, 255, 0, 128, 128];
        let mut out = [0u8; 8];
        write_bgra_premultiplied(&rgba, &mut out, 0.5);
        assert_eq!(out[3], 128);
        assert_eq!(out[0], 25);
        assert_eq!(out[1], 50);
        assert_eq!(out[2], 100);
        assert!(out[7] <= 65 && out[7] >= 63);
        assert!(out[4] <= out[7] && out[5] <= out[7] && out[6] <= out[7]);
    }
}
