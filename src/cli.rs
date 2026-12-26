use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use crate::analytics::analyze_samples;
use crate::controller::{format_hex_dump, BravoController};
use crate::driver::{self, DriverActionReport, DriverStatusReport};
use crate::ipc;
use crate::mcp;
use crate::model::{
    ControllerError, CurvePoints, FanMode, Result, Scenario, SessionMeta, TelemetrySample,
    TelemetrySnapshot, ThermalAnalysisReport,
};
use crate::osd_win::OsdController;
use crate::system_win;
use crate::telemetry_store::{sample_from_snapshot, TelemetryStore};

const WATCH_MIN_DURATION_SEC: u64 = 1;
const WATCH_MAX_DURATION_SEC: u64 = 300;
const WATCH_MIN_INTERVAL_MS: u64 = 250;
const WATCH_MAX_INTERVAL_MS: u64 = 5000;
const ANALYZE_DEFAULT_LAST_SECONDS: u64 = 300;
const ANALYZE_BURST_SAMPLES: usize = 3;
const ANALYZE_BURST_INTERVAL_MS: u64 = 500;
const OSD_PREVIEW_WAIT_MS: u64 = 2700;

#[derive(Parser, Debug)]
#[command(
    name = "bravo-ctl",
    version,
    about = "MSI Bravo 17 A4DDR (MS-17FK) için hafif yerel fan ve donanım denetleyicisi"
)]
pub struct CliArgs {
    #[arg(
        long,
        global = true,
        help = "Donanım yazma işlemlerini simüle et (canlı EC/WMI/güç planı değiştirilmez)"
    )]
    pub dry_run: bool,

    #[arg(long, help = "Uygulamayı sistem tepsisinde küçültülmüş olarak başlat")]
    pub minimized: bool,

    #[arg(
        long,
        value_name = "DİZİN",
        help = "Otomatik görsel doğrulama için ekran görüntülerini bu dizine kaydet"
    )]
    pub screenshot_dir: Option<PathBuf>,

    #[arg(long, global = true, help = "Çıktıyı JSON biçiminde yazdır")]
    pub json: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Command {
    /// Canlı telemetri, 7 noktalı fan eğrileri, pil ve sistem durumunu göster
    Status,
    /// 256 baytlık EC RAM içeriğini 16x16 onaltılık (hex) döküm olarak yazdır
    Dump,
    /// Çalışma senaryosunu değiştir (extreme|balanced|silent|super-battery|user)
    Scenario { name: String },
    /// Fan modunu değiştir (auto|silent|advanced|cooler-boost)
    FanMode { mode: String },
    /// Cooler Boost durumunu ayarla (on|off)
    CoolerBoost { state: String },
    /// Pil şarj sınırını ayarla (50..=100)
    BatteryLimit { pct: u8 },
    /// Klavye arka aydınlatma seviyesini ayarla (0..=3)
    KbBacklight { level: u8 },
    /// Win ve Fn tuş takasını ayarla (on|off)
    WinFn { state: String },
    /// Web kamerası donanım anahtarını ayarla (on|off)
    Webcam { state: String },
    /// Low-Latency işlemci C-State modunu ayarla (on|off)
    LowLatency { state: String },
    /// Ekran parlaklığını ayarla (0..=100)
    Brightness { pct: u8 },
    /// Dokunmatik yüzeyi (Touchpad Fn+F3) aç/kapat
    Touchpad,
    /// Kayıtlı özel fan profilini ad veya kimlikle uygula
    Profile { name_or_id: String },
    /// MCP (JSON-RPC 2.0 stdio) sunucusunu başlat
    Mcp,
    /// Antigravity mcp_config.json dosyasına bravo-ctl MCP kaydını ekle/güncelle
    McpInstall {
        #[arg(long, value_name = "DOSYA")]
        config_path: Option<PathBuf>,
    },
    /// Belirli süre boyunca canlı telemetri örnekle, isteğe bağlı JSONL olarak kaydet ve analiz et
    Watch {
        #[arg(long, default_value_t = 10)]
        duration: u64,
        #[arg(long, default_value_t = 1000)]
        interval_ms: u64,
        #[arg(long)]
        save: bool,
        #[arg(long)]
        label: Option<String>,
    },
    /// Halka tampon veya kayıtlı oturum üzerinde termal analiz raporu üret
    Analyze {
        #[arg(long)]
        last_seconds: Option<u64>,
        #[arg(long)]
        session: Option<String>,
    },
    /// Canlı animasyonlu OSD bildirimini önizle (scenario|cooler_boost|info)
    OsdPreview {
        #[arg(long, default_value = "scenario")]
        kind: String,
        #[arg(long)]
        scenario: Option<String>,
    },
    /// Bağımsız WINIO sürücüsü ve WmiAcpi MOF durumunu denetle (salt okunur)
    DriverStatus,
    /// Doğrulanmış KernCoreLib64.Sys ve msiapcfg.dll dosyalarını bağımsız konuma kur
    DriverInstall {
        #[arg(long, value_name = "DİZİN")]
        source_dir: Option<PathBuf>,
    },
    /// Bağımsız WINIO servisini ve sürücü klasörünü kaldır (SysWOW64 msiapcfg.dll korunur)
    DriverUninstall,
}

