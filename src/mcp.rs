use std::io::{self, BufRead, Write};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{Local, Utc};
use serde_json::{json, Value};

use crate::analytics::analyze_samples;
use crate::cli::{parse_fan_mode, parse_scenario};
use crate::controller::{format_hex_dump, BravoController, CURVE_POINTS_COUNT};
use crate::ec::registers::{REG_BATTERY_LIMIT, REG_WIN_FN_SWAP};
use crate::ipc;
use crate::model::{
    AiActionLogEntry, ControllerError, FanMode, Result, RollbackSnapshot, Scenario, SessionMeta,
    TelemetrySample, TelemetrySnapshot,
};
use crate::system_win;
use crate::telemetry_store::{sample_from_snapshot, TelemetryStore};

pub use crate::ipc::IPC_PIPE_NAME;

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];
const SERVER_NAME: &str = "bravo-ctl";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

const JSONRPC_PARSE_ERROR: i32 = -32700;
const JSONRPC_INVALID_REQUEST: i32 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
const JSONRPC_INVALID_PARAMS: i32 = -32602;

const WRITE_GATE_ERROR_TR: &str =
    "AI yazma izni kapalı (UI -> AI & Kayıt -> AI Yazma İzni)";

const RESOURCE_LIVE: &str = "bravo://telemetry/live";
const RESOURCE_ANALYSIS_5M: &str = "bravo://telemetry/analysis/5m";
const RESOURCE_CONFIG: &str = "bravo://config";

#[derive(Clone, Debug)]
pub enum McpUiNotify {
    RefreshOnly,
    ShowScenario { target: Scenario, source: String },
    ShowCoolerBoost { enabled: bool, source: String },
    ShowInfo { title: String, subtitle: String, source: String },
    RecordingChanged,
}

pub struct McpExecutor {
    dry_run: bool,
    use_gui_ipc: bool,
    local: Option<(BravoController, TelemetryStore)>,
}

impl McpExecutor {
    pub fn new(dry_run: bool) -> Self {
        Self {
            dry_run,
            // Never forward explicit dry-run MCP invocations to a potentially live GUI instance.
            use_gui_ipc: !dry_run,
            local: None,
        }
    }

    #[cfg(test)]
    pub fn with_local(controller: BravoController, store: TelemetryStore) -> Self {
        Self {
            dry_run: controller.is_dry_run(),
            use_gui_ipc: false,
            local: Some((controller, store)),
        }
    }

    pub fn call_tool(
        &mut self,
        name: &str,
        params: &Value,
    ) -> std::result::Result<Value, String> {
        if self.use_gui_ipc {
            if let Some(ipc_result) = ipc::call_gui_ipc(name, params) {
                return ipc_result.map(|val| annotate_transport(val, "gui_ipc"));
            }
        }

        if self.local.is_none() {
            let controller = BravoController::open(self.dry_run)
                .map_err(|err| format!("Standalone denetleyici açılamadı: {err}"))?;
            let store = TelemetryStore::new();
            self.local = Some((controller, store));
        }

        let (controller, store) = self
            .local
            .as_mut()
            .expect("local executor initialized above");
        dispatch_local_rpc(controller, store, name, params, None)
            .map(|val| annotate_transport(val, "standalone"))
    }
}

fn annotate_transport(mut value: Value, transport: &str) -> Value {
    if let Some(obj) = value.as_object_mut() {
        obj.insert("transport".to_string(), Value::String(transport.to_string()));
    }
    value
}

pub fn run_mcp_stdio(dry_run: bool) -> Result<()> {
    eprintln!(
        "[bravo-ctl mcp] stdio sunucusu başlatıldı (dry_run={dry_run}, pipe={IPC_PIPE_NAME})"
    );
    let mut executor = McpExecutor::new(dry_run);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let line = line_res
            .map_err(|err| ControllerError::Io(format!("MCP stdin okuma hatası: {err}")))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) = handle_jsonrpc_message(&mut executor, trimmed) {
            let encoded = serde_json::to_string(&response).map_err(|err| {
                ControllerError::Config(format!("MCP yanıt JSON serileştirilemedi: {err}"))
            })?;
            out.write_all(encoded.as_bytes())
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
                .map_err(|err| ControllerError::Io(format!("MCP stdout yazma hatası: {err}")))?;
        }
    }

    Ok(())
}

pub fn handle_jsonrpc_message(executor: &mut McpExecutor, raw_line: &str) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw_line) {
        Ok(val) => val,
        Err(err) => {
            return Some(jsonrpc_error(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("JSON ayrıştırma hatası: {err}"),
            ));
        }
    };

    let Some(obj) = parsed.as_object() else {
        return Some(jsonrpc_error(
            Value::Null,
            JSONRPC_INVALID_REQUEST,
            "JSON-RPC isteği bir nesne olmalıdır",
        ));
    };

    let id_opt = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return id_opt.map(|id| {
            jsonrpc_error(
                id,
                JSONRPC_INVALID_REQUEST,
                "JSON-RPC 'method' alanı eksik veya geçersiz",
            )
        });
    };
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (including notifications/initialized) carry no id and expect no response.
    let Some(id) = id_opt else {
        return None;
    };

    let response = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                DEFAULT_PROTOCOL_VERSION
            };
            jsonrpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": {},
                        "resources": {}
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION
                    }
                }),
            )
        }
        "ping" => jsonrpc_result(id, json!({})),
        "tools/list" => jsonrpc_result(id, json!({ "tools": tool_definitions() })),
        "tools/call" => handle_tools_call(executor, id, &params),
        "resources/list" => jsonrpc_result(id, json!({ "resources": resource_definitions() })),
        "resources/read" => handle_resources_read(executor, id, &params),
        other => jsonrpc_error(
            id,
            JSONRPC_METHOD_NOT_FOUND,
            format!("Desteklenmeyen JSON-RPC metodu: {other}"),
        ),
    };

    Some(response)
}

fn handle_tools_call(executor: &mut McpExecutor, id: Value, params: &Value) -> Value {
    let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
        return jsonrpc_error(
            id,
            JSONRPC_INVALID_PARAMS,
            "tools/call için 'name' alanı zorunludur",
        );
    };

    if !is_known_tool(tool_name) {
        return jsonrpc_error(
            id,
            JSONRPC_INVALID_PARAMS,
            format!("Bilinmeyen araç: {tool_name}"),
        );
    }

    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match executor.call_tool(tool_name, &arguments) {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value)
                .unwrap_or_else(|err| format!("{{\"serialization_error\":\"{err}\"}}"));
            jsonrpc_result(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false
                }),
            )
        }
        Err(err) => {
            let text = serde_json::to_string_pretty(&json!({ "error": err }))
                .unwrap_or(err);
            jsonrpc_result(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": true
                }),
            )
        }
    }
}

