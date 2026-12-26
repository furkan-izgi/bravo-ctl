use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Local, NaiveDateTime, Utc};

use crate::model::{
    AiActionLogEntry, ControllerError, Result, RollbackSnapshot, SessionMeta, TelemetrySample,
    TelemetrySnapshot,
};
use crate::profiles::make_profile_id;

pub const RING_CAPACITY: usize = 3600;
pub const MAX_AI_ACTION_ROWS: usize = 100;
pub const MAX_RECORDING_DURATION_SEC: u64 = 7200;
pub const MIN_RECORDING_INTERVAL_MS: u64 = 250;

const MAX_RECORDING_INTERVAL_MS: u64 = 5000;
const APP_DIR_NAME: &str = "BravoCtl";
const SESSIONS_DIR_NAME: &str = "sessions";
const SESSION_PREFIX: &str = "session_";
const DEFAULT_RECORDING_LABEL: &str = "Oturum";
const DEFAULT_RECORDING_SLUG: &str = "oturum";
const JSONL_EXT: &str = "jsonl";
const META_EXT: &str = "meta.json";
const MAX_SESSION_ID_LEN: usize = 160;

struct ActiveRecording {
    meta: SessionMeta,
    meta_path: PathBuf,
    writer: BufWriter<File>,
    started_epoch_ms: i64,
    last_written_epoch_ms: Option<i64>,
}

struct StoreInner {
    ring: VecDeque<TelemetrySample>,
    active_recording: Option<ActiveRecording>,
    ai_actions: VecDeque<AiActionLogEntry>,
    rollback: Option<RollbackSnapshot>,
}

impl StoreInner {
    fn new() -> Self {
        Self {
            ring: VecDeque::with_capacity(RING_CAPACITY),
            active_recording: None,
            ai_actions: VecDeque::with_capacity(MAX_AI_ACTION_ROWS),
            rollback: None,
        }
    }
}

pub struct TelemetryStore {
    sessions_dir: PathBuf,
    inner: Mutex<StoreInner>,
}

impl Default for TelemetryStore {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sessions_dir() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata)
            .join(APP_DIR_NAME)
            .join(SESSIONS_DIR_NAME);
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            return exe_dir.join(SESSIONS_DIR_NAME);
        }
    }

    PathBuf::from(SESSIONS_DIR_NAME)
}

pub fn sample_from_snapshot(snap: &TelemetrySnapshot, low_latency: bool) -> TelemetrySample {
    let epoch_ms = Utc::now().timestamp_millis();
    let timestamp = if snap.timestamp.trim().is_empty() {
        Local::now().format("%H:%M:%S").to_string()
    } else {
        snap.timestamp.clone()
    };

    TelemetrySample {
        epoch_ms,
        timestamp,
        cpu_temp_c: snap.cpu_temp_c,
        gpu_temp_c: snap.gpu_temp_c,
        cpu_duty_pct: snap.cpu_duty_pct,
        gpu_duty_pct: snap.gpu_duty_pct,
        cpu_rpm: snap.cpu_rpm,
        gpu_rpm: snap.gpu_rpm,
        scenario: snap.scenario,
        fan_mode: snap.fan_mode,
        cooler_boost: snap.cooler_boost,
        battery_soc: snap.battery.soc_pct,
        battery_power_w: snap.battery.power_watts,
        battery_temp_c: snap.battery.temp_c,
        battery_ac: snap.battery.ac_online,
        low_latency,
    }
}

impl TelemetryStore {
    pub fn new() -> Self {
        Self::with_sessions_dir(sessions_dir())
    }

    pub fn with_sessions_dir(dir: PathBuf) -> Self {
        Self {
            sessions_dir: dir,
            inner: Mutex::new(StoreInner::new()),
        }
    }

    pub fn ring_len(&self) -> usize {
        self.lock_inner().ring.len()
    }

