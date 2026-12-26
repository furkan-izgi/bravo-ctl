use std::f32::consts::{PI, TAU};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

pub const MAX_RPM_SCALE: f32 = 6200.0;

const IMG_W: u32 = 1020;
const IMG_H: u32 = 450;

const LEFT_CX: f32 = 376.5;
const RIGHT_CX: f32 = 643.5;
const FAN_CY: f32 = 225.0;

const DISC_RADIUS: f32 = 120.0;
const DISC_RIM_W: f32 = 1.8;
const CAVITY_RADIUS: f32 = 109.0;
const CAVITY_BEZEL_W: f32 = 2.4;

const SHADOW_OFFSET_Y: f32 = 5.0;
const SHADOW_SIGMA: f32 = 11.5;
const SHADOW_PEAK_ALPHA: f32 = 0.16;
const SHADOW_CUTOFF_DIST: f32 = 33.0;

const BLADE_COUNT: f32 = 7.0;
const BLADE_SWEEP_RAD: f32 = 0.72;
const BLADE_SWEEP_EXP: f32 = 1.12;
const BLADE_TIP_RADIUS: f32 = 106.5;
const BLADE_AA_FEATHER_MIN: f32 = 0.75;
const BLADE_AA_FEATHER_MAX: f32 = 1.85;
const BLADE_BLUR_REF_RPM: f32 = 6000.0;
const HUB_RADIUS: f32 = 38.0;
const HUB_RIM_W: f32 = 1.6;
const HUB_RING_R: f32 = 31.5;
const HUB_INNER_RING_R: f32 = 21.0;
const HUB_RING_HALF_W: f32 = 0.6;
const HUB_CAP_R: f32 = 11.5;

// Symmetrical flanking curved tachometer arcs (screen coords, +y down).
// Left arc starts at bottom-left (+141°) and grows upward through 180° to top-left (+219°).
// Right arc starts at bottom-right (+39°) and grows upward through 0° to top-right (-39°).
const ARC_RADIUS: f32 = 222.0;
const ARC_SPAN_DEG: f32 = 78.0;
const ARC_LEFT_START_DEG: f32 = 141.0;
const ARC_RIGHT_START_DEG: f32 = 39.0;
const ARC_TRACK_HALF_W: f32 = 1.25;
const ARC_ACTIVE_HALF_W: f32 = 2.25;
const ARC_AA_FEATHER: f32 = 0.75;

const TICK_COUNT: usize = 29;
const TICK_MAJOR_STRIDE: usize = 7;
const TICK_INNER_R: f32 = 229.5;
const TICK_MINOR_OUTER_R: f32 = 239.25;
const TICK_MAJOR_OUTER_R: f32 = 243.75;
const TICK_HALF_W: f32 = 0.72;

#[derive(Clone, Copy)]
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

    fn to_pixel(self, alpha: u8) -> Rgba8Pixel {
        Rgba8Pixel {
            r: self.r.clamp(0.0, 255.0).round() as u8,
            g: self.g.clamp(0.0, 255.0).round() as u8,
            b: self.b.clamp(0.0, 255.0).round() as u8,
            a: alpha,
        }
    }
}

const COLOR_SHADOW: Rgb = Rgb::new(24.0, 24.0, 28.0);
const COLOR_RING_HI: Rgb = Rgb::new(255.0, 255.0, 255.0); // #FFFFFF
const COLOR_RING_LO: Rgb = Rgb::new(232.0, 230.0, 224.0); // #E8E6E0
const COLOR_DISC_RIM: Rgb = Rgb::new(196.0, 193.0, 185.0); // #C4C1B9
const COLOR_CAVITY_BEZEL_HI: Rgb = Rgb::new(128.0, 131.0, 140.0); // #80838C (top-left shadow lip)
const COLOR_CAVITY_BEZEL_LO: Rgb = Rgb::new(250.0, 249.0, 246.0); // #FAF9F6 (bottom-right specular catch-light)
const COLOR_CAVITY_OUTER: Rgb = Rgb::new(56.0, 60.0, 70.0); // #383C46
const COLOR_CAVITY_INNER: Rgb = Rgb::new(96.0, 102.0, 115.0); // #606673
const COLOR_CAVITY_AO: Rgb = Rgb::new(36.0, 39.0, 47.0); // #24272F
const COLOR_CAST_SHADOW: Rgb = Rgb::new(30.0, 33.0, 40.0); // #1E2128
const COLOR_BLADE_TRAIL: Rgb = Rgb::new(150.0, 154.0, 165.0); // #969AA5
const COLOR_BLADE_MID: Rgb = Rgb::new(224.0, 224.0, 226.0); // #E0E0E2
const COLOR_BLADE_LEAD: Rgb = Rgb::new(254.0, 253.0, 250.0); // #FEFDFA
const COLOR_SPEC_WHITE: Rgb = Rgb::new(255.0, 255.0, 255.0); // #FFFFFF
const COLOR_HUB_HI: Rgb = Rgb::new(250.0, 250.0, 250.0); // #FAFAFA
const COLOR_HUB_LO: Rgb = Rgb::new(216.0, 215.0, 209.0); // #D8D7D1
const COLOR_HUB_SEAM: Rgb = Rgb::new(72.0, 76.0, 86.0); // #484C56
const COLOR_HUB_RING: Rgb = Rgb::new(186.0, 185.0, 178.0); // #BAB9B2
const COLOR_HUB_CAP_HI: Rgb = Rgb::new(62.0, 67.0, 80.0); // #3E4350
const COLOR_HUB_CAP_LO: Rgb = Rgb::new(37.0, 40.0, 48.0); // #252830
const COLOR_HUB_CAP_CHAMFER: Rgb = Rgb::new(236.0, 235.0, 230.0); // #ECEBE6

const COLOR_ARC_TRACK: Rgb = Rgb::new(213.0, 212.0, 206.0); // #D5D4CE
const COLOR_TICK_MINOR: Rgb = Rgb::new(188.0, 187.0, 181.0); // #BCBBB5
const COLOR_TICK_MAJOR: Rgb = Rgb::new(142.0, 141.0, 136.0); // #8E8D88
const COLOR_ARC_INK: Rgb = Rgb::new(24.0, 26.0, 30.0); // #181A1E
const COLOR_ARC_BOOST: Rgb = Rgb::new(212.0, 78.0, 67.0); // #D44E43

const AMBIENT_W: u32 = 640;
const AMBIENT_H: u32 = 260;
const AMBIENT_BASE: Rgb = Rgb::new(243.0, 242.0, 238.0); // #F3F2EE
const AMBIENT_WARM: Rgb = Rgb::new(230.0, 182.0, 111.0); // #E6B66F
const AMBIENT_WARM_CX: f32 = 0.56;
const AMBIENT_WARM_CY: f32 = 0.52;
const AMBIENT_WARM_RX: f32 = 0.25;
const AMBIENT_WARM_RY: f32 = 0.44;
const AMBIENT_WARM_BLEND: f32 = 0.50;
const AMBIENT_COOL: Rgb = Rgb::new(131.0, 165.0, 194.0); // #83A5C2
const AMBIENT_COOL_CX: f32 = 0.84;
const AMBIENT_COOL_CY: f32 = 0.40;
const AMBIENT_COOL_RX: f32 = 0.27;
const AMBIENT_COOL_RY: f32 = 0.44;
const AMBIENT_COOL_BLEND: f32 = 0.54;
const AMBIENT_DITHER_AMP: f32 = 0.45;
const BAYER_4X4: [f32; 16] = [
    0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0,
];

const HIST_W: u32 = 1240;
const HIST_H: u32 = 280;
const HIST_RIGHT_X: f32 = 1208.0;
const HIST_STROKE_MIN_Y: f32 = 6.0;
const HIST_STROKE_MAX_Y: f32 = 274.0;
const HIST_SUBDIVISIONS: usize = 16;
const HIST_CORE_HALF_W: f32 = 2.15; // Smooth 4.3px AA stroke at 2x -> crisp 2.15px on screen
const HIST_STROKE_AA_FEATHER: f32 = 0.90;
const HIST_DASH_ALPHA: f32 = 88.0 / 255.0;
const HIST_DASH_PERIOD: u32 = 24;
const HIST_DASH_ON: u32 = 12;
const HIST_DASH_END_GAP: f32 = 18.0;
const HIST_DANGER_TEMP: f32 = 85.0;
const HIST_DANGER_LINE_ALPHA: f32 = 0.34;
const HIST_DANGER_DASH_PERIOD: u32 = 22;
const HIST_DANGER_DASH_ON: u32 = 10;
const HIST_UNDER_GLOW_HEIGHT: f32 = 42.0;
const HIST_UNDER_GLOW_ALPHA: f32 = 0.13;
const HIST_UNCOLLECTED_COLOR: Rgb = Rgb::new(255.0, 255.0, 255.0);
const HIST_UNCOLLECTED_ALPHA: f32 = 6.0 / 255.0; // #FFFFFF06 subtle pre-data wash
const HIST_LEADIN_DIVIDER_ALPHA: f32 = 22.0 / 255.0;
const HIST_LEADIN_GUIDE_ALPHA: f32 = 0.24;
const HIST_CPU_COLOR: Rgb = Rgb::new(140.0, 200.0, 226.0); // #8CC8E2
const HIST_GPU_COLOR: Rgb = Rgb::new(226.0, 158.0, 75.0); // #E29E4B
const HIST_DANGER_COLOR: Rgb = Rgb::new(212.0, 91.0, 82.0); // #D45B52