pub fn parse_scenario(raw: &str) -> Result<Scenario> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "extreme" | "extreme-performance" | "sport" => Ok(Scenario::Extreme),
        "balanced" | "green" => Ok(Scenario::Balanced),
        "silent" => Ok(Scenario::Silent),
        "super-battery" | "superbattery" | "eco" => Ok(Scenario::SuperBattery),
        "user" | "comfort" => Ok(Scenario::User),
        other => Err(ControllerError::Config(format!(
            "Geçersiz senaryo: '{other}'. Geçerli değerler: extreme, balanced, silent, super-battery, user"
        ))),
    }
}

pub fn parse_fan_mode(raw: &str) -> Result<FanMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(FanMode::Auto),
        "silent" => Ok(FanMode::Silent),
        "advanced" | "custom" => Ok(FanMode::Advanced),
        "cooler-boost" | "coolerboost" | "boost" => Ok(FanMode::CoolerBoost),
        other => Err(ControllerError::Config(format!(
            "Geçersiz fan modu: '{other}'. Geçerli değerler: auto, silent, advanced, cooler-boost"
        ))),
    }
}

pub fn parse_on_off(raw: &str, label: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "enabled" | "acik" => Ok(true),
        "off" | "0" | "false" | "disabled" | "kapali" => Ok(false),
        other => Err(ControllerError::Config(format!(
            "{label} için geçersiz durum: '{other}'. Geçerli değerler: on, off"
        ))),
    }
}

fn on_off_tr(value: bool) -> &'static str {
    if value {
        "Açık"
    } else {
        "Kapalı"
    }
}

fn format_curve_line(label: &str, curve: &CurvePoints) -> String {
    let mut parts = Vec::with_capacity(curve.temps.len());
    for idx in 0..curve.temps.len() {
        let marker = if idx == 6 { " [HW PT 7]" } else { "" };
        parts.push(format!(
            "P{}:{}°C->{}%{marker}",
            idx + 1,
            curve.temps[idx],
            curve.speeds[idx]
        ));
    }
    format!("  {label:<4} {}", parts.join(" | "))
}

fn print_status_table(snap: &TelemetrySnapshot, safety_summary: &str) {
    let mode_tag = if snap.dry_run { " [DRY-RUN]" } else { "" };
    println!("BravoCtl — MS-17FK / MSI Bravo 17 A4DDR{mode_tag}");
    println!("══════════════════════════════════════════════════════════════");
    println!(
        "Arka Uç      : {} | Tam EC: {} | İmza: {} | Zaman: {}",
        snap.backend.label(),
        if snap.has_full_dump {
            "Evet"
        } else {
            "Hayır (WMI)"
        },
        if snap.signature_ok {
            "Doğrulandı"
        } else {
            "Uyarı"
        },
        snap.timestamp
    );
    println!("EC Firmware  : {}", snap.ec_fw_version);
    println!("Güvenlik     : {safety_summary}");
    println!("──────────────────────────────────────────────────────────────");
    println!(
        "CPU          : {:>3} °C | Görev: {:>3}% | Fan 1: {:>4} RPM",
        snap.cpu_temp_c, snap.cpu_duty_pct, snap.cpu_rpm
    );
    println!(
        "GPU          : {:>3} °C | Görev: {:>3}% | Fan 2: {:>4} RPM",
        snap.gpu_temp_c, snap.gpu_duty_pct, snap.gpu_rpm
    );
    println!(
        "Senaryo      : {} | Fan Modu: {} | Cooler Boost: {}",
        snap.scenario.label_tr(),
        snap.fan_mode.label_tr(),
        on_off_tr(snap.cooler_boost)
    );
    println!(
        "Ham EC Bayt  : 0xF2=0x{:02X} | 0xF4=0x{:02X} | 0xF3=0x{:02X} | 0xEF=0x{:02X}",
        snap.shift_raw, snap.fan_mode_raw, snap.kb_backlight_raw, snap.battery_limit_raw
    );
    println!("──────────────────────────────────────────────────────────────");
    println!("Fan Eğrileri (7 Nokta — HW PT 7 dahil):");
    println!("{}", format_curve_line("CPU", &snap.cpu_curve));
    println!("{}", format_curve_line("GPU", &snap.gpu_curve));
    println!("──────────────────────────────────────────────────────────────");
    let b = &snap.battery;
    let bat_state = if b.is_charging {
        "Şarj Oluyor"
    } else if b.ac_online {
        "Prizde (Dolu/Sabit)"
    } else if b.current_ma < 0 {
        "Deşarj Oluyor"
    } else {
        "Pil / Boşta"
    };
    println!(
        "Pil          : %{} ({}) | Şarj Sınırı (0xEF): %{}",
        b.soc_pct, bat_state, snap.battery_limit_pct
    );
    println!(
        "Pil Detay    : {} mV | {} mA | {:.2} W | {:.1} °C | Sağlık: %{:.1}",
        b.voltage_mv, b.current_ma, b.power_watts, b.temp_c, b.health_pct
    );
    println!(
        "Kapasite     : Kalan {} mAh / Tam {} mAh / Tasarım {} mAh ({} mV)",
        b.remaining_mah, b.full_charge_mah, b.design_mah, b.design_voltage_mv
    );
    println!("──────────────────────────────────────────────────────────────");
    let low_latency = system_win::read_low_latency()
        .map(on_off_tr)
        .unwrap_or("Okunamadı");
    let brightness = system_win::read_brightness()
        .map(|v| format!("%{v}"))
        .unwrap_or_else(|| "Desteklenmiyor".to_string());
    let webcam_state = if snap.webcam_supported {
        on_off_tr(snap.webcam_enabled)
    } else {
        "Desteklenmiyor"
    };
    println!(
        "Anahtarlar   : Klavye={}/3 | Win↔Fn={} | Webcam={} | Panel OD={}",
        snap.kb_backlight,
        on_off_tr(snap.win_fn_swap),
        webcam_state,
        on_off_tr(snap.panel_od)
    );
    println!(
        "Sistem       : Low-Latency={low_latency} | Parlaklık={brightness} | Otomatik Başlatma={}",
        on_off_tr(system_win::is_autostart_enabled())
    );
}

