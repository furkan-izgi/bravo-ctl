use std::sync::{mpsc::Sender, Arc};

use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use crate::model::Scenario;

const TRAY_ICON_WIDTH: u32 = 32;
const TRAY_ICON_HEIGHT: u32 = 32;
const TRAY_ICON_RGBA: &[u8] = include_bytes!("../assets/tray_32.rgba");
const TRAY_ICON_EXPECTED_BYTES: usize = (TRAY_ICON_WIDTH * TRAY_ICON_HEIGHT * 4) as usize;
const MAX_TOOLTIP_UTF16_LEN: usize = 127;

const ID_SHOW_HIDE: &str = "show_hide";
const ID_HEADER_SCENARIOS: &str = "header_scenarios";
const ID_SCENARIO_EXTREME: &str = "scenario_extreme";
const ID_SCENARIO_BALANCED: &str = "scenario_balanced";
const ID_SCENARIO_SILENT: &str = "scenario_silent";
const ID_SCENARIO_SUPER_BATTERY: &str = "scenario_super_battery";
const ID_SCENARIO_USER: &str = "scenario_user";
const ID_COOLER_BOOST: &str = "cooler_boost";
const ID_LOW_LATENCY: &str = "low_latency";
const ID_BATTERY_60: &str = "battery_60";
const ID_BATTERY_80: &str = "battery_80";
const ID_BATTERY_100: &str = "battery_100";
const ID_QUIT: &str = "quit";

const LABEL_HEADER_SCENARIOS: &str = "Senaryo Modu (Ctrl+Alt+F7)";
const LABEL_SCENARIO_EXTREME: &str = "Performans";
const LABEL_SCENARIO_BALANCED: &str = "Dengeli";
const LABEL_SCENARIO_SILENT: &str = "Sessiz";
const LABEL_SCENARIO_USER: &str = "Özel (Oto Boost)";
const LABEL_SCENARIO_SUPER_BATTERY: &str = "Süper Pil";
const LABEL_COOLER_BOOST: &str = "Cooler Boost (Ctrl+Alt+F8)";
const LABEL_LOW_LATENCY: &str = "Düşük Gecikme (CPU Idle Kapat)";
const LABEL_BATTERY_60: &str = "Pil Limiti %60";
const LABEL_BATTERY_80: &str = "Pil Limiti %80";
const LABEL_BATTERY_100: &str = "Pil Limiti %100";

const BATTERY_LIMIT_60: u8 = 60;
const BATTERY_LIMIT_80: u8 = 80;
const BATTERY_LIMIT_100: u8 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    SetScenarioExtreme,
    SetScenarioBalanced,
    SetScenarioSilent,
    SetScenarioSuperBattery,
    SetScenarioUser,
    ToggleCoolerBoost,
    ToggleLowLatency,
    SetBatteryLimit(u8),
    Quit,
}

type WakeFn = Arc<dyn Fn() + Send + Sync + 'static>;

struct TrayMenuChecks {
    scenario_extreme: CheckMenuItem,
    scenario_balanced: CheckMenuItem,
    scenario_silent: CheckMenuItem,
    scenario_user: CheckMenuItem,
    scenario_super_battery: CheckMenuItem,
    cooler_boost: CheckMenuItem,
    low_latency: CheckMenuItem,
    battery_60: CheckMenuItem,
    battery_80: CheckMenuItem,
    battery_100: CheckMenuItem,
}

pub struct TrayManager {
    tray_icon: TrayIcon,
    checks: TrayMenuChecks,
}

impl TrayManager {
    pub fn new_with_wake(
        sender: Sender<TrayAction>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        Self::build(sender, Some(Arc::new(wake)))
    }

    fn build(sender: Sender<TrayAction>, wake: Option<WakeFn>) -> Result<Self, String> {
        let icon = load_embedded_icon()?;
        let (menu, checks) = build_context_menu()?;

        install_event_handlers(sender, wake);

        let tray_icon = TrayIconBuilder::new()
            .with_id("bravo-ctl-tray")
            .with_tooltip("BravoCtl — Hazırlanıyor")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|err| format!("Failed to create tray icon: {err}"))?;