fn handle_resources_read(executor: &mut McpExecutor, id: Value, params: &Value) -> Value {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return jsonrpc_error(
            id,
            JSONRPC_INVALID_PARAMS,
            "resources/read için 'uri' alanı zorunludur",
        );
    };

    let call_res = match uri {
        RESOURCE_LIVE => executor.call_tool("bravo_get_snapshot", &json!({})),
        RESOURCE_ANALYSIS_5M => executor.call_tool(
            "bravo_analyze_thermals",
            &json!({ "source": "ring_buffer", "last_seconds": 300 }),
        ),
        RESOURCE_CONFIG => executor.call_tool("bravo_get_config", &json!({})),
        other => {
            return jsonrpc_error(
                id,
                JSONRPC_INVALID_PARAMS,
                format!("Bilinmeyen kaynak URI: {other}"),
            );
        }
    };

    match call_res {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value)
                .unwrap_or_else(|err| format!("{{\"serialization_error\":\"{err}\"}}"));
            jsonrpc_result(
                id,
                json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": text
                    }]
                }),
            )
        }
        Err(err) => jsonrpc_error(id, -32000, format!("Kaynak okunamadı ({uri}): {err}")),
    }
}

fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn resource_definitions() -> Value {
    json!([
        {
            "uri": RESOURCE_LIVE,
            "name": "Canlı Telemetri",
            "description": "CPU/GPU sıcaklıkları, RPM, fan görev yüzdeleri, senaryo, pil ve sistem bayraklarının canlı görüntüsü.",
            "mimeType": "application/json"
        },
        {
            "uri": RESOURCE_ANALYSIS_5M,
            "name": "5 Dakikalık Termal Analiz",
            "description": "Bellekteki son 300 saniyelik halka tampon üzerinde hesaplanan termal analiz ve eğri önerileri.",
            "mimeType": "application/json"
        },
        {
            "uri": RESOURCE_CONFIG,
            "name": "BravoCtl Yapılandırması",
            "description": "Kayıtlı özel profiller, AI yazma izni, OSD ve geri alma (rollback) durumu.",
            "mimeType": "application/json"
        }
    ])
}

pub fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "bravo_get_snapshot"
            | "bravo_get_history"
            | "bravo_watch_telemetry"
            | "bravo_start_recording"
            | "bravo_stop_recording"
            | "bravo_list_sessions"
            | "bravo_analyze_thermals"
            | "bravo_get_config"
            | "bravo_set_scenario"
            | "bravo_set_fan_mode"
            | "bravo_set_cooler_boost"
            | "bravo_set_fan_curve"
            | "bravo_set_hardware"
            | "bravo_manage_profiles"
            | "bravo_rollback_last_ai_change"
            | "bravo_get_diagnostics"
            | "bravo_preview_osd"
    )
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "bravo_get_snapshot",
            "description": "Read live CPU/GPU temperatures, RPMs, fan duties, curves, battery telemetry, active scenario, low_latency, brightness_pct, ai_allow_writes, ring_sample_count, and active_recording.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_get_history",
            "description": "Query recent telemetry samples from the in-memory ring buffer with optional peak-preserving downsampling.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "last_seconds": { "type": "integer", "minimum": 0, "default": 300 },
                    "max_points": { "type": "integer", "minimum": 0, "default": 180 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_watch_telemetry",
            "description": "Actively sample hardware telemetry for duration_sec (1..120s) at interval_ms (250..5000ms), optionally save as a JSONL session, and return samples with ThermalAnalysisReport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "duration_sec": { "type": "integer", "minimum": 1, "maximum": 120, "default": 10 },
                    "interval_ms": { "type": "integer", "minimum": 250, "maximum": 5000, "default": 1000 },
                    "save_session": { "type": "boolean", "default": false },
                    "label": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_start_recording",
            "description": "Start a background JSONL telemetry recording session (duration_sec 0=manual..7200, interval_ms 250..5000).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "duration_sec": { "type": "integer", "minimum": 0, "maximum": 7200, "default": 300 },
                    "interval_ms": { "type": "integer", "minimum": 250, "maximum": 5000, "default": 1000 },
                    "label": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_stop_recording",
            "description": "Stop the active JSONL recording session, load its samples, and return session metadata plus ThermalAnalysisReport.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_list_sessions",
            "description": "List saved telemetry recording sessions sorted newest first.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_analyze_thermals",
            "description": "Compute ThermalAnalysisReport (stats, OLS slope, hunting score, findings, curve suggestions) from the ring buffer or a saved session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["ring_buffer", "session"], "default": "ring_buffer" },
                    "last_seconds": { "type": "integer", "minimum": 0, "default": 300 },
                    "session_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_get_config",
            "description": "Return AppConfig, rollback availability/summary, and dry_run state.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_set_scenario",
            "description": "Switch MSI performance scenario (requires ai_allow_writes). Saves rollback snapshot first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scenario": { "type": "string", "enum": ["extreme", "balanced", "silent", "super-battery", "user"] },
                    "show_osd": { "type": "boolean", "default": true }
                },
                "required": ["scenario"],
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_set_fan_mode",
            "description": "Set EC fan mode (requires ai_allow_writes). Saves rollback snapshot first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["auto", "silent", "advanced", "cooler-boost"] }
                },
                "required": ["mode"],
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_set_cooler_boost",
            "description": "Enable or disable Cooler Boost (requires ai_allow_writes and thermal safety guard). Saves rollback snapshot first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean" },
                    "show_osd": { "type": "boolean", "default": true }
                },
                "required": ["enabled"],
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_set_fan_curve",
            "description": "Update 7-point CPU and/or GPU fan curves including HW PT 7 (requires ai_allow_writes and thermal guards). Saves rollback snapshot first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cpu_temps": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 }, "minItems": 7, "maxItems": 7 },
                    "cpu_speeds": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 }, "minItems": 7, "maxItems": 7 },
                    "gpu_temps": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 }, "minItems": 7, "maxItems": 7 },
                    "gpu_speeds": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 }, "minItems": 7, "maxItems": 7 },
                    "switch_to_advanced": { "type": "boolean", "default": true },
                    "enforce_monotonic": { "type": "boolean", "default": true }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_set_hardware",
            "description": "Adjust hardware toggles and limits (battery_limit, kb_backlight, low_latency, win_fn_swap, webcam, panel_od, brightness). Requires ai_allow_writes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "battery_limit": { "type": "integer", "minimum": 50, "maximum": 100 },
                    "kb_backlight": { "type": "integer", "minimum": 0, "maximum": 3 },
                    "low_latency": { "type": "boolean" },
                    "win_fn_swap": { "type": "boolean" },
                    "webcam": { "type": "boolean" },
                    "panel_od": { "type": "boolean" },
                    "brightness": { "type": "integer", "minimum": 0, "maximum": 100 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_manage_profiles",
            "description": "List, apply, save, or delete custom fan profiles. Mutating actions require ai_allow_writes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "apply", "save", "delete"] },
                    "name_or_id": { "type": "string" },
                    "name": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_rollback_last_ai_change",
            "description": "Restore hardware state from the last captured AI rollback snapshot (requires ai_allow_writes).",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_get_diagnostics",
            "description": "Return EC firmware version, backend kind, signature status, safety summary, EC audit log, AI action log, and optional 256-byte EC hex dump.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_ec_dump": { "type": "boolean", "default": false }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "bravo_preview_osd",
            "description": "Trigger an animated OSD overlay preview in the running GUI (scenario, cooler_boost, or info).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["scenario", "cooler_boost", "info"], "default": "scenario" },
                    "scenario": { "type": "string", "enum": ["extreme", "balanced", "silent", "super-battery", "user"] },
                    "cooler_boost": { "type": "boolean" },
                    "title": { "type": "string" },
                    "subtitle": { "type": "string" }
                },
                "additionalProperties": false
            }
        }
    ])
}

