use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_MODE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use crate::model::{ControllerError, Result};
use crate::system_win::{current_session_id, LocalUserSecurityDescriptor};

pub const IPC_PIPE_NAME: &str = r"\\.\pipe\BravoCtlRpc_v1";

pub fn pipe_name_for_session(sid: Option<u32>) -> String {
    match sid {
        Some(1) | None => IPC_PIPE_NAME.to_string(),
        Some(other) => format!(r"{IPC_PIPE_NAME}_s{other}"),
    }
}

/// Returns the active RPC pipe name for the current Windows desktop session.
/// Session 1 keeps the canonical `\\.\pipe\BravoCtlRpc_v1` name; Session 0 and secondary
/// Fast-User-Switching sessions (`sid != 1`) get an isolated suffix.
pub fn current_ipc_pipe_name() -> String {
    pipe_name_for_session(current_session_id())
}

const PIPE_BUFFER_SIZE: u32 = 65_536;
const PIPE_MAX_INSTANCES: u32 = 8;
const PIPE_DEFAULT_TIMEOUT_MS: u32 = 1_000;
const PIPE_BUSY_WAIT_MS: u32 = 250;
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const READ_CHUNK_SIZE: usize = 8_192;
const SHUTDOWN_POKE_ATTEMPTS: usize = 20;
const SHUTDOWN_POKE_DELAY: Duration = Duration::from_millis(5);
const ACCEPT_RETRY_DELAY: Duration = Duration::from_millis(20);

pub type RpcHandlerFn =
    dyn Fn(&str, serde_json::Value) -> std::result::Result<serde_json::Value, String> + Send + Sync;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct IpcRequest {
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct IpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    pub fn ok(result: serde_json::Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

struct ClientPipeHandle(HANDLE);

impl Drop for ClientPipeHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            if let Err(err) = unsafe { CloseHandle(self.0) } {
                eprintln!("[ipc] failed to close client pipe handle: {err}");
            }
        }
    }
}

struct ServerPipeHandle {
    raw: usize,
    connected: bool,
}

unsafe impl Send for ServerPipeHandle {}

impl ServerPipeHandle {
    fn new(handle: HANDLE) -> Self {
        Self {
            raw: handle.0 as usize,
            connected: false,
        }
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.raw as *mut c_void)
    }

    fn mark_connected(&mut self) {
        self.connected = true;
    }
}

impl Drop for ServerPipeHandle {
    fn drop(&mut self) {
        let handle = self.handle();
        if handle.is_invalid() {
            return;
        }
        if self.connected {
            if let Err(err) = unsafe { DisconnectNamedPipe(handle) } {
                let code = err.code();
                if code != ERROR_BROKEN_PIPE.to_hresult() && code != ERROR_NO_DATA.to_hresult() {
                    eprintln!("[ipc] DisconnectNamedPipe warning: {err}");
                }
            }
        }
        if let Err(err) = unsafe { CloseHandle(handle) } {
            eprintln!("[ipc] failed to close server pipe handle: {err}");
        }
    }
}