fn print_audit_if_dry_run(controller: &BravoController, dry_run: bool) {
    if !dry_run {
        return;
    }
    let entries = controller.audit_log();
    if entries.is_empty() {
        return;
    }
    println!("──────────────────────────────────────────────────────────────");
    println!("DRY-RUN Denetim Kaydı ({} işlem):", entries.len());
    for entry in entries {
        println!(
            "  • [{}] {} 0x{:02X}: 0x{:02X} -> 0x{:02X} ({}) — {}",
            entry.timestamp,
            entry.backend,
            entry.offset,
            entry.old_val,
            entry.new_val,
            entry.status,
            entry.note
        );
    }
}

fn print_analysis_report(
    report: &ThermalAnalysisReport,
    source_note: &str,
    session: Option<&SessionMeta>,
) {
    println!("BravoCtl — Termal Analiz Raporu");
    println!("══════════════════════════════════════════════════════════════");
    println!("Kaynak       : {source_note}");
    if let Some(meta) = session {
        println!(
            "Oturum       : {} ({}) | Dosya: {}",
            meta.label, meta.session_id, meta.file_path
        );
    }
    println!(
        "Örnek        : {} | Süre: {:.1} s | Cooler Boost: %{:.1}",
        report.sample_count, report.elapsed_seconds, report.cooler_boost_pct
    );
    println!(
        "Sağlık Skoru : {}/100 — {}",
        report.overall_health_score, report.verdict_tr
    );
    println!("──────────────────────────────────────────────────────────────");
    println!(
        "CPU          : min {} / ort {:.1} / P95 {:.1} / maks {} °C | eğim {:+.1} °C/dk | Fan ort {:.0} RPM (dalgalanma: {})",
        report.cpu.temp_min_c,
        report.cpu.temp_avg_c,
        report.cpu.temp_p95_c,
        report.cpu.temp_max_c,
        report.cpu.temp_slope_c_per_min,
        report.cpu.rpm_avg,
        report.cpu.hunting_score
    );
    println!(
        "GPU          : min {} / ort {:.1} / P95 {:.1} / maks {} °C | eğim {:+.1} °C/dk | Fan ort {:.0} RPM (dalgalanma: {})",
        report.gpu.temp_min_c,
        report.gpu.temp_avg_c,
        report.gpu.temp_p95_c,
        report.gpu.temp_max_c,
        report.gpu.temp_slope_c_per_min,
        report.gpu.rpm_avg,
        report.gpu.hunting_score
    );
    println!(
        "Güç / Pil    : ort {:.1} W (tepe {:.1} W) | SOC %{} -> %{} ({:+}) | Priz oranı %{:.0} | Maks pil {:.1} °C",
        report.power.avg_watts,
        report.power.peak_watts,
        report.power.soc_start,
        report.power.soc_end,
        report.power.soc_delta,
        report.power.ac_ratio_pct,
        report.power.battery_max_temp_c
    );
    if !report.findings.is_empty() {
        println!("──────────────────────────────────────────────────────────────");
        println!("Bulgular ({}):", report.findings.len());
        for finding in &report.findings {
            let tag = match finding.severity.as_str() {
                "critical" => "KRİTİK",
                "warn" => "UYARI",
                _ => "BİLGİ",
            };
            println!("  • [{tag}] {}: {}", finding.title_tr, finding.detail_tr);
            println!("    Öneri: {}", finding.recommendation_tr);
        }
    }
    if !report.suggested_curves.is_empty() {
        println!("──────────────────────────────────────────────────────────────");
        println!("Önerilen Eğri Düzeltmeleri:");
        for adj in &report.suggested_curves {
            println!("  • {} — {}", adj.target, adj.reason_tr);
            println!(
                "    Mevcut : {:?} -> Önerilen: {:?}",
                adj.current_speeds, adj.suggested_speeds
            );
        }
    }
}