const ANIM_RPM_SMOOTH_RATE: f32 = 6.0;
const ANIM_ARC_REBUILD_DELTA_RPM: f32 = 18.0;
// Sub-Nyquist visual angular speed for a 7-blade impeller at 25 FPS (dt = 0.04s):
// pitch = TAU / 7 ≈ 0.898 rad; Nyquist = 0.449 rad/frame ≈ 11.22 rad/s.
// Capping at 5.2 rad/s eliminates wagon-wheel reversal at max RPM.
const ANIM_MAX_VISUAL_RAD_PER_SEC: f32 = 5.2;
const ANIM_MAX_DT_SEC: f32 = 0.25;
const ANIM_BLADE_PITCH: f32 = TAU / BLADE_COUNT;
const ANIM_RADIAL_SPAN: f32 = BLADE_TIP_RADIUS - HUB_RADIUS;
const ANIM_ARC_INNER_R: f32 = ARC_RADIUS - ARC_ACTIVE_HALF_W - 1.5;
const ANIM_ARC_OUTER_R: f32 = ARC_RADIUS + ARC_ACTIVE_HALF_W + 1.5;
const ANIM_IMP_INNER_R: f32 = HUB_RADIUS - 0.8;
const ANIM_IMP_OUTER_R: f32 = BLADE_TIP_RADIUS + 1.2;

#[derive(Clone, Copy)]
struct ArcLutPixel {
    buf_idx: u32,
    dx: f32,
    dy: f32,
    r: f32,
    rel_deg: f32,
    base_px: Rgba8Pixel,
    is_cpu: bool,
}

#[derive(Clone, Copy)]
struct FanRingPixel {
    buf_idx: u32,
    r: f32,
    theta: f32,
    sweep_sign: f32,
    sweep: f32,
    cos_slant: f32,
    half_w: f32,
    tip_mask: f32,
    hub_edge_mask: f32,
    cavity_bg: Rgb,
    hub_bg: Rgb,
    diffuse_gain: f32,
    is_cpu: bool,
}

struct DashedLine {
    y: f32,
    x_end: u32,
    period: u32,
    dash_on: u32,
    color: Rgb,
    alpha: f32,
}

/// Precomputed sculpted precision machined dual-fan software renderer (1020x450
/// retina) with floating ceramic housings, deep anodized titanium-slate cavities,
/// 7 broad counter-rotating satin-silver airfoil blades with soft cast shadows,
/// domed hubs with concentric lathe rings and dark titanium center caps, and
/// flanking millimeter-tick arcs.
pub struct DualFanAnimator {
    static_frame: Vec<Rgba8Pixel>,
    composited_static: Vec<Rgba8Pixel>,
    arc_lut: Vec<ArcLutPixel>,
    fan_rings: Vec<FanRingPixel>,
    display_cpu_rpm: f32,
    display_gpu_rpm: f32,
    cached_cpu_rpm: f32,
    cached_gpu_rpm: f32,
    cached_cooler_boost: bool,
    arc_cache_ready: bool,
    cpu_angle: f32,
    gpu_angle: f32,
}

impl Default for DualFanAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl DualFanAnimator {
    pub fn new() -> Self {
        let total_pixels = (IMG_W * IMG_H) as usize;
        let mut static_frame = vec![
            Rgba8Pixel {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            };
            total_pixels
        ];
        let mut arc_lut = Vec::with_capacity(5_000);
        let mut fan_rings = Vec::with_capacity(65_000);

        let left_track_start = arc_endpoint(ARC_LEFT_START_DEG);
        let left_track_end = arc_endpoint(ARC_LEFT_START_DEG + ARC_SPAN_DEG);
        let right_track_start = arc_endpoint(ARC_RIGHT_START_DEG);
        let right_track_end = arc_endpoint(ARC_RIGHT_START_DEG - ARC_SPAN_DEG);

        for y in 0..IMG_H {
            let py = y as f32 + 0.5;
            for x in 0..IMG_W {
                let px = x as f32 + 0.5;
                let idx = (y * IMG_W + x) as usize;

                let mut out = Rgba8Pixel {
                    r: 0,
                    g: 0,
                    b: 0,
                    a: 0,
                };

                let dlx = px - LEFT_CX;
                let dly = py - FAN_CY;
                let dl = (dlx * dlx + dly * dly).sqrt();
                let drx = px - RIGHT_CX;
                let dry = py - FAN_CY;
                let dr = (drx * drx + dry * dry).sqrt();

                let sdy = py - (FAN_CY + SHADOW_OFFSET_Y);
                let d_shadow_l = (dlx * dlx + sdy * sdy).sqrt() - DISC_RADIUS;
                let d_shadow_r = (drx * drx + sdy * sdy).sqrt() - DISC_RADIUS;
                let d_shadow = d_shadow_l.min(d_shadow_r);
                if d_shadow <= SHADOW_CUTOFF_DIST {
                    let d_eff = d_shadow.max(0.0);
                    let shadow_a =
                        SHADOW_PEAK_ALPHA * (-0.5 * (d_eff / SHADOW_SIGMA).powi(2)).exp();
                    out = composite_over(out, COLOR_SHADOW, shadow_a);
                }

                if dl <= DISC_RADIUS + 1.0 {
                    let disc_a = 1.0 - smoothstep(DISC_RADIUS - 0.75, DISC_RADIUS + 0.75, dl);
                    if disc_a > 0.0 {
                        out = composite_over(out, render_disc_and_hub(dlx, dly, dl), disc_a);
                        if (ANIM_IMP_INNER_R..=ANIM_IMP_OUTER_R).contains(&dl) {
                            fan_rings.push(build_fan_ring_pixel(
                                idx as u32, dlx, dly, dl, 1.0, true,
                            ));
                        }
                    }
                }

                if dr <= DISC_RADIUS + 1.0 {
                    let disc_a = 1.0 - smoothstep(DISC_RADIUS - 0.75, DISC_RADIUS + 0.75, dr);
                    if disc_a > 0.0 {
                        out = composite_over(out, render_disc_and_hub(drx, dry, dr), disc_a);
                        if (ANIM_IMP_INNER_R..=ANIM_IMP_OUTER_R).contains(&dr) {
                            fan_rings.push(build_fan_ring_pixel(
                                idx as u32, drx, dry, dr, -1.0, false,
                            ));
                        }
                    }
                }

                if (ANIM_ARC_INNER_R..=ANIM_ARC_OUTER_R).contains(&dl) {
                    let rel_deg = left_arc_rel_deg(dlx, dly);
                    let d_track = sd_arc_segment_rel(
                        dlx,
                        dly,
                        dl,
                        rel_deg,
                        ARC_SPAN_DEG,
                        left_track_start,
                        left_track_end,
                    );
                    let track_cov = 1.0
                        - smoothstep(
                            ARC_TRACK_HALF_W - ARC_AA_FEATHER,
                            ARC_TRACK_HALF_W + ARC_AA_FEATHER,
                            d_track,
                        );
                    if track_cov > 0.0 {
                        out = composite_over(out, COLOR_ARC_TRACK, track_cov);
                    }
                    if rel_deg <= ARC_SPAN_DEG + 4.0 || rel_deg >= 356.0 {
                        arc_lut.push(ArcLutPixel {
                            buf_idx: idx as u32,
                            dx: dlx,
                            dy: dly,
                            r: dl,
                            rel_deg,
                            base_px: out,
                            is_cpu: true,
                        });
                    }
                }

                if (ANIM_ARC_INNER_R..=ANIM_ARC_OUTER_R).contains(&dr) {
                    let rel_deg = right_arc_rel_deg(drx, dry);
                    let d_track = sd_arc_segment_rel(
                        drx,
                        dry,
                        dr,
                        rel_deg,
                        ARC_SPAN_DEG,
                        right_track_start,
                        right_track_end,
                    );
                    let track_cov = 1.0
                        - smoothstep(
                            ARC_TRACK_HALF_W - ARC_AA_FEATHER,
                            ARC_TRACK_HALF_W + ARC_AA_FEATHER,
                            d_track,
                        );
                    if track_cov > 0.0 {
                        out = composite_over(out, COLOR_ARC_TRACK, track_cov);
                    }
                    if rel_deg <= ARC_SPAN_DEG + 4.0 || rel_deg >= 356.0 {
                        arc_lut.push(ArcLutPixel {
                            buf_idx: idx as u32,
                            dx: drx,
                            dy: dry,
                            r: dr,
                            rel_deg,
                            base_px: out,
                            is_cpu: false,
                        });
                    }
                }

                static_frame[idx] = out;
            }
        }

        draw_flanking_ticks(&mut static_frame, LEFT_CX, ARC_LEFT_START_DEG, 1.0);
        draw_flanking_ticks(&mut static_frame, RIGHT_CX, ARC_RIGHT_START_DEG, -1.0);

        let composited_static = static_frame.clone();
        Self {
            static_frame,
            composited_static,
            arc_lut,
            fan_rings,
            display_cpu_rpm: 0.0,
            display_gpu_rpm: 0.0,
            cached_cpu_rpm: -1.0,
            cached_gpu_rpm: -1.0,
            cached_cooler_boost: false,
            arc_cache_ready: false,
            cpu_angle: 0.0,
            gpu_angle: 0.0,
        }
    }

    pub fn reset_to_static(&mut self, cpu_rpm: u32, gpu_rpm: u32, cooler_boost: bool) -> Image {
        self.display_cpu_rpm = cpu_rpm as f32;
        self.display_gpu_rpm = gpu_rpm as f32;
        self.cpu_angle = 0.0;
        self.gpu_angle = 0.0;
        self.arc_cache_ready = false;
        self.rebuild_arc_cache(cooler_boost);
        self.render_frame()
    }

