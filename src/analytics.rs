use crate::model::{
    ChannelThermalStats, CurvePoints, PowerAnalysisStats, Scenario, ScenarioTimeEntry,
    SuggestedCurveAdjustment, TelemetrySample, ThermalAnalysisReport, ThermalFinding,
};

pub const CPU_THROTTLE_RISK_C: u8 = 90;
pub const GPU_THROTTLE_RISK_C: u8 = 84;
pub const HUNTING_MIN_SWING_RPM: u32 = 350;
pub const IDLE_TEMP_CEILING_C: u8 = 50;
pub const IDLE_HIGH_RPM: u32 = 3400;

const HIGH_TEMP_C: u8 = 80;
const SUSTAINED_HOT_C: u8 = 85;
const SUSTAINED_HOT_PCT_THRESHOLD: f32 = 10.0;
const RAPID_WARMING_SLOPE_C_PER_MIN: f32 = 8.0;
const RAPID_WARMING_MIN_ELAPSED_SEC: f32 = 15.0;
const HUNTING_WARN_SCORE: u8 = 35;
const HUNTING_REVERSALS_PER_MIN_MAX: f32 = 12.0;
const HUNTING_MIN_WINDOW_MIN: f32 = 1.0 / 6.0;
const HIGH_DISCHARGE_WATTS: f32 = 25.0;
const BATTERY_HOT_C: f32 = 42.0;
const IDLE_RPM_WARN_THRESHOLD: f32 = 4200.0;
const HOT_CURVE_MIN_TOP_SPEED: u8 = 65;

const SEVERITY_INFO: &str = "info";
const SEVERITY_WARN: &str = "warn";
const SEVERITY_CRITICAL: &str = "critical";

pub fn analyze_samples(
    samples: &[TelemetrySample],
    cpu_curve: Option<&CurvePoints>,
    gpu_curve: Option<&CurvePoints>,
) -> ThermalAnalysisReport {
    if samples.is_empty() {
        return ThermalAnalysisReport {
            sample_count: 0,
            elapsed_seconds: 0.0,
            cpu: ChannelThermalStats::default(),
            gpu: ChannelThermalStats::default(),
            power: PowerAnalysisStats::default(),
            scenario_breakdown: Vec::new(),
            cooler_boost_pct: 0.0,
            findings: vec![ThermalFinding {
                severity: SEVERITY_INFO.to_string(),
                code: "no_data".to_string(),
                title_tr: "Analiz edilecek veri yok".to_string(),
                detail_tr: "Seçili zaman aralığında veya oturumda telemetri örneği bulunamadı."
                    .to_string(),
                recommendation_tr: "Kayıt başlatın veya daha geniş bir zaman aralığı seçin."
                    .to_string(),
            }],
            suggested_curves: Vec::new(),
            overall_health_score: 0,
            verdict_tr: "Yeterli telemetri verisi yok".to_string(),
        };
    }

    let elapsed_seconds = compute_elapsed_seconds(samples);
    let cpu = analyze_channel(
        samples,
        elapsed_seconds,
        CPU_THROTTLE_RISK_C,
        |s| s.cpu_temp_c,
        |s| s.cpu_rpm,
        |s| s.cpu_duty_pct,
    );
    let gpu = analyze_channel(
        samples,
        elapsed_seconds,
        GPU_THROTTLE_RISK_C,
        |s| s.gpu_temp_c,
        |s| s.gpu_rpm,
        |s| s.gpu_duty_pct,
    );
    let power = analyze_power(samples);
    let scenario_breakdown = compute_scenario_breakdown(samples);
    let cooler_boost_count = samples.iter().filter(|s| s.cooler_boost).count();
    let cooler_boost_pct = cooler_boost_count as f32 * 100.0 / samples.len() as f32;

    let mut findings = Vec::new();
    append_channel_findings(
        &mut findings,
        "cpu",
        "CPU",
        &cpu,
        CPU_THROTTLE_RISK_C,
        samples.len(),
        elapsed_seconds,
    );
    append_channel_findings(
        &mut findings,
        "gpu",
        "GPU",
        &gpu,
        GPU_THROTTLE_RISK_C,
        samples.len(),
        elapsed_seconds,
    );
    append_power_findings(&mut findings, &power);

    let has_alert = findings
        .iter()
        .any(|f| f.severity == SEVERITY_WARN || f.severity == SEVERITY_CRITICAL);
    if !has_alert {
        findings.push(ThermalFinding {
            severity: SEVERITY_INFO.to_string(),
            code: "thermal_healthy".to_string(),
            title_tr: "Termal durum sağlıklı ve kararlı".to_string(),
            detail_tr: format!(
                "CPU ort. {:.1}°C (P95 {:.1}°C), GPU ort. {:.1}°C (P95 {:.1}°C) aralığında kararlı çalışıyor.",
                cpu.temp_avg_c, cpu.temp_p95_c, gpu.temp_avg_c, gpu.temp_p95_c
            ),
            recommendation_tr: "Mevcut fan eğrisi ve senaryo ayarları korunabilir.".to_string(),
        });
    }

    let mut suggested_curves = Vec::new();
    if let Some(curve) = cpu_curve {
        if let Some(adj) = suggest_curve("CPU", &cpu, curve, CPU_THROTTLE_RISK_C) {
            suggested_curves.push(adj);
        }
    }
    if let Some(curve) = gpu_curve {
        if let Some(adj) = suggest_curve("GPU", &gpu, curve, GPU_THROTTLE_RISK_C) {
            suggested_curves.push(adj);
        }
    }

    let overall_health_score = compute_health_score(&findings, &cpu, &gpu);
    let verdict_tr = build_verdict(overall_health_score).to_string();

    ThermalAnalysisReport {
        sample_count: samples.len(),
        elapsed_seconds,
        cpu,
        gpu,
        power,
        scenario_breakdown,
        cooler_boost_pct,
        findings,
        suggested_curves,
        overall_health_score,
        verdict_tr,
    }
}