fn print_json_value(value: &Value, context: &str) -> Result<()> {
    let encoded = serde_json::to_string_pretty(value)
        .map_err(|err| ControllerError::Config(format!("{context} JSON serileştirilemedi: {err}")))?;
    println!("{encoded}");
    Ok(())
}

fn default_antigravity_config_path() -> Result<PathBuf> {
    let profile = std::env::var_os("USERPROFILE").ok_or_else(|| {
        ControllerError::Config(
            "USERPROFILE ortam değişkeni bulunamadı; mcp_config.json yolu belirlenemedi".to_string(),
        )
    })?;
    Ok(PathBuf::from(profile)
        .join(".gemini")
        .join("antigravity")
        .join("mcp_config.json"))
}

fn run_mcp_install(config_path: Option<PathBuf>, as_json: bool) -> Result<()> {
    let exe_path = std::env::current_exe().map_err(|err| {
        ControllerError::Io(format!("Çalıştırılabilir dosya yolu alınamadı: {err}"))
    })?;
    let expected_target = match &config_path {
        Some(path) => path.clone(),
        None => default_antigravity_config_path()?,
    };
    let existed_before = expected_target.exists();
    let backup_path = if existed_before {
        expected_target
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| expected_target.with_file_name(format!("{name}.bak")))
    } else {
        None
    };

    let installed_path =
        system_win::install_antigravity_mcp_config(&exe_path, config_path.as_deref())?;

    if as_json {
        return print_json_value(
            &json!({
                "exe_path": exe_path,
                "config_path": installed_path,
                "backup_path": backup_path,
                "snippet": serde_json::from_str::<Value>(&system_win::mcp_config_json(&exe_path))
                    .unwrap_or(Value::Null)
            }),
            "mcp-install",
        );
    }

    println!("BravoCtl MCP yapılandırması güncellendi.");
    println!("  Yürütülebilir : {}", exe_path.display());
    println!("  Yapılandırma  : {}", installed_path.display());
    if let Some(bak) = backup_path {
        println!("  Yedek         : {}", bak.display());
    } else {
        println!("  Yedek         : (yeni dosya oluşturuldu)");
    }
    Ok(())
}

fn run_watch_command(
    controller: &mut BravoController,
    duration: u64,
    interval_ms: u64,
    save: bool,
    label: Option<String>,
    as_json: bool,
) -> Result<()> {
    let duration_sec = duration.clamp(WATCH_MIN_DURATION_SEC, WATCH_MAX_DURATION_SEC);
    let interval = interval_ms.clamp(WATCH_MIN_INTERVAL_MS, WATCH_MAX_INTERVAL_MS);
    let store = TelemetryStore::new();

    let mut finalized_session: Option<SessionMeta> = None;
    if save {
        store.start_recording(duration_sec, interval, label)?;
    }

    let deadline = Instant::now() + Duration::from_secs(duration_sec);
    let interval_dur = Duration::from_millis(interval);
    let mut samples: Vec<TelemetrySample> = Vec::new();
    let mut last_curves: Option<(CurvePoints, CurvePoints)>;

    if !as_json {
        let mode_tag = if controller.is_dry_run() {
            " [DRY-RUN]"
        } else {
            ""
        };
        println!(
            "BravoCtl Canlı İzleme{mode_tag} ({duration_sec}s, aralık {interval} ms, kayıt: {})",
            if save { "Evet" } else { "Hayır" }
        );
        println!("Saat      | CPU °C | CPU RPM | GPU °C | GPU RPM | Senaryo     | Güç W");
        println!("──────────┼────────┼─────────┼────────┼─────────┼─────────────┼──────");
    }

    loop {
        let tick_start = Instant::now();
        let snap = match controller.snapshot() {
            Ok(s) => s,
            Err(err) => {
                if save && finalized_session.is_none() {
                    if let Err(stop_err) = store.stop_recording() {
                        eprintln!("[cli watch] kayıt kapatılamadı: {stop_err}");
                    }
                }
                return Err(err);
            }
        };
        let low_latency = system_win::read_low_latency().unwrap_or(false);
        let sample = sample_from_snapshot(&snap, low_latency);
        last_curves = Some((snap.cpu_curve, snap.gpu_curve));
        if let Some(meta) = store.push_sample(sample.clone()) {
            finalized_session = Some(meta);
        }

        if !as_json {
            println!(
                "{:<9} | {:>6} | {:>7} | {:>6} | {:>7} | {:<11} | {:>5.1}",
                sample.timestamp,
                sample.cpu_temp_c,
                sample.cpu_rpm,
                sample.gpu_temp_c,
                sample.gpu_rpm,
                sample.scenario.label_tr(),
                sample.battery_power_w
            );
        }

        samples.push(sample);

        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let elapsed_tick = now.saturating_duration_since(tick_start);
        let wait = interval_dur
            .saturating_sub(elapsed_tick)
            .min(deadline.saturating_duration_since(now));
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }

    if save && finalized_session.is_none() {
        finalized_session = store.stop_recording()?;
    }

    let (cpu_ref, gpu_ref) = match &last_curves {
        Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
        None => (None, None),
    };
    let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);

    if as_json {
        return print_json_value(
            &json!({
                "samples": samples,
                "analysis": analysis,
                "session": finalized_session
            }),
            "watch",
        );
    }

    println!();
    print_analysis_report(
        &analysis,
        "Canlı watch örneklemesi",
        finalized_session.as_ref(),
    );
    Ok(())
}