        Ok(Self { tray_icon, checks })
    }

    pub fn update_tooltip(
        &self,
        cpu_temp: u8,
        gpu_temp: u8,
        cpu_rpm: u32,
        gpu_rpm: u32,
        scenario: &str,
    ) {
        let full = format!(
            "BravoCtl | CPU {cpu_temp}°C · {cpu_rpm} RPM | GPU {gpu_temp}°C · {gpu_rpm} RPM | {scenario}"
        );
        let tooltip = truncate_utf16_chars(&full, MAX_TOOLTIP_UTF16_LEN);
        if let Err(err) = self.tray_icon.set_tooltip(Some(tooltip)) {
            eprintln!("[tray] failed to update tooltip: {err}");
        }
    }

    pub fn update_checks(
        &self,
        scenario: Scenario,
        cooler_boost: bool,
        low_latency: bool,
        battery_limit_pct: u8,
    ) {
        self.checks
            .scenario_extreme
            .set_checked(scenario == Scenario::Extreme);
        self.checks
            .scenario_balanced
            .set_checked(scenario == Scenario::Balanced);
        self.checks
            .scenario_silent
            .set_checked(scenario == Scenario::Silent);
        self.checks
            .scenario_user
            .set_checked(scenario == Scenario::User);
        self.checks
            .scenario_super_battery
            .set_checked(scenario == Scenario::SuperBattery);
        self.checks.cooler_boost.set_checked(cooler_boost);
        self.checks.low_latency.set_checked(low_latency);
        self.checks
            .battery_60
            .set_checked(battery_limit_pct == BATTERY_LIMIT_60);
        self.checks
            .battery_80
            .set_checked(battery_limit_pct == BATTERY_LIMIT_80);
        self.checks
            .battery_100
            .set_checked(battery_limit_pct == BATTERY_LIMIT_100);
    }
}

impl Drop for TrayManager {
    fn drop(&mut self) {
        MenuEvent::set_event_handler::<fn(MenuEvent)>(None);
        TrayIconEvent::set_event_handler::<fn(TrayIconEvent)>(None);
    }
}