pub struct IpcServerHandle {
    pipe_name: String,
    running: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl IpcServerHandle {
    pub fn spawn<F>(handler: F) -> Result<Self>
    where
        F: Fn(&str, serde_json::Value) -> std::result::Result<serde_json::Value, String>
            + Send
            + Sync
            + 'static,
    {
        let pipe_name = current_ipc_pipe_name();
        Self::spawn_with_name(&pipe_name, handler)
    }

    pub fn spawn_with_name<F>(pipe_name: &str, handler: F) -> Result<Self>
    where
        F: Fn(&str, serde_json::Value) -> std::result::Result<serde_json::Value, String>
            + Send
            + Sync
            + 'static,
    {
        let initial_pipe = create_pipe_instance(pipe_name, true)?;
        let running = Arc::new(AtomicBool::new(true));
        let finished = Arc::new(AtomicBool::new(false));
        let running_thread = Arc::clone(&running);
        let finished_thread = Arc::clone(&finished);
        let handler_arc: Arc<RpcHandlerFn> = Arc::new(handler);
        let pipe_name_owned = pipe_name.to_string();
        let pipe_name_thread = pipe_name_owned.clone();

        let accept_thread = thread::Builder::new()
            .name("bravo-ipc-accept".to_string())
            .spawn(move || {
                let mut next_pipe = Some(initial_pipe);

                while running_thread.load(Ordering::Acquire) {
                    let mut pipe = match next_pipe.take() {
                        Some(existing) => existing,
                        None => match create_pipe_instance(&pipe_name_thread, false) {
                            Ok(fresh) => fresh,
                            Err(err) => {
                                eprintln!("[ipc] CreateNamedPipeW failed: {err}");
                                if !running_thread.load(Ordering::Acquire) {
                                    break;
                                }
                                thread::sleep(ACCEPT_RETRY_DELAY);
                                continue;
                            }
                        },
                    };

                    let connect_res = unsafe { ConnectNamedPipe(pipe.handle(), None) };
                    let connected = match connect_res {
                        Ok(()) => true,
                        Err(err) if err.code() == ERROR_PIPE_CONNECTED.to_hresult() => true,
                        Err(err) => {
                            if running_thread.load(Ordering::Acquire) {
                                eprintln!("[ipc] ConnectNamedPipe failed: {err}");
                            }
                            false
                        }
                    };

                    if !connected {
                        if !running_thread.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(ACCEPT_RETRY_DELAY);
                        continue;
                    }

                    pipe.mark_connected();

                    if !running_thread.load(Ordering::Acquire) {
                        break;
                    }

                    // Pre-create the next server pipe handle BEFORE handing off the connected
                    // instance so there is never a zero-handle window for squatters or racing clients.
                    next_pipe = match create_pipe_instance(&pipe_name_thread, false) {
                        Ok(fresh) => Some(fresh),
                        Err(err) => {
                            eprintln!("[ipc] pre-create CreateNamedPipeW warning: {err}");
                            None
                        }
                    };

                    let conn_handler = Arc::clone(&handler_arc);
                    if let Err(err) = thread::Builder::new()
                        .name("bravo-ipc-conn".to_string())
                        .spawn(move || serve_connection(pipe, conn_handler))
                    {
                        eprintln!("[ipc] failed to spawn connection thread: {err}");
                    }
                }

                finished_thread.store(true, Ordering::Release);
            })
            .map_err(|err| {
                ControllerError::Io(format!("IPC sunucu iş parçacığı başlatılamadı: {err}"))
            })?;

        Ok(Self {
            pipe_name: pipe_name_owned,
            running,
            finished,
            accept_thread: Some(accept_thread),
        })
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);

        // Unblock ConnectNamedPipe by briefly connecting as a local client until the loop exits.
        for _ in 0..SHUTDOWN_POKE_ATTEMPTS {
            if self.finished.load(Ordering::Acquire) {
                break;
            }
            if let Some(Ok(client)) = open_pipe_client(&self.pipe_name) {
                drop(client);
                break;
            }
            thread::sleep(SHUTDOWN_POKE_DELAY);
        }

        if let Some(handle) = self.accept_thread.take() {
            if handle.join().is_err() {
                eprintln!("[ipc] accept thread panicked during shutdown");
            }
        }
    }
}

pub fn call_gui_ipc(
    method: &str,
    params: &serde_json::Value,
) -> Option<std::result::Result<serde_json::Value, String>> {
    let pipe_name = current_ipc_pipe_name();
    call_pipe(&pipe_name, method, params)
}