fn run_analyze_command(
    controller: &mut BravoController,
    last_seconds: Option<u64>,
    session: Option<String>,
    dry_run: bool,
    as_json: bool,
) -> Result<()> {
    if let Some(session_id) = session {
        let store = TelemetryStore::new();
        let (meta, samples) = store.load_session_samples(&session_id)?;
        let curves = controller
            .read_curves()
            .ok()
            .or_else(|| controller.snapshot().ok().map(|s| (s.cpu_curve, s.gpu_curve)));
        let (cpu_ref, gpu_ref) = match &curves {
            Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
            None => (None, None),
        };
        let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);
        if as_json {
            return print_json_value(
                &json!({
                    "source": "session",
                    "session": meta,
                    "analysis": analysis
                }),
                "analyze",
            );
        }
        print_analysis_report(&analysis, "Kayıtlı JSONL oturumu", Some(&meta));
        return Ok(());
    }

    let window_sec = last_seconds.unwrap_or(ANALYZE_DEFAULT_LAST_SECONDS);
    if !dry_run {
        if let Some(ipc_res) = ipc::call_gui_ipc(
            "bravo_analyze_thermals",
            &json!({ "source": "ring_buffer", "last_seconds": window_sec }),
        ) {
            let value = ipc_res.map_err(ControllerError::System)?;
            if as_json {
                return print_json_value(&value, "analyze");
            }
            let report: ThermalAnalysisReport =
                serde_json::from_value(value.get("analysis").cloned().unwrap_or(Value::Null))
                    .map_err(|err| {
                        ControllerError::Config(format!(
                            "GUI analiz yanıtı ayrıştırılamadı: {err}"
                        ))
                    })?;
            let note = format!("GUI bellek halka tamponu (son {window_sec}s)");
            print_analysis_report(&report, &note, None);
            return Ok(());
        }
    }

    let mut samples = Vec::with_capacity(ANALYZE_BURST_SAMPLES);
    let mut curves = None;
    for idx in 0..ANALYZE_BURST_SAMPLES {
        let snap = controller.snapshot()?;
        let low_latency = system_win::read_low_latency().unwrap_or(false);
        curves = Some((snap.cpu_curve, snap.gpu_curve));
        samples.push(sample_from_snapshot(&snap, low_latency));
        if idx + 1 < ANALYZE_BURST_SAMPLES {
            thread::sleep(Duration::from_millis(ANALYZE_BURST_INTERVAL_MS));
        }
    }

    let (cpu_ref, gpu_ref) = match &curves {
        Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
        None => (None, None),
    };
    let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);
    let note = format!(
        "Canlı hızlı örnekleme ({ANALYZE_BURST_SAMPLES} örnek, {ANALYZE_BURST_INTERVAL_MS} ms aralıklı — çalışan GUI bulunamadı)"
    );

    if as_json {
        return print_json_value(
            &json!({
                "source": "live_burst",
                "note": note,
                "samples": samples,
                "analysis": analysis
            }),
            "analyze",
        );
    }

    print_analysis_report(&analysis, &note, None);
    Ok(())
}