fn compute_elapsed_seconds(samples: &[TelemetrySample]) -> f32 {
    let mut min_ms = samples[0].epoch_ms;
    let mut max_ms = samples[0].epoch_ms;
    for sample in &samples[1..] {
        min_ms = min_ms.min(sample.epoch_ms);
        max_ms = max_ms.max(sample.epoch_ms);
    }
    (max_ms as i128 - min_ms as i128).max(0) as f32 / 1000.0
}

fn analyze_channel(
    samples: &[TelemetrySample],
    elapsed_seconds: f32,
    throttle_risk_c: u8,
    pick_temp: fn(&TelemetrySample) -> u8,
    pick_rpm: fn(&TelemetrySample) -> u32,
    pick_duty: fn(&TelemetrySample) -> u8,
) -> ChannelThermalStats {
    let count = samples.len();
    let count_f = count as f64;

    let mut temps: Vec<f32> = Vec::with_capacity(count);
    let mut rpms: Vec<u32> = Vec::with_capacity(count);
    let mut rpms_sorted: Vec<f32> = Vec::with_capacity(count);

    let mut temp_min = u8::MAX;
    let mut temp_max = u8::MIN;
    let mut temp_sum = 0.0_f64;
    let mut count_ge_80 = 0usize;
    let mut count_ge_85 = 0usize;
    let mut count_throttle = 0usize;

    let mut rpm_min = u32::MAX;
    let mut rpm_max = 0u32;
    let mut rpm_sum = 0.0_f64;

    let mut duty_max = 0u8;
    let mut duty_sum = 0.0_f64;

    for sample in samples {
        let temp = pick_temp(sample);
        let rpm = pick_rpm(sample);
        let duty = pick_duty(sample);

        temps.push(temp as f32);
        rpms.push(rpm);
        rpms_sorted.push(rpm as f32);

        temp_min = temp_min.min(temp);
        temp_max = temp_max.max(temp);
        temp_sum += temp as f64;
        if temp >= HIGH_TEMP_C {
            count_ge_80 += 1;
        }
        if temp >= SUSTAINED_HOT_C {
            count_ge_85 += 1;
        }
        if temp >= throttle_risk_c {
            count_throttle += 1;
        }

        rpm_min = rpm_min.min(rpm);
        rpm_max = rpm_max.max(rpm);
        rpm_sum += rpm as f64;

        duty_max = duty_max.max(duty);
        duty_sum += duty as f64;
    }

    temps.sort_by(|a, b| a.total_cmp(b));
    rpms_sorted.sort_by(|a, b| a.total_cmp(b));

    let temp_avg_f64 = temp_sum / count_f;
    let variance = temps
        .iter()
        .map(|&t| {
            let diff = t as f64 - temp_avg_f64;
            diff * diff
        })
        .sum::<f64>()
        / count_f;

    let temp_avg_c = temp_avg_f64 as f32;
    let rpm_avg = (rpm_sum / count_f) as f32;
    let (hunting_reversals, hunting_score) = detect_fan_hunting(&rpms, elapsed_seconds);

    ChannelThermalStats {
        temp_min_c: temp_min,
        temp_avg_c,
        temp_median_c: percentile_sorted(&temps, 50.0),
        temp_p95_c: percentile_sorted(&temps, 95.0),
        temp_max_c: temp_max,
        temp_std_dev_c: variance.sqrt() as f32,
        temp_slope_c_per_min: compute_slope_c_per_min(samples, pick_temp),
        pct_ge_80c: count_ge_80 as f32 * 100.0 / count as f32,
        pct_ge_85c: count_ge_85 as f32 * 100.0 / count as f32,
        pct_throttle_risk: count_throttle as f32 * 100.0 / count as f32,
        rpm_min,
        rpm_avg,
        rpm_p95: percentile_sorted(&rpms_sorted, 95.0),
        rpm_max,
        duty_avg_pct: (duty_sum / count_f) as f32,
        duty_max_pct: duty_max,
        hunting_reversals,
        hunting_score,
        cooling_efficiency_rpm_per_c: rpm_avg / temp_avg_c.max(1.0),
    }
}