/// Dispatches an RPC call against a shared GUI `Mutex<BravoController>`, releasing the controller
/// mutex between sample sleeps during long-running `bravo_watch_telemetry` calls (up to 120s)
/// so the Slint main thread, tray menu, and emergency hotkeys never block.
pub fn dispatch_shared_rpc(
    controller: &Mutex<BravoController>,
    store: &TelemetryStore,
    method: &str,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> std::result::Result<Value, String> {
    if method == "bravo_watch_telemetry" {
        let dry_run = controller
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_dry_run();
        let result = handle_watch_telemetry_with(store, params, ui_notify, || {
            controller
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot()
        });
        match &result {
            Ok((_, summary)) => log_ai_action(store, method, summary, "TAMAM", dry_run, false),
            Err(err) => log_ai_action(store, method, err, "HATA", dry_run, false),
        }
        return result.map(|(value, _summary)| value);
    }

    let mut guard = controller.lock().unwrap_or_else(|e| e.into_inner());
    dispatch_local_rpc(&mut guard, store, method, params, ui_notify)
}

pub fn dispatch_local_rpc(
    controller: &mut BravoController,
    store: &TelemetryStore,
    method: &str,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> std::result::Result<Value, String> {
    let dry_run = controller.is_dry_run();
    let is_write = is_mutating_call(method, params);

    if is_write && !controller.store.config.ai_allow_writes {
        log_ai_action(
            store,
            method,
            WRITE_GATE_ERROR_TR,
            "REDDEDİLDİ",
            dry_run,
            false,
        );
        return Err(WRITE_GATE_ERROR_TR.to_string());
    }

    let reversible = is_write && method != "bravo_rollback_last_ai_change";
    let result = match method {
        "bravo_get_snapshot" => handle_get_snapshot(controller, store),
        "bravo_get_history" => handle_get_history(store, params),
        "bravo_watch_telemetry" => handle_watch_telemetry(controller, store, params, ui_notify),
        "bravo_start_recording" => handle_start_recording(store, params, ui_notify),
        "bravo_stop_recording" => handle_stop_recording(controller, store, ui_notify),
        "bravo_list_sessions" => handle_list_sessions(store),
        "bravo_analyze_thermals" => handle_analyze_thermals(controller, store, params),
        "bravo_get_config" => handle_get_config(controller, store),
        "bravo_set_scenario" => handle_set_scenario(controller, store, params, ui_notify),
        "bravo_set_fan_mode" => handle_set_fan_mode(controller, store, params, ui_notify),
        "bravo_set_cooler_boost" => handle_set_cooler_boost(controller, store, params, ui_notify),
        "bravo_set_fan_curve" => handle_set_fan_curve(controller, store, params, ui_notify),
        "bravo_set_hardware" => handle_set_hardware(controller, store, params, ui_notify),
        "bravo_manage_profiles" => handle_manage_profiles(controller, store, params, ui_notify),
        "bravo_rollback_last_ai_change" => {
            // Ensure immediate back-to-back AI undo clears SafetyGuard::MIN_WRITE_INTERVAL_MS (25ms).
            thread::sleep(Duration::from_millis(30));
            handle_rollback_last_ai_change(controller, store, ui_notify)
        }
        "bravo_get_diagnostics" => handle_get_diagnostics(controller, store, params),
        "bravo_preview_osd" => handle_preview_osd(controller, params, ui_notify),
        other => Err(format!("Bilinmeyen RPC aracı: {other}")),
    };

    match &result {
        Ok((_, summary)) => {
            let status = if is_write && dry_run { "DRY-RUN" } else { "TAMAM" };
            log_ai_action(store, method, summary, status, dry_run, reversible);
        }
        Err(err) => {
            log_ai_action(store, method, err, "HATA", dry_run, false);
        }
    }

    result.map(|(value, _summary)| value)
}

fn is_mutating_call(method: &str, params: &Value) -> bool {
    match method {
        "bravo_set_scenario"
        | "bravo_set_fan_mode"
        | "bravo_set_cooler_boost"
        | "bravo_set_fan_curve"
        | "bravo_set_hardware"
        | "bravo_rollback_last_ai_change" => true,
        "bravo_manage_profiles" => params
            .get("action")
            .and_then(Value::as_str)
            .map(|act| !act.eq_ignore_ascii_case("list"))
            .unwrap_or(false),
        _ => false,
    }
}

fn log_ai_action(
    store: &TelemetryStore,
    tool: &str,
    summary: &str,
    status: &str,
    dry_run: bool,
    reversible: bool,
) {
    store.push_ai_action(AiActionLogEntry {
        timestamp: Local::now().format("%H:%M:%S").to_string(),
        tool: tool.to_string(),
        summary: summary.to_string(),
        status: status.to_string(),
        dry_run,
        reversible,
    });
}

fn capture_rollback_snapshot(
    controller: &mut BravoController,
    reason: &str,
) -> std::result::Result<RollbackSnapshot, String> {
    let snap = controller.snapshot().map_err(|err| err.to_string())?;
    Ok(RollbackSnapshot {
        captured_at: Utc::now().to_rfc3339(),
        reason: reason.to_string(),
        scenario: snap.scenario,
        fan_mode: snap.fan_mode,
        cooler_boost: snap.cooler_boost,
        cpu_curve: snap.cpu_curve,
        gpu_curve: snap.gpu_curve,
        battery_limit_pct: snap.battery_limit_pct,
        kb_backlight: snap.kb_backlight,
        low_latency: system_win::read_low_latency().ok(),
        win_fn_swap: snap.win_fn_swap,
        webcam_enabled: snap.webcam_enabled,
        panel_od: snap.panel_od,
        brightness_pct: system_win::read_brightness(),
    })
}

fn notify_ui(ui_notify: Option<&dyn Fn(McpUiNotify)>, event: McpUiNotify) {
    if let Some(cb) = ui_notify {
        cb(event);
    }
}

type ToolOutcome = std::result::Result<(Value, String), String>;

fn handle_get_snapshot(controller: &mut BravoController, store: &TelemetryStore) -> ToolOutcome {
    let snap = controller.snapshot().map_err(|err| err.to_string())?;
    let summary = format!(
        "CPU {} °C ({} RPM) · GPU {} °C ({} RPM) · {}",
        snap.cpu_temp_c,
        snap.cpu_rpm,
        snap.gpu_temp_c,
        snap.gpu_rpm,
        snap.scenario.label_tr()
    );
    let mut val = serde_json::to_value(&snap)
        .map_err(|err| format!("Snapshot serileştirilemedi: {err}"))?;
    let low_latency = system_win::read_low_latency().ok();
    let brightness_pct = system_win::read_brightness();
    if let Some(obj) = val.as_object_mut() {
        obj.insert("low_latency".to_string(), json!(low_latency));
        obj.insert("brightness_pct".to_string(), json!(brightness_pct));
        obj.insert(
            "ai_allow_writes".to_string(),
            json!(controller.store.config.ai_allow_writes),
        );
        obj.insert("ring_sample_count".to_string(), json!(store.ring_len()));
        obj.insert(
            "active_recording".to_string(),
            json!(store.active_recording()),
        );
    }
    Ok((val, summary))
}

fn handle_get_history(store: &TelemetryStore, params: &Value) -> ToolOutcome {
    let last_seconds = params
        .get("last_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(300);
    let max_points = params
        .get("max_points")
        .and_then(Value::as_u64)
        .unwrap_or(180) as usize;
    let samples = store.query_ring(last_seconds, max_points);
    let summary = format!("{} örnek (son {last_seconds}s)", samples.len());
    Ok((
        json!({
            "last_seconds": last_seconds,
            "max_points": max_points,
            "ring_sample_count": store.ring_len(),
            "samples": samples
        }),
        summary,
    ))
}

fn handle_watch_telemetry(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    handle_watch_telemetry_with(store, params, ui_notify, || controller.snapshot())
}

fn handle_watch_telemetry_with<F>(
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
    mut read_snapshot: F,
) -> ToolOutcome
where
    F: FnMut() -> Result<TelemetrySnapshot>,
{
    let duration_sec = params
        .get("duration_sec")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 120);
    let interval_ms = params
        .get("interval_ms")
        .and_then(Value::as_u64)
        .unwrap_or(1000)
        .clamp(250, 5000);
    let save_session = params
        .get("save_session")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let label = params
        .get("label")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let mut finalized_session: Option<SessionMeta> = None;
    if save_session {
        store
            .start_recording(duration_sec, interval_ms, label)
            .map_err(|err| err.to_string())?;
        notify_ui(ui_notify, McpUiNotify::RecordingChanged);
    }

    let deadline = Instant::now() + Duration::from_secs(duration_sec);
    let interval = Duration::from_millis(interval_ms);
    let mut samples: Vec<TelemetrySample> = Vec::new();
    let mut last_curves;

    loop {
        let tick_start = Instant::now();
        let snap = match read_snapshot() {
            Ok(s) => s,
            Err(err) => {
                if save_session && finalized_session.is_none() {
                    if let Err(stop_err) = store.stop_recording() {
                        eprintln!("[mcp] watch cleanup stop_recording failed: {stop_err}");
                    }
                    notify_ui(ui_notify, McpUiNotify::RecordingChanged);
                }
                return Err(err.to_string());
            }
        };
        let low_latency = system_win::read_low_latency().unwrap_or(false);
        let sample = sample_from_snapshot(&snap, low_latency);
        last_curves = Some((snap.cpu_curve, snap.gpu_curve));
        if let Some(meta) = store.push_sample(sample.clone()) {
            finalized_session = Some(meta);
        }
        samples.push(sample);

        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let elapsed_tick = now.saturating_duration_since(tick_start);
        let sleep_budget = interval.saturating_sub(elapsed_tick);
        let remaining = deadline.saturating_duration_since(now);
        let wait = sleep_budget.min(remaining);
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }

    if save_session && finalized_session.is_none() {
        finalized_session = store.stop_recording().map_err(|err| err.to_string())?;
    }
    if save_session {
        notify_ui(ui_notify, McpUiNotify::RecordingChanged);
    }

    let (cpu_ref, gpu_ref) = match &last_curves {
        Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
        None => (None, None),
    };
    let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);
    let summary = format!(
        "{duration_sec}s izlendi · {} örnek · skor {}/100",
        samples.len(),
        analysis.overall_health_score
    );
    Ok((
        json!({
            "duration_sec": duration_sec,
            "interval_ms": interval_ms,
            "samples": samples,
            "analysis": analysis,
            "session": finalized_session
        }),
        summary,
    ))
}

fn handle_start_recording(
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let duration_sec = params
        .get("duration_sec")
        .and_then(Value::as_u64)
        .unwrap_or(300)
        .min(7200);
    let interval_ms = params
        .get("interval_ms")
        .and_then(Value::as_u64)
        .unwrap_or(1000)
        .clamp(250, 5000);
    let label = params
        .get("label")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let meta = store
        .start_recording(duration_sec, interval_ms, label)
        .map_err(|err| err.to_string())?;
    notify_ui(ui_notify, McpUiNotify::RecordingChanged);
    let summary = format!("Kayıt başlatıldı: {} ({duration_sec}s)", meta.label);
    let val = serde_json::to_value(&meta)
        .map_err(|err| format!("Oturum bilgisi serileştirilemedi: {err}"))?;
    Ok((val, summary))
}

fn handle_stop_recording(
    controller: &mut BravoController,
    store: &TelemetryStore,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let stopped = store
        .stop_recording()
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "Aktif kayıt oturumu yok".to_string())?;
    notify_ui(ui_notify, McpUiNotify::RecordingChanged);

    let (meta, samples) = store
        .load_session_samples(&stopped.session_id)
        .map_err(|err| err.to_string())?;
    let curves = controller.read_curves().ok();
    let (cpu_ref, gpu_ref) = match &curves {
        Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
        None => (None, None),
    };
    let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);
    let summary = format!(
        "Kayıt durduruldu: {} ({} örnek)",
        meta.label, meta.sample_count
    );
    Ok((json!({ "session": meta, "analysis": analysis }), summary))
}