fn run_osd_preview_command(
    kind: &str,
    scenario: Option<String>,
    dry_run: bool,
    as_json: bool,
) -> Result<()> {
    let normalized = kind.trim().to_ascii_lowercase();
    let canonical_kind = match normalized.as_str() {
        "scenario" => "scenario",
        "cooler_boost" | "cooler-boost" | "boost" => "cooler_boost",
        "info" => "info",
        other => {
            return Err(ControllerError::Config(format!(
                "Geçersiz OSD türü: '{other}'. Geçerli değerler: scenario, cooler_boost, info"
            )));
        }
    };

    if !dry_run {
        let mut params = json!({ "kind": canonical_kind });
        if let (Some(sc), Some(obj)) = (&scenario, params.as_object_mut()) {
            obj.insert("scenario".to_string(), Value::String(sc.clone()));
        }
        if let Some(ipc_res) = ipc::call_gui_ipc("bravo_preview_osd", &params) {
            let value = ipc_res.map_err(ControllerError::System)?;
            if as_json {
                return print_json_value(&value, "osd-preview");
            }
            println!(
                "OSD önizleme çalışan GUI penceresine iletildi ({canonical_kind})."
            );
            return Ok(());
        }
    }

    let mut controller = BravoController::open(dry_run)?;
    let snap = controller.snapshot()?;
    let target_scenario = match scenario.as_deref() {
        Some(raw) => parse_scenario(raw)?,
        None => snap.scenario,
    };

    let osd = OsdController::spawn().map_err(ControllerError::System)?;
    let source = if dry_run { "DRY-RUN" } else { "CLI" };
    match canonical_kind {
        "scenario" => osd.show_scenario(
            target_scenario,
            snap.cpu_temp_c,
            snap.gpu_temp_c,
            snap.cpu_rpm,
            snap.gpu_rpm,
            snap.cooler_boost,
            source,
        ),
        "cooler_boost" => osd.show_cooler_boost(
            snap.cooler_boost,
            snap.cpu_temp_c,
            snap.gpu_temp_c,
            snap.cpu_rpm,
            snap.gpu_rpm,
            source,
        ),
        "info" => osd.show_info(
            "BravoCtl OSD",
            format!(
                "CPU {} °C · GPU {} °C · {}",
                snap.cpu_temp_c,
                snap.gpu_temp_c,
                snap.scenario.label_tr()
            ),
            (0x38, 0xBD, 0xF8),
            source,
        ),
        _ => {}
    }

    thread::sleep(Duration::from_millis(OSD_PREVIEW_WAIT_MS));
    drop(osd);

    if as_json {
        return print_json_value(
            &json!({
                "kind": canonical_kind,
                "scenario": target_scenario,
                "transport": "standalone",
                "dry_run": dry_run
            }),
            "osd-preview",
        );
    }

    println!("OSD önizleme tamamlandı: {canonical_kind} ({})", target_scenario.label_tr());
    Ok(())
}

fn print_driver_status_report(report: &DriverStatusReport) {
    println!("BravoCtl — Sürücü ve WMI/MOF Durumu");
    println!("══════════════════════════════════════════════════════════════");
    println!(
        "WINIO Özet   : {} | {}",
        report.short_label(),
        report.mof_label()
    );
    println!(
        "WINIO Servis : Kayıtlı={} | Çalışıyor={} | Bağımsız={}",
        if report.winio_registered { "Evet" } else { "Hayır" },
        if report.winio_running { "Evet" } else { "Hayır" },
        if report.is_standalone { "Evet" } else { "Hayır" }
    );
    println!(
        "WINIO Yol    : {}",
        report
            .winio_image_path
            .as_deref()
            .unwrap_or("(kayıtlı değil)")
    );
    let start_label = match report.winio_start_type {
        Some(0) => "0 (Boot)".to_string(),
        Some(1) => "1 (System)".to_string(),
        Some(2) => "2 (Auto)".to_string(),
        Some(3) => "3 (Demand/Manual)".to_string(),
        Some(4) => "4 (Disabled)".to_string(),
        Some(other) => other.to_string(),
        None => "(yok)".to_string(),
    };
    println!("WINIO Start  : {start_label}");
    println!(
        "Bağımsız Sys : Mevcut={} | SHA-256={}",
        if report.standalone_file_present { "Evet" } else { "Hayır" },
        if report.standalone_hash_ok { "Doğrulandı" } else { "Uyarı/Eksik" }
    );
    println!(
        "SysWOW64 MOF : Mevcut={} | SHA-256={} | Kayıt={}",
        if report.msiapcfg_present { "Evet" } else { "Hayır" },
        if report.msiapcfg_hash_ok { "Doğrulandı" } else { "Uyarı/Eksik" },
        if report.wmi_mof_ok { "Doğrulandı" } else { "Uyarı/Eksik" }
    );
    println!(
        "MofImagePath : {}",
        report.wmi_mof_path.as_deref().unwrap_or("(kayıtlı değil)")
    );
    if report.msi_bloat_services_present.is_empty() {
        println!("MSI Servis   : Kalıntı bloat servis tespit edilmedi");
    } else {
        println!(
            "MSI Servis   : {} adet mevcut ({})",
            report.msi_bloat_services_present.len(),
            report.msi_bloat_services_present.join(", ")
        );
    }
}

fn print_driver_action_report(report: &DriverActionReport) {
    let mode_tag = if report.dry_run { " [DRY-RUN]" } else { "" };
    println!(
        "BravoCtl — Sürücü İşlemi ({}){mode_tag} | Başarılı: {}",
        report.action,
        if report.success { "Evet" } else { "Hayır" }
    );
    println!("──────────────────────────────────────────────────────────────");
    for step in &report.steps {
        println!("  • {step}");
    }
    if !report.warnings.is_empty() {
        println!("Uyarılar:");
        for warning in &report.warnings {
            println!("  ! {warning}");
        }
    }
}