    pub fn step_frame(
        &mut self,
        dt_sec: f32,
        target_cpu_rpm: u32,
        target_gpu_rpm: u32,
        cooler_boost: bool,
    ) -> Image {
        let dt = dt_sec.clamp(0.0, ANIM_MAX_DT_SEC);
        let ease = (dt * ANIM_RPM_SMOOTH_RATE).clamp(0.0, 1.0);

        let target_cpu = target_cpu_rpm as f32;
        let target_gpu = target_gpu_rpm as f32;
        self.display_cpu_rpm += (target_cpu - self.display_cpu_rpm) * ease;
        self.display_gpu_rpm += (target_gpu - self.display_gpu_rpm) * ease;

        if target_cpu_rpm == 0 && self.display_cpu_rpm < 0.5 {
            self.display_cpu_rpm = 0.0;
        }
        if target_gpu_rpm == 0 && self.display_gpu_rpm < 0.5 {
            self.display_gpu_rpm = 0.0;
        }

        // Backward-swept centrifugal blades: CPU rotates CCW (-theta), GPU rotates CW (+theta).
        let cpu_omega = rpm_to_visual_rad_per_sec(self.display_cpu_rpm);
        let gpu_omega = rpm_to_visual_rad_per_sec(self.display_gpu_rpm);
        self.cpu_angle = (self.cpu_angle - cpu_omega * dt).rem_euclid(TAU);
        self.gpu_angle = (self.gpu_angle + gpu_omega * dt).rem_euclid(TAU);

        let cpu_zero_snap = self.display_cpu_rpm == 0.0 && self.cached_cpu_rpm != 0.0;
        let gpu_zero_snap = self.display_gpu_rpm == 0.0 && self.cached_gpu_rpm != 0.0;
        let needs_arc_rebuild = !self.arc_cache_ready
            || cooler_boost != self.cached_cooler_boost
            || cpu_zero_snap
            || gpu_zero_snap
            || (self.display_cpu_rpm - self.cached_cpu_rpm).abs() >= ANIM_ARC_REBUILD_DELTA_RPM
            || (self.display_gpu_rpm - self.cached_gpu_rpm).abs() >= ANIM_ARC_REBUILD_DELTA_RPM;

        if needs_arc_rebuild {
            self.rebuild_arc_cache(cooler_boost);
        }

        self.render_frame()
    }

    fn rebuild_arc_cache(&mut self, cooler_boost: bool) {
        self.composited_static.copy_from_slice(&self.static_frame);

        let cpu_frac = (self.display_cpu_rpm / MAX_RPM_SCALE).clamp(0.0, 1.0);
        let gpu_frac = (self.display_gpu_rpm / MAX_RPM_SCALE).clamp(0.0, 1.0);
        let cpu_span = ARC_SPAN_DEG * cpu_frac;
        let gpu_span = ARC_SPAN_DEG * gpu_frac;
        let left_start_cap = arc_endpoint(ARC_LEFT_START_DEG);
        let left_end_cap = arc_endpoint(ARC_LEFT_START_DEG + cpu_span);
        let right_start_cap = arc_endpoint(ARC_RIGHT_START_DEG);
        let right_end_cap = arc_endpoint(ARC_RIGHT_START_DEG - gpu_span);
        let active_col = if cooler_boost {
            COLOR_ARC_BOOST
        } else {
            COLOR_ARC_INK
        };

        let aa_outer = ARC_ACTIVE_HALF_W + ARC_AA_FEATHER;
        let aa_inner = ARC_ACTIVE_HALF_W - ARC_AA_FEATHER;
        for px in &self.arc_lut {
            let (frac, span, start_cap, end_cap) = if px.is_cpu {
                (cpu_frac, cpu_span, left_start_cap, left_end_cap)
            } else {
                (gpu_frac, gpu_span, right_start_cap, right_end_cap)
            };
            if frac <= 0.001 {
                continue;
            }

            let d_arc =
                sd_arc_segment_rel(px.dx, px.dy, px.r, px.rel_deg, span, start_cap, end_cap);
            if d_arc > aa_outer {
                continue;
            }

            let cov = 1.0 - smoothstep(aa_inner, aa_outer, d_arc);
            if cov > 0.0 {
                self.composited_static[px.buf_idx as usize] =
                    composite_over(px.base_px, active_col, cov);
            }
        }

        self.cached_cpu_rpm = self.display_cpu_rpm;
        self.cached_gpu_rpm = self.display_gpu_rpm;
        self.cached_cooler_boost = cooler_boost;
        self.arc_cache_ready = true;
    }

    fn render_frame(&self) -> Image {
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(IMG_W, IMG_H);
        let pixels = buffer.make_mut_slice();
        pixels.copy_from_slice(&self.composited_static);

        let cpu_feather = blade_azimuthal_feather(self.display_cpu_rpm);
        let gpu_feather = blade_azimuthal_feather(self.display_gpu_rpm);

        for p in &self.fan_rings {
            let (angle, feather) = if p.is_cpu {
                (self.cpu_angle, cpu_feather)
            } else {
                (self.gpu_angle, gpu_feather)
            };
            let col = shade_ring_blade_pixel(p, angle, feather);
            pixels[p.buf_idx as usize] = col.to_pixel(255);
        }

        Image::from_rgba8(buffer)
    }
}

/// Generate a 640x260 opaque alabaster-pearl backdrop with soft warm golden-amber
/// and cool slate-blue atmospheric mists plus deterministic Bayer dithering.
/// The top strip (v <= 0.035) stays locked to pure #F3F2EE (AMBIENT_BASE) across the
/// full horizontal span so it meets Windows 11's solid #F3F2EE DWM titlebar seamlessly.
pub fn generate_editorial_ambient_bg() -> Image {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(AMBIENT_W, AMBIENT_H);
    let pixels = buffer.make_mut_slice();

    for y in 0..AMBIENT_H {
        let v = (y as f32 + 0.5) / AMBIENT_H as f32;
        let top_fade = smoothstep(0.035, 0.28, v);
        let dv_warm = (v - AMBIENT_WARM_CY) / AMBIENT_WARM_RY;
        let dv_cool = (v - AMBIENT_COOL_CY) / AMBIENT_COOL_RY;
        let bayer_row = (y as usize & 3) * 4;
        let row_base = y as usize * AMBIENT_W as usize;

        for x in 0..AMBIENT_W {
            let u = (x as f32 + 0.5) / AMBIENT_W as f32;
            let du_warm = (u - AMBIENT_WARM_CX) / AMBIENT_WARM_RX;
            let du_cool = (u - AMBIENT_COOL_CX) / AMBIENT_COOL_RX;

            let g_warm = (-(du_warm * du_warm + dv_warm * dv_warm)).exp();
            let g_cool = (-(du_cool * du_cool + dv_cool * dv_cool)).exp();

            let mut col =
                AMBIENT_BASE.lerp(AMBIENT_WARM, g_warm * AMBIENT_WARM_BLEND * top_fade);
            col = col.lerp(AMBIENT_COOL, g_cool * AMBIENT_COOL_BLEND * top_fade);

            let dither = ((BAYER_4X4[bayer_row + (x as usize & 3)] / 15.0) - 0.5)
                * (2.0 * AMBIENT_DITHER_AMP)
                * top_fade;
            pixels[row_base + x as usize] = col.offset(dither).to_pixel(255);
        }
    }

    Image::from_rgba8(buffer)
}

pub fn blade_azimuthal_feather(rpm: f32) -> f32 {
    let t = (rpm / BLADE_BLUR_REF_RPM).clamp(0.0, 1.0);
    BLADE_AA_FEATHER_MIN + (BLADE_AA_FEATHER_MAX - BLADE_AA_FEATHER_MIN) * t
}

fn rpm_to_visual_rad_per_sec(rpm: f32) -> f32 {
    let frac = (rpm / MAX_RPM_SCALE).clamp(0.0, 1.0);
    frac * ANIM_MAX_VISUAL_RAD_PER_SEC
}

fn build_fan_ring_pixel(
    buf_idx: u32,
    dx: f32,
    dy: f32,
    r: f32,
    sweep_sign: f32,
    is_cpu: bool,
) -> FanRingPixel {
    let theta = dy.atan2(dx);
    let rn = ((r - HUB_RADIUS) / ANIM_RADIAL_SPAN).clamp(0.0, 1.0);
    let sweep = sweep_sign * BLADE_SWEEP_RAD * rn.powf(BLADE_SWEEP_EXP);
    let ds_dr =
        sweep_sign * BLADE_SWEEP_RAD * BLADE_SWEEP_EXP * rn.max(0.002).powf(BLADE_SWEEP_EXP - 1.0)
            / ANIM_RADIAL_SPAN;
    let slope = r * ds_dr;
    let cos_slant = 1.0 / (1.0 + slope * slope).sqrt();
    let half_w = 12.6 + rn * 13.0;
    let tip_mask = 1.0 - smoothstep(BLADE_TIP_RADIUS - 0.9, BLADE_TIP_RADIUS + 0.6, r);
    let hub_edge_mask = 1.0 - smoothstep(HUB_RADIUS - 0.75, HUB_RADIUS + 0.75, r);
    let inv_r = 1.0 / r.max(1.0);
    let top_left_dot = -0.62 * (dx * inv_r) - 0.78 * (dy * inv_r);
    let diffuse_gain = 0.90 + 0.14 * top_left_dot;
    let cavity_bg = shade_cavity_dish(dx, dy, r);
    let hub_bg = shade_hub_surface(dx, dy, r);

    FanRingPixel {
        buf_idx,
        r,
        theta,
        sweep_sign,
        sweep,
        cos_slant,
        half_w,
        tip_mask,
        hub_edge_mask,
        cavity_bg,
        hub_bg,
        diffuse_gain,
        is_cpu,
    }
}