fn handle_list_sessions(store: &TelemetryStore) -> ToolOutcome {
    let sessions = store.list_sessions().map_err(|err| err.to_string())?;
    let summary = format!("{} kayıtlı oturum listelendi", sessions.len());
    Ok((json!({ "sessions": sessions }), summary))
}

fn handle_analyze_thermals(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
) -> ToolOutcome {
    let explicit_source = params.get("source").and_then(Value::as_str);
    let session_id = params.get("session_id").and_then(Value::as_str);
    let source = match explicit_source {
        Some(s) => s,
        None if session_id.is_some() => "session",
        None => "ring_buffer",
    };

    let (session_meta, samples) = match source {
        "ring_buffer" => {
            let last_seconds = params
                .get("last_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(300);
            (None, store.query_ring(last_seconds, 0))
        }
        "session" => {
            let id = session_id
                .ok_or_else(|| "source='session' için 'session_id' zorunludur".to_string())?;
            let (meta, loaded) = store
                .load_session_samples(id)
                .map_err(|err| err.to_string())?;
            (Some(meta), loaded)
        }
        other => {
            return Err(format!(
                "Geçersiz analiz kaynağı: '{other}' (geçerli: ring_buffer, session)"
            ));
        }
    };

    let curves = controller
        .read_curves()
        .ok()
        .or_else(|| controller.snapshot().ok().map(|s| (s.cpu_curve, s.gpu_curve)));
    let (cpu_ref, gpu_ref) = match &curves {
        Some((cpu, gpu)) => (Some(cpu), Some(gpu)),
        None => (None, None),
    };
    let analysis = analyze_samples(&samples, cpu_ref, gpu_ref);
    let summary = format!(
        "Analiz ({source}): {} örnek · skor {}/100",
        analysis.sample_count, analysis.overall_health_score
    );
    Ok((
        json!({
            "source": source,
            "session": session_meta,
            "analysis": analysis
        }),
        summary,
    ))
}

fn handle_get_config(controller: &BravoController, store: &TelemetryStore) -> ToolOutcome {
    let rollback_summary = store.rollback_summary();
    let can_rollback = rollback_summary.is_some();
    let summary = format!(
        "{} profil · AI yazma: {}",
        controller.store.config.custom_profiles.len(),
        if controller.store.config.ai_allow_writes {
            "Açık"
        } else {
            "Kapalı"
        }
    );
    Ok((
        json!({
            "config": controller.store.config,
            "can_rollback": can_rollback,
            "rollback_summary": rollback_summary,
            "dry_run": controller.is_dry_run()
        }),
        summary,
    ))
}

fn handle_set_scenario(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let raw = params
        .get("scenario")
        .and_then(Value::as_str)
        .ok_or_else(|| "'scenario' parametresi zorunludur".to_string())?;
    let show_osd = params
        .get("show_osd")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let target = parse_scenario(raw).map_err(|err| err.to_string())?;

    let rollback = capture_rollback_snapshot(controller, "bravo_set_scenario")?;
    store.set_rollback(rollback);

    controller
        .set_scenario(target)
        .map_err(|err| err.to_string())?;

    if show_osd {
        notify_ui(
            ui_notify,
            McpUiNotify::ShowScenario {
                target,
                source: "AI".to_string(),
            },
        );
    } else {
        notify_ui(ui_notify, McpUiNotify::RefreshOnly);
    }

    let summary = format!("Senaryo -> {}", target.label_tr());
    Ok((
        json!({
            "scenario": target,
            "label_tr": target.label_tr(),
            "dry_run": controller.is_dry_run(),
            "osd_requested": show_osd
        }),
        summary,
    ))
}

fn handle_set_fan_mode(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let raw = params
        .get("mode")
        .and_then(Value::as_str)
        .ok_or_else(|| "'mode' parametresi zorunludur".to_string())?;
    let mode = parse_fan_mode(raw).map_err(|err| err.to_string())?;

    let rollback = capture_rollback_snapshot(controller, "bravo_set_fan_mode")?;
    store.set_rollback(rollback);

    controller
        .set_fan_mode(mode)
        .map_err(|err| err.to_string())?;
    notify_ui(ui_notify, McpUiNotify::RefreshOnly);

    let summary = format!("Fan modu -> {}", mode.label_tr());
    Ok((
        json!({
            "fan_mode": mode,
            "label_tr": mode.label_tr(),
            "dry_run": controller.is_dry_run()
        }),
        summary,
    ))
}

fn handle_set_cooler_boost(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let enabled = params
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| "'enabled' (boolean) parametresi zorunludur".to_string())?;
    let show_osd = params
        .get("show_osd")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let rollback = capture_rollback_snapshot(controller, "bravo_set_cooler_boost")?;
    store.set_rollback(rollback);

    controller
        .set_cooler_boost(enabled)
        .map_err(|err| err.to_string())?;

    if show_osd {
        notify_ui(
            ui_notify,
            McpUiNotify::ShowCoolerBoost {
                enabled,
                source: "AI".to_string(),
            },
        );
    } else {
        notify_ui(ui_notify, McpUiNotify::RefreshOnly);
    }

    let state_tr = if enabled { "Açık" } else { "Kapalı" };
    let summary = format!("Cooler Boost -> {state_tr}");
    Ok((
        json!({
            "cooler_boost": enabled,
            "dry_run": controller.is_dry_run(),
            "osd_requested": show_osd
        }),
        summary,
    ))
}