pub fn call_pipe(
    pipe_name: &str,
    method: &str,
    params: &serde_json::Value,
) -> Option<std::result::Result<serde_json::Value, String>> {
    let client = match open_pipe_client(pipe_name)? {
        Ok(handle) => handle,
        Err(err) => return Some(Err(err)),
    };

    let req = IpcRequest {
        method: method.to_string(),
        params: params.clone(),
    };
    let mut payload = match serde_json::to_vec(&req) {
        Ok(bytes) => bytes,
        Err(err) => {
            return Some(Err(format!("IPC isteği serileştirilemedi: {err}")));
        }
    };
    payload.push(b'\n');

    if let Err(err) = write_all_pipe(client.0, &payload) {
        return Some(Err(format!("IPC isteği yazılamadı: {err}")));
    }
    if let Err(err) = flush_pipe_best_effort(client.0) {
        return Some(Err(format!("IPC isteği iletilemedi: {err}")));
    }

    let line = match read_line_limited(client.0, MAX_RESPONSE_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Some(Err("IPC sunucusu yanıt vermeden bağlantıyı kapattı".to_string())),
        Err(err) => return Some(Err(format!("IPC yanıtı okunamadı: {err}"))),
    };

    let resp = match serde_json::from_slice::<IpcResponse>(&line) {
        Ok(parsed) => parsed,
        Err(err) => return Some(Err(format!("IPC yanıt JSON ayrıştırılamadı: {err}"))),
    };

    if resp.ok {
        Some(Ok(resp.result.unwrap_or(serde_json::Value::Null)))
    } else {
        Some(Err(
            resp.error
                .unwrap_or_else(|| "Bilinmeyen IPC sunucu hatası".to_string()),
        ))
    }
}

fn serve_connection(pipe: ServerPipeHandle, handler: Arc<RpcHandlerFn>) {
    let handle = pipe.handle();
    let response = match read_line_limited(handle, MAX_REQUEST_BYTES) {
        Ok(None) => return,
        Ok(Some(line)) => match serde_json::from_slice::<IpcRequest>(&line) {
            Ok(req) => match handler(&req.method, req.params) {
                Ok(value) => IpcResponse::ok(value),
                Err(err) => IpcResponse::err(err),
            },
            Err(err) => IpcResponse::err(format!("Geçersiz IPC istek JSON'u: {err}")),
        },
        Err(err) => IpcResponse::err(format!("IPC istek okuma hatası: {err}")),
    };

    let mut payload = match serde_json::to_vec(&response) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("[ipc] failed to serialize response: {err}");
            return;
        }
    };
    payload.push(b'\n');

    if let Err(err) = write_all_pipe(handle, &payload) {
        eprintln!("[ipc] failed to write response: {err}");
        return;
    }
    if let Err(err) = flush_pipe_best_effort(handle) {
        eprintln!("[ipc] failed to flush response: {err}");
    }
}

fn to_wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_pipe_instance(pipe_name: &str, first_instance: bool) -> Result<ServerPipeHandle> {
    let wide = to_wide_null(pipe_name);
    let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    let open_mode = if first_instance {
        PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        PIPE_ACCESS_DUPLEX
    };
    let sd_guard = LocalUserSecurityDescriptor::for_sddl_access("GRGW")?;
    let sec_attrs = sd_guard.security_attributes();

    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR::from_raw(wide.as_ptr()),
            open_mode,
            mode,
            PIPE_MAX_INSTANCES,
            PIPE_BUFFER_SIZE,
            PIPE_BUFFER_SIZE,
            PIPE_DEFAULT_TIMEOUT_MS,
            Some(&sec_attrs),
        )
    };

    if handle.is_invalid() {
        let code = unsafe { GetLastError().0 };
        return Err(ControllerError::Io(format!(
            "CreateNamedPipeW('{pipe_name}') başarısız (Win32 hata {code})"
        )));
    }

    Ok(ServerPipeHandle::new(handle))
}