fn shade_ring_blade_pixel(p: &FanRingPixel, angle: f32, edge_feather: f32) -> Rgb {
    let mut col = p.cavity_bg;

    if p.tip_mask > 0.0 {
        let phi = (p.theta - angle - p.sweep).rem_euclid(ANIM_BLADE_PITCH);
        let d_ang = if phi > ANIM_BLADE_PITCH * 0.5 {
            phi - ANIM_BLADE_PITCH
        } else {
            phi
        };
        let d_perp = d_ang * p.r * p.cos_slant;
        let feather = edge_feather.clamp(BLADE_AA_FEATHER_MIN, BLADE_AA_FEATHER_MAX);
        let shadow_reach = 7.2 + (feather - BLADE_AA_FEATHER_MIN);

        // Soft cast shadow falling on the trailing side of each sculpted blade,
        // widening subtly with RPM azimuthal motion blur.
        let trail_dist = -d_perp * p.sweep_sign - p.half_w;
        if trail_dist > -feather && trail_dist < shadow_reach {
            let shadow_falloff = 1.0 - smoothstep(-feather, shadow_reach, trail_dist);
            col = col.lerp(COLOR_CAST_SHADOW, 0.55 * shadow_falloff * p.tip_mask);
        }

        let blade_cov =
            (1.0 - smoothstep(p.half_w - feather, p.half_w + feather, d_perp.abs())) * p.tip_mask;
        if blade_cov > 0.0 {
            let camber_t =
                ((d_perp * p.sweep_sign) / p.half_w.max(1.0) * 0.5 + 0.5).clamp(0.0, 1.0);
            let mut base = if camber_t < 0.5 {
                COLOR_BLADE_TRAIL.lerp(COLOR_BLADE_MID, camber_t * 2.0)
            } else {
                COLOR_BLADE_MID.lerp(COLOR_BLADE_LEAD, (camber_t - 0.5) * 2.0)
            };
            if camber_t > 0.80 {
                let spec_t = smoothstep(0.80, 1.0, camber_t);
                base = base.lerp(COLOR_SPEC_WHITE, 0.45 * spec_t);
            }
            let root_ao = if p.r < HUB_RADIUS + 6.0 {
                let ao_t = 1.0 - smoothstep(HUB_RADIUS, HUB_RADIUS + 6.0, p.r);
                1.0 - 0.12 * ao_t
            } else {
                1.0
            };
            let gain = p.diffuse_gain * root_ao;
            let blade_col = Rgb::new(base.r * gain, base.g * gain, base.b * gain);
            col = col.lerp(blade_col, blade_cov);
        }
    }

    if p.hub_edge_mask > 0.0 {
        col = col.lerp(p.hub_bg, p.hub_edge_mask);
    }

    col
}

fn shade_cavity_dish(dx: f32, dy: f32, r: f32) -> Rgb {
    let radial_t = ((r - HUB_RADIUS) / (CAVITY_RADIUS - HUB_RADIUS)).clamp(0.0, 1.0);
    let mut col = COLOR_CAVITY_INNER.lerp(COLOR_CAVITY_OUTER, radial_t * radial_t);
    let inv_r = 1.0 / r.max(1.0);
    // Recessed concave interior darkens toward the top-left wall facing away from key light.
    let top_left_dot = (-0.62 * (dx * inv_r) - 0.78 * (dy * inv_r)).clamp(-1.0, 1.0);
    col = col.offset(-12.0 * top_left_dot * (0.35 + 0.65 * radial_t));
    if r > CAVITY_RADIUS - 7.0 {
        let ao_t = smoothstep(CAVITY_RADIUS - 7.0, CAVITY_RADIUS, r);
        col = col.lerp(COLOR_CAVITY_AO, 0.55 * ao_t);
    }
    col
}

fn shade_hub_surface(dx: f32, dy: f32, r: f32) -> Rgb {
    let rn = (r / HUB_RADIUS).clamp(0.0, 1.0);
    let inv_r = 1.0 / r.max(1.0);
    let top_left = (0.5 + 0.5 * (-0.62 * (dx * inv_r) - 0.78 * (dy * inv_r))).clamp(0.0, 1.0);
    let dome_t = ((1.0 - top_left) * 0.68 + rn * 0.32).clamp(0.0, 1.0);
    let mut col = COLOR_HUB_HI.lerp(COLOR_HUB_LO, dome_t);

    let seam_in = HUB_RADIUS - HUB_RIM_W;
    let seam_cov = smoothstep(seam_in - 0.6, seam_in + 0.6, r);
    if seam_cov > 0.0 {
        col = col.lerp(COLOR_HUB_SEAM, seam_cov);
    }

    let d_ring = (r - HUB_RING_R).abs();
    let ring_cov = 1.0 - smoothstep(HUB_RING_HALF_W - 0.45, HUB_RING_HALF_W + 0.45, d_ring);
    if ring_cov > 0.0 {
        col = col.lerp(COLOR_HUB_RING, ring_cov * 0.85);
    }

    let d_inner_ring = (r - HUB_INNER_RING_R).abs();
    let inner_ring_cov =
        1.0 - smoothstep(HUB_RING_HALF_W - 0.45, HUB_RING_HALF_W + 0.45, d_inner_ring);
    if inner_ring_cov > 0.0 {
        col = col.lerp(COLOR_HUB_RING, inner_ring_cov * 0.75);
    }

    if r <= HUB_CAP_R + 0.85 {
        let cap_cov = 1.0 - smoothstep(HUB_CAP_R - 0.65, HUB_CAP_R + 0.65, r);
        if cap_cov > 0.0 {
            let cap_col = COLOR_HUB_CAP_LO.lerp(COLOR_HUB_CAP_HI, top_left);
            col = col.lerp(cap_col, cap_cov);
        }
    }

    if r <= HUB_CAP_R + 1.5 {
        let chamfer_d = (r - (HUB_CAP_R + 0.2)).abs();
        let chamfer_cov = 1.0 - smoothstep(0.25, 0.80, chamfer_d);
        if chamfer_cov > 0.0 {
            col = col.lerp(COLOR_HUB_CAP_CHAMFER, chamfer_cov);
        }
    }

    col
}

fn render_disc_and_hub(dx: f32, dy: f32, r: f32) -> Rgb {
    let inv_r = 1.0 / r.max(1.0);
    let dir_t = (0.5 + 0.5 * (0.62 * (dx * inv_r) + 0.78 * (dy * inv_r))).clamp(0.0, 1.0);
    let mut col = COLOR_RING_HI.lerp(COLOR_RING_LO, dir_t);

    let rim_inner = DISC_RADIUS - DISC_RIM_W;
    let rim_cov = smoothstep(rim_inner - 0.65, rim_inner + 0.65, r);
    if rim_cov > 0.0 {
        col = col.lerp(COLOR_DISC_RIM, rim_cov);
    }

    let bezel_outer = CAVITY_RADIUS + CAVITY_BEZEL_W;
    if r <= bezel_outer + 0.85 {
        let bezel_cov = 1.0 - smoothstep(bezel_outer - 0.65, bezel_outer + 0.65, r);
        let bezel_col = COLOR_CAVITY_BEZEL_HI.lerp(COLOR_CAVITY_BEZEL_LO, dir_t);
        col = col.lerp(bezel_col, bezel_cov);
    }

    if r <= CAVITY_RADIUS + 0.9 {
        let cav_cov = 1.0 - smoothstep(CAVITY_RADIUS - 0.75, CAVITY_RADIUS + 0.75, r);
        col = col.lerp(shade_cavity_dish(dx, dy, r), cav_cov);
    }

    if r <= HUB_RADIUS + 0.9 {
        let hub_cov = 1.0 - smoothstep(HUB_RADIUS - 0.75, HUB_RADIUS + 0.75, r);
        col = col.lerp(shade_hub_surface(dx, dy, r), hub_cov);
    }

    col
}

fn draw_flanking_ticks(buf: &mut [Rgba8Pixel], center_x: f32, start_deg: f32, dir_sign: f32) {
    let pad = 3i32;
    let step_deg = ARC_SPAN_DEG / (TICK_COUNT - 1) as f32;
    for idx in 0..TICK_COUNT {
        let is_major = idx % TICK_MAJOR_STRIDE == 0;
        let outer_r = if is_major {
            TICK_MAJOR_OUTER_R
        } else {
            TICK_MINOR_OUTER_R
        };
        let tick_col = if is_major {
            COLOR_TICK_MAJOR
        } else {
            COLOR_TICK_MINOR
        };
        let rad = (start_deg + dir_sign * step_deg * idx as f32) * (PI / 180.0);
        let cos_a = rad.cos();
        let sin_a = rad.sin();

        let ax = center_x + TICK_INNER_R * cos_a;
        let ay = FAN_CY + TICK_INNER_R * sin_a;
        let bx = center_x + outer_r * cos_a;
        let by = FAN_CY + outer_r * sin_a;

        let x0 = (ax.min(bx).floor() as i32 - pad).max(0);
        let x1 = (ax.max(bx).ceil() as i32 + pad).min(IMG_W as i32 - 1);
        let y0 = (ay.min(by).floor() as i32 - pad).max(0);
        let y1 = (ay.max(by).ceil() as i32 + pad).min(IMG_H as i32 - 1);

        let edge_in = TICK_HALF_W - ARC_AA_FEATHER;
        let edge_out = TICK_HALF_W + ARC_AA_FEATHER;
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            let row_base = y as usize * IMG_W as usize;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let d = sd_segment_sq(px, py, ax, ay, bx, by).sqrt();
                if d >= edge_out {
                    continue;
                }
                let cov = 1.0 - smoothstep(edge_in, edge_out, d);
                if cov > 0.001 {
                    let slot = &mut buf[row_base + x as usize];
                    *slot = composite_over(*slot, tick_col, cov);
                }
            }
        }
    }
}