pub fn parse_menu_id(id: &str) -> Option<TrayAction> {
    match id {
        ID_SHOW_HIDE => Some(TrayAction::ToggleWindow),
        ID_SCENARIO_EXTREME => Some(TrayAction::SetScenarioExtreme),
        ID_SCENARIO_BALANCED => Some(TrayAction::SetScenarioBalanced),
        ID_SCENARIO_SILENT => Some(TrayAction::SetScenarioSilent),
        ID_SCENARIO_SUPER_BATTERY => Some(TrayAction::SetScenarioSuperBattery),
        ID_SCENARIO_USER => Some(TrayAction::SetScenarioUser),
        ID_COOLER_BOOST => Some(TrayAction::ToggleCoolerBoost),
        ID_LOW_LATENCY => Some(TrayAction::ToggleLowLatency),
        ID_BATTERY_60 => Some(TrayAction::SetBatteryLimit(BATTERY_LIMIT_60)),
        ID_BATTERY_80 => Some(TrayAction::SetBatteryLimit(BATTERY_LIMIT_80)),
        ID_BATTERY_100 => Some(TrayAction::SetBatteryLimit(BATTERY_LIMIT_100)),
        ID_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

fn load_embedded_icon() -> Result<Icon, String> {
    if TRAY_ICON_RGBA.len() != TRAY_ICON_EXPECTED_BYTES {
        return Err(format!(
            "Embedded tray icon size mismatch: expected {TRAY_ICON_EXPECTED_BYTES} bytes, got {}",
            TRAY_ICON_RGBA.len()
        ));
    }
    Icon::from_rgba(TRAY_ICON_RGBA.to_vec(), TRAY_ICON_WIDTH, TRAY_ICON_HEIGHT)
        .map_err(|err| format!("Failed to decode embedded tray icon RGBA: {err}"))
}

fn build_context_menu() -> Result<(Menu, TrayMenuChecks), String> {
    let menu = Menu::new();
    let show_hide = MenuItem::with_id(MenuId::new(ID_SHOW_HIDE), "Göster / Gizle", true, None);
    let sep1 = PredefinedMenuItem::separator();

    let header_scenarios = MenuItem::with_id(
        MenuId::new(ID_HEADER_SCENARIOS),
        LABEL_HEADER_SCENARIOS,
        false,
        None,
    );
    let scenario_extreme = CheckMenuItem::with_id(
        MenuId::new(ID_SCENARIO_EXTREME),
        LABEL_SCENARIO_EXTREME,
        true,
        false,
        None,
    );
    let scenario_balanced = CheckMenuItem::with_id(
        MenuId::new(ID_SCENARIO_BALANCED),
        LABEL_SCENARIO_BALANCED,
        true,
        true,
        None,
    );
    let scenario_silent = CheckMenuItem::with_id(
        MenuId::new(ID_SCENARIO_SILENT),
        LABEL_SCENARIO_SILENT,
        true,
        false,
        None,
    );
    let scenario_user = CheckMenuItem::with_id(
        MenuId::new(ID_SCENARIO_USER),
        LABEL_SCENARIO_USER,
        true,
        false,
        None,
    );
    let scenario_super_battery = CheckMenuItem::with_id(
        MenuId::new(ID_SCENARIO_SUPER_BATTERY),
        LABEL_SCENARIO_SUPER_BATTERY,
        true,
        false,
        None,
    );

    let sep_toggles = PredefinedMenuItem::separator();
    let cooler_boost = CheckMenuItem::with_id(
        MenuId::new(ID_COOLER_BOOST),
        LABEL_COOLER_BOOST,
        true,
        false,
        None,
    );
    let low_latency = CheckMenuItem::with_id(
        MenuId::new(ID_LOW_LATENCY),
        LABEL_LOW_LATENCY,
        true,
        false,
        None,
    );

    let sep2 = PredefinedMenuItem::separator();
    let battery_60 = CheckMenuItem::with_id(
        MenuId::new(ID_BATTERY_60),
        LABEL_BATTERY_60,
        true,
        false,
        None,
    );
    let battery_80 = CheckMenuItem::with_id(
        MenuId::new(ID_BATTERY_80),
        LABEL_BATTERY_80,
        true,
        false,
        None,
    );
    let battery_100 = CheckMenuItem::with_id(
        MenuId::new(ID_BATTERY_100),
        LABEL_BATTERY_100,
        true,
        true,
        None,
    );

    let sep3 = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id(MenuId::new(ID_QUIT), "Çıkış", true, None);

    let items: [&dyn tray_icon::menu::IsMenuItem; 17] = [
        &show_hide,
        &sep1,
        &header_scenarios,
        &scenario_extreme,
        &scenario_balanced,
        &scenario_silent,
        &scenario_user,
        &scenario_super_battery,
        &sep_toggles,
        &cooler_boost,
        &low_latency,
        &sep2,
        &battery_60,
        &battery_80,
        &battery_100,
        &sep3,
        &quit,
    ];

    for item in items {
        menu.append(item)
            .map_err(|err| format!("Failed to append tray menu item: {err}"))?;
    }

    let checks = TrayMenuChecks {
        scenario_extreme,
        scenario_balanced,
        scenario_silent,
        scenario_user,
        scenario_super_battery,
        cooler_boost,
        low_latency,
        battery_60,
        battery_80,
        battery_100,
    };

    Ok((menu, checks))
}

fn install_event_handlers(sender: Sender<TrayAction>, wake: Option<WakeFn>) {
    let menu_sender = sender.clone();
    let menu_wake = wake.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some(action) = parse_menu_id(event.id.as_ref()) {
            dispatch_action(&menu_sender, menu_wake.as_deref(), action);
        }
    }));

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            dispatch_action(&sender, wake.as_deref(), TrayAction::ToggleWindow);
        }
    }));
}