fn parse_curve_array(params: &Value, key: &str) -> std::result::Result<Option<[u8; CURVE_POINTS_COUNT]>, String> {
    let Some(raw) = params.get(key) else {
        return Ok(None);
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| format!("'{key}' alanı 7 elemanlı bir dizi olmalıdır"))?;
    if arr.len() != CURVE_POINTS_COUNT {
        return Err(format!(
            "'{key}' alanı tam olarak {CURVE_POINTS_COUNT} değer içermelidir (gelen: {})",
            arr.len()
        ));
    }
    let mut out = [0u8; CURVE_POINTS_COUNT];
    for (idx, item) in arr.iter().enumerate() {
        let num = item
            .as_u64()
            .ok_or_else(|| format!("'{key}[{idx}]' pozitif tam sayı olmalıdır"))?;
        if num > u8::MAX as u64 {
            return Err(format!("'{key}[{idx}]' 0..=100 aralığında olmalıdır"));
        }
        out[idx] = num as u8;
    }
    Ok(Some(out))
}

fn handle_set_fan_curve(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let cpu_temps = parse_curve_array(params, "cpu_temps")?;
    let cpu_speeds = parse_curve_array(params, "cpu_speeds")?;
    let gpu_temps = parse_curve_array(params, "gpu_temps")?;
    let gpu_speeds = parse_curve_array(params, "gpu_speeds")?;

    if cpu_temps.is_none() && cpu_speeds.is_none() && gpu_temps.is_none() && gpu_speeds.is_none() {
        return Err(
            "En az bir eğri dizisi verilmelidir (cpu_temps, cpu_speeds, gpu_temps, gpu_speeds)"
                .to_string(),
        );
    }

    let switch_to_advanced = params
        .get("switch_to_advanced")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let enforce_monotonic = params
        .get("enforce_monotonic")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let rollback = capture_rollback_snapshot(controller, "bravo_set_fan_curve")?;
    store.set_rollback(rollback);

    let (mut cpu, mut gpu) = controller.read_curves().map_err(|err| err.to_string())?;
    if let Some(v) = cpu_temps {
        cpu.temps = v;
    }
    if let Some(v) = cpu_speeds {
        cpu.speeds = v;
    }
    if let Some(v) = gpu_temps {
        gpu.temps = v;
    }
    if let Some(v) = gpu_speeds {
        gpu.speeds = v;
    }

    if enforce_monotonic {
        cpu.enforce_monotonic();
        gpu.enforce_monotonic();
    }

    controller
        .apply_curves(&cpu, &gpu, switch_to_advanced)
        .map_err(|err| err.to_string())?;
    notify_ui(ui_notify, McpUiNotify::RefreshOnly);

    let summary = format!(
        "Eğri güncellendi (CPU P7={}%, GPU P7={}%, adv={switch_to_advanced})",
        cpu.speeds[6], gpu.speeds[6]
    );
    Ok((
        json!({
            "cpu_curve": cpu,
            "gpu_curve": gpu,
            "switch_to_advanced": switch_to_advanced,
            "enforce_monotonic": enforce_monotonic,
            "dry_run": controller.is_dry_run()
        }),
        summary,
    ))
}