fn percentile_sorted(sorted: &[f32], percentile: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = (percentile.clamp(0.0, 100.0) / 100.0) * (sorted.len() - 1) as f32;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    let frac = rank - lo as f32;
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

fn compute_slope_c_per_min(
    samples: &[TelemetrySample],
    pick_temp: fn(&TelemetrySample) -> u8,
) -> f32 {
    if samples.len() < 2 {
        return 0.0;
    }

    let origin_ms = samples[0].epoch_ms as i128;
    let n = samples.len() as f64;
    let mut sum_x = 0.0_f64;
    let mut sum_y = 0.0_f64;

    for sample in samples {
        let x_min = (sample.epoch_ms as i128 - origin_ms) as f64 / 60_000.0;
        sum_x += x_min;
        sum_y += pick_temp(sample) as f64;
    }

    let mean_x = sum_x / n;
    let mean_y = sum_y / n;

    let mut cov_xy = 0.0_f64;
    let mut var_x = 0.0_f64;
    for sample in samples {
        let x_min = (sample.epoch_ms as i128 - origin_ms) as f64 / 60_000.0;
        let dx = x_min - mean_x;
        let dy = pick_temp(sample) as f64 - mean_y;
        cov_xy += dx * dy;
        var_x += dx * dx;
    }

    if var_x <= f64::EPSILON {
        0.0
    } else {
        (cov_xy / var_x) as f32
    }
}

fn detect_fan_hunting(rpms: &[u32], elapsed_seconds: f32) -> (usize, u8) {
    if rpms.len() < 3 {
        return (0, 0);
    }

    let threshold = HUNTING_MIN_SWING_RPM as i64;
    let mut direction: i8 = 0;
    let mut pivot_min = rpms[0] as i64;
    let mut pivot_max = rpms[0] as i64;
    let mut last_extreme = rpms[0] as i64;
    let mut reversals = 0usize;

    for &rpm in &rpms[1..] {
        let value = rpm as i64;
        match direction {
            0 => {
                pivot_min = pivot_min.min(value);
                pivot_max = pivot_max.max(value);
                if value - pivot_min >= threshold {
                    direction = 1;
                    last_extreme = value;
                } else if pivot_max - value >= threshold {
                    direction = -1;
                    last_extreme = value;
                }
            }
            1 => {
                if value > last_extreme {
                    last_extreme = value;
                } else if last_extreme - value >= threshold {
                    reversals += 1;
                    direction = -1;
                    last_extreme = value;
                }
            }
            _ => {
                if value < last_extreme {
                    last_extreme = value;
                } else if value - last_extreme >= threshold {
                    reversals += 1;
                    direction = 1;
                    last_extreme = value;
                }
            }
        }
    }

    if reversals == 0 {
        return (0, 0);
    }

    let window_min = (elapsed_seconds / 60.0).max(HUNTING_MIN_WINDOW_MIN);
    let reversals_per_min = reversals as f32 / window_min;
    let score = ((reversals_per_min / HUNTING_REVERSALS_PER_MIN_MAX) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;

    (reversals, score)
}

fn analyze_power(samples: &[TelemetrySample]) -> PowerAnalysisStats {
    let mut sum_watts = 0.0_f64;
    let mut peak_watts = 0.0_f32;
    let mut ac_count = 0usize;
    let mut max_temp = f32::NEG_INFINITY;

    for sample in samples {
        let watts = if sample.battery_power_w.is_finite() {
            sample.battery_power_w.max(0.0)
        } else {
            0.0
        };
        sum_watts += watts as f64;
        peak_watts = peak_watts.max(watts);

        if sample.battery_ac {
            ac_count += 1;
        }
        if sample.battery_temp_c.is_finite() {
            max_temp = max_temp.max(sample.battery_temp_c);
        }
    }

    let soc_start = samples[0].battery_soc;
    let soc_end = samples[samples.len() - 1].battery_soc;
    let battery_max_temp_c = if max_temp.is_finite() { max_temp } else { 0.0 };

    PowerAnalysisStats {
        avg_watts: (sum_watts / samples.len() as f64) as f32,
        peak_watts,
        soc_start,
        soc_end,
        soc_delta: soc_end as i16 - soc_start as i16,
        ac_ratio_pct: ac_count as f32 * 100.0 / samples.len() as f32,
        battery_max_temp_c,
    }
}

fn compute_scenario_breakdown(samples: &[TelemetrySample]) -> Vec<ScenarioTimeEntry> {
    let total = samples.len() as f32;
    let mut entries: Vec<ScenarioTimeEntry> = Scenario::all()
        .into_iter()
        .filter_map(|scenario| {
            let count = samples.iter().filter(|s| s.scenario == scenario).count();
            if count == 0 {
                None
            } else {
                Some(ScenarioTimeEntry {
                    scenario,
                    label_tr: scenario.label_tr().to_string(),
                    sample_count: count,
                    pct: count as f32 * 100.0 / total,
                })
            }
        })
        .collect();

    entries.sort_by(|a, b| {
        b.sample_count
            .cmp(&a.sample_count)
            .then_with(|| a.scenario.as_index().cmp(&b.scenario.as_index()))
    });
    entries
}

fn append_channel_findings(
    findings: &mut Vec<ThermalFinding>,
    prefix: &str,
    label: &str,
    stats: &ChannelThermalStats,
    throttle_risk_c: u8,
    sample_count: usize,
    elapsed_seconds: f32,
) {
    if stats.pct_throttle_risk > 0.0 {
        findings.push(ThermalFinding {
            severity: SEVERITY_CRITICAL.to_string(),
            code: format!("{prefix}_throttle_risk"),
            title_tr: format!("{label} termal kısma riski tespit edildi"),
            detail_tr: format!(
                "Sürelerin %{:.1} bölümünde {label} sıcaklığı ≥ {throttle_risk_c}°C seviyesine ulaştı (tepe: {}°C).",
                stats.pct_throttle_risk, stats.temp_max_c
            ),
            recommendation_tr: format!(
                "{label} fan eğrisinde üst kademe hızlarını artırın veya Cooler Boost kullanın."
            ),
        });
    }

    if stats.pct_ge_85c >= SUSTAINED_HOT_PCT_THRESHOLD {
        findings.push(ThermalFinding {
            severity: SEVERITY_WARN.to_string(),
            code: format!("{prefix}_sustained_high_temp"),
            title_tr: format!("{label} sürekli yüksek sıcaklıkta çalışıyor"),
            detail_tr: format!(
                "Örneklerin %{:.1} oranında {label} sıcaklığı ≥ {SUSTAINED_HOT_C}°C (P95: {:.1}°C).",
                stats.pct_ge_85c, stats.temp_p95_c
            ),
            recommendation_tr: format!(
                "Uzun süreli yük altında {label} fan eğrisini daha erken yükseltmeyi değerlendirin."
            ),
        });
    }

    if sample_count >= 2
        && elapsed_seconds >= RAPID_WARMING_MIN_ELAPSED_SEC
        && stats.temp_slope_c_per_min >= RAPID_WARMING_SLOPE_C_PER_MIN
    {
        findings.push(ThermalFinding {
            severity: SEVERITY_WARN.to_string(),
            code: format!("{prefix}_rapid_warming"),
            title_tr: format!("{label} sıcaklığı hızla yükseliyor"),
            detail_tr: format!(
                "{label} ısınma eğimi +{:.1}°C/dk (eşik: {:.0}°C/dk).",
                stats.temp_slope_c_per_min, RAPID_WARMING_SLOPE_C_PER_MIN
            ),
            recommendation_tr: "Soğutma kanallarını kontrol edin ve yük altında daha agresif bir senaryo seçin."
                .to_string(),
        });
    }

    if stats.hunting_score >= HUNTING_WARN_SCORE {
        findings.push(ThermalFinding {
            severity: SEVERITY_WARN.to_string(),
            code: format!("{prefix}_fan_hunting"),
            title_tr: format!("{label} fan devrinde dalgalanma (hunting)"),
            detail_tr: format!(
                "≥ {HUNTING_MIN_SWING_RPM} RPM genlikli {} yön değişimi algılandı (skor: {}/100).",
                stats.hunting_reversals, stats.hunting_score
            ),
            recommendation_tr: format!(
                "{label} fan eğrisinde ardışık sıcaklık kademeleri arasındaki hız farklarını yumuşatın."
            ),
        });
    }

    if stats.temp_avg_c <= IDLE_TEMP_CEILING_C as f32 && stats.rpm_avg >= IDLE_HIGH_RPM as f32 {
        let severity = if stats.rpm_avg >= IDLE_RPM_WARN_THRESHOLD {
            SEVERITY_WARN
        } else {
            SEVERITY_INFO
        };
        findings.push(ThermalFinding {
            severity: severity.to_string(),
            code: format!("{prefix}_idle_high_rpm"),
            title_tr: format!("{label} boşta gereksiz yüksek fan devri"),
            detail_tr: format!(
                "Ortalama sıcaklık {:.1}°C olmasına rağmen {label} fanı ort. {:.0} RPM hızında dönüyor.",
                stats.temp_avg_c, stats.rpm_avg
            ),
            recommendation_tr: "Daha sessiz çalışma için düşük sıcaklık kademelerindeki fan yüzdesini azaltın."
                .to_string(),
        });
    }
}

fn append_power_findings(findings: &mut Vec<ThermalFinding>, power: &PowerAnalysisStats) {
    if power.ac_ratio_pct < 50.0 && power.avg_watts >= HIGH_DISCHARGE_WATTS {
        findings.push(ThermalFinding {
            severity: SEVERITY_INFO.to_string(),
            code: "high_battery_discharge".to_string(),
            title_tr: "Pilde yüksek güç tüketimi".to_string(),
            detail_tr: format!(
                "Oturumun %{:.0} kısmı pilde geçti ve ortalama tüketim {:.1} W (tepe: {:.1} W).",
                100.0 - power.ac_ratio_pct,
                power.avg_watts,
                power.peak_watts
            ),
            recommendation_tr: "Pil ömrünü uzatmak için Süper Pil senaryosuna geçin veya ekran parlaklığını düşürün."
                .to_string(),
        });
    }

    if power.battery_max_temp_c >= BATTERY_HOT_C {
        findings.push(ThermalFinding {
            severity: SEVERITY_WARN.to_string(),
            code: "battery_high_temp".to_string(),
            title_tr: "Batarya sıcaklığı yüksek".to_string(),
            detail_tr: format!(
                "Kaydedilen en yüksek batarya sıcaklığı {:.1}°C (uyarı eşiği: {BATTERY_HOT_C:.0}°C).",
                power.battery_max_temp_c
            ),
            recommendation_tr: "Cihazı düz ve havadar bir yüzeyde kullanın; yüksek yükte şarj etmeyi azaltın."
                .to_string(),
        });
    }
}

fn suggest_curve(
    target: &str,
    stats: &ChannelThermalStats,
    active: &CurvePoints,
    throttle_risk_c: u8,
) -> Option<SuggestedCurveAdjustment> {
    let is_hot = stats.pct_throttle_risk > 0.0 || stats.pct_ge_85c >= SUSTAINED_HOT_PCT_THRESHOLD;
    let is_hunting = stats.hunting_score >= HUNTING_WARN_SCORE;

    if !is_hot && !is_hunting {
        return None;
    }

    let mut suggested = active.speeds;
    let mut reasons = Vec::new();

    if is_hot {
        let deltas: [u8; 7] = if stats.pct_throttle_risk > 0.0 {
            [0, 0, 0, 10, 15, 18, 20]
        } else {
            [0, 0, 0, 6, 10, 12, 15]
        };
        for idx in 0..7 {
            suggested[idx] = suggested[idx].saturating_add(deltas[idx]).min(100);
        }
        suggested[6] = suggested[6].max(HOT_CURVE_MIN_TOP_SPEED);

        if stats.pct_throttle_risk > 0.0 {
            reasons.push(format!(
                "{target} ≥ {throttle_risk_c}°C termal kısma riski nedeniyle üst kademeler yükseltildi"
            ));
        } else {
            reasons.push(format!(
                "{target} sürekli ≥ {SUSTAINED_HOT_C}°C çalıştığı için üst kademeler güçlendirildi"
            ));
        }
    }

    if is_hunting {
        let prev_top = suggested[6];
        let base = suggested;
        for idx in 1..6 {
            let smoothed = (base[idx - 1] as u16 + base[idx] as u16 * 2 + base[idx + 1] as u16 + 2) / 4;
            suggested[idx] = (smoothed as u8).min(100);
        }
        suggested[6] = prev_top.max(active.speeds[6]);
        if is_hot {
            suggested[6] = suggested[6].max(HOT_CURVE_MIN_TOP_SPEED);
        }
        reasons.push(format!(
            "fan dalgalanmasını (skor: {}) azaltmak için geçişler yumuşatıldı",
            stats.hunting_score
        ));
    }

    for idx in 0..7 {
        suggested[idx] = suggested[idx].min(100);
        if idx > 0 && suggested[idx] < suggested[idx - 1] {
            suggested[idx] = suggested[idx - 1];
        }
    }

    if suggested == active.speeds {
        return None;
    }

    Some(SuggestedCurveAdjustment {
        target: target.to_string(),
        reason_tr: format!("{}.", reasons.join("; ")),
        current_speeds: active.speeds,
        suggested_speeds: suggested,
        temps: active.temps,
    })
}

fn compute_health_score(
    findings: &[ThermalFinding],
    cpu: &ChannelThermalStats,
    gpu: &ChannelThermalStats,
) -> u8 {
    let mut score: i32 = 100;

    for finding in findings {
        match finding.severity.as_str() {
            SEVERITY_CRITICAL => score -= 22,
            SEVERITY_WARN => score -= 10,
            _ => {}
        }
    }

    if cpu.temp_p95_c >= 88.0 {
        score -= 8;
    } else if cpu.temp_p95_c >= 82.0 {
        score -= 4;
    }
    if gpu.temp_p95_c >= 82.0 {
        score -= 8;
    } else if gpu.temp_p95_c >= 76.0 {
        score -= 4;
    }

    let throttle_penalty = ((cpu.pct_throttle_risk + gpu.pct_throttle_risk) * 0.2)
        .round()
        .min(20.0) as i32;
    let hunting_penalty = (cpu.hunting_score.max(gpu.hunting_score) as i32 / 10).min(10);

    (score - throttle_penalty - hunting_penalty).clamp(0, 100) as u8
}

fn build_verdict(score: u8) -> &'static str {
    match score {
        85..=100 => "Sağlıklı ve dengeli",
        65..=84 => "İyi · hafif iyileştirme önerilir",
        40..=64 => "Termal stres · eğriyi kontrol et",
        _ => "Kritik ısı · soğutmayı artır",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FanMode;

    fn sample(
        epoch_ms: i64,
        cpu_temp_c: u8,
        gpu_temp_c: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        ac: bool,
        power_w: f32,
        bat_temp: f32,
    ) -> TelemetrySample {
        TelemetrySample {
            epoch_ms,
            timestamp: "12:00:00".to_string(),
            cpu_temp_c,
            gpu_temp_c,
            cpu_duty_pct: 55,
            gpu_duty_pct: 50,
            cpu_rpm,
            gpu_rpm,
            scenario: Scenario::Balanced,
            fan_mode: FanMode::Advanced,
            cooler_boost: false,
            battery_soc: 70,
            battery_power_w: power_w,
            battery_temp_c: bat_temp,
            battery_ac: ac,
            low_latency: false,
        }
    }

    #[test]
    fn empty_and_single_sample_reports() {
        let empty = analyze_samples(&[], None, None);
        assert_eq!(empty.sample_count, 0);
        assert_eq!(empty.overall_health_score, 0);
        assert_eq!(empty.findings.len(), 1);
        assert_eq!(empty.findings[0].code, "no_data");
        assert_eq!(empty.findings[0].severity, "info");

        let single = analyze_samples(
            &[sample(1_000_000, 58, 52, 2600, 2400, true, 12.0, 31.0)],
            None,
            None,
        );
        assert_eq!(single.sample_count, 1);
        assert_eq!(single.elapsed_seconds, 0.0);
        assert_eq!(single.cpu.temp_min_c, 58);
        assert_eq!(single.cpu.temp_max_c, 58);
        assert_eq!(single.cpu.temp_slope_c_per_min, 0.0);
        assert_eq!(single.cpu.hunting_reversals, 0);
        assert!(single.findings.iter().any(|f| f.code == "thermal_healthy"));
    }

    #[test]
    fn ols_slope_matches_exact_rate() {
        let samples = vec![
            sample(0, 50, 45, 2500, 2200, true, 10.0, 30.0),
            sample(30_000, 55, 47, 2700, 2300, true, 10.0, 30.0),
            sample(60_000, 60, 49, 2900, 2400, true, 10.0, 30.0),
            sample(90_000, 65, 51, 3100, 2500, true, 10.0, 30.0),
        ];

        let report = analyze_samples(&samples, None, None);
        assert!((report.cpu.temp_slope_c_per_min - 10.0).abs() < 0.01);
        assert!((report.gpu.temp_slope_c_per_min - 4.0).abs() < 0.01);
        assert!(report.findings.iter().any(|f| f.code == "cpu_rapid_warming"));
    }

    #[test]
    fn throttle_risk_triggers_critical_and_safe_monotonic_curve_suggestion() {
        let samples = vec![
            sample(0, 88, 78, 4200, 3600, true, 40.0, 36.0),
            sample(10_000, 92, 85, 4600, 4000, true, 42.0, 37.0),
            sample(20_000, 95, 86, 4800, 4200, true, 44.0, 38.0),
            sample(30_000, 91, 84, 4700, 4100, true, 43.0, 38.0),
        ];
        let low_curve = CurvePoints {
            temps: [45, 52, 59, 66, 73, 79, 85],
            speeds: [25, 30, 35, 40, 42, 44, 45],
        };

        let report = analyze_samples(&samples, Some(&low_curve), Some(&low_curve));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "cpu_throttle_risk" && f.severity == "critical"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "gpu_throttle_risk" && f.severity == "critical"));
        assert_eq!(report.suggested_curves.len(), 2);

        for suggestion in &report.suggested_curves {
            assert!(suggestion.suggested_speeds[6] >= 65);
            let candidate = CurvePoints {
                temps: suggestion.temps,
                speeds: suggestion.suggested_speeds,
            };
            assert!(candidate.validate().is_ok());
            assert!(suggestion.suggested_speeds[6] > suggestion.current_speeds[6]);
        }
        assert!(report.overall_health_score < 60);
    }

    #[test]
    fn fan_hunting_detects_reversals_and_ignores_small_noise() {
        let noisy_but_stable = vec![
            sample(0, 62, 55, 3100, 2600, true, 15.0, 32.0),
            sample(10_000, 63, 55, 3250, 2650, true, 15.0, 32.0),
            sample(20_000, 62, 55, 3120, 2580, true, 15.0, 32.0),
            sample(30_000, 63, 55, 3290, 2700, true, 15.0, 32.0),
            sample(40_000, 62, 55, 3150, 2610, true, 15.0, 32.0),
        ];
        let stable_report = analyze_samples(&noisy_but_stable, None, None);
        assert_eq!(stable_report.cpu.hunting_reversals, 0);
        assert_eq!(stable_report.cpu.hunting_score, 0);

        let oscillating = vec![
            sample(0, 65, 58, 2800, 2600, true, 20.0, 33.0),
            sample(10_000, 67, 58, 3600, 2650, true, 20.0, 33.0),
            sample(20_000, 64, 58, 2900, 2600, true, 20.0, 33.0),
            sample(30_000, 68, 58, 3700, 2650, true, 20.0, 33.0),
            sample(40_000, 64, 58, 2850, 2600, true, 20.0, 33.0),
            sample(50_000, 67, 58, 3650, 2650, true, 20.0, 33.0),
        ];
        let cpu_curve = CurvePoints::factory_cpu();
        let hunt_report = analyze_samples(&oscillating, Some(&cpu_curve), None);
        assert!(hunt_report.cpu.hunting_reversals >= 4);
        assert!(hunt_report.cpu.hunting_score >= HUNTING_WARN_SCORE);
        assert!(hunt_report
            .findings
            .iter()
            .any(|f| f.code == "cpu_fan_hunting" && f.severity == "warn"));
        assert!(hunt_report.suggested_curves.iter().any(|s| s.target == "CPU"));
    }

    #[test]
    fn battery_discharge_and_high_temp_findings_trigger() {
        let samples = vec![
            sample(0, 55, 50, 2400, 2200, false, 28.0, 41.0),
            sample(15_000, 56, 51, 2450, 2250, false, 32.0, 43.0),
            sample(30_000, 57, 52, 2500, 2300, false, 30.0, 42.5),
        ];
        let report = analyze_samples(&samples, None, None);
        assert!((report.power.avg_watts - 30.0).abs() < 0.01);
        assert_eq!(report.power.ac_ratio_pct, 0.0);
        assert!((report.power.battery_max_temp_c - 43.0).abs() < 0.01);
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "high_battery_discharge" && f.severity == "info"));
        assert!(report
            .findings
            .iter()
            .any(|f| f.code == "battery_high_temp" && f.severity == "warn"));
    }
}