fn open_pipe_client(pipe_name: &str) -> Option<std::result::Result<ClientPipeHandle, String>> {
    let wide = to_wide_null(pipe_name);
    let access = GENERIC_READ.0 | GENERIC_WRITE.0;

    let try_open = || unsafe {
        CreateFileW(
            PCWSTR::from_raw(wide.as_ptr()),
            access,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            HANDLE::default(),
        )
    };

    const MAX_PIPE_BUSY_RETRIES: usize = 12;
    let mut attempt = 0usize;
    loop {
        match try_open() {
            Ok(handle) => return Some(Ok(ClientPipeHandle(handle))),
            Err(err) if err.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return None,
            Err(err) if err.code() == ERROR_PIPE_BUSY.to_hresult() && attempt < MAX_PIPE_BUSY_RETRIES => {
                attempt += 1;
                let waited =
                    unsafe { WaitNamedPipeW(PCWSTR::from_raw(wide.as_ptr()), PIPE_BUSY_WAIT_MS) };
                if !waited.as_bool() {
                    let wait_err = unsafe { GetLastError().0 };
                    if wait_err == ERROR_FILE_NOT_FOUND.0 {
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            Err(err) if err.code() == ERROR_PIPE_BUSY.to_hresult() => {
                return Some(Err(format!(
                    "IPC pipe meşgul ({attempt} deneme sonrası): {err}"
                )));
            }
            Err(err) => return Some(Err(format!("IPC pipe açılamadı: {err}"))),
        }
    }
}

fn write_all_pipe(handle: HANDLE, data: &[u8]) -> std::result::Result<(), String> {
    let mut written_total = 0usize;
    while written_total < data.len() {
        let mut bytes_written = 0u32;
        unsafe {
            WriteFile(
                handle,
                Some(&data[written_total..]),
                Some(&mut bytes_written),
                None,
            )
        }
        .map_err(|err| format!("WriteFile başarısız: {err}"))?;
        if bytes_written == 0 {
            return Err("WriteFile 0 bayt yazdı".to_string());
        }
        written_total += bytes_written as usize;
    }
    Ok(())
}

fn flush_pipe_best_effort(handle: HANDLE) -> std::result::Result<(), String> {
    match unsafe { FlushFileBuffers(handle) } {
        Ok(()) => Ok(()),
        Err(err) => {
            let code = err.code();
            if code == ERROR_BROKEN_PIPE.to_hresult() || code == ERROR_NO_DATA.to_hresult() {
                Ok(())
            } else {
                Err(format!("FlushFileBuffers başarısız: {err}"))
            }
        }
    }
}

fn read_line_limited(handle: HANDLE, max_bytes: usize) -> std::result::Result<Option<Vec<u8>>, String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; READ_CHUNK_SIZE];

    loop {
        let mut bytes_read = 0u32;
        let read_res = unsafe { ReadFile(handle, Some(&mut chunk), Some(&mut bytes_read), None) };

        match read_res {
            Ok(()) => {
                if bytes_read == 0 {
                    break;
                }
                let slice = &chunk[..bytes_read as usize];
                if let Some(newline_pos) = slice.iter().position(|&b| b == b'\n') {
                    if buffer.len() + newline_pos > max_bytes {
                        return Err(format!("IPC mesajı {max_bytes} bayt sınırını aştı"));
                    }
                    buffer.extend_from_slice(&slice[..newline_pos]);
                    trim_trailing_cr(&mut buffer);
                    return Ok(Some(buffer));
                }
                if buffer.len() + slice.len() > max_bytes {
                    return Err(format!("IPC mesajı {max_bytes} bayt sınırını aştı"));
                }
                buffer.extend_from_slice(slice);
            }
            Err(err) => {
                let code = err.code();
                if code == ERROR_BROKEN_PIPE.to_hresult() || code == ERROR_NO_DATA.to_hresult() {
                    break;
                }
                return Err(format!("ReadFile başarısız: {err}"));
            }
        }
    }

    if buffer.is_empty() {
        Ok(None)
    } else {
        trim_trailing_cr(&mut buffer);
        Ok(Some(buffer))
    }
}

fn trim_trailing_cr(buf: &mut Vec<u8>) {
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::AtomicU64;

    static TEST_PIPE_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_pipe_name(label: &str) -> String {
        let seq = TEST_PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\BravoCtlRpc_Test_{label}_{}_{}", std::process::id(), seq)
    }

    #[test]
    fn ipc_request_and_response_serde_roundtrip() {
        let req = IpcRequest {
            method: "bravo_get_snapshot".to_string(),
            params: json!({ "detail": true }),
        };
        let encoded = serde_json::to_string(&req).expect("serialize request");
        let decoded: IpcRequest = serde_json::from_str(&encoded).expect("deserialize request");
        assert_eq!(decoded, req);

        let default_params: IpcRequest =
            serde_json::from_str(r#"{"method":"ping"}"#).expect("deserialize default params");
        assert_eq!(default_params.params, serde_json::Value::Null);

        let ok_resp = IpcResponse::ok(json!({ "cpu_temp_c": 62 }));
        let ok_json = serde_json::to_string(&ok_resp).expect("serialize ok response");
        assert!(!ok_json.contains("\"error\""));
        let ok_parsed: IpcResponse = serde_json::from_str(&ok_json).expect("deserialize ok");
        assert_eq!(ok_parsed, ok_resp);

        let err_resp = IpcResponse::err("denied");
        let err_json = serde_json::to_string(&err_resp).expect("serialize err response");
        assert!(!err_json.contains("\"result\""));
        let err_parsed: IpcResponse = serde_json::from_str(&err_json).expect("deserialize err");
        assert_eq!(err_parsed, err_resp);
    }

    #[test]
    fn missing_pipe_returns_none() {
        let name = temp_pipe_name("missing");
        assert!(call_pipe(&name, "bravo_get_snapshot", &json!({})).is_none());
    }

    #[test]
    fn session_pipe_naming_isolates_session_zero_and_secondary_sessions() {
        assert_eq!(pipe_name_for_session(None), r"\\.\pipe\BravoCtlRpc_v1");
        assert_eq!(pipe_name_for_session(Some(1)), r"\\.\pipe\BravoCtlRpc_v1");
        assert_eq!(pipe_name_for_session(Some(0)), r"\\.\pipe\BravoCtlRpc_v1_s0");
        assert_eq!(pipe_name_for_session(Some(2)), r"\\.\pipe\BravoCtlRpc_v1_s2");
    }

    #[test]
    fn first_pipe_instance_rejects_duplicate_server_squatter() {
        let name = temp_pipe_name("first_instance");
        let server = IpcServerHandle::spawn_with_name(&name, |_m, _p| Ok(json!({"ok": true})))
            .expect("primary server owns pipe");
        let squatter = IpcServerHandle::spawn_with_name(&name, |_m, _p| Ok(json!({"squat": true})));
        assert!(squatter.is_err(), "duplicate server must be rejected by FILE_FLAG_FIRST_PIPE_INSTANCE");
        drop(server);
    }

    #[test]
    fn named_pipe_roundtrip_sequential_concurrent_and_clean_drop() {
        let name = temp_pipe_name("roundtrip");
        let server = IpcServerHandle::spawn_with_name(&name, |method, params| match method {
            "echo" => Ok(json!({ "method": method, "params": params })),
            "fail" => Err("expected test error".to_string()),
            other => Err(format!("unknown method: {other}")),
        })
        .expect("spawn test ipc server");

        let ok_res = call_pipe(&name, "echo", &json!({ "value": 42 }))
            .expect("pipe should exist")
            .expect("echo should succeed");
        assert_eq!(ok_res["params"]["value"], json!(42));

        let err_res = call_pipe(&name, "fail", &json!({}))
            .expect("pipe should exist")
            .expect_err("fail should return Err");
        assert_eq!(err_res, "expected test error");

        let mut handles = Vec::new();
        for idx in 0..4u64 {
            let pipe_name = name.clone();
            handles.push(thread::spawn(move || {
                let res = call_pipe(&pipe_name, "echo", &json!({ "idx": idx }))
                    .expect("pipe exists")
                    .expect("concurrent echo ok");
                assert_eq!(res["params"]["idx"], json!(idx));
            }));
        }
        for handle in handles {
            handle.join().expect("client thread finished cleanly");
        }

        drop(server);
        assert!(call_pipe(&name, "echo", &json!({})).is_none());
    }
}