fn composite_over(dst: Rgba8Pixel, src: Rgb, src_alpha: f32) -> Rgba8Pixel {
    let sa = src_alpha.clamp(0.0, 1.0);
    if sa <= 0.0005 {
        return dst;
    }
    let da = f32::from(dst.a) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0005 {
        return Rgba8Pixel {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
    }
    let inv_out = 1.0 / out_a;
    let r = (src.r * sa + f32::from(dst.r) * da * (1.0 - sa)) * inv_out;
    let g = (src.g * sa + f32::from(dst.g) * da * (1.0 - sa)) * inv_out;
    let b = (src.b * sa + f32::from(dst.b) * da * (1.0 - sa)) * inv_out;
    Rgba8Pixel {
        r: r.clamp(0.0, 255.0).round() as u8,
        g: g.clamp(0.0, 255.0).round() as u8,
        b: b.clamp(0.0, 255.0).round() as u8,
        a: (out_a * 255.0).clamp(0.0, 255.0).round() as u8,
    }
}

fn left_arc_rel_deg(dx: f32, dy: f32) -> f32 {
    let mut deg = dy.atan2(dx) * (180.0 / PI);
    if deg < 0.0 {
        deg += 360.0;
    }
    (deg - ARC_LEFT_START_DEG).rem_euclid(360.0)
}

fn right_arc_rel_deg(dx: f32, dy: f32) -> f32 {
    let deg_signed = dy.atan2(dx) * (180.0 / PI);
    (ARC_RIGHT_START_DEG - deg_signed).rem_euclid(360.0)
}

/// Generate a 1.5x retina (1020x450) minimalist floating dual-fan image using the
/// exact same `DualFanAnimator` pipeline at zero rotation.
#[cfg(test)]
pub fn generate_dual_fan_image(cpu_rpm: u32, gpu_rpm: u32, cooler_boost: bool) -> Image {
    let mut animator = DualFanAnimator::new();
    animator.reset_to_static(cpu_rpm, gpu_rpm, cooler_boost)
}

/// Generate a 2x-DPI (1240x280) transparent live temperature history chart
/// tuned for the `#0D0E10` obsidian deck with Catmull-Rom anti-aliased 4.3px
/// lines (unbroken 2.15px on screen), gentle downward translucent under-glows,
/// and a quiet dashed 85°C threshold hairline.
/// Live endpoint dots are rendered as 1:1 vector circles in Slint (`OverviewView`)
/// so they stay circular under `image-fit: fill`. GPU renders beneath CPU.
pub fn generate_history_chart_image(
    cpu_history: &[u8],
    gpu_history: &[u8],
    min_temp: f32,
    max_temp: f32,
) -> Image {
    generate_history_chart_image_timed(cpu_history, gpu_history, None, min_temp, max_temp)
}

/// Time-axis-accurate variant of `generate_history_chart_image`.
/// When `x_fractions` (`0.0..=1.0` across `-window .. Şimdi`) is supplied, partial
/// startup histories plot strictly across their true elapsed slice on the right
/// (e.g. `12s` of data in a `60s` window spans `[0.80 * HIST_RIGHT_X .. HIST_RIGHT_X]`)
/// with a quiet `#FFFFFF06` pre-data wash and dashed lead-in guides on the uncollected left.
pub fn generate_history_chart_image_timed(
    cpu_history: &[u8],
    gpu_history: &[u8],
    x_fractions: Option<&[f32]>,
    min_temp: f32,
    max_temp: f32,
) -> Image {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(HIST_W, HIST_H);
    if cpu_history.is_empty() && gpu_history.is_empty() {
        return Image::from_rgba8(buffer);
    }

    let span = (max_temp - min_temp).max(1.0);
    let cpu_xs = resolve_history_xs(cpu_history.len(), x_fractions);
    let gpu_xs = resolve_history_xs(gpu_history.len(), x_fractions);

    let gpu_curve = (gpu_history.len() >= 2)
        .then(|| sample_history_curve_at_xs(gpu_history, &gpu_xs, min_temp, span));
    let cpu_curve = (cpu_history.len() >= 2)
        .then(|| sample_history_curve_at_xs(cpu_history, &cpu_xs, min_temp, span));

    let pixels = buffer.make_mut_slice();

    // Subtle #FFFFFF06 wash + dashed lead-in on the uncollected left portion of the time window.
    if x_fractions.is_some() {
        let lead_x = cpu_curve
            .as_ref()
            .and_then(|c| c.first().map(|p| p.0))
            .or_else(|| gpu_curve.as_ref().and_then(|c| c.first().map(|p| p.0)))
            .unwrap_or(HIST_RIGHT_X);

        if lead_x > 10.0 {
            draw_uncollected_region(pixels, lead_x);
            let guide_x_end = (lead_x - 10.0).max(0.0) as u32;
            if guide_x_end >= 12 {
                if let Some(first_gpu) = gpu_curve.as_ref().and_then(|c| c.first()) {
                    draw_dashed_horizontal_line(
                        pixels,
                        &DashedLine {
                            y: first_gpu.1,
                            x_end: guide_x_end,
                            period: HIST_DASH_PERIOD,
                            dash_on: HIST_DASH_ON,
                            color: HIST_GPU_COLOR,
                            alpha: HIST_LEADIN_GUIDE_ALPHA,
                        },
                    );
                }
                if let Some(first_cpu) = cpu_curve.as_ref().and_then(|c| c.first()) {
                    draw_dashed_horizontal_line(
                        pixels,
                        &DashedLine {
                            y: first_cpu.1,
                            x_end: guide_x_end,
                            period: HIST_DASH_PERIOD,
                            dash_on: HIST_DASH_ON,
                            color: HIST_CPU_COLOR,
                            alpha: HIST_LEADIN_GUIDE_ALPHA,
                        },
                    );
                }
            }
        }
    }

    if HIST_DANGER_TEMP > min_temp && HIST_DANGER_TEMP < max_temp {
        let y_danger = history_temp_f32_y(HIST_DANGER_TEMP, min_temp, span);
        draw_dashed_horizontal_line(
            pixels,
            &DashedLine {
                y: y_danger,
                x_end: HIST_W,
                period: HIST_DANGER_DASH_PERIOD,
                dash_on: HIST_DANGER_DASH_ON,
                color: HIST_DANGER_COLOR,
                alpha: HIST_DANGER_LINE_ALPHA,
            },
        );
    }

    if gpu_curve.is_some() || cpu_curve.is_some() {
        let mut dist_sq_buf = vec![f32::INFINITY; (HIST_W * HIST_H) as usize];
        if let Some(ref curve) = gpu_curve {
            draw_history_under_glow(pixels, curve, HIST_GPU_COLOR);
            draw_history_stroke(pixels, &mut dist_sq_buf, curve, HIST_GPU_COLOR);
        }
        if let Some(ref curve) = cpu_curve {
            draw_history_under_glow(pixels, curve, HIST_CPU_COLOR);
            draw_history_stroke(pixels, &mut dist_sq_buf, curve, HIST_CPU_COLOR);
        }
    }

    let guide_end = (HIST_RIGHT_X - HIST_DASH_END_GAP).max(0.0) as u32;
    if gpu_history.len() == 1 {
        let y = history_temp_y(gpu_history[0], min_temp, span)
            .clamp(HIST_STROKE_MIN_Y, HIST_STROKE_MAX_Y);
        draw_dashed_horizontal_line(
            pixels,
            &DashedLine {
                y,
                x_end: guide_end,
                period: HIST_DASH_PERIOD,
                dash_on: HIST_DASH_ON,
                color: HIST_GPU_COLOR,
                alpha: HIST_DASH_ALPHA,
            },
        );
    }
    if cpu_history.len() == 1 {
        let y = history_temp_y(cpu_history[0], min_temp, span)
            .clamp(HIST_STROKE_MIN_Y, HIST_STROKE_MAX_Y);
        draw_dashed_horizontal_line(
            pixels,
            &DashedLine {
                y,
                x_end: guide_end,
                period: HIST_DASH_PERIOD,
                dash_on: HIST_DASH_ON,
                color: HIST_CPU_COLOR,
                alpha: HIST_DASH_ALPHA,
            },
        );
    }

    Image::from_rgba8(buffer)
}

fn resolve_history_xs(len: usize, x_fractions: Option<&[f32]>) -> Vec<f32> {
    if len == 0 {
        return Vec::new();
    }
    if len == 1 {
        return vec![HIST_RIGHT_X];
    }

    if let Some(fracs) = x_fractions {
        if fracs.len() == len {
            let mut xs: Vec<f32> = fracs
                .iter()
                .map(|&f| f.clamp(0.0, 1.0) * HIST_RIGHT_X)
                .collect();
            // Guarantee strictly non-decreasing X coordinates even under sub-millisecond bursts.
            xs[len - 1] = xs[len - 1].clamp(0.0, HIST_RIGHT_X);
            for i in (0..len - 1).rev() {
                let ceiling = (xs[i + 1] - 0.05).max(0.0);
                if xs[i] > ceiling {
                    xs[i] = ceiling;
                }
            }
            for i in 1..len {
                if xs[i] <= xs[i - 1] {
                    xs[i] = (xs[i - 1] + 0.05).min(HIST_RIGHT_X);
                }
            }
            return xs;
        }
    }

    let step = HIST_RIGHT_X / ((len - 1) as f32);
    (0..len).map(|idx| step * (idx as f32)).collect()
}

fn draw_uncollected_region(pixels: &mut [Rgba8Pixel], x_boundary: f32) {
    let x_end = (x_boundary.floor() as i32).clamp(0, HIST_W as i32);
    for y in 0..(HIST_H as i32) {
        for x in 0..x_end {
            blend_pixel(pixels, x, y, HIST_UNCOLLECTED_COLOR, HIST_UNCOLLECTED_ALPHA);
        }
    }
    let divider_x = x_boundary.round() as i32;
    if divider_x > 2 && divider_x < HIST_W as i32 {
        for y in 0..(HIST_H as i32) {
            if ((y as u32) % 14) < 7 {
                blend_pixel(
                    pixels,
                    divider_x,
                    y,
                    HIST_UNCOLLECTED_COLOR,
                    HIST_LEADIN_DIVIDER_ALPHA,
                );
            }
        }
    }
}

fn history_temp_f32_y(temp: f32, min_temp: f32, span: f32) -> f32 {
    let norm = ((temp - min_temp) / span).clamp(0.0, 1.0);
    (1.0 - norm) * (HIST_H as f32)
}

fn history_temp_y(temp: u8, min_temp: f32, span: f32) -> f32 {
    history_temp_f32_y(f32::from(temp), min_temp, span)
}

fn sample_history_curve_at_xs(
    values: &[u8],
    xs: &[f32],
    min_temp: f32,
    span: f32,
) -> Vec<(f32, f32)> {
    let n = values.len();
    if n < 2 || xs.len() != n {
        return Vec::new();
    }

    let raw: Vec<(f32, f32)> = values
        .iter()
        .enumerate()
        .map(|(idx, &temp)| (xs[idx], history_temp_y(temp, min_temp, span)))
        .collect();

    let mut out = Vec::with_capacity((n - 1) * HIST_SUBDIVISIONS + 1);
    if n == 2 {
        let p0 = raw[0];
        let p1 = raw[1];
        for s in 0..HIST_SUBDIVISIONS {
            let t = s as f32 / HIST_SUBDIVISIONS as f32;
            let x = p0.0 + (p1.0 - p0.0) * t;
            let y = (p0.1 + (p1.1 - p0.1) * t).clamp(HIST_STROKE_MIN_Y, HIST_STROKE_MAX_Y);
            out.push((x, y));
        }
    } else {
        for i in 0..(n - 1) {
            let p0 = raw[i.saturating_sub(1)];
            let p1 = raw[i];
            let p2 = raw[i + 1];
            let p3 = raw[(i + 2).min(n - 1)];
            for s in 0..HIST_SUBDIVISIONS {
                let t = s as f32 / HIST_SUBDIVISIONS as f32;
                let t2 = t * t;
                let t3 = t2 * t;
                let x = p1.0 + (p2.0 - p1.0) * t;
                let y = 0.5
                    * ((2.0 * p1.1)
                        + (-p0.1 + p2.1) * t
                        + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
                        + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3);
                out.push((
                    x.clamp(p1.0, p2.0),
                    y.clamp(HIST_STROKE_MIN_Y, HIST_STROKE_MAX_Y),
                ));
            }
        }
    }

    let last = raw[n - 1];
    out.push((last.0, last.1.clamp(HIST_STROKE_MIN_Y, HIST_STROKE_MAX_Y)));
    out
}

fn draw_history_stroke(
    pixels: &mut [Rgba8Pixel],
    dist_sq_buf: &mut [f32],
    curve: &[(f32, f32)],
    stroke_col: Rgb,
) {
    if curve.len() < 2 {
        return;
    }

    dist_sq_buf.fill(f32::INFINITY);
    let max_r = HIST_CORE_HALF_W + HIST_STROKE_AA_FEATHER + 0.5;
    let max_r_sq = max_r * max_r;
    let pad = max_r.ceil() as i32;

    let mut dirty_x0 = HIST_W as i32;
    let mut dirty_x1 = -1i32;
    let mut dirty_y0 = HIST_H as i32;
    let mut dirty_y1 = -1i32;

    for pair in curve.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let x0 = (a.0.min(b.0).floor() as i32 - pad).max(0);
        let x1 = (a.0.max(b.0).ceil() as i32 + pad).min(HIST_W as i32 - 1);
        let y0 = (a.1.min(b.1).floor() as i32 - pad).max(0);
        let y1 = (a.1.max(b.1).ceil() as i32 + pad).min(HIST_H as i32 - 1);
        if x0 > x1 || y0 > y1 {
            continue;
        }
        dirty_x0 = dirty_x0.min(x0);
        dirty_x1 = dirty_x1.max(x1);
        dirty_y0 = dirty_y0.min(y0);
        dirty_y1 = dirty_y1.max(y1);

        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            let row_base = y as usize * HIST_W as usize;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let d_sq = sd_segment_sq(px, py, a.0, a.1, b.0, b.1);
                let slot = &mut dist_sq_buf[row_base + x as usize];
                if d_sq < *slot {
                    *slot = d_sq;
                }
            }
        }
    }

    if dirty_x0 > dirty_x1 || dirty_y0 > dirty_y1 {
        return;
    }

    let edge_in = HIST_CORE_HALF_W - HIST_STROKE_AA_FEATHER;
    let edge_out = HIST_CORE_HALF_W + HIST_STROKE_AA_FEATHER;
    for y in dirty_y0..=dirty_y1 {
        let row_base = y as usize * HIST_W as usize;
        for x in dirty_x0..=dirty_x1 {
            let d_sq = dist_sq_buf[row_base + x as usize];
            if d_sq > max_r_sq {
                continue;
            }
            let d = d_sq.sqrt();
            let core_cov = 1.0 - smoothstep(edge_in, edge_out, d);
            if core_cov > 0.001 {
                blend_pixel(pixels, x, y, stroke_col, core_cov);
            }
        }
    }
}