fn run_driver_status_command(as_json: bool) -> Result<()> {
    let report = driver::inspect_driver_status();
    if as_json {
        return print_json_value(
            &json!({
                "status": report,
                "short_label": report.short_label(),
                "mof_label": report.mof_label(),
            }),
            "driver-status",
        );
    }
    print_driver_status_report(&report);
    Ok(())
}

fn run_driver_install_command(
    source_dir: Option<PathBuf>,
    dry_run: bool,
    as_json: bool,
) -> Result<()> {
    let report = driver::install_standalone_driver(source_dir.as_deref(), dry_run)?;
    if as_json {
        return print_json_value(
            &serde_json::to_value(&report).map_err(|err| {
                ControllerError::Config(format!("driver-install JSON serileştirilemedi: {err}"))
            })?,
            "driver-install",
        );
    }
    print_driver_action_report(&report);
    Ok(())
}

fn run_driver_uninstall_command(dry_run: bool, as_json: bool) -> Result<()> {
    let report = driver::uninstall_standalone_driver(dry_run)?;
    if as_json {
        return print_json_value(
            &serde_json::to_value(&report).map_err(|err| {
                ControllerError::Config(format!("driver-uninstall JSON serileştirilemedi: {err}"))
            })?,
            "driver-uninstall",
        );
    }
    print_driver_action_report(&report);
    Ok(())
}