fn handle_set_hardware(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let battery_limit = params
        .get("battery_limit")
        .map(|v| parse_u8_field(v, "battery_limit"))
        .transpose()?;
    let kb_backlight = params
        .get("kb_backlight")
        .map(|v| parse_u8_field(v, "kb_backlight"))
        .transpose()?;
    let low_latency = params
        .get("low_latency")
        .map(|v| parse_bool_field(v, "low_latency"))
        .transpose()?;
    let win_fn_swap = params
        .get("win_fn_swap")
        .map(|v| parse_bool_field(v, "win_fn_swap"))
        .transpose()?;
    let webcam = params
        .get("webcam")
        .map(|v| parse_bool_field(v, "webcam"))
        .transpose()?;
    let panel_od = params
        .get("panel_od")
        .map(|v| parse_bool_field(v, "panel_od"))
        .transpose()?;
    let brightness = params
        .get("brightness")
        .map(|v| parse_u8_field(v, "brightness"))
        .transpose()?;

    if battery_limit.is_none()
        && kb_backlight.is_none()
        && low_latency.is_none()
        && win_fn_swap.is_none()
        && webcam.is_none()
        && panel_od.is_none()
        && brightness.is_none()
    {
        return Err("En az bir donanım parametresi belirtilmelidir".to_string());
    }

    let rollback = capture_rollback_snapshot(controller, "bravo_set_hardware")?;
    store.set_rollback(rollback);

    let mut applied = Vec::new();
    if let Some(pct) = battery_limit {
        controller
            .set_battery_limit(pct)
            .map_err(|err| err.to_string())?;
        applied.push(format!("battery_limit=%{pct}"));
    }
    if let Some(level) = kb_backlight {
        controller
            .set_kb_backlight(level)
            .map_err(|err| err.to_string())?;
        applied.push(format!("kb_backlight={level}/3"));
    }
    if let Some(enabled) = low_latency {
        controller
            .set_low_latency(enabled)
            .map_err(|err| err.to_string())?;
        applied.push(format!("low_latency={enabled}"));
    }
    if let Some(swapped) = win_fn_swap {
        controller
            .set_win_fn_swap(swapped)
            .map_err(|err| err.to_string())?;
        applied.push(format!("win_fn_swap={swapped}"));
    }
    if let Some(enabled) = webcam {
        controller
            .set_webcam(enabled)
            .map_err(|err| err.to_string())?;
        applied.push(format!("webcam={enabled}"));
    }
    if let Some(enabled) = panel_od {
        controller
            .set_panel_od(enabled)
            .map_err(|err| err.to_string())?;
        applied.push(format!("panel_od={enabled}"));
    }
    if let Some(pct) = brightness {
        controller
            .set_brightness(pct)
            .map_err(|err| err.to_string())?;
        applied.push(format!("brightness=%{pct}"));
    }

    notify_ui(ui_notify, McpUiNotify::RefreshOnly);
    let summary = format!("Donanım: {}", applied.join(", "));
    Ok((
        json!({
            "applied": applied,
            "dry_run": controller.is_dry_run()
        }),
        summary,
    ))
}

fn parse_u8_field(value: &Value, key: &str) -> std::result::Result<u8, String> {
    let raw = value
        .as_u64()
        .ok_or_else(|| format!("'{key}' pozitif tam sayı olmalıdır"))?;
    u8::try_from(raw).map_err(|_| format!("'{key}' değeri 0..=255 aralığında olmalıdır"))
}

fn parse_bool_field(value: &Value, key: &str) -> std::result::Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("'{key}' boolean olmalıdır"))
}

fn handle_manage_profiles(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "'action' parametresi zorunludur (list|apply|save|delete)".to_string())?;
    let name_or_id = params.get("name_or_id").and_then(Value::as_str);
    let name = params.get("name").and_then(Value::as_str);

    match action.trim().to_ascii_lowercase().as_str() {
        "list" => {
            let profiles = &controller.store.config.custom_profiles;
            let summary = format!("{} özel profil listelendi", profiles.len());
            Ok((
                json!({
                    "active_profile_id": controller.store.config.active_profile_id,
                    "profiles": profiles
                }),
                summary,
            ))
        }
        "apply" => {
            let query = name_or_id
                .or(name)
                .ok_or_else(|| "action='apply' için 'name_or_id' zorunludur".to_string())?;
            let rollback = capture_rollback_snapshot(controller, "bravo_manage_profiles:apply")?;
            store.set_rollback(rollback);
            controller
                .apply_custom_profile(query)
                .map_err(|err| err.to_string())?;
            notify_ui(ui_notify, McpUiNotify::RefreshOnly);
            let summary = format!("Profil uygulandı: {query}");
            Ok((
                json!({
                    "applied": query,
                    "dry_run": controller.is_dry_run()
                }),
                summary,
            ))
        }
        "save" => {
            let profile_name = name
                .or(name_or_id)
                .ok_or_else(|| "action='save' için 'name' zorunludur".to_string())?;
            let rollback = capture_rollback_snapshot(controller, "bravo_manage_profiles:save")?;
            store.set_rollback(rollback);
            let (cpu, gpu) = controller.read_curves().map_err(|err| err.to_string())?;
            let saved = controller
                .save_custom_profile(profile_name, cpu, gpu)
                .map_err(|err| err.to_string())?;
            notify_ui(ui_notify, McpUiNotify::RefreshOnly);
            let summary = format!("Profil kaydedildi: {}", saved.name);
            Ok((json!({ "profile": saved }), summary))
        }
        "delete" => {
            let query = name_or_id
                .or(name)
                .ok_or_else(|| "action='delete' için 'name_or_id' zorunludur".to_string())?;
            let target_id = controller
                .store
                .find_profile_by_name_or_id(query)
                .map(|p| p.id.clone())
                .unwrap_or_else(|| query.to_string());
            let rollback = capture_rollback_snapshot(controller, "bravo_manage_profiles:delete")?;
            store.set_rollback(rollback);
            let deleted = controller
                .delete_custom_profile(&target_id)
                .map_err(|err| err.to_string())?;
            notify_ui(ui_notify, McpUiNotify::RefreshOnly);
            let summary = if deleted {
                format!("Profil silindi: {target_id}")
            } else {
                format!("Profil bulunamadı: {query}")
            };
            Ok((
                json!({
                    "deleted": deleted,
                    "id": target_id
                }),
                summary,
            ))
        }
        other => Err(format!(
            "Geçersiz profil eylemi: '{other}' (geçerli: list, apply, save, delete)"
        )),
    }
}