fn draw_history_under_glow(pixels: &mut [Rgba8Pixel], curve: &[(f32, f32)], stroke_col: Rgb) {
    if curve.len() < 2 {
        return;
    }
    let max_x = curve[curve.len() - 1].0.min(HIST_RIGHT_X);
    let x_start = curve[0].0.floor().max(0.0) as i32;
    let x_end = max_x.floor().min((HIST_W - 1) as f32) as i32;
    if x_start > x_end {
        return;
    }

    let glow_px = HIST_UNDER_GLOW_HEIGHT.ceil() as i32;
    let mut seg = 0usize;
    for x in x_start..=x_end {
        let px = x as f32 + 0.5;
        if px > max_x {
            break;
        }
        while seg + 2 < curve.len() && curve[seg + 1].0 < px {
            seg += 1;
        }
        let a = curve[seg];
        let b = curve[seg + 1];
        let dx = b.0 - a.0;
        let t = if dx > 0.0001 {
            ((px - a.0) / dx).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let curve_y = a.1 + (b.1 - a.1) * t;
        let y_start = curve_y.floor().max(0.0) as i32;
        let y_end = (y_start + glow_px).min(HIST_H as i32 - 1);
        for y in y_start..=y_end {
            let dy = (y as f32 + 0.5) - curve_y;
            if dy < 0.0 || dy >= HIST_UNDER_GLOW_HEIGHT {
                continue;
            }
            let falloff = 1.0 - dy / HIST_UNDER_GLOW_HEIGHT;
            let alpha = HIST_UNDER_GLOW_ALPHA * falloff * falloff;
            blend_pixel(pixels, x, y, stroke_col, alpha);
        }
    }
}

fn draw_dashed_horizontal_line(pixels: &mut [Rgba8Pixel], line: &DashedLine) {
    let x_end = line.x_end.min(HIST_W);
    let y0 = (line.y - 2.0).floor().max(0.0) as i32;
    let y1 = ((line.y + 2.0).ceil() as i32).min(HIST_H as i32 - 1);
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        let v_cov = 1.0 - smoothstep(0.65, 1.55, (py - line.y).abs());
        if v_cov <= 0.001 {
            continue;
        }
        for x in 0..x_end {
            if (x % line.period) < line.dash_on {
                blend_pixel(pixels, x as i32, y, line.color, line.alpha * v_cov);
            }
        }
    }
}

fn blend_pixel(buf: &mut [Rgba8Pixel], x: i32, y: i32, col: Rgb, alpha: f32) {
    if x < 0 || y < 0 || x >= HIST_W as i32 || y >= HIST_H as i32 {
        return;
    }
    let idx = (y as u32 * HIST_W + x as u32) as usize;
    buf[idx] = composite_over(buf[idx], col, alpha);
}

fn arc_endpoint(deg: f32) -> (f32, f32) {
    let rad = deg * (PI / 180.0);
    (ARC_RADIUS * rad.cos(), ARC_RADIUS * rad.sin())
}

fn sd_arc_segment_rel(
    dx: f32,
    dy: f32,
    r: f32,
    rel_deg: f32,
    span_deg: f32,
    start_cap: (f32, f32),
    end_cap: (f32, f32),
) -> f32 {
    if span_deg <= 0.001 {
        return f32::INFINITY;
    }
    if rel_deg <= span_deg {
        (r - ARC_RADIUS).abs()
    } else {
        let d_start = ((dx - start_cap.0).powi(2) + (dy - start_cap.1).powi(2)).sqrt();
        let d_end = ((dx - end_cap.0).powi(2) + (dy - end_cap.1).powi(2)).sqrt();
        d_start.min(d_end)
    }
}