fn dispatch_action(
    sender: &Sender<TrayAction>,
    wake: Option<&(dyn Fn() + Send + Sync + 'static)>,
    action: TrayAction,
) {
    if let Err(err) = sender.send(action) {
        eprintln!("[tray] failed to forward action {action:?}: {err}");
        return;
    }
    if let Some(wake_cb) = wake {
        wake_cb();
    }
}

fn truncate_utf16_chars(input: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut units = 0usize;
    for ch in input.chars() {
        let len = ch.len_utf16();
        if units + len > max_units {
            break;
        }
        out.push(ch);
        units += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_menu_ids_cover_all_actions() {
        assert_eq!(parse_menu_id(ID_SHOW_HIDE), Some(TrayAction::ToggleWindow));
        assert_eq!(
            parse_menu_id(ID_SCENARIO_EXTREME),
            Some(TrayAction::SetScenarioExtreme)
        );
        assert_eq!(
            parse_menu_id(ID_SCENARIO_BALANCED),
            Some(TrayAction::SetScenarioBalanced)
        );
        assert_eq!(
            parse_menu_id(ID_SCENARIO_SILENT),
            Some(TrayAction::SetScenarioSilent)
        );
        assert_eq!(
            parse_menu_id(ID_SCENARIO_SUPER_BATTERY),
            Some(TrayAction::SetScenarioSuperBattery)
        );
        assert_eq!(
            parse_menu_id(ID_SCENARIO_USER),
            Some(TrayAction::SetScenarioUser)
        );
        assert_eq!(
            parse_menu_id(ID_COOLER_BOOST),
            Some(TrayAction::ToggleCoolerBoost)
        );
        assert_eq!(
            parse_menu_id(ID_LOW_LATENCY),
            Some(TrayAction::ToggleLowLatency)
        );
        assert_eq!(
            parse_menu_id(ID_BATTERY_60),
            Some(TrayAction::SetBatteryLimit(60))
        );
        assert_eq!(
            parse_menu_id(ID_BATTERY_80),
            Some(TrayAction::SetBatteryLimit(80))
        );
        assert_eq!(
            parse_menu_id(ID_BATTERY_100),
            Some(TrayAction::SetBatteryLimit(100))
        );
        assert_eq!(parse_menu_id(ID_QUIT), Some(TrayAction::Quit));
        assert_eq!(parse_menu_id("unknown"), None);
    }

    #[test]
    fn embedded_icon_rgba_has_exact_32x32_size() {
        assert_eq!(TRAY_ICON_RGBA.len(), TRAY_ICON_EXPECTED_BYTES);
    }

    #[test]
    fn tooltip_truncation_respects_utf16_limit() {
        let long = "°".repeat(200);
        let truncated = truncate_utf16_chars(&long, MAX_TOOLTIP_UTF16_LEN);
        assert!(truncated.encode_utf16().count() <= MAX_TOOLTIP_UTF16_LEN);
    }

    #[test]
    fn tray_labels_include_turkish_terminology_and_shortcut_hints() {
        assert_eq!(parse_menu_id(ID_HEADER_SCENARIOS), None);
        assert!(LABEL_HEADER_SCENARIOS.contains("Ctrl+Alt+F7"));
        assert!(LABEL_COOLER_BOOST.contains("Ctrl+Alt+F8"));
        assert_eq!(LABEL_SCENARIO_EXTREME, "Performans");
        assert_eq!(LABEL_SCENARIO_USER, "Özel (Oto Boost)");
        assert!(LABEL_LOW_LATENCY.starts_with("Düşük Gecikme"));
    }
}