fn handle_rollback_last_ai_change(
    controller: &mut BravoController,
    store: &TelemetryStore,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let rb = store
        .take_rollback()
        .ok_or_else(|| "Geri alınacak bir AI değişikliği bulunamadı".to_string())?;

    let current = controller.snapshot().map_err(|err| err.to_string())?;
    let mut restored = Vec::new();
    let mut warnings = Vec::new();

    if current.cooler_boost && !rb.cooler_boost {
        record_restore_step(
            "cooler_boost",
            controller.set_cooler_boost(false),
            &mut restored,
            &mut warnings,
        );
    }

    if current.scenario != rb.scenario {
        record_restore_step(
            "scenario",
            controller.set_scenario(rb.scenario),
            &mut restored,
            &mut warnings,
        );
    }

    if current.cpu_curve != rb.cpu_curve || current.gpu_curve != rb.gpu_curve {
        record_restore_step(
            "fan_curves",
            controller.apply_curves(&rb.cpu_curve, &rb.gpu_curve, false),
            &mut restored,
            &mut warnings,
        );
    }

    if rb.cooler_boost {
        if !current.cooler_boost {
            record_restore_step(
                "cooler_boost",
                controller.set_cooler_boost(true),
                &mut restored,
                &mut warnings,
            );
        }
    } else if current.fan_mode != rb.fan_mode || rb.fan_mode == FanMode::Advanced {
        record_restore_step(
            "fan_mode",
            controller.set_fan_mode(rb.fan_mode),
            &mut restored,
            &mut warnings,
        );
    }

    if controller.supports_offset(REG_BATTERY_LIMIT) && current.battery_limit_pct != rb.battery_limit_pct
    {
        record_restore_step(
            "battery_limit",
            controller.set_battery_limit(rb.battery_limit_pct),
            &mut restored,
            &mut warnings,
        );
    }

    if current.kb_backlight != rb.kb_backlight || rb.scenario == Scenario::SuperBattery {
        record_restore_step(
            "kb_backlight",
            controller.set_kb_backlight(rb.kb_backlight),
            &mut restored,
            &mut warnings,
        );
    }

    if let Some(prev_ll) = rb.low_latency {
        let cur_ll = system_win::read_low_latency().ok();
        if cur_ll != Some(prev_ll) {
            record_restore_step(
                "low_latency",
                controller.set_low_latency(prev_ll),
                &mut restored,
                &mut warnings,
            );
        }
    }

    if controller.supports_offset(REG_WIN_FN_SWAP) && current.win_fn_swap != rb.win_fn_swap {
        record_restore_step(
            "win_fn_swap",
            controller.set_win_fn_swap(rb.win_fn_swap),
            &mut restored,
            &mut warnings,
        );
    }

    if current.webcam_enabled != rb.webcam_enabled {
        record_restore_step(
            "webcam",
            controller.set_webcam(rb.webcam_enabled),
            &mut restored,
            &mut warnings,
        );
    }

    if current.panel_od != rb.panel_od {
        record_restore_step(
            "panel_od",
            controller.set_panel_od(rb.panel_od),
            &mut restored,
            &mut warnings,
        );
    }

    if let Some(prev_brightness) = rb.brightness_pct {
        let cur_brightness = system_win::read_brightness();
        if cur_brightness != Some(prev_brightness) {
            record_restore_step(
                "brightness",
                controller.set_brightness(prev_brightness),
                &mut restored,
                &mut warnings,
            );
        }
    }

    notify_ui(ui_notify, McpUiNotify::RefreshOnly);
    let summary = format!(
        "Geri alındı ({}): {} alan yenilendi{}",
        rb.reason,
        restored.len(),
        if warnings.is_empty() {
            String::new()
        } else {
            format!(", {} uyarı", warnings.len())
        }
    );
    Ok((
        json!({
            "rolled_back_reason": rb.reason,
            "captured_at": rb.captured_at,
            "restored": restored,
            "warnings": warnings,
            "dry_run": controller.is_dry_run()
        }),
        summary,
    ))
}

fn record_restore_step(
    label: &str,
    res: Result<()>,
    restored: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    match res {
        Ok(()) => restored.push(label.to_string()),
        Err(err) => warnings.push(format!("{label}: {err}")),
    }
}

fn handle_get_diagnostics(
    controller: &mut BravoController,
    store: &TelemetryStore,
    params: &Value,
) -> ToolOutcome {
    let include_ec_dump = params
        .get("include_ec_dump")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let snap = controller.snapshot().map_err(|err| err.to_string())?;
    let ec_hex_dump = if include_ec_dump {
        snap.raw_ec.as_deref().map(format_hex_dump)
    } else {
        None
    };

    let audit_log = controller.audit_log();
    let ai_action_log = store.ai_action_log();
    let summary = format!(
        "Tanı: {} | {} audit · {} AI kaydı",
        snap.backend.label(),
        audit_log.len(),
        ai_action_log.len()
    );
    Ok((
        json!({
            "ec_fw_version": snap.ec_fw_version,
            "backend": snap.backend.label(),
            "signature_ok": snap.signature_ok,
            "has_full_dump": snap.has_full_dump,
            "dry_run": snap.dry_run,
            "safety_summary": controller.safety_summary(),
            "audit_log": audit_log,
            "ai_action_log": ai_action_log,
            "ec_hex_dump": ec_hex_dump
        }),
        summary,
    ))
}

