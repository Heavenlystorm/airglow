//! Opt-in local cooling session recorder matching `cooling.py`.
//!
//! Records timestamped CPU/GPU/liquid temperature, fan duty, RPM, and per-channel telemetry
//! into `%APPDATA%\Airglow-rs\cooling-sessions.json`, bounded to 1,800 samples per session
//! and 12 retained sessions, with CSV export.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const MAX_SAMPLES: usize = 1800;
pub const MAX_SESSIONS: usize = 12;
pub const SAMPLE_INTERVAL_SECS: f64 = 2.0;
pub const PERSIST_EVERY_SAMPLES: usize = 10;
pub const PERSIST_INTERVAL_SECS: f64 = 15.0;
pub const MAX_ANNOTATION_CHARS: usize = 1000;
pub const COOLING_NOTE: &str =
    "Workload and ambient conditions affect comparisons. RPM is not a noise measurement.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoolingChannelSample {
    pub id: String,
    pub name: String,
    pub mode: Option<String>,
    pub rpm: Option<f64>,
    pub target: Option<f64>,
    pub duty: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoolingCurveMeta {
    pub name: String,
    pub source: String,
    pub failsafe: u8,
    pub points: Vec<[u8; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoolingSample {
    pub t: f64,
    pub elapsed: f64,
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub liquid: Option<f64>,
    pub temp: Option<f64>,
    pub duty: Option<f64>,
    pub rpm: Option<f64>,
    pub curve: Option<CoolingCurveMeta>,
    #[serde(default)]
    pub channels: Vec<CoolingChannelSample>,
}

#[derive(Debug, Clone, Default)]
pub struct CoolingSampleInput {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub liquid: Option<f32>,
    pub temp: Option<f32>,
    pub duty: Option<f32>,
    pub rpm: Option<f32>,
    pub curve: Option<CoolingCurveMeta>,
    pub channels: Vec<CoolingChannelSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoolingSession {
    pub id: String,
    pub annotation: String,
    pub started_at: f64,
    pub ended_at: Option<f64>,
    pub ended_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_note: Option<String>,
    #[serde(default)]
    pub samples: Vec<CoolingSample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoolingSessionSummary {
    pub id: String,
    pub annotation: String,
    pub started_at: f64,
    pub ended_at: Option<f64>,
    pub ended_reason: Option<String>,
    pub recovery_note: Option<String>,
    pub sample_count: usize,
    pub duration_seconds: f64,
    pub cpu_mean: Option<f64>,
    pub cpu_max: Option<f64>,
    pub gpu_mean: Option<f64>,
    pub gpu_max: Option<f64>,
    pub liquid_mean: Option<f64>,
    pub liquid_max: Option<f64>,
    pub temp_mean: Option<f64>,
    pub temp_max: Option<f64>,
    pub duty_mean: Option<f64>,
    pub duty_max: Option<f64>,
    pub rpm_mean: Option<f64>,
    pub rpm_max: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
struct PersistedCoolingFile {
    version: u32,
    sessions: Vec<CoolingSession>,
    active: Option<CoolingSession>,
}

/// Pre-serialized compact JSON for completed sessions, plus O(1)-snapshotted chunked samples
/// for the running session so checkpoints never deep-clone the active history or re-serialize
/// completed sessions.
struct ActiveSessionSnap {
    id: String,
    annotation: String,
    started_at: f64,
    ended_at: Option<f64>,
    ended_reason: Option<String>,
    recovery_note: Option<String>,
    sample_chunks: Vec<Arc<Vec<CoolingSample>>>,
}

struct ChunkedSamplesWire<'a>(&'a [Arc<Vec<CoolingSample>>]);

impl Serialize for ChunkedSamplesWire<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let total: usize = self.0.iter().map(|c| c.len()).sum();
        let mut seq = serializer.serialize_seq(Some(total))?;
        for chunk in self.0 {
            for sample in chunk.iter() {
                seq.serialize_element(sample)?;
            }
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct ActiveSessionWire<'a> {
    id: &'a str,
    annotation: &'a str,
    started_at: f64,
    ended_at: Option<f64>,
    ended_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_note: Option<&'a str>,
    samples: ChunkedSamplesWire<'a>,
}

struct PersistSnapshot {
    /// Cached compact JSON strings for completed sessions (one per session).
    session_jsons: Vec<Arc<String>>,
    active: Option<ActiveSessionSnap>,
}

fn write_cooling_file(path: &Path, snap: &PersistSnapshot) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.is_dir()
    {
        fs::create_dir_all(parent).context("create cooling data directory")?;
    }
    let tmp = path.with_extension("json.tmp");
    let file = fs::File::create(&tmp).context("create temporary cooling sessions file")?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    writer
        .write_all(b"{\"version\":1,\"sessions\":[")
        .context("write temporary cooling sessions file")?;
    for (idx, sess_json) in snap.session_jsons.iter().enumerate() {
        if idx > 0 {
            writer
                .write_all(b",")
                .context("write temporary cooling sessions file")?;
        }
        writer
            .write_all(sess_json.as_bytes())
            .context("write temporary cooling sessions file")?;
    }
    writer
        .write_all(b"],\"active\":")
        .context("write temporary cooling sessions file")?;
    if let Some(ref act) = snap.active {
        let wire = ActiveSessionWire {
            id: &act.id,
            annotation: &act.annotation,
            started_at: act.started_at,
            ended_at: act.ended_at,
            ended_reason: act.ended_reason.as_deref(),
            recovery_note: act.recovery_note.as_deref(),
            samples: ChunkedSamplesWire(&act.sample_chunks),
        };
        serde_json::to_writer(&mut writer, &wire)?;
    } else {
        writer
            .write_all(b"null")
            .context("write temporary cooling sessions file")?;
    }
    writer
        .write_all(b"}")
        .context("write temporary cooling sessions file")?;
    let file = writer
        .into_inner()
        .map_err(|e| e.into_error())
        .context("flush temporary cooling sessions file")?;
    file.sync_all()
        .context("sync temporary cooling sessions file")?;
    drop(file);
    let mut last_err = None;
    for attempt in 0..4u32 {
        match fs::rename(&tmp, path) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) if is_transient_rename_err(&e) && attempt < 3 => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(20u64 << attempt));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    if let Some(e) = last_err {
        return Err(e).context("replace cooling-sessions.json");
    }
    Ok(())
}

fn is_transient_rename_err(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[derive(Default)]
struct WriterState {
    /// Newest snapshot not yet written. A newer submit replaces it: it contains everything the
    /// older one did, so only the latest save ever reaches the disk.
    pending: Option<(u64, PersistSnapshot)>,
    queued_gen: u64,
    written_gen: u64,
    /// Outcome of the save that produced `written_gen`.
    last_error: Option<String>,
    shutdown: bool,
}

struct WriterShared {
    state: Mutex<WriterState>,
    wake: Condvar,
}

/// Writes `cooling-sessions.json` on its own lazy-spawned thread. Serializing and fsyncing the
/// history takes long enough to stall the engine's frame loop, so recording checkpoints only hand
/// over a snapshot here. The thread is not spawned until the first save so startup pays zero
/// thread overhead when cooling recording is unused.
struct CoolingWriter {
    path: PathBuf,
    shared: Arc<WriterShared>,
    thread: Option<thread::JoinHandle<()>>,
    spawn_attempted: bool,
}

impl CoolingWriter {
    fn new(path: PathBuf) -> Self {
        let shared = Arc::new(WriterShared {
            state: Mutex::new(WriterState::default()),
            wake: Condvar::new(),
        });
        Self {
            path,
            shared,
            thread: None,
            spawn_attempted: false,
        }
    }

    fn ensure_spawned(&mut self) {
        if self.thread.is_some() || self.spawn_attempted {
            return;
        }
        self.spawn_attempted = true;
        let shared = Arc::clone(&self.shared);
        let path = self.path.clone();
        self.thread = thread::Builder::new()
            .name("airglow-cooling-writer".to_string())
            .spawn(move || Self::run(&path, &shared))
            .ok();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, WriterState> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn run(path: &Path, shared: &WriterShared) {
        let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some((gen_id, snap)) = st.pending.take() {
                drop(st);
                let result = write_cooling_file(path, &snap).map_err(|e| format!("{e:#}"));
                drop(snap);
                st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
                st.written_gen = gen_id;
                st.last_error = result.err();
                shared.wake.notify_all();
                continue;
            }
            if st.shutdown {
                return;
            }
            st = shared.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Queues `snap` and returns its generation. Without a writer thread (it failed to start)
    /// the save happens right here instead.
    fn submit(&mut self, snap: PersistSnapshot) -> u64 {
        self.ensure_spawned();
        let mut st = self.lock();
        st.queued_gen += 1;
        let gen_id = st.queued_gen;
        if self.thread.is_none() {
            st.last_error = write_cooling_file(&self.path, &snap)
                .err()
                .map(|e| format!("{e:#}"));
            st.written_gen = gen_id;
            return gen_id;
        }
        st.pending = Some((gen_id, snap));
        self.shared.wake.notify_all();
        gen_id
    }

    /// Blocks until save `gen_id` (or a newer one) is on disk and returns how it went.
    fn wait(&self, gen_id: u64) -> std::result::Result<(), String> {
        let mut st = self.lock();
        while st.written_gen < gen_id {
            if self.thread.as_ref().is_none_or(|t| t.is_finished()) {
                return Err("the cooling history writer stopped".to_string());
            }
            st = self
                .shared
                .wake
                .wait_timeout(st, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        match &st.last_error {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    /// Newest finished save and its error, if any.
    fn poll(&self) -> (u64, Option<String>) {
        if !self.spawn_attempted {
            return (0, None);
        }
        let st = self.lock();
        (st.written_gen, st.last_error.clone())
    }
}

impl Drop for CoolingWriter {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            self.lock().shutdown = true;
            self.shared.wake.notify_all();
            let _ = t.join();
        }
    }
}

pub struct CoolingRecorder {
    path: PathBuf,
    sessions: Arc<Vec<CoolingSession>>,
    /// Cached summaries for completed sessions (newest first), updated only on load/finish/delete.
    cached_summaries: Vec<CoolingSessionSummary>,
    /// Lazily populated compact JSON fragments parallel to `sessions` so checkpoints never
    /// re-serialize completed history.
    session_json_cache: Vec<Option<Arc<String>>>,
    active: Option<CoolingSession>,
    /// Incremental `Arc`-shared sample chunks for `active`, so checkpoints only clone the
    /// newly recorded delta (typically 10 samples) instead of the entire active recording.
    active_chunks: Vec<Arc<Vec<CoolingSample>>>,
    active_chunked_len: usize,
    started_mono: Option<Instant>,
    last_sample_mono: Option<Instant>,
    samples_since_persist: usize,
    last_persist_elapsed_s: Option<f64>,
    load_error: Option<String>,
    save_error: Option<String>,
    seq: u64,
    writer: CoolingWriter,
    /// Last writer generation whose outcome was folded into `save_error`.
    seen_gen: u64,
}

impl CoolingRecorder {
    /// Default Airglow-rs data directory (`%APPDATA%\Airglow-rs`).
    pub fn default_dir() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Airglow-rs")
    }

    pub fn new(dir: impl AsRef<Path>) -> Self {
        let path = dir.as_ref().join("cooling-sessions.json");
        let writer = CoolingWriter::new(path.clone());
        let mut rec = Self {
            path,
            sessions: Arc::new(Vec::new()),
            cached_summaries: Vec::new(),
            session_json_cache: Vec::new(),
            active: None,
            active_chunks: Vec::new(),
            active_chunked_len: 0,
            started_mono: None,
            last_sample_mono: None,
            samples_since_persist: 0,
            last_persist_elapsed_s: None,
            load_error: None,
            save_error: None,
            seq: 0,
            writer,
            seen_gen: 0,
        };
        rec.load();
        rec
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_recording(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_session(&self) -> Option<&CoolingSession> {
        self.active.as_ref()
    }

    pub fn active_sample_count(&self) -> usize {
        self.active.as_ref().map_or(0, |s| s.samples.len())
    }

    pub fn sessions(&self) -> &[CoolingSession] {
        &self.sessions
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
    }

    /// Polls the background writer for any finished save outcome (including after an automatic
    /// `sample_limit` stop when no more samples are being recorded) and returns the current
    /// save or load error, if any.
    pub fn poll_status(&mut self) -> Option<&str> {
        self.poll_writer();
        self.save_error.as_deref().or(self.load_error.as_deref())
    }

    /// Returns summaries of completed sessions, newest first (served from cache).
    pub fn summaries(&self) -> Vec<CoolingSessionSummary> {
        self.cached_summaries.clone()
    }

    pub fn active_summary(&self) -> Option<CoolingSessionSummary> {
        self.active.as_ref().map(Self::summarize_session)
    }

    pub fn summarize_session(session: &CoolingSession) -> CoolingSessionSummary {
        #[derive(Clone, Copy)]
        struct Acc {
            sum: f64,
            count: usize,
            max: f64,
        }
        impl Acc {
            const fn new() -> Self {
                Self {
                    sum: 0.0,
                    count: 0,
                    max: f64::NEG_INFINITY,
                }
            }
            #[inline]
            fn push(&mut self, val: Option<f64>) {
                if let Some(v) = val
                    && v.is_finite()
                {
                    self.sum += v;
                    self.count += 1;
                    if v > self.max {
                        self.max = v;
                    }
                }
            }
            #[inline]
            fn finish(self) -> (Option<f64>, Option<f64>) {
                if self.count == 0 {
                    (None, None)
                } else {
                    (
                        Some(round2(self.sum / self.count as f64)),
                        Some(round3(self.max)),
                    )
                }
            }
        }

        let samples = &session.samples;
        let duration_seconds = samples.last().map_or(0.0, |s| s.elapsed);
        let (mut cpu, mut gpu, mut liquid, mut temp, mut duty, mut rpm) = (
            Acc::new(),
            Acc::new(),
            Acc::new(),
            Acc::new(),
            Acc::new(),
            Acc::new(),
        );
        for s in samples {
            cpu.push(s.cpu);
            gpu.push(s.gpu);
            liquid.push(s.liquid);
            temp.push(s.temp);
            duty.push(s.duty);
            rpm.push(s.rpm);
        }

        let (cpu_mean, cpu_max) = cpu.finish();
        let (gpu_mean, gpu_max) = gpu.finish();
        let (liquid_mean, liquid_max) = liquid.finish();
        let (temp_mean, temp_max) = temp.finish();
        let (duty_mean, duty_max) = duty.finish();
        let (rpm_mean, rpm_max) = rpm.finish();

        CoolingSessionSummary {
            id: session.id.clone(),
            annotation: session.annotation.clone(),
            started_at: session.started_at,
            ended_at: session.ended_at,
            ended_reason: session.ended_reason.clone(),
            recovery_note: session.recovery_note.clone(),
            sample_count: samples.len(),
            duration_seconds,
            cpu_mean,
            cpu_max,
            gpu_mean,
            gpu_max,
            liquid_mean,
            liquid_max,
            temp_mean,
            temp_max,
            duty_mean,
            duty_max,
            rpm_mean,
            rpm_max,
        }
    }

    fn rebuild_summary_cache(&mut self) {
        self.cached_summaries = self
            .sessions
            .iter()
            .rev()
            .map(Self::summarize_session)
            .collect();
    }

    /// Starts a new opt-in cooling recording session. Returns the new session ID.
    pub fn start(&mut self, annotation: impl Into<String>) -> Result<String> {
        if let Some(err) = &self.load_error {
            bail!("{err}");
        }
        if self.active.is_some() {
            bail!("A cooling recording is already running");
        }
        if self.sessions.len() >= MAX_SESSIONS {
            bail!("12 recordings are retained; export and delete one before starting another");
        }
        let annotation = annotation.into();
        if annotation.chars().count() > MAX_ANNOTATION_CHARS {
            bail!("Workload annotation must be at most 1,000 characters");
        }

        let id = self.next_session_id();
        let session = CoolingSession {
            id: id.clone(),
            annotation: annotation.trim().to_string(),
            started_at: round3(now_epoch_secs()),
            ended_at: None,
            ended_reason: None,
            recovery_note: None,
            samples: Vec::new(),
        };

        self.active = Some(session);
        self.active_chunks.clear();
        self.active_chunked_len = 0;
        self.started_mono = Some(Instant::now());
        self.last_sample_mono = None;
        self.samples_since_persist = 0;
        self.last_persist_elapsed_s = Some(0.0);

        if let Err(e) = self.persist() {
            self.active = None;
            self.active_chunks.clear();
            self.active_chunked_len = 0;
            self.started_mono = None;
            self.last_persist_elapsed_s = None;
            return Err(e);
        }
        Ok(id)
    }

    /// Starts a new cooling recording, automatically evicting the oldest completed session if
    /// `MAX_SESSIONS` (12) are already stored. Returns `(new_session_id, evicted_session_id)`.
    /// If persisting fails, any eviction is rolled back cleanly.
    pub fn start_evicting_oldest(
        &mut self,
        annotation: impl Into<String>,
    ) -> Result<(String, Option<String>)> {
        if let Some(err) = &self.load_error {
            bail!("{err}");
        }
        if self.active.is_some() {
            bail!("A cooling recording is already running");
        }
        let annotation = annotation.into();
        if annotation.chars().count() > MAX_ANNOTATION_CHARS {
            bail!("Workload annotation must be at most 1,000 characters");
        }

        let evicted = if self.sessions.len() >= MAX_SESSIONS {
            let sess = Arc::make_mut(&mut self.sessions).remove(0);
            let json = if !self.session_json_cache.is_empty() {
                Some(self.session_json_cache.remove(0))
            } else {
                None
            };
            self.rebuild_summary_cache();
            Some((sess, json))
        } else {
            None
        };

        let evicted_id = evicted.as_ref().map(|(s, _)| s.id.clone());
        match self.start(annotation) {
            Ok(id) => Ok((id, evicted_id)),
            Err(e) => {
                if let Some((sess, json)) = evicted {
                    Arc::make_mut(&mut self.sessions).insert(0, sess);
                    if let Some(cached) = json {
                        self.session_json_cache.insert(0, cached);
                    }
                    self.rebuild_summary_cache();
                }
                Err(e)
            }
        }
    }

    /// Appends a sample if a recording is active and at least `SAMPLE_INTERVAL_SECS` (2 s)
    /// has passed since the last sample. Returns `true` if a sample was recorded.
    pub fn record_sample(&mut self, input: CoolingSampleInput) -> bool {
        if self.active.is_none() {
            return false;
        }
        let now = Instant::now();
        if let Some(last) = self.last_sample_mono
            && now.duration_since(last).as_secs_f64() < SAMPLE_INTERVAL_SECS
        {
            return false;
        }
        let elapsed = self
            .started_mono
            .map_or(0.0, |s| now.duration_since(s).as_secs_f64());
        self.last_sample_mono = Some(now);
        self.record_sample_at(input, elapsed, now_epoch_secs())
    }

    /// Appends a sample with explicit `elapsed_s` and `epoch_s` timestamps (useful for tests).
    /// Automatically finishes and saves the session upon reaching `MAX_SAMPLES` (1,800).
    pub fn record_sample_at(
        &mut self,
        input: CoolingSampleInput,
        elapsed_s: f64,
        epoch_s: f64,
    ) -> bool {
        if self.active.is_none() {
            return false;
        }
        self.poll_writer();
        let Some(active) = self.active.as_mut() else {
            return false;
        };

        let sample = CoolingSample {
            t: round3(epoch_s),
            elapsed: round3(elapsed_s.max(0.0)),
            cpu: finite_f32(input.cpu),
            gpu: finite_f32(input.gpu),
            liquid: finite_f32(input.liquid),
            temp: finite_f32(input.temp),
            duty: finite_f32(input.duty),
            rpm: finite_f32(input.rpm),
            curve: input.curve,
            channels: input.channels.into_iter().take(64).collect(),
        };
        active.samples.push(sample);
        let sample_count = active.samples.len();

        if sample_count >= MAX_SAMPLES {
            // Runs on the engine thread mid-recording: save in the background like a checkpoint.
            let _ = self.finish_active("sample_limit", false);
            return true;
        }

        self.samples_since_persist += 1;
        let elapsed_clamped = elapsed_s.max(0.0);
        let elapsed_due = self
            .last_persist_elapsed_s
            .is_some_and(|prev| elapsed_clamped - prev >= PERSIST_INTERVAL_SECS);
        if self.samples_since_persist >= PERSIST_EVERY_SAMPLES || elapsed_due {
            // Hand the snapshot to the writer thread; a failure shows up in `save_error` on a
            // later sample, and the next checkpoint retries with everything recorded so far.
            self.checkpoint();
            self.samples_since_persist = 0;
            self.last_persist_elapsed_s = Some(elapsed_clamped);
        }
        true
    }

    /// Stops the active recording, moves it to completed sessions, and persists to disk.
    pub fn stop(&mut self) -> Result<CoolingSession> {
        self.finish_active("stopped", true)
    }

    /// Deletes a completed session by ID and persists the updated history.
    pub fn delete_session(&mut self, session_id: &str) -> Result<()> {
        if self.active.as_ref().is_some_and(|s| s.id == session_id) {
            bail!("Stop recording before deleting it");
        }
        let Some(pos) = self.sessions.iter().position(|s| s.id == session_id) else {
            bail!("Recording not found");
        };
        let removed = Arc::make_mut(&mut self.sessions).remove(pos);
        let removed_json = if pos < self.session_json_cache.len() {
            Some(self.session_json_cache.remove(pos))
        } else {
            None
        };
        self.rebuild_summary_cache();
        if let Err(e) = self.persist() {
            Arc::make_mut(&mut self.sessions).insert(pos, removed);
            if let Some(json) = removed_json {
                self.session_json_cache.insert(pos, json);
            }
            self.rebuild_summary_cache();
            return Err(e);
        }
        Ok(())
    }

    /// Looks up either a completed session or the active recording by ID.
    pub fn get(&self, session_id: &str) -> Option<&CoolingSession> {
        self.sessions
            .iter()
            .find(|s| s.id == session_id)
            .or_else(|| self.active.as_ref().filter(|s| s.id == session_id))
    }

    /// Exports a recorded session as CSV matching Python Airglow's column layout and formula safety.
    pub fn export_csv(&self, session_id: &str) -> Result<String> {
        use std::borrow::Cow;

        let session = self.get(session_id).context("Recording not found")?;
        const HEADER: &str = "time_epoch_s,elapsed_s,cpu_c,gpu_c,liquid_c,source_c,curve_commanded_duty_pct,measured_rpm,curve,temperature_source,channel_id,channel_name,channel_mode,channel_target_pct,channel_measured_duty_pct,channel_rpm,workload\r\n";

        let escaped_annotation: Cow<'_, str> = if csv_cell_is_plain(&session.annotation) {
            Cow::Borrowed(&session.annotation)
        } else {
            let mut buf = String::with_capacity(session.annotation.len() + 4);
            write_csv_cell(&mut buf, &session.annotation);
            Cow::Owned(buf)
        };

        let est_rows: usize = session
            .samples
            .iter()
            .map(|s| s.channels.len().max(1))
            .sum();
        let row_est = 128usize.saturating_add(escaped_annotation.len());
        let mut out = String::with_capacity(HEADER.len() + est_rows.saturating_mul(row_est));
        out.push_str(HEADER);

        let empty_channels = [CoolingChannelSample {
            id: String::new(),
            name: String::new(),
            mode: None,
            rpm: None,
            target: None,
            duty: None,
        }];

        // Format the 10 sample-level columns once per sample instead of once per channel.
        let mut sample_prefix = String::with_capacity(128);

        for sample in &session.samples {
            let curve_name = sample
                .curve
                .as_ref()
                .map(|c| c.name.as_str())
                .unwrap_or("");
            let curve_src = sample
                .curve
                .as_ref()
                .map(|c| c.source.as_str())
                .unwrap_or("");
            let channels: &[CoolingChannelSample] = if sample.channels.is_empty() {
                &empty_channels
            } else {
                &sample.channels
            };

            if channels.len() == 1 {
                write_sample_prefix(&mut out, sample, curve_name, curve_src);
                write_channel_suffix(&mut out, &channels[0], &escaped_annotation);
            } else {
                sample_prefix.clear();
                write_sample_prefix(&mut sample_prefix, sample, curve_name, curve_src);
                for ch in channels {
                    out.push_str(&sample_prefix);
                    write_channel_suffix(&mut out, ch, &escaped_annotation);
                }
            }
        }
        Ok(out)
    }

    /// Exports a session's CSV directly to `dest_dir/airglow-cooling-<id12>.csv`.
    pub fn export_csv_to_file(&self, session_id: &str, dest_dir: &Path) -> Result<PathBuf> {
        let csv = self.export_csv(session_id)?;
        fs::create_dir_all(dest_dir).context("create cooling export directory")?;
        let short_id: String = session_id.chars().take(12).collect();
        let file = dest_dir.join(format!("airglow-cooling-{short_id}.csv"));
        fs::write(&file, csv).with_context(|| format!("write {}", file.display()))?;
        Ok(file)
    }

    /// Moves the running recording into the history. `wait == false` saves in the background
    /// (automatic stops on the engine thread); its outcome then arrives through `poll_writer`.
    fn finish_active(&mut self, reason: &str, wait: bool) -> Result<CoolingSession> {
        let mut session = self
            .active
            .take()
            .context("No cooling recording is running")?;
        self.active_chunks.clear();
        self.active_chunked_len = 0;
        self.started_mono = None;
        self.last_sample_mono = None;
        self.samples_since_persist = 0;
        self.last_persist_elapsed_s = None;
        session.ended_at = Some(round3(now_epoch_secs()));
        session.ended_reason = Some(reason.to_string());
        let summary = Self::summarize_session(&session);
        let serialized = serde_json::to_string(&session).ok().map(Arc::new);
        let cloned = session.clone();
        Arc::make_mut(&mut self.sessions).push(session);
        self.session_json_cache.push(serialized);
        self.cached_summaries.insert(0, summary);
        if !wait {
            self.checkpoint();
        } else if let Err(e) = self.persist() {
            self.save_error = Some(format!("Recording is kept in memory; save failed: {e}"));
        } else {
            self.save_error = None;
        }
        Ok(cloned)
    }

    fn load(&mut self) {
        let raw_file = match fs::File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                self.load_error = Some(format!(
                    "Cooling history could not be read: read cooling-sessions.json: {e}. The original file is protected."
                ));
                return;
            }
        };
        let result: Result<()> = (|| {
            let reader = BufReader::with_capacity(64 * 1024, raw_file);
            let mut file: PersistedCoolingFile =
                serde_json::from_reader(reader).context("parse cooling-sessions.json")?;
            if file.version != 1 {
                bail!("unknown recording format version {}", file.version);
            }
            if file.sessions.len() + usize::from(file.active.is_some()) > MAX_SESSIONS {
                bail!("invalid session count");
            }
            for s in &file.sessions {
                if s.samples.len() > MAX_SAMPLES {
                    bail!("session exceeds sample limit");
                }
            }
            if let Some(mut interrupted) = file.active.take() {
                if interrupted.samples.len() > MAX_SAMPLES {
                    interrupted.samples.truncate(MAX_SAMPLES);
                }
                interrupted.ended_at = None;
                interrupted.ended_reason = Some("interrupted".to_string());
                interrupted.recovery_note = Some(if interrupted.samples.is_empty() {
                    "Airglow stopped before this recording was saved. Only the start marker survived."
                        .to_string()
                } else {
                    format!(
                        "Airglow stopped while recording. {} saved samples were recovered; later samples may be missing.",
                        interrupted.samples.len()
                    )
                });
                file.sessions.push(interrupted);
            }
            self.session_json_cache = vec![None; file.sessions.len()];
            self.sessions = Arc::new(file.sessions);
            self.rebuild_summary_cache();
            Ok(())
        })();

        if let Err(e) = result {
            self.load_error = Some(format!(
                "Cooling history could not be read: {e}. The original file is protected."
            ));
        }
    }

    fn snapshot(&mut self) -> PersistSnapshot {
        // Lazily populate compact JSON cache for completed sessions (computed at most once).
        if self.session_json_cache.len() != self.sessions.len() {
            self.session_json_cache.resize(self.sessions.len(), None);
        }
        let mut session_jsons = Vec::with_capacity(self.sessions.len());
        for (sess, slot) in self.sessions.iter().zip(self.session_json_cache.iter_mut()) {
            let cached = slot.get_or_insert_with(|| {
                Arc::new(serde_json::to_string(sess).unwrap_or_else(|_| "{}".to_string()))
            });
            session_jsons.push(Arc::clone(cached));
        }

        // Flush only newly recorded active samples into a new Arc chunk (O(delta) instead of O(total)).
        let active = self.active.as_ref().map(|act| {
            if act.samples.len() > self.active_chunked_len {
                let delta = act.samples[self.active_chunked_len..].to_vec();
                self.active_chunks.push(Arc::new(delta));
                self.active_chunked_len = act.samples.len();
            }
            ActiveSessionSnap {
                id: act.id.clone(),
                annotation: act.annotation.clone(),
                started_at: act.started_at,
                ended_at: act.ended_at,
                ended_reason: act.ended_reason.clone(),
                recovery_note: act.recovery_note.clone(),
                sample_chunks: self.active_chunks.clone(),
            }
        });

        PersistSnapshot {
            session_jsons,
            active,
        }
    }

    /// Saves now and waits for the result (start, stop, delete).
    fn persist(&mut self) -> Result<()> {
        if let Some(err) = &self.load_error {
            bail!("{err}");
        }
        let snap = self.snapshot();
        let gen_id = self.writer.submit(snap);
        let result = self.writer.wait(gen_id);
        self.seen_gen = self.seen_gen.max(gen_id);
        match result {
            Ok(()) => {
                self.save_error = None;
                Ok(())
            }
            Err(e) => bail!("{e}"),
        }
    }

    /// Queues a save without waiting (recording checkpoints on the engine thread).
    fn checkpoint(&mut self) {
        if self.load_error.is_none() {
            let snap = self.snapshot();
            self.writer.submit(snap);
        }
    }

    /// Waits for every queued save, then folds in its outcome (tests).
    #[cfg(test)]
    fn flush_writer(&mut self) {
        let queued = self.writer.lock().queued_gen;
        let _ = self.writer.wait(queued);
        self.poll_writer();
    }

    /// Folds the outcome of finished background saves into `save_error`.
    fn poll_writer(&mut self) {
        let (gen_id, err) = self.writer.poll();
        if gen_id > self.seen_gen {
            self.seen_gen = gen_id;
            self.save_error = err.map(|e| {
                format!("Recording is kept in memory; checkpoint save failed: {e}")
            });
        }
    }

    fn next_session_id(&mut self) -> String {
        self.seq = self.seq.wrapping_add(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{:016x}{:08x}{:08x}", nanos as u64, std::process::id(), self.seq as u32)
    }
}

fn now_epoch_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn finite_f32(v: Option<f32>) -> Option<f64> {
    v.filter(|x| x.is_finite()).map(|x| round3(x as f64))
}

#[inline]
fn push_u64(out: &mut String, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    // SAFETY: `buf[i..]` contains only ASCII digits `'0'..='9'`.
    out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[i..]) });
}

#[inline]
fn write_opt_f64(out: &mut String, v: Option<f64>) {
    let Some(n) = v else {
        return;
    };
    if !n.is_finite() {
        return;
    }
    if n == 0.0 {
        if n.is_sign_negative() {
            out.push_str("-0");
        } else {
            out.push('0');
        }
        return;
    }
    let abs = n.abs();
    // Exact integer fast path (covers ~80% of CSV columns: timestamps, elapsed, RPM, integer duties).
    if abs < 4_503_599_627_370_496.0 {
        let iv = n as i64;
        if (iv as f64) == n {
            if iv < 0 {
                out.push('-');
            }
            push_u64(out, iv.unsigned_abs());
            return;
        }
    }
    // Exact 1..=3 decimal place fast path (matches all `round3`-stored sample readings).
    if abs < 4_000_000_000_000.0 {
        let scaled = (n * 1000.0).round() as i64;
        if (scaled as f64) / 1000.0 == n {
            if scaled < 0 {
                out.push('-');
            }
            let mag = scaled.unsigned_abs();
            let int_part = mag / 1000;
            let frac = (mag % 1000) as u32;
            push_u64(out, int_part);
            if frac != 0 {
                let mut fbuf = [b'.', 0, 0, 0];
                let d1 = (frac / 100) as u8;
                let rem = frac % 100;
                fbuf[1] = b'0' + d1;
                let flen = if rem == 0 {
                    2
                } else {
                    let d2 = (rem / 10) as u8;
                    let d3 = (rem % 10) as u8;
                    fbuf[2] = b'0' + d2;
                    if d3 == 0 {
                        3
                    } else {
                        fbuf[3] = b'0' + d3;
                        4
                    }
                };
                // SAFETY: `fbuf[..flen]` contains only `'.'` and ASCII digits.
                out.push_str(unsafe { std::str::from_utf8_unchecked(&fbuf[..flen]) });
            }
            return;
        }
    }
    let _ = write!(out, "{n}");
}

#[inline]
fn csv_cell_is_plain(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    let needs_prefix = matches!(
        trimmed.as_bytes().first(),
        Some(b'=' | b'+' | b'-' | b'@')
    );
    !needs_prefix
        && !raw
            .bytes()
            .any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n'))
}

#[inline]
fn write_csv_cell(out: &mut String, raw: &str) {
    let trimmed = raw.trim_start();
    let needs_prefix = matches!(
        trimmed.as_bytes().first(),
        Some(b'=' | b'+' | b'-' | b'@')
    );
    let mut has_quote = false;
    let mut needs_quote = false;
    for b in raw.bytes() {
        match b {
            b'"' => {
                has_quote = true;
                needs_quote = true;
            }
            b',' | b'\r' | b'\n' => {
                needs_quote = true;
            }
            _ => {}
        }
    }
    if !needs_quote {
        if needs_prefix {
            out.push('\'');
        }
        out.push_str(raw);
        return;
    }
    out.push('"');
    if needs_prefix {
        out.push('\'');
    }
    if !has_quote {
        out.push_str(raw);
    } else {
        for ch in raw.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
    }
    out.push('"');
}

#[inline]
fn write_sample_prefix(out: &mut String, sample: &CoolingSample, curve_name: &str, curve_src: &str) {
    write_opt_f64(out, Some(sample.t));
    out.push(',');
    write_opt_f64(out, Some(sample.elapsed));
    out.push(',');
    write_opt_f64(out, sample.cpu);
    out.push(',');
    write_opt_f64(out, sample.gpu);
    out.push(',');
    write_opt_f64(out, sample.liquid);
    out.push(',');
    write_opt_f64(out, sample.temp);
    out.push(',');
    write_opt_f64(out, sample.duty);
    out.push(',');
    write_opt_f64(out, sample.rpm);
    out.push(',');
    write_csv_cell(out, curve_name);
    out.push(',');
    write_csv_cell(out, curve_src);
    out.push(',');
}

#[inline]
fn write_channel_suffix(out: &mut String, ch: &CoolingChannelSample, escaped_annotation: &str) {
    write_csv_cell(out, &ch.id);
    out.push(',');
    write_csv_cell(out, &ch.name);
    out.push(',');
    write_csv_cell(out, ch.mode.as_deref().unwrap_or(""));
    out.push(',');
    write_opt_f64(out, ch.target);
    out.push(',');
    write_opt_f64(out, ch.duty);
    out.push(',');
    write_opt_f64(out, ch.rpm);
    out.push(',');
    out.push_str(escaped_annotation);
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "airglow_cooling_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn start_record_stop_persist_and_export_csv() {
        let dir = temp_dir("basic");
        let mut rec = CoolingRecorder::new(&dir);
        assert!(!rec.is_recording());

        let id = rec.start("=Cinebench R24, 10m").expect("start");
        assert!(rec.is_recording());

        assert!(rec.record_sample_at(
            CoolingSampleInput {
                cpu: Some(68.5),
                gpu: Some(52.0),
                liquid: Some(34.2),
                temp: Some(68.5),
                duty: Some(60.0),
                rpm: Some(1250.0),
                curve: Some(CoolingCurveMeta {
                    name: "balanced".to_string(),
                    source: "max".to_string(),
                    failsafe: 30,
                    points: vec![[40, 30], [88, 100]],
                }),
                channels: vec![CoolingChannelSample {
                    id: "/lpc/nct6701d/0/control/0".to_string(),
                    name: "Front Fans".to_string(),
                    mode: Some("curve".to_string()),
                    rpm: Some(1250.0),
                    target: Some(60.0),
                    duty: Some(60.0),
                }],
            },
            0.0,
            1_700_000_000.0
        ));
        assert!(rec.record_sample_at(
            CoolingSampleInput {
                cpu: Some(72.5),
                gpu: Some(54.0),
                temp: Some(72.5),
                duty: Some(70.0),
                ..CoolingSampleInput::default()
            },
            2.0,
            1_700_000_002.0
        ));

        let finished = rec.stop().expect("stop");
        assert_eq!(finished.samples.len(), 2);
        assert_eq!(finished.ended_reason.as_deref(), Some("stopped"));

        // Reload from disk
        let reloaded = CoolingRecorder::new(&dir);
        assert_eq!(reloaded.sessions().len(), 1);
        let summary = &reloaded.summaries()[0];
        assert_eq!(summary.id, id);
        assert_eq!(summary.sample_count, 2);
        assert_eq!(summary.cpu_mean, Some(70.5));
        assert_eq!(summary.cpu_max, Some(72.5));

        let csv = reloaded.export_csv(&id).expect("csv");
        assert!(csv.starts_with("time_epoch_s,elapsed_s,cpu_c,"));
        assert!(csv.contains("\"'=Cinebench R24, 10m\""));
        assert!(csv.contains("/lpc/nct6701d/0/control/0"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_sample_limit_and_max_sessions() {
        let dir = temp_dir("bounds");
        let mut rec = CoolingRecorder::new(&dir);

        rec.start("long run").unwrap();
        for i in 0..MAX_SAMPLES {
            rec.record_sample_at(
                CoolingSampleInput {
                    cpu: Some(55.0),
                    ..CoolingSampleInput::default()
                },
                (i as f64) * 2.0,
                1_700_000_000.0 + (i as f64) * 2.0,
            );
        }
        assert!(!rec.is_recording());
        assert_eq!(rec.sessions().len(), 1);
        assert_eq!(rec.sessions()[0].samples.len(), MAX_SAMPLES);
        assert_eq!(
            rec.sessions()[0].ended_reason.as_deref(),
            Some("sample_limit")
        );

        for n in 1..MAX_SESSIONS {
            rec.start(format!("run {n}")).unwrap();
            rec.stop().unwrap();
        }
        assert_eq!(rec.sessions().len(), MAX_SESSIONS);
        assert!(rec.start("overflow").is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_interrupted_recording_on_reload() {
        let dir = temp_dir("recover");
        {
            let mut rec = CoolingRecorder::new(&dir);
            rec.start("crashed mid-run").unwrap();
            assert!(rec.is_recording());
        }
        let reloaded = CoolingRecorder::new(&dir);
        assert!(!reloaded.is_recording());
        assert_eq!(reloaded.sessions().len(), 1);
        assert_eq!(
            reloaded.sessions()[0].ended_reason.as_deref(),
            Some("interrupted")
        );
        assert!(reloaded.sessions()[0].recovery_note.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_periodically_persisted_samples_after_crash() {
        let dir = temp_dir("recover_samples");
        {
            let mut rec = CoolingRecorder::new(&dir);
            rec.start("crash mid-session").unwrap();
            for i in 0..PERSIST_EVERY_SAMPLES {
                rec.record_sample_at(
                    CoolingSampleInput {
                        cpu: Some(60.0 + i as f32),
                        duty: Some(50.0),
                        ..CoolingSampleInput::default()
                    },
                    i as f64,
                    1_700_000_000.0 + i as f64,
                );
            }
            // Drop without calling stop() to simulate a crash
        }
        let reloaded = CoolingRecorder::new(&dir);
        assert!(!reloaded.is_recording());
        assert_eq!(reloaded.sessions().len(), 1);
        let recovered = &reloaded.sessions()[0];
        assert_eq!(recovered.ended_reason.as_deref(), Some("interrupted"));
        assert_eq!(recovered.samples.len(), PERSIST_EVERY_SAMPLES);
        assert!(
            recovered
                .recovery_note
                .as_deref()
                .is_some_and(|n| n.contains("saved samples were recovered")),
            "unexpected recovery note: {:?}",
            recovered.recovery_note
        );

        // Also verify time-based checkpoint (elapsed >= PERSIST_INTERVAL_SECS)
        let dir_time = temp_dir("recover_time");
        {
            let mut rec = CoolingRecorder::new(&dir_time);
            rec.start("time checkpoint").unwrap();
            rec.record_sample_at(
                CoolingSampleInput {
                    cpu: Some(55.0),
                    ..CoolingSampleInput::default()
                },
                0.0,
                1_700_000_000.0,
            );
            rec.record_sample_at(
                CoolingSampleInput {
                    cpu: Some(65.0),
                    ..CoolingSampleInput::default()
                },
                PERSIST_INTERVAL_SECS + 1.0,
                1_700_000_016.0,
            );
        }
        let reloaded_time = CoolingRecorder::new(&dir_time);
        assert_eq!(reloaded_time.sessions().len(), 1);
        assert_eq!(reloaded_time.sessions()[0].samples.len(), 2);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir_time);
    }

    fn sample(cpu: f32) -> CoolingSampleInput {
        CoolingSampleInput {
            cpu: Some(cpu),
            ..CoolingSampleInput::default()
        }
    }

    #[test]
    fn background_checkpoint_failures_are_reported_and_cleared_on_recovery() {
        let dir = temp_dir("writer_errors");
        let mut rec = CoolingRecorder::new(&dir);
        rec.start("checkpoint errors").unwrap();
        // A directory where the temporary file goes makes every write fail.
        let blocker = dir.join("cooling-sessions.json.tmp");
        fs::create_dir_all(&blocker).unwrap();
        for i in 0..PERSIST_EVERY_SAMPLES {
            assert!(rec.record_sample_at(sample(50.0), i as f64, 1_700_000_000.0 + i as f64));
        }
        rec.flush_writer();
        let err = rec.save_error().expect("checkpoint failure is reported");
        assert!(err.contains("checkpoint save failed"), "error: {err}");
        assert!(rec.is_recording(), "a failed checkpoint keeps recording");

        fs::remove_dir_all(&blocker).unwrap();
        for i in 0..PERSIST_EVERY_SAMPLES {
            let t = (PERSIST_EVERY_SAMPLES + i) as f64;
            rec.record_sample_at(sample(55.0), t, 1_700_000_000.0 + t);
        }
        rec.flush_writer();
        assert!(rec.save_error().is_none(), "error: {:?}", rec.save_error());

        let finished = rec.stop().unwrap();
        assert_eq!(finished.samples.len(), PERSIST_EVERY_SAMPLES * 2);
        drop(rec);
        let reloaded = CoolingRecorder::new(&dir);
        assert_eq!(reloaded.sessions()[0].samples.len(), PERSIST_EVERY_SAMPLES * 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn queued_checkpoints_coalesce_to_the_latest_snapshot() {
        let dir = temp_dir("writer_coalesce");
        let mut rec = CoolingRecorder::new(&dir);
        rec.start("many checkpoints").unwrap();
        let total = PERSIST_EVERY_SAMPLES * 25;
        for i in 0..total {
            rec.record_sample_at(sample(40.0 + (i % 30) as f32), i as f64, 1_700_000_000.0 + i as f64);
        }
        rec.flush_writer();
        assert!(rec.save_error().is_none());
        // What is on disk is the newest checkpoint, whatever older ones were skipped.
        let raw = fs::read_to_string(dir.join("cooling-sessions.json")).unwrap();
        let file: PersistedCoolingFile = serde_json::from_str(&raw).unwrap();
        assert_eq!(file.active.expect("active recording").samples.len(), total);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fast_csv_float_formatter_matches_display_exactly() {
        let cases = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            48.0,
            55.5,
            47.25,
            33.125,
            -0.001,
            -12.345,
            1_700_000_000.0,
            1_700_000_000.5,
            1_700_000_000.123,
            0.1 + 0.2,
            1e15,
            1e-6,
        ];
        for &val in &cases {
            let mut got = String::new();
            write_opt_f64(&mut got, Some(val));
            assert_eq!(got, format!("{val}"), "mismatch for {val:?}");
        }
        // Exhaustively verify round3 outputs across 0.000..=100.000
        for step in 0..=1000 {
            let val = round3(step as f64 * 0.101);
            let mut got = String::new();
            write_opt_f64(&mut got, Some(val));
            assert_eq!(got, format!("{val}"), "mismatch for round3 value {val:?}");
        }
    }

    #[test]
    fn delete_session_and_start_evicting_oldest_rotate_history_atomically() {
        let dir = temp_dir("evict_and_delete");
        let mut rec = CoolingRecorder::new(&dir);

        let mut ids = Vec::new();
        for n in 0..MAX_SESSIONS {
            let id = rec.start(format!("run {n}")).unwrap();
            rec.record_sample_at(sample(50.0 + n as f32), 0.0, 1_700_000_000.0 + n as f64);
            rec.stop().unwrap();
            ids.push(id);
        }
        assert_eq!(rec.sessions().len(), MAX_SESSIONS);

        // If persist fails, start_evicting_oldest must roll back the eviction cleanly.
        let blocker = dir.join("cooling-sessions.json.tmp");
        fs::create_dir_all(&blocker).unwrap();
        assert!(rec.start_evicting_oldest("blocked").is_err());
        assert_eq!(rec.sessions().len(), MAX_SESSIONS);
        assert_eq!(rec.sessions()[0].id, ids[0]);
        assert!(!rec.is_recording());
        fs::remove_dir_all(&blocker).unwrap();

        // When disk is writable, start_evicting_oldest drops ids[0] and starts a new session.
        let (new_id, evicted_id) = rec.start_evicting_oldest("run 12").unwrap();
        assert_eq!(evicted_id.as_deref(), Some(ids[0].as_str()));
        assert!(rec.is_recording());
        assert_eq!(rec.sessions().len(), MAX_SESSIONS - 1);
        rec.stop().unwrap();
        assert_eq!(rec.sessions().len(), MAX_SESSIONS);
        assert_eq!(rec.sessions()[0].id, ids[1]);
        assert_eq!(rec.sessions().last().unwrap().id, new_id);

        // Deleting a completed session removes it from memory, summary cache, and disk.
        rec.delete_session(&ids[1]).unwrap();
        assert_eq!(rec.sessions().len(), MAX_SESSIONS - 1);
        assert!(rec.get(&ids[1]).is_none());
        assert!(!rec.summaries().iter().any(|s| s.id == ids[1]));

        drop(rec);
        let reloaded = CoolingRecorder::new(&dir);
        assert_eq!(reloaded.sessions().len(), MAX_SESSIONS - 1);
        assert!(reloaded.get(&ids[0]).is_none());
        assert!(reloaded.get(&ids[1]).is_none());
        assert!(reloaded.get(&new_id).is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_status_surfaces_async_save_failure_after_sample_limit() {
        let dir = temp_dir("sample_limit_err");
        let mut rec = CoolingRecorder::new(&dir);
        rec.start("auto-stop error").unwrap();

        // Fill up to MAX_SAMPLES - 1 cleanly.
        for i in 0..(MAX_SAMPLES - 1) {
            assert!(rec.record_sample_at(sample(55.0), i as f64, 1_700_000_000.0 + i as f64));
        }
        rec.flush_writer();
        assert!(rec.poll_status().is_none());

        // Block writes just before the final sample triggers auto-stop (wait = false).
        let blocker = dir.join("cooling-sessions.json.tmp");
        fs::create_dir_all(&blocker).unwrap();
        assert!(rec.record_sample_at(
            sample(56.0),
            (MAX_SAMPLES - 1) as f64,
            1_700_000_000.0 + (MAX_SAMPLES - 1) as f64,
        ));
        assert!(!rec.is_recording());

        // Wait for the background writer thread to finish and verify poll_status surfaces the error.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut surfaced = None;
        while Instant::now() < deadline {
            if let Some(err) = rec.poll_status() {
                surfaced = Some(err.to_string());
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let err = surfaced.expect("poll_status must report async save failure after sample_limit");
        assert!(err.contains("checkpoint save failed"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&blocker);
        let _ = fs::remove_dir_all(&dir);
    }
}