    pub fn push_sample(&self, sample: TelemetrySample) -> Option<SessionMeta> {
        let mut inner = self.lock_inner();

        if inner.ring.len() >= RING_CAPACITY {
            inner.ring.pop_front();
        }
        inner.ring.push_back(sample.clone());

        let mut should_finalize = false;
        if let Some(active) = inner.active_recording.as_mut() {
            let interval_elapsed = match active.last_written_epoch_ms {
                None => true,
                Some(last_ms) => {
                    sample.epoch_ms.saturating_sub(last_ms) >= active.meta.interval_ms as i64
                }
            };

            if interval_elapsed {
                if let Err(err) = write_sample_line(&mut active.writer, &sample) {
                    eprintln!(
                        "[TelemetryStore] Failed to append sample to '{}': {err}",
                        active.meta.file_path
                    );
                } else {
                    active.last_written_epoch_ms = Some(sample.epoch_ms);
                    active.meta.sample_count += 1;
                }
            }

            if active.meta.duration_sec > 0 {
                let elapsed_ms = sample.epoch_ms.saturating_sub(active.started_epoch_ms);
                let limit_ms = (active.meta.duration_sec as i64).saturating_mul(1000);
                if elapsed_ms >= limit_ms {
                    should_finalize = true;
                }
            }
        }

        if !should_finalize {
            return None;
        }

        let active = inner.active_recording.take()?;
        match finalize_recording(active) {
            Ok(meta) => Some(meta),
            Err(err) => {
                eprintln!("[TelemetryStore] Failed to auto-finalize recording: {err}");
                None
            }
        }
    }

    pub fn start_recording(
        &self,
        duration_sec: u64,
        interval_ms: u64,
        label: Option<String>,
    ) -> Result<SessionMeta> {
        let mut inner = self.lock_inner();
        if let Some(existing) = inner.active_recording.as_ref() {
            return Err(ControllerError::Config(format!(
                "Recording '{}' is already active",
                existing.meta.session_id
            )));
        }

        fs::create_dir_all(&self.sessions_dir).map_err(|err| {
            ControllerError::Io(format!(
                "Failed to create sessions directory ({}): {err}",
                self.sessions_dir.display()
            ))
        })?;

        let clamped_duration = duration_sec.min(MAX_RECORDING_DURATION_SEC);
        let clamped_interval = interval_ms.clamp(MIN_RECORDING_INTERVAL_MS, MAX_RECORDING_INTERVAL_MS);

        let clean_label = label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_RECORDING_LABEL)
            .to_string();
        let slug = if clean_label == DEFAULT_RECORDING_LABEL {
            DEFAULT_RECORDING_SLUG.to_string()
        } else {
            make_profile_id(&clean_label)
        };

        let now_local = Local::now();
        let now_utc = Utc::now();
        let stamp = now_local.format("%Y%m%d_%H%M%S").to_string();
        let session_id = allocate_unique_session_id(&self.sessions_dir, &stamp, &slug);

        let jsonl_path = self.sessions_dir.join(format!("{session_id}.{JSONL_EXT}"));
        let meta_path = self.sessions_dir.join(format!("{session_id}.{META_EXT}"));

        let jsonl_file = File::create(&jsonl_path).map_err(|err| {
            ControllerError::Io(format!(
                "Failed to create recording file ({}): {err}",
                jsonl_path.display()
            ))
        })?;

        let meta = SessionMeta {
            session_id,
            label: clean_label,
            started_at: now_utc.to_rfc3339(),
            ended_at: None,
            sample_count: 0,
            duration_sec: clamped_duration,
            interval_ms: clamped_interval,
            file_path: jsonl_path.to_string_lossy().into_owned(),
            active: true,
        };

        write_meta_atomic(&meta_path, &meta)?;

        inner.active_recording = Some(ActiveRecording {
            meta: meta.clone(),
            meta_path,
            writer: BufWriter::new(jsonl_file),
            started_epoch_ms: now_utc.timestamp_millis(),
            last_written_epoch_ms: None,
        });