fn handle_preview_osd(
    controller: &mut BravoController,
    params: &Value,
    ui_notify: Option<&dyn Fn(McpUiNotify)>,
) -> ToolOutcome {
    let kind = params
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("scenario")
        .trim()
        .to_ascii_lowercase();

    let (event, summary) = match kind.as_str() {
        "scenario" => {
            let target = match params.get("scenario").and_then(Value::as_str) {
                Some(raw) => parse_scenario(raw).map_err(|err| err.to_string())?,
                None => controller.snapshot().map_err(|err| err.to_string())?.scenario,
            };
            (
                McpUiNotify::ShowScenario {
                    target,
                    source: "AI".to_string(),
                },
                format!("OSD önizleme: Senaryo ({})", target.label_tr()),
            )
        }
        "cooler_boost" => {
            let enabled = match params.get("cooler_boost").and_then(Value::as_bool) {
                Some(flag) => flag,
                None => controller
                    .snapshot()
                    .map_err(|err| err.to_string())?
                    .cooler_boost,
            };
            (
                McpUiNotify::ShowCoolerBoost {
                    enabled,
                    source: "AI".to_string(),
                },
                format!(
                    "OSD önizleme: Cooler Boost ({})",
                    if enabled { "Açık" } else { "Kapalı" }
                ),
            )
        }
        "info" => {
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("BravoCtl AI")
                .to_string();
            let subtitle = params
                .get("subtitle")
                .and_then(Value::as_str)
                .unwrap_or("OSD bildirim önizlemesi")
                .to_string();
            (
                McpUiNotify::ShowInfo {
                    title: title.clone(),
                    subtitle,
                    source: "AI".to_string(),
                },
                format!("OSD önizleme: Bilgi ({title})"),
            )
        }
        other => {
            return Err(format!(
                "Geçersiz OSD türü: '{other}' (geçerli: scenario, cooler_boost, info)"
            ));
        }
    };

    let notified = ui_notify.is_some();
    notify_ui(ui_notify, event);
    let message = if notified {
        "OSD bildirimi GUI penceresine iletildi"
    } else {
        "GUI çalışmadığı için canlı OSD bildirimi gösterilmedi"
    };

    Ok((
        json!({
            "kind": kind,
            "notified": notified,
            "message": message
        }),
        summary,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "bravo_ctl_mcp_unit_{label}_{}_{}",
                std::process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn make_dry_executor(temp: &TempDirGuard) -> McpExecutor {
        let mut controller = BravoController::open(true).expect("open dry-run controller");
        controller.store = crate::profiles::ProfileStore::load_from(temp.path.join("config.json"))
            .expect("isolated test profile store");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());
        McpExecutor::with_local(controller, store)
    }

    #[test]
    fn tool_definitions_has_exact_17_unique_tools() {
        let defs = tool_definitions();
        let arr = defs.as_array().expect("tools must be array");
        assert_eq!(arr.len(), 17);

        let mut names = HashSet::new();
        for tool in arr {
            let name = tool["name"].as_str().expect("tool name string");
            assert!(is_known_tool(name), "is_known_tool missing '{name}'");
            assert!(names.insert(name.to_string()), "duplicate tool '{name}'");
            assert_eq!(tool["inputSchema"]["type"], json!("object"));
        }
    }

    #[test]
    fn jsonrpc_initialize_ping_notification_and_resources_list() {
        let temp = TempDirGuard::new("proto");
        let mut exec = make_dry_executor(&temp);

        let init = handle_jsonrpc_message(
            &mut exec,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        )
        .expect("initialize returns response");
        assert_eq!(init["result"]["protocolVersion"], json!("2025-03-26"));
        assert_eq!(init["result"]["serverInfo"]["name"], json!("bravo-ctl"));

        let init_fallback = handle_jsonrpc_message(
            &mut exec,
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
        )
        .expect("initialize fallback response");
        assert_eq!(init_fallback["result"]["protocolVersion"], json!("2024-11-05"));

        assert!(handle_jsonrpc_message(
            &mut exec,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());

        let ping = handle_jsonrpc_message(&mut exec, r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#)
            .expect("ping response");
        assert_eq!(ping["result"], json!({}));

        let tools =
            handle_jsonrpc_message(&mut exec, r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#)
                .expect("tools/list response");
        assert_eq!(tools["result"]["tools"].as_array().expect("tools").len(), 17);

        let resources = handle_jsonrpc_message(
            &mut exec,
            r#"{"jsonrpc":"2.0","id":5,"method":"resources/list"}"#,
        )
        .expect("resources/list response");
        assert_eq!(
            resources["result"]["resources"].as_array().expect("resources").len(),
            3
        );
    }

    #[test]
    fn jsonrpc_rejects_invalid_tool_and_bad_json() {
        let temp = TempDirGuard::new("errors");
        let mut exec = make_dry_executor(&temp);

        let parse_err = handle_jsonrpc_message(&mut exec, "{not-json").expect("parse error");
        assert_eq!(parse_err["error"]["code"], json!(JSONRPC_PARSE_ERROR));

        let unknown_tool = handle_jsonrpc_message(
            &mut exec,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"bravo_nope","arguments":{}}}"#,
        )
        .expect("unknown tool error");
        assert_eq!(unknown_tool["error"]["code"], json!(JSONRPC_INVALID_PARAMS));
    }

    #[test]
    fn dispatch_local_rpc_blocks_mutations_when_ai_writes_disabled() {
        let temp = TempDirGuard::new("write_gate");
        let mut controller = BravoController::open(true).expect("open dry-run controller");
        controller.store = crate::profiles::ProfileStore::load_from(temp.path.join("config.json"))
            .expect("isolated test profile store");
        controller.store.config.ai_allow_writes = false;
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        let err = dispatch_local_rpc(
            &mut controller,
            &store,
            "bravo_set_scenario",
            &json!({ "scenario": "extreme" }),
            None,
        )
        .expect_err("write must be blocked");
        assert!(err.contains("AI yazma izni kapalı"));

        let logs = store.ai_action_log();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].status, "REDDEDİLDİ");
        assert!(!logs[0].reversible);

        // Read-only profile listing stays allowed even when AI writes are disabled.
        let list_res = dispatch_local_rpc(
            &mut controller,
            &store,
            "bravo_manage_profiles",
            &json!({ "action": "list" }),
            None,
        );
        assert!(list_res.is_ok());

        // Mutating profile action is blocked by the same write gate.
        let apply_res = dispatch_local_rpc(
            &mut controller,
            &store,
            "bravo_manage_profiles",
            &json!({ "action": "apply", "name_or_id": "test" }),
            None,
        );
        assert!(apply_res.is_err());
    }
}