pub fn run_cli(command: Command, dry_run: bool, as_json: bool) -> Result<()> {
    match command {
        Command::Mcp => return mcp::run_mcp_stdio(dry_run),
        Command::McpInstall { config_path } => return run_mcp_install(config_path, as_json),
        Command::OsdPreview { kind, scenario } => {
            return run_osd_preview_command(&kind, scenario, dry_run, as_json);
        }
        Command::DriverStatus => return run_driver_status_command(as_json),
        Command::DriverInstall { source_dir } => {
            return run_driver_install_command(source_dir, dry_run, as_json);
        }
        Command::DriverUninstall => return run_driver_uninstall_command(dry_run, as_json),
        _ => {}
    }

    let mut controller = BravoController::open(dry_run)?;
    let prefix = if dry_run { "[DRY-RUN] " } else { "" };

    match command {
        Command::Mcp
        | Command::McpInstall { .. }
        | Command::OsdPreview { .. }
        | Command::DriverStatus
        | Command::DriverInstall { .. }
        | Command::DriverUninstall => {
            unreachable!("handled before opening controller")
        }
        Command::Watch {
            duration,
            interval_ms,
            save,
            label,
        } => {
            run_watch_command(&mut controller, duration, interval_ms, save, label, as_json)?;
        }
        Command::Analyze {
            last_seconds,
            session,
        } => {
            run_analyze_command(&mut controller, last_seconds, session, dry_run, as_json)?;
        }
        Command::Status => {
            let snap = controller.snapshot()?;
            if as_json {
                let json = serde_json::to_string_pretty(&snap).map_err(|err| {
                    ControllerError::Config(format!("Durum JSON olarak serileştirilemedi: {err}"))
                })?;
                println!("{json}");
            } else {
                let summary = controller.safety_summary();
                print_status_table(&snap, &summary);
            }
        }
        Command::Dump => {
            let snap = controller.snapshot()?;
            if !snap.has_full_dump {
                println!(
                    "Uyarı: Yalnızca WMI üzerinden erişilebilen EC alanları dolu (tam 256B döküm için WINIO gerekir)."
                );
            }
            if let Some(raw) = &snap.raw_ec {
                print!("{}", format_hex_dump(raw));
            } else {
                return Err(ControllerError::System(
                    "EC RAM ham dökümü alınamadı".to_string(),
                ));
            }
        }
        Command::Scenario { name } => {
            let scenario = parse_scenario(&name)?;
            controller.set_scenario(scenario)?;
            println!("{prefix}Senaryo uygulandı: {}", scenario.label_tr());
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::FanMode { mode } => {
            let fan_mode = parse_fan_mode(&mode)?;
            controller.set_fan_mode(fan_mode)?;
            println!("{prefix}Fan modu uygulandı: {}", fan_mode.label_tr());
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::CoolerBoost { state } => {
            let enabled = parse_on_off(&state, "Cooler Boost")?;
            controller.set_cooler_boost(enabled)?;
            println!("{prefix}Cooler Boost: {}", on_off_tr(enabled));
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::BatteryLimit { pct } => {
            controller.set_battery_limit(pct)?;
            println!("{prefix}Pil şarj sınırı ayarlandı: %{pct}");
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::KbBacklight { level } => {
            controller.set_kb_backlight(level)?;
            println!("{prefix}Klavye aydınlatma seviyesi ayarlandı: {level}/3");
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::WinFn { state } => {
            let swapped = parse_on_off(&state, "Win↔Fn")?;
            controller.set_win_fn_swap(swapped)?;
            println!("{prefix}Win↔Fn tuş takası: {}", on_off_tr(swapped));
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::Webcam { state } => {
            let enabled = parse_on_off(&state, "Webcam")?;
            controller.set_webcam(enabled)?;
            println!("{prefix}Web kamerası: {}", on_off_tr(enabled));
            print_audit_if_dry_run(&controller, dry_run);
        }
        Command::LowLatency { state } => {
            let enabled = parse_on_off(&state, "Low-Latency")?;
            controller.set_low_latency(enabled)?;
            println!("{prefix}Low-Latency (C-State): {}", on_off_tr(enabled));
        }
        Command::Brightness { pct } => {
            controller.set_brightness(pct)?;
            println!("{prefix}Ekran parlaklığı ayarlandı: %{pct}");
        }
        Command::Touchpad => {
            controller.toggle_touchpad()?;
            println!("{prefix}Touchpad (Fn+F3) kısayolu gönderildi.");
        }
        Command::Profile { name_or_id } => {
            controller.apply_custom_profile(&name_or_id)?;
            println!("{prefix}Özel profil uygulandı: {name_or_id}");
            print_audit_if_dry_run(&controller, dry_run);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parsers_accept_expected_values_and_reject_invalid() {
        assert_eq!(parse_scenario("extreme").expect("extreme"), Scenario::Extreme);
        assert_eq!(
            parse_scenario("super-battery").expect("super-battery"),
            Scenario::SuperBattery
        );
        assert!(parse_scenario("turbo-bogus").is_err());

        assert_eq!(
            parse_fan_mode("cooler-boost").expect("cb"),
            FanMode::CoolerBoost
        );
        assert_eq!(parse_fan_mode("advanced").expect("adv"), FanMode::Advanced);
        assert!(parse_fan_mode("manual-invalid").is_err());

        assert!(parse_on_off("on", "test").expect("on"));
        assert!(!parse_on_off("off", "test").expect("off"));
        assert!(parse_on_off("maybe", "test").is_err());
    }

    #[test]
    fn cli_parses_new_mcp_watch_analyze_and_osd_subcommands() {
        let mcp_args = CliArgs::try_parse_from(["bravo-ctl", "--dry-run", "mcp"]).expect("mcp");
        assert!(mcp_args.dry_run);
        assert!(matches!(mcp_args.command, Some(Command::Mcp)));

        let install_args = CliArgs::try_parse_from([
            "bravo-ctl",
            "mcp-install",
            "--config-path",
            r"C:\Temp\mcp_config.json",
        ])
        .expect("mcp-install");
        assert!(matches!(
            install_args.command,
            Some(Command::McpInstall { config_path: Some(_) })
        ));

        let watch_args = CliArgs::try_parse_from([
            "bravo-ctl",
            "--json",
            "watch",
            "--duration",
            "15",
            "--interval-ms",
            "500",
            "--save",
            "--label",
            "Oyun",
        ])
        .expect("watch");
        assert!(watch_args.json);
        assert!(matches!(
            watch_args.command,
            Some(Command::Watch {
                duration: 15,
                interval_ms: 500,
                save: true,
                label: Some(_),
            })
        ));

        let analyze_args = CliArgs::try_parse_from([
            "bravo-ctl",
            "analyze",
            "--last-seconds",
            "120",
        ])
        .expect("analyze");
        assert!(matches!(
            analyze_args.command,
            Some(Command::Analyze {
                last_seconds: Some(120),
                session: None,
            })
        ));

        let osd_args = CliArgs::try_parse_from([
            "bravo-ctl",
            "osd-preview",
            "--kind",
            "scenario",
            "--scenario",
            "extreme",
        ])
        .expect("osd-preview");
        assert!(matches!(
            osd_args.command,
            Some(Command::OsdPreview { kind, scenario: Some(_) }) if kind == "scenario"
        ));

        let drv_status = CliArgs::try_parse_from(["bravo-ctl", "--json", "driver-status"])
            .expect("driver-status");
        assert!(drv_status.json);
        assert!(matches!(drv_status.command, Some(Command::DriverStatus)));

        let drv_install = CliArgs::try_parse_from([
            "bravo-ctl",
            "--dry-run",
            "driver-install",
            "--source-dir",
            r"C:\ProgramData\BravoCtl\driver",
        ])
        .expect("driver-install");
        assert!(drv_install.dry_run);
        assert!(matches!(
            drv_install.command,
            Some(Command::DriverInstall { source_dir: Some(_) })
        ));

        let drv_uninstall = CliArgs::try_parse_from(["bravo-ctl", "--dry-run", "driver-uninstall"])
            .expect("driver-uninstall");
        assert!(drv_uninstall.dry_run);
        assert!(matches!(drv_uninstall.command, Some(Command::DriverUninstall)));
    }
}