        Ok(meta)
    }

    pub fn stop_recording(&self) -> Result<Option<SessionMeta>> {
        let active = {
            let mut inner = self.lock_inner();
            inner.active_recording.take()
        };

        match active {
            Some(recording) => Ok(Some(finalize_recording(recording)?)),
            None => Ok(None),
        }
    }

    pub fn active_recording(&self) -> Option<SessionMeta> {
        self.lock_inner()
            .active_recording
            .as_ref()
            .map(|active| active.meta.clone())
    }

    pub fn query_ring(&self, last_seconds: u64, max_points: usize) -> Vec<TelemetrySample> {
        let filtered: Vec<TelemetrySample> = {
            let inner = self.lock_inner();
            let Some(newest) = inner.ring.back() else {
                return Vec::new();
            };

            if last_seconds == 0 {
                inner.ring.iter().cloned().collect()
            } else {
                let cutoff_ms = newest
                    .epoch_ms
                    .saturating_sub((last_seconds as i64).saturating_mul(1000));
                inner
                    .ring
                    .iter()
                    .filter(|sample| sample.epoch_ms >= cutoff_ms)
                    .cloned()
                    .collect()
            }
        };

        if max_points >= 2 && filtered.len() > max_points {
            downsample_preserving_peaks(&filtered, max_points)
        } else {
            filtered
        }
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionMeta>> {
        let live_meta = self.active_recording();
        let mut sessions = Vec::new();

        if self.sessions_dir.exists() {
            let entries = fs::read_dir(&self.sessions_dir).map_err(|err| {
                ControllerError::Io(format!(
                    "Failed to read sessions directory ({}): {err}",
                    self.sessions_dir.display()
                ))
            })?;

            for entry_res in entries {
                let entry = match entry_res {
                    Ok(item) => item,
                    Err(err) => {
                        eprintln!(
                            "[TelemetryStore] Skipping unreadable directory entry in '{}': {err}",
                            self.sessions_dir.display()
                        );
                        continue;
                    }
                };

                let path = entry.path();
                let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !file_name.ends_with(&format!(".{META_EXT}")) {
                    continue;
                }

                match read_meta_file(&path) {
                    Ok(meta) => sessions.push(meta),
                    Err(err) => {
                        eprintln!(
                            "[TelemetryStore] Ignoring invalid session metadata '{}': {err}",
                            path.display()
                        );
                    }
                }
            }
        }

        if let Some(active) = live_meta {
            if let Some(existing) = sessions
                .iter_mut()
                .find(|item| item.session_id == active.session_id)
            {
                *existing = active;
            } else {
                sessions.push(active);
            }
        }

        sessions.sort_by(|a, b| {
            compare_started_at_desc(&a.started_at, &b.started_at)
                .then_with(|| b.session_id.cmp(&a.session_id))
        });

        Ok(sessions)
    }

    pub fn load_session_samples(
        &self,
        session_id: &str,
    ) -> Result<(SessionMeta, Vec<TelemetrySample>)> {
        validate_session_id(session_id)?;

        let meta_path = self.sessions_dir.join(format!("{session_id}.{META_EXT}"));
        let jsonl_path = self.sessions_dir.join(format!("{session_id}.{JSONL_EXT}"));

        let live_meta = {
            let mut inner = self.lock_inner();
            if let Some(active) = inner.active_recording.as_mut() {
                if active.meta.session_id == session_id {
                    active.writer.flush().map_err(|err| {
                        ControllerError::Io(format!(
                            "Failed to flush active recording '{}': {err}",
                            session_id
                        ))
                    })?;
                    Some(active.meta.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };

        let meta = match live_meta {
            Some(active_meta) => active_meta,
            None => read_meta_file(&meta_path)?,
        };

        let file = File::open(&jsonl_path).map_err(|err| {
            ControllerError::Io(format!(
                "Failed to open session JSONL ({}): {err}",
                jsonl_path.display()
            ))
        })?;
        let reader = BufReader::new(file);
        let mut samples = Vec::with_capacity(meta.sample_count);

        for (line_idx, line_res) in reader.lines().enumerate() {
            let line = line_res.map_err(|err| {
                ControllerError::Io(format!(
                    "Failed to read line {} of session '{}': {err}",
                    line_idx + 1,
                    session_id
                ))
            })?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let sample = serde_json::from_str::<TelemetrySample>(trimmed).map_err(|err| {
                ControllerError::Config(format!(
                    "Invalid JSON at line {} of session '{}': {err}",
                    line_idx + 1,
                    session_id
                ))
            })?;
            samples.push(sample);
        }

        Ok((meta, samples))
    }

    pub fn push_ai_action(&self, entry: AiActionLogEntry) {
        let mut inner = self.lock_inner();
        if inner.ai_actions.len() >= MAX_AI_ACTION_ROWS {
            inner.ai_actions.pop_front();
        }
        inner.ai_actions.push_back(entry);
    }

    pub fn ai_action_log(&self) -> Vec<AiActionLogEntry> {
        self.lock_inner().ai_actions.iter().rev().cloned().collect()
    }

    pub fn set_rollback(&self, snap: RollbackSnapshot) {
        self.lock_inner().rollback = Some(snap);
    }

    pub fn take_rollback(&self) -> Option<RollbackSnapshot> {
        self.lock_inner().rollback.take()
    }

    pub fn rollback_summary(&self) -> Option<String> {
        let inner = self.lock_inner();
        let snap = inner.rollback.as_ref()?;
        let formatted_time = format_compact_timestamp(&snap.captured_at);
        if formatted_time.is_empty() {
            Some(snap.reason.clone())
        } else {
            Some(format!("{formatted_time} · {}", snap.reason))
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, StoreInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn validate_session_id(session_id: &str) -> Result<()> {
    if session_id.is_empty() || session_id.len() > MAX_SESSION_ID_LEN {
        return Err(ControllerError::Config(format!(
            "Invalid session identifier length: '{}'",
            session_id
        )));
    }

    let is_safe = session_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    if !is_safe {
        return Err(ControllerError::Config(format!(
            "Session identifier contains disallowed characters: '{}'",
            session_id
        )));
    }

    Ok(())
}

fn allocate_unique_session_id(dir: &Path, stamp: &str, slug: &str) -> String {
    let base = format!("{SESSION_PREFIX}{stamp}_{slug}");
    let mut candidate = base.clone();
    let mut suffix = 2usize;

    while dir.join(format!("{candidate}.{JSONL_EXT}")).exists()
        || dir.join(format!("{candidate}.{META_EXT}")).exists()
    {
        candidate = format!("{base}_{suffix}");
        suffix += 1;
    }

    candidate
}

fn write_sample_line(writer: &mut BufWriter<File>, sample: &TelemetrySample) -> Result<()> {
    let json = serde_json::to_string(sample)
        .map_err(|err| ControllerError::Config(format!("Failed to serialize sample: {err}")))?;
    writer
        .write_all(json.as_bytes())
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
        .map_err(|err| ControllerError::Io(format!("Failed to write JSONL sample: {err}")))
}

fn write_meta_atomic(meta_path: &Path, meta: &SessionMeta) -> Result<()> {
    let json = serde_json::to_string_pretty(meta).map_err(|err| {
        ControllerError::Config(format!("Failed to serialize session metadata: {err}"))
    })?;
    let tmp_path = meta_path.with_extension("json.tmp");

    let mut file = File::create(&tmp_path).map_err(|err| {
        ControllerError::Io(format!(
            "Failed to create temp metadata file ({}): {err}",
            tmp_path.display()
        ))
    })?;
    file.write_all(json.as_bytes()).map_err(|err| {
        ControllerError::Io(format!(
            "Failed to write temp metadata file ({}): {err}",
            tmp_path.display()
        ))
    })?;
    file.sync_all().map_err(|err| {
        ControllerError::Io(format!(
            "Failed to sync temp metadata file ({}): {err}",
            tmp_path.display()
        ))
    })?;
    drop(file);

    fs::rename(&tmp_path, meta_path).map_err(|err| {
        ControllerError::Io(format!(
            "Failed to finalize metadata file ({} -> {}): {err}",
            tmp_path.display(),
            meta_path.display()
        ))
    })
}

fn read_meta_file(path: &Path) -> Result<SessionMeta> {
    let raw = fs::read_to_string(path).map_err(|err| {
        ControllerError::Io(format!(
            "Failed to read session metadata ({}): {err}",
            path.display()
        ))
    })?;
    serde_json::from_str::<SessionMeta>(&raw).map_err(|err| {
        ControllerError::Config(format!(
            "Failed to parse session metadata ({}): {err}",
            path.display()
        ))
    })
}

fn finalize_recording(mut active: ActiveRecording) -> Result<SessionMeta> {
    active.writer.flush().map_err(|err| {
        ControllerError::Io(format!(
            "Failed to flush recording '{}': {err}",
            active.meta.session_id
        ))
    })?;
    drop(active.writer);

    active.meta.active = false;
    active.meta.ended_at = Some(Utc::now().to_rfc3339());
    write_meta_atomic(&active.meta_path, &active.meta)?;
    Ok(active.meta)
}

fn compare_started_at_desc(a: &str, b: &str) -> std::cmp::Ordering {
    match (
        DateTime::parse_from_rfc3339(a),
        DateTime::parse_from_rfc3339(b),
    ) {
        (Ok(ta), Ok(tb)) => tb.cmp(&ta),
        _ => b.cmp(a),
    }
}

fn format_compact_timestamp(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return dt.with_timezone(&Local).format("%d/%m %H:%M").to_string();
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return naive.format("%d/%m %H:%M").to_string();
    }
    trimmed.to_string()
}

fn downsample_preserving_peaks(
    samples: &[TelemetrySample],
    max_points: usize,
) -> Vec<TelemetrySample> {
    let total = samples.len();
    if max_points < 2 || total <= max_points {
        return samples.to_vec();
    }

    let mut result = Vec::with_capacity(max_points);
    result.push(samples[0].clone());

    if max_points > 2 {
        let middle_slots = max_points - 2;
        let interior_len = total - 2;

        for bucket in 0..middle_slots {
            let start = 1 + ((bucket as u128 * interior_len as u128) / middle_slots as u128) as usize;
            let end =
                1 + (((bucket + 1) as u128 * interior_len as u128) / middle_slots as u128) as usize;

            let mut best_idx = start;
            let mut best_peak = peak_sort_key(&samples[start]);

            for (offset, candidate) in samples[start + 1..end].iter().enumerate() {
                let candidate_key = peak_sort_key(candidate);
                if candidate_key > best_peak {
                    best_peak = candidate_key;
                    best_idx = start + 1 + offset;
                }
            }

            result.push(samples[best_idx].clone());
        }
    }

    result.push(samples[total - 1].clone());
    result
}

fn peak_sort_key(sample: &TelemetrySample) -> (u8, u16, u32) {
    let max_temp = sample.cpu_temp_c.max(sample.gpu_temp_c);
    let combined_temp = sample.cpu_temp_c as u16 + sample.gpu_temp_c as u16;
    let max_rpm = sample.cpu_rpm.max(sample.gpu_rpm);
    (max_temp, combined_temp, max_rpm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CurvePoints, FanMode, Scenario};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "bravo_ctl_store_test_{name}_{}_{}",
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

    fn make_sample(epoch_ms: i64, cpu_temp_c: u8, gpu_temp_c: u8) -> TelemetrySample {
        TelemetrySample {
            epoch_ms,
            timestamp: "12:00:00".to_string(),
            cpu_temp_c,
            gpu_temp_c,
            cpu_duty_pct: 50,
            gpu_duty_pct: 45,
            cpu_rpm: 3000,
            gpu_rpm: 2800,
            scenario: Scenario::Balanced,
            fan_mode: FanMode::Auto,
            cooler_boost: false,
            battery_soc: 80,
            battery_power_w: 18.0,
            battery_temp_c: 32.0,
            battery_ac: true,
            low_latency: false,
        }
    }

    #[test]
    fn ring_buffer_evicts_oldest_at_capacity() {
        let temp = TempDirGuard::new("ring_wrap");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        let total = RING_CAPACITY + 25;
        for idx in 0..total {
            store.push_sample(make_sample(idx as i64 * 1000, 50, 45));
        }

        assert_eq!(store.ring_len(), RING_CAPACITY);
        let all = store.query_ring(0, 0);
        assert_eq!(all.len(), RING_CAPACITY);
        assert_eq!(all.first().expect("first").epoch_ms, 25_000);
        assert_eq!(all.last().expect("last").epoch_ms, (total - 1) as i64 * 1000);
    }

    #[test]
    fn query_ring_filters_time_and_preserves_peaks() {
        let temp = TempDirGuard::new("downsample");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        for idx in 0..100 {
            let cpu = if idx == 47 { 94 } else { 52 };
            let gpu = if idx == 73 { 88 } else { 44 };
            store.push_sample(make_sample(idx as i64 * 1000, cpu, gpu));
        }

        let recent = store.query_ring(10, 0);
        assert_eq!(recent.len(), 11);
        assert_eq!(recent.first().expect("recent first").epoch_ms, 89_000);
        assert_eq!(recent.last().expect("recent last").epoch_ms, 99_000);

        let downsampled = store.query_ring(0, 12);
        assert_eq!(downsampled.len(), 12);
        assert_eq!(downsampled.first().expect("first").epoch_ms, 0);
        assert_eq!(downsampled.last().expect("last").epoch_ms, 99_000);
        assert!(downsampled.iter().any(|s| s.epoch_ms == 47_000 && s.cpu_temp_c == 94));
        assert!(downsampled.iter().any(|s| s.epoch_ms == 73_000 && s.gpu_temp_c == 88));
    }

    #[test]
    fn recording_round_trip_start_write_stop_list_and_load() {
        let temp = TempDirGuard::new("record_roundtrip");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        let meta = store
            .start_recording(600, 500, Some("Oyun Testi".to_string()))
            .expect("start recording");
        assert!(meta.active);
        assert!(store.start_recording(60, 500, None).is_err());

        let base = Utc::now().timestamp_millis();
        store.push_sample(make_sample(base, 60, 55));
        // Inside 500ms interval: ignored for JSONL write
        store.push_sample(make_sample(base + 200, 61, 56));
        // At interval boundary: written
        store.push_sample(make_sample(base + 500, 68, 62));

        let live = store.active_recording().expect("active recording");
        assert_eq!(live.sample_count, 2);

        let stopped = store
            .stop_recording()
            .expect("stop recording")
            .expect("stopped meta");
        assert!(!stopped.active);
        assert!(stopped.ended_at.is_some());
        assert_eq!(stopped.sample_count, 2);
        assert!(store.active_recording().is_none());

        let listed = store.list_sessions().expect("list sessions");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, meta.session_id);

        let (loaded_meta, loaded_samples) = store
            .load_session_samples(&meta.session_id)
            .expect("load session");
        assert_eq!(loaded_meta.sample_count, 2);
        assert_eq!(loaded_samples.len(), 2);
        assert_eq!(loaded_samples[0].cpu_temp_c, 60);
        assert_eq!(loaded_samples[1].cpu_temp_c, 68);
    }

    #[test]
    fn recording_auto_stops_when_duration_expires() {
        let temp = TempDirGuard::new("record_autostop");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        store
            .start_recording(2, 250, Some("Kısa Kayıt".to_string()))
            .expect("start recording");

        let now_ms = Utc::now().timestamp_millis();
        assert!(store.push_sample(make_sample(now_ms, 55, 50)).is_none());
        let finalized = store
            .push_sample(make_sample(now_ms + 2_500, 72, 66))
            .expect("should auto-finalize");

        assert!(!finalized.active);
        assert!(finalized.ended_at.is_some());
        assert_eq!(finalized.sample_count, 2);
        assert!(store.active_recording().is_none());
    }

    #[test]
    fn load_session_rejects_path_traversal() {
        let temp = TempDirGuard::new("traversal");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        for bad_id in ["../secret", "..\\secret", "a/b", "a\\b", "foo.meta", "", "c:evil"] {
            assert!(
                store.load_session_samples(bad_id).is_err(),
                "expected rejection for '{bad_id}'"
            );
        }
    }

    #[test]
    fn ai_action_log_is_capped_and_newest_first() {
        let temp = TempDirGuard::new("ai_log");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());

        for idx in 0..(MAX_AI_ACTION_ROWS + 15) {
            store.push_ai_action(AiActionLogEntry {
                timestamp: format!("12:00:{:02}", idx % 60),
                tool: format!("tool_{idx}"),
                summary: format!("Action {idx}"),
                status: "ok".to_string(),
                dry_run: true,
                reversible: true,
            });
        }

        let log = store.ai_action_log();
        assert_eq!(log.len(), MAX_AI_ACTION_ROWS);
        assert_eq!(log[0].tool, format!("tool_{}", MAX_AI_ACTION_ROWS + 14));
        assert_eq!(log[MAX_AI_ACTION_ROWS - 1].tool, "tool_15");
    }

    #[test]
    fn rollback_slot_lifecycle_and_summary() {
        let temp = TempDirGuard::new("rollback");
        let store = TelemetryStore::with_sessions_dir(temp.path.clone());
        assert!(store.rollback_summary().is_none());

        let snap = RollbackSnapshot {
            captured_at: "2026-12-24 14:35:10".to_string(),
            reason: "bravo_set_scenario".to_string(),
            scenario: Scenario::Balanced,
            fan_mode: FanMode::Auto,
            cooler_boost: false,
            cpu_curve: CurvePoints::factory_cpu(),
            gpu_curve: CurvePoints::factory_gpu(),
            battery_limit_pct: 80,
            kb_backlight: 2,
            low_latency: Some(false),
            win_fn_swap: false,
            webcam_enabled: true,
            panel_od: false,
            brightness_pct: Some(75),
        };

        store.set_rollback(snap.clone());
        assert_eq!(
            store.rollback_summary().as_deref(),
            Some("24/12 14:35 · bravo_set_scenario")
        );

        let taken = store.take_rollback().expect("take rollback");
        assert_eq!(taken, snap);
        assert!(store.take_rollback().is_none());
        assert!(store.rollback_summary().is_none());
    }
}