fn sd_segment_sq(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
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
    dx * dx + dy * dy
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() < 0.0001 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_arc_ink(p: Rgba8Pixel) -> bool {
        p.a > 200 && p.r < 40 && p.g < 42 && p.b < 46
    }

    fn is_vermilion(p: Rgba8Pixel) -> bool {
        p.a > 200 && p.r > 180 && p.g < 105 && p.b < 95 && u16::from(p.r) > u16::from(p.g) + 95
    }

    const TEST_LEFT_ARC_MAX_X: u32 = 213;
    const TEST_RIGHT_ARC_MIN_X: u32 = 807;

    fn count_flanking_ink_pixels(buf: &SharedPixelBuffer<Rgba8Pixel>, is_left: bool) -> usize {
        let slice = buf.as_slice();
        let (x_start, x_end) = if is_left {
            (0, TEST_LEFT_ARC_MAX_X)
        } else {
            (TEST_RIGHT_ARC_MIN_X, IMG_W)
        };
        let mut count = 0usize;
        for y in 0..IMG_H {
            for x in x_start..x_end {
                if is_arc_ink(slice[(y * IMG_W + x) as usize]) {
                    count += 1;
                }
            }
        }
        count
    }

    fn count_vermilion_pixels(buf: &SharedPixelBuffer<Rgba8Pixel>) -> usize {
        buf.as_slice().iter().copied().filter(|&p| is_vermilion(p)).count()
    }

    #[test]
    fn dual_fan_image_has_expected_dimensions_and_transparent_perimeter() {
        let img = generate_dual_fan_image(3000, 2000, false);
        let size = img.size();
        assert_eq!((size.width, size.height), (IMG_W, IMG_H));

        let buf = img.to_rgba8().expect("rgba8 buffer");
        let slice = buf.as_slice();
        for x in 0..IMG_W {
            assert_eq!(slice[x as usize].a, 0, "top perimeter pixel x={x}");
            assert_eq!(
                slice[((IMG_H - 1) * IMG_W + x) as usize].a,
                0,
                "bottom perimeter pixel x={x}"
            );
        }
        for y in 0..IMG_H {
            assert_eq!(slice[(y * IMG_W) as usize].a, 0, "left perimeter pixel y={y}");
            assert_eq!(
                slice[(y * IMG_W + IMG_W - 1) as usize].a,
                0,
                "right perimeter pixel y={y}"
            );
        }

        let left_hub = slice[(FAN_CY as u32 * IMG_W + LEFT_CX as u32) as usize];
        let right_hub = slice[(FAN_CY as u32 * IMG_W + RIGHT_CX as u32) as usize];
        assert_eq!(left_hub.a, 255);
        assert_eq!(right_hub.a, 255);
    }

    #[test]
    fn dual_fan_image_draws_flanking_ink_arcs_proportional_to_rpm() {
        let idle = generate_dual_fan_image(0, 0, false)
            .to_rgba8()
            .expect("idle rgba8 buffer");
        let active = generate_dual_fan_image(4280, 2720, false)
            .to_rgba8()
            .expect("active rgba8 buffer");

        let idle_left = count_flanking_ink_pixels(&idle, true);
        let idle_right = count_flanking_ink_pixels(&idle, false);
        let active_left = count_flanking_ink_pixels(&active, true);
        let active_right = count_flanking_ink_pixels(&active, false);

        assert_eq!(idle_left, 0);
        assert_eq!(idle_right, 0);
        assert!(
            active_left > active_right && active_right > 0,
            "expected proportional flanking ink arcs: left={active_left}, right={active_right}"
        );
        assert!(
            active_left > 580 && active_left < 1250,
            "expected crisp 4.5px left ink arc, got {active_left}"
        );
        assert!(
            active_right > 360 && active_right < 900,
            "expected crisp 4.5px right ink arc, got {active_right}"
        );
    }

    #[test]
    fn dual_fan_blade_to_cavity_contrast_exceeds_minimum() {
        let buf = generate_dual_fan_image(3000, 3000, false)
            .to_rgba8()
            .expect("fan rgba8 buffer");
        let slice = buf.as_slice();
        let mut lumas = Vec::new();
        let r_min = HUB_RADIUS + 18.0;
        let r_max = BLADE_TIP_RADIUS - 18.0;
        for y in 0..IMG_H {
            let py = y as f32 + 0.5;
            for x in 0..IMG_W {
                let px = x as f32 + 0.5;
                let r = ((px - LEFT_CX).powi(2) + (py - FAN_CY).powi(2)).sqrt();
                if (r_min..=r_max).contains(&r) {
                    let p = slice[(y * IMG_W + x) as usize];
                    if p.a == 255 {
                        let luma = 0.2126 * f32::from(p.r)
                            + 0.7152 * f32::from(p.g)
                            + 0.0722 * f32::from(p.b);
                        lumas.push(luma);
                    }
                }
            }
        }
        assert!(lumas.len() > 1000, "expected dense mid-blade sample ring");
        lumas.sort_by(|a, b| a.total_cmp(b));
        let p10 = lumas[lumas.len() / 10];
        let p90 = lumas[(lumas.len() * 9) / 10];
        let contrast = p90 - p10;
        assert!(
            contrast >= 60.0,
            "expected blade-to-cavity luminance contrast >= 60, got {contrast:.1} (p10={p10:.1}, p90={p90:.1})"
        );
    }

    #[test]
    fn dual_fan_cooler_boost_switches_arcs_to_vermilion_without_bleed() {
        let mut animator = DualFanAnimator::new();
        let normal = animator
            .reset_to_static(5200, 5200, false)
            .to_rgba8()
            .expect("normal frame");
        let boost = animator
            .reset_to_static(5200, 5200, true)
            .to_rgba8()
            .expect("boost frame");

        let vermilion = count_vermilion_pixels(&boost);
        assert!(
            vermilion > 1400,
            "expected crisp vermilion boost arcs, got {vermilion}"
        );
        assert_eq!(count_flanking_ink_pixels(&boost, true), 0);
        assert_eq!(count_flanking_ink_pixels(&boost, false), 0);

        let outer_limit = ARC_RADIUS + ARC_ACTIVE_HALF_W + 2.0;
        let inner_limit = ARC_RADIUS - ARC_ACTIVE_HALF_W - 2.0;
        let normal_px = normal.as_slice();
        let boost_px = boost.as_slice();
        for y in 0..IMG_H {
            let py = y as f32 + 0.5;
            for x in 0..IMG_W {
                let px = x as f32 + 0.5;
                let dl = ((px - LEFT_CX).powi(2) + (py - FAN_CY).powi(2)).sqrt();
                let dr = ((px - RIGHT_CX).powi(2) + (py - FAN_CY).powi(2)).sqrt();
                let on_left_arc = x < TEST_LEFT_ARC_MAX_X && dl >= inner_limit && dl <= outer_limit;
                let on_right_arc = x > TEST_RIGHT_ARC_MIN_X && dr >= inner_limit && dr <= outer_limit;
                if !on_left_arc && !on_right_arc {
                    let idx = (y * IMG_W + x) as usize;
                    assert_eq!(normal_px[idx], boost_px[idx]);
                }
            }
        }
    }

    #[test]
    fn editorial_ambient_bg_matches_dimensions_and_mists() {
        let img = generate_editorial_ambient_bg();
        assert_eq!((img.size().width, img.size().height), (AMBIENT_W, AMBIENT_H));
        let buf = img.to_rgba8().expect("ambient rgba8 buffer");
        let slice = buf.as_slice();
        assert!(slice.iter().all(|p| p.a == 255));

        let warm_x = (AMBIENT_WARM_CX * AMBIENT_W as f32) as u32;
        let warm_y = (AMBIENT_WARM_CY * AMBIENT_H as f32) as u32;
        let warm_px = slice[(warm_y * AMBIENT_W + warm_x) as usize];
        assert!(
            u16::from(warm_px.r) > u16::from(warm_px.b) + 25,
            "expected warm golden-amber mist at (0.56, 0.52), got {:?}",
            (warm_px.r, warm_px.g, warm_px.b)
        );

        let cool_x = (AMBIENT_COOL_CX * AMBIENT_W as f32) as u32;
        let cool_y = (AMBIENT_COOL_CY * AMBIENT_H as f32) as u32;
        let cool_px = slice[(cool_y * AMBIENT_W + cool_x) as usize];
        assert!(
            cool_px.b > cool_px.r,
            "expected cool slate-blue mist at (0.84, 0.40), got {:?}",
            (cool_px.r, cool_px.g, cool_px.b)
        );

        // Top row (y == 0) must match Windows 11 DWM #F3F2EE caption byte-for-byte across all X.
        let expected_top = AMBIENT_BASE.to_pixel(255);
        for x in 0..AMBIENT_W {
            assert_eq!(
                slice[x as usize], expected_top,
                "top row pixel x={x} must match solid #F3F2EE titlebar without seam"
            );
        }

        let tl_x = (0.08 * AMBIENT_W as f32) as u32;
        let tl_y = (0.08 * AMBIENT_H as f32) as u32;
        let tl_px = slice[(tl_y * AMBIENT_W + tl_x) as usize];
        let max_delta = tl_px
            .r
            .abs_diff(AMBIENT_BASE.r as u8)
            .max(tl_px.g.abs_diff(AMBIENT_BASE.g as u8))
            .max(tl_px.b.abs_diff(AMBIENT_BASE.b as u8));
        assert!(
            max_delta <= 6,
            "expected pure pearl #F3F2EE near top-left (0.08, 0.08), got {:?} (delta={max_delta})",
            (tl_px.r, tl_px.g, tl_px.b)
        );
    }

    #[test]
    fn history_chart_image_handles_empty_single_and_multi() {
        let empty = generate_history_chart_image(&[], &[], 25.0, 100.0);
        assert_eq!((empty.size().width, empty.size().height), (HIST_W, HIST_H));
        let empty_buf = empty.to_rgba8().expect("empty rgba8 buffer");
        assert!(empty_buf.as_slice().iter().all(|p| p.a == 0));

        let single = generate_history_chart_image(&[68], &[48], 25.0, 100.0);
        assert_eq!(
            (single.size().width, single.size().height),
            (HIST_W, HIST_H)
        );
        let single_buf = single.to_rgba8().expect("single rgba8 buffer");
        let single_slice = single_buf.as_slice();
        let single_nonzero = single_slice.iter().filter(|p| p.a > 0).count();
        let single_cpu = single_slice
            .iter()
            .filter(|p| {
                p.a >= 30 && p.b >= 210 && p.g >= 185 && p.r <= 155 && u16::from(p.b) > u16::from(p.r) + 75
            })
            .count();
        let single_gpu = single_slice
            .iter()
            .filter(|p| {
                p.a >= 30 && p.r >= 210 && p.g >= 145 && p.b <= 90 && u16::from(p.r) > u16::from(p.b) + 130
            })
            .count();
        assert!(
            single_cpu > 500,
            "expected #8CC8E2 CPU dashed guide, got {single_cpu}"
        );
        assert!(
            single_gpu > 500,
            "expected #E29E4B GPU dashed guide, got {single_gpu}"
        );
        assert!(
            (0..HIST_W).all(|x| single_slice[(20 * HIST_W + x) as usize].a == 0),
            "expected no red danger band wash above 85C hairline"
        );

        let multi = generate_history_chart_image(&[42, 58, 72, 69], &[38, 46, 54, 51], 25.0, 100.0);
        assert_eq!((multi.size().width, multi.size().height), (HIST_W, HIST_H));
        let multi_buf = multi.to_rgba8().expect("multi rgba8 buffer");
        let multi_slice = multi_buf.as_slice();
        let multi_nonzero = multi_slice.iter().filter(|p| p.a > 0).count();
        let multi_cpu = multi_slice
            .iter()
            .filter(|p| {
                p.a > 120 && p.b >= 210 && p.g >= 185 && p.r <= 155 && u16::from(p.b) > u16::from(p.r) + 75
            })
            .count();
        let multi_gpu = multi_slice
            .iter()
            .filter(|p| {
                p.a > 120 && p.r >= 210 && p.g >= 145 && p.b <= 90 && u16::from(p.r) > u16::from(p.b) + 130
            })
            .count();
        assert!(
            multi_cpu > 3500,
            "expected crisp 4.3px #8CC8E2 CPU curve, got {multi_cpu}"
        );
        assert!(
            multi_gpu > 3500,
            "expected crisp 4.3px #E29E4B GPU curve, got {multi_gpu}"
        );
        assert!(
            single_nonzero < multi_nonzero,
            "cold-start density ({single_nonzero}) should be lower than multi-sample ({multi_nonzero})"
        );
        assert!(
            (0..HIST_W).all(|x| multi_slice[(20 * HIST_W + x) as usize].a == 0),
            "expected no red danger band wash above 85C hairline"
        );
        assert!(
            (0..HIST_W).all(|x| multi_slice[(278 * HIST_W + x) as usize].a == 0),
            "expected no vertical area fill curtain below under-glow"
        );
        assert!(
            (120..HIST_H).all(|y| (1215..HIST_W).all(|x| multi_slice[(y * HIST_W + x) as usize].a == 0)),
            "expected curve stroke and under-glow not to exceed HIST_RIGHT_X"
        );
    }

    #[test]
    fn history_chart_has_continuous_unbroken_stroke_across_columns() {
        let chart = generate_history_chart_image(
            &[42, 58, 72, 69, 64, 78],
            &[38, 46, 54, 51, 49, 55],
            25.0,
            100.0,
        );
        assert_eq!((chart.size().width, chart.size().height), (HIST_W, HIST_H));
        let buf = chart.to_rgba8().expect("history chart rgba8 buffer");
        let slice = buf.as_slice();

        for x in 10..=1200 {
            let has_cpu = (0..HIST_H).any(|y| {
                let p = slice[(y * HIST_W + x) as usize];
                p.a >= 240
                    && p.b >= 210
                    && p.g >= 185
                    && p.r <= 155
                    && u16::from(p.b) > u16::from(p.r) + 75
            });
            let has_gpu = (0..HIST_H).any(|y| {
                let p = slice[(y * HIST_W + x) as usize];
                p.a >= 240
                    && p.r >= 210
                    && p.g >= 145
                    && p.b <= 90
                    && u16::from(p.r) > u16::from(p.b) + 130
            });
            assert!(has_cpu, "missing opaque CPU stroke pixel in column x={x}");
            assert!(has_gpu, "missing opaque GPU stroke pixel in column x={x}");
        }
    }

    #[test]
    fn dual_fan_animator_preserves_dimensions_corners_and_hub_opacity() {
        let mut animator = DualFanAnimator::new();
        let img = animator.reset_to_static(3400, 2600, false);
        assert_eq!((img.size().width, img.size().height), (IMG_W, IMG_H));

        let buf = img.to_rgba8().expect("animator rgba8 buffer");
        let slice = buf.as_slice();
        let corners = [
            0usize,
            (IMG_W - 1) as usize,
            ((IMG_H - 1) * IMG_W) as usize,
            (IMG_H * IMG_W - 1) as usize,
        ];
        for idx in corners {
            assert_eq!(slice[idx].a, 0);
        }

        let left_hub = slice[(FAN_CY as u32 * IMG_W + LEFT_CX as u32) as usize];
        let right_hub = slice[(FAN_CY as u32 * IMG_W + RIGHT_CX as u32) as usize];
        assert_eq!(left_hub.a, 255);
        assert_eq!(right_hub.a, 255);
    }

    #[test]
    fn dual_fan_animator_steps_blades_and_keeps_hub_and_idle_static() {
        let mut animator = DualFanAnimator::new();
        let idle_a = animator
            .reset_to_static(0, 0, false)
            .to_rgba8()
            .expect("idle a");
        let idle_b = animator
            .step_frame(0.08, 0, 0, false)
            .to_rgba8()
            .expect("idle b");
        assert_eq!(idle_a.as_slice(), idle_b.as_slice());

        let base = animator
            .reset_to_static(3600, 2800, false)
            .to_rgba8()
            .expect("base frame");
        let stepped = animator
            .step_frame(0.08, 3600, 2800, false)
            .to_rgba8()
            .expect("stepped frame");

        let base_px = base.as_slice();
        let step_px = stepped.as_slice();
        let mut changed_blades = 0usize;

        for y in 0..IMG_H {
            let py = y as f32 + 0.5;
            for x in 0..IMG_W {
                let px = x as f32 + 0.5;
                let idx = (y * IMG_W + x) as usize;
                let dl = ((px - LEFT_CX).powi(2) + (py - FAN_CY).powi(2)).sqrt();
                let dr = ((px - RIGHT_CX).powi(2) + (py - FAN_CY).powi(2)).sqrt();
                let r_min = dl.min(dr);

                if r_min < HUB_RADIUS - 2.0 {
                    assert_eq!(step_px[idx].a, 255);
                    assert_eq!(step_px[idx], base_px[idx]);
                } else if (HUB_RADIUS + 4.5..=BLADE_TIP_RADIUS - 3.5).contains(&r_min)
                    && step_px[idx] != base_px[idx]
                {
                    changed_blades += 1;
                }
            }
        }

        assert!(
            changed_blades > 2200,
            "expected spinning blades to shift >2200 pixels, got {changed_blades}"
        );
    }

    #[test]
    fn blade_azimuthal_feather_scales_from_075_to_185_with_rpm() {
        assert!((blade_azimuthal_feather(0.0) - 0.75).abs() < 0.0001);
        assert!((blade_azimuthal_feather(3000.0) - 1.30).abs() < 0.0001);
        assert!((blade_azimuthal_feather(6000.0) - 1.85).abs() < 0.0001);
        assert!((blade_azimuthal_feather(6800.0) - 1.85).abs() < 0.0001);
    }

    #[test]
    fn timed_history_chart_plots_partial_window_on_right_with_lead_in() {
        // 12 seconds of samples in a 60-second window -> [0.80 .. 1.00]
        let fracs = [0.80_f32, 0.85, 0.90, 0.95, 1.00];
        let chart = generate_history_chart_image_timed(
            &[52, 58, 64, 62, 66],
            &[44, 47, 50, 49, 51],
            Some(&fracs),
            25.0,
            100.0,
        );
        let buf = chart.to_rgba8().expect("timed chart rgba8");
        let slice = buf.as_slice();

        // Left uncollected zone (x < 70% of HIST_RIGHT_X) must have zero opaque stroke pixels,
        // only subtle #FFFFFF06 wash + faint lead-in dashes.
        let uncollected_max_x = (0.70 * HIST_RIGHT_X) as u32;
        for x in 0..uncollected_max_x {
            let any_opaque = (0..HIST_H).any(|y| slice[(y * HIST_W + x) as usize].a >= 180);
            assert!(
                !any_opaque,
                "uncollected left region column x={x} should not contain opaque curve stroke"
            );
        }
        // Subtle #FFFFFF06 wash is present on the left
        assert!(slice[(140 * HIST_W + 40) as usize].a >= 5);

        // Right collected zone (0.81 * HIST_RIGHT_X .. 0.99 * HIST_RIGHT_X) must have opaque curve stroke
        let active_start = (0.81 * HIST_RIGHT_X) as u32;
        let active_end = (0.99 * HIST_RIGHT_X) as u32;
        for x in active_start..=active_end {
            let has_opaque = (0..HIST_H).any(|y| slice[(y * HIST_W + x) as usize].a >= 240);
            assert!(
                has_opaque,
                "collected right region column x={x} missing opaque curve stroke"
            );
        }
    }
}
