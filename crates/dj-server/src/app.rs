//! Manual commands, scheduled actions and track preparation. The AI conductor
//! uses the same decoder and installs validated performances under the engine lock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use dj_core::buffer::{PcmBuffer, StemBuffers, TrackBuffers};
use dj_core::decode::{decode_file, resample};
use dj_core::library::{Job, JobStatus, LogLevel, ServerMessage, StemStatus, Track};
use dj_core::output::SharedEngine;
use dj_core::protocol::{Command, CommandResult, DeckId, DeckTrack};
use dj_core::EngineEvent;
use parking_lot::Mutex;
use tokio::sync::{broadcast, Semaphore};

use crate::agent::Agent;
use crate::library::Library;
use crate::stems::{self, StemPaths, StemService};

const STATE_HZ: u64 = 30;
const MAX_JOBS: usize = 50;

/// A track decoded off the engine lock, ready to install.
pub struct Prepared {
    pub info: DeckTrack,
    pub buffers: Arc<TrackBuffers>,
    pub stems: Option<Arc<StemBuffers>>,
}

pub fn deck_track(t: &Track) -> DeckTrack {
    DeckTrack {
        id: t.id.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        duration: t.duration,
        bpm: t.bpm,
        beat_offset: t.beat_offset,
        key: t.key.clone(),
        camelot: t.camelot.clone(),
    }
}

pub struct App {
    pub engine: SharedEngine,
    pub audio: broadcast::Sender<axum::body::Bytes>,
    pub library: Arc<Library>,
    pub stems: Arc<StemService>,
    pub agent: Agent,
    /// Pre-serialized `ServerMessage`s fanned out to every WebSocket client.
    pub tx: broadcast::Sender<Arc<str>>,
    shared: Arc<Shared>,
    /// Guards against a slow load finishing after a newer one on the same deck.
    /// Changed and checked only with the engine locked.
    load_generation: [AtomicU64; 2],
}

/// What all decks on this server have in common, besides the library and stems.
struct Shared {
    jobs: Mutex<Vec<Job>>,
    next_job: AtomicU64,
    analysis_slots: Arc<Semaphore>,
    apps: Mutex<Vec<Weak<App>>>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl App {
    pub fn new(engine: SharedEngine, library: Arc<Library>, stems: Arc<StemService>) -> Arc<Self> {
        let workers = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(1, 4);
        let shared = Arc::new(Shared {
            jobs: Mutex::new(Vec::new()),
            next_job: AtomicU64::new(1),
            analysis_slots: Arc::new(Semaphore::new(workers)),
            apps: Mutex::default(),
        });
        Self::with(engine, library, stems, shared)
    }

    /// Separate decks and AI DJ on the same library.
    pub fn sibling(&self, engine: SharedEngine) -> Arc<Self> {
        Self::with(engine, self.library.clone(), self.stems.clone(), self.shared.clone())
    }

    fn with(engine: SharedEngine, library: Arc<Library>, stems: Arc<StemService>, shared: Arc<Shared>) -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        let app = Arc::new(Self {
            engine,
            // Retain several seconds for clients recovering from network stalls.
            audio: broadcast::channel(256).0,
            library,
            stems,
            agent: Agent::new(tx.clone()),
            tx,
            shared: shared.clone(),
            load_generation: [AtomicU64::new(0), AtomicU64::new(0)],
        });
        let mut apps = shared.apps.lock();
        apps.retain(|a| a.strong_count() > 0);
        apps.push(Arc::downgrade(&app));
        app
    }

    /// Every set of decks on this server, including this one.
    fn all(&self) -> Vec<Arc<App>> {
        self.shared.apps.lock().iter().filter_map(Weak::upgrade).collect()
    }

    // ------------------------------------------------------------ broadcasting

    pub fn send(&self, msg: &ServerMessage) {
        if self.tx.receiver_count() > 0 {
            if let Ok(json) = serde_json::to_string(msg) {
                let _ = self.tx.send(json.into());
            }
        }
    }

    pub fn log(&self, level: LogLevel, message: impl Into<String>) {
        let message = message.into();
        match level {
            LogLevel::Info => tracing::info!("{message}"),
            LogLevel::Warn => tracing::warn!("{message}"),
            LogLevel::Error => tracing::error!("{message}"),
        }
        self.send(&ServerMessage::Log { level, message, ts: now_ms() });
    }

    pub fn push_library(&self) {
        let msg = ServerMessage::Library { tracks: self.library.tracks() };
        self.all().iter().for_each(|a| a.send(&msg));
    }

    pub fn jobs(&self) -> Vec<Job> {
        self.shared.jobs.lock().clone()
    }

    /// Stream engine state and handle engine events.
    pub async fn run_ticker(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_micros(1_000_000 / STATE_HZ));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let capacity = self.engine.lock().sample_rate() as usize * 2;
        let mut spare = Vec::with_capacity(capacity);
        loop {
            tick.tick().await;
            let listening = self.audio.receiver_count() > 0;
            let next = listening.then(|| std::mem::take(&mut spare));
            let (state, events, frames) = {
                let mut e = self.engine.lock();
                (e.snapshot(), e.drain_events(), e.swap_monitor(next))
            };
            if let Some(mut buf) = frames {
                if listening && !buf.is_empty() {
                    let mut packet = Vec::with_capacity(4 + buf.len() * 4);
                    packet.extend_from_slice(&state.sample_rate.to_le_bytes());
                    for sample in buf.iter().flatten() {
                        packet.extend_from_slice(&((sample * 32767.0) as i16).to_le_bytes());
                    }
                    let _ = self.audio.send(packet.into());
                }
                buf.clear();
                spare = buf;
            } else if listening {
                spare = Vec::with_capacity(capacity);
            }
            self.send(&ServerMessage::State { state });
            for ev in events {
                match ev {
                    EngineEvent::Log(m) => self.log(LogLevel::Info, m),
                    EngineEvent::Deferred(cmd) => {
                        let r = self.execute(cmd);
                        if let Some(e) = r.error {
                            self.log(LogLevel::Warn, e);
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ commands

    /// Execute any command. Must be called from within the tokio runtime.
    /// The AI DJ doesn't come through here, so this also tells it that someone else is at the decks.
    pub fn execute(self: &Arc<Self>, cmd: Command) -> CommandResult {
        self.agent.manual(&cmd);
        match cmd {
            Command::Load { deck, track_id } => match self.start_load(deck, track_id) {
                Ok(()) => CommandResult::ok(),
                Err(e) => CommandResult::err(e.to_string()),
            },
            other => self.engine.lock().apply(other),
        }
    }

    fn start_load(self: &Arc<Self>, deck: DeckId, track_id: String) -> Result<()> {
        self.library.get(&track_id).with_context(|| format!("unknown track '{track_id}'"))?;
        let generation = {
            let mut e = self.engine.lock();
            if e.deck(deck).playing {
                anyhow::bail!("deck {deck:?} is playing; pause it before loading a new track");
            }
            e.set_loading(deck, true);
            self.claim_deck(deck)
        };
        let app = self.clone();
        tokio::task::spawn_blocking(move || {
            let result = app.load_blocking(deck, &track_id, generation);
            {
                let mut e = app.engine.lock();
                if app.load_generation(deck) != generation {
                    return;
                }
                e.set_loading(deck, false);
            }
            if let Err(e) = result {
                app.log(LogLevel::Error, format!("Loading failed: {e:#}"));
            }
        });
        Ok(())
    }

    pub fn load_generation(&self, deck: DeckId) -> u64 {
        self.load_generation[deck.index()].load(Ordering::SeqCst)
    }

    /// Make every load still running for this deck stale. Call with the engine locked.
    pub fn claim_deck(&self, deck: DeckId) -> u64 {
        self.load_generation[deck.index()].fetch_add(1, Ordering::SeqCst) + 1
    }

    fn decode_main(&self, track_id: &str) -> Result<(DeckTrack, Arc<TrackBuffers>)> {
        let mut track = self.library.get(track_id).context("unknown track")?;
        if !track.analyzed {
            track = self.library.analyze_blocking(track_id)?;
            self.push_library();
        }
        let path = self.library.path(track_id).context("missing file")?;
        let sr = self.engine.lock().sample_rate();
        Ok((deck_track(&track), Arc::new(TrackBuffers { sample_rate: sr, main: decode_pcm(&path, sr)? })))
    }

    fn decode_existing_stems(&self, track_id: &str) -> Result<Option<Arc<StemBuffers>>> {
        let Some(paths) = stems::existing_stems(&self.library.stems_dir(), track_id) else { return Ok(None) };
        let sr = self.engine.lock().sample_rate();
        Ok(Some(Arc::new(decode_stems(&paths, sr)?)))
    }

    /// Decode a track and its stems without touching a deck.
    pub fn prepare_blocking(&self, track_id: &str) -> Result<Prepared> {
        let (info, buffers) = self.decode_main(track_id)?;
        Ok(Prepared { info, buffers, stems: self.decode_existing_stems(track_id)? })
    }

    fn load_blocking(self: &Arc<Self>, deck: DeckId, track_id: &str, generation: u64) -> Result<()> {
        let (info, buffers) = self.decode_main(track_id)?;
        let title = info.title.clone();
        let old = {
            let mut e = self.engine.lock();
            if self.load_generation(deck) != generation {
                return Ok(());
            }
            if e.deck(deck).playing {
                anyhow::bail!("deck {deck:?} started playing while loading");
            }
            e.install_track(deck, info, buffers, None)
        };
        drop(old); // free big buffers outside the audio lock
        self.log(LogLevel::Info, format!("Loaded \"{title}\" on deck {deck:?}"));

        if let Some(stems) = self.decode_existing_stems(track_id)? {
            self.engine.lock().install_stems(deck, track_id, stems);
        }
        Ok(())
    }

    // ------------------------------------------------------------ analysis

    pub fn rescan(self: &Arc<Self>) -> Result<()> {
        let pending = self.library.scan()?;
        self.push_library();
        for id in pending {
            let app = self.clone();
            tokio::spawn(async move {
                let Ok(_permit) = app.shared.analysis_slots.clone().acquire_owned().await else { return };
                let worker = app.clone();
                let tid = id.clone();
                let res = tokio::task::spawn_blocking(move || worker.library.analyze_blocking(&tid)).await;
                match res {
                    Ok(Ok(t)) => app.log(LogLevel::Info, format!("Analyzed \"{}\": {:.2} BPM", t.title, t.bpm)),
                    Ok(Err(e)) => {
                        app.library.mark_failed(&id, &format!("{e:#}"));
                        app.log(LogLevel::Error, format!("Analysis of {id} failed: {e:#}"));
                    }
                    Err(e) => app.log(LogLevel::Error, format!("Analysis of {id} crashed: {e}")),
                }
                app.push_library();
            });
        }
        Ok(())
    }

    // ------------------------------------------------------------ stem jobs

    fn update_job(&self, id: u64, f: impl FnOnce(&mut Job)) {
        let jobs = {
            let mut jobs = self.shared.jobs.lock();
            if let Some(j) = jobs.iter_mut().find(|j| j.id == id) {
                f(j);
                j.updated_at = now_ms();
            }
            jobs.clone()
        };
        let msg = ServerMessage::Jobs { jobs };
        self.all().iter().for_each(|a| a.send(&msg));
    }

    fn set_stem_status(&self, track_id: &str, status: StemStatus) {
        self.library.set_stem_status(track_id, status);
        self.push_library();
    }

    pub fn start_stems(self: &Arc<Self>, track_id: &str) -> Result<Job> {
        let track = self.library.get(track_id).context("unknown track")?;
        let input = self.library.path(track_id).context("missing file")?;
        let job = {
            let mut jobs = self.shared.jobs.lock();
            let active = |j: &&Job| {
                j.track_id == track_id && matches!(j.status, JobStatus::Queued | JobStatus::Running)
            };
            if let Some(j) = jobs.iter().find(active) {
                return Ok(j.clone());
            }
            let now = now_ms();
            let job = Job {
                id: self.shared.next_job.fetch_add(1, Ordering::SeqCst),
                track_id: track_id.to_string(),
                kind: "stems".into(),
                status: JobStatus::Queued,
                stage: "Waiting".into(),
                progress: 0.0,
                error: None,
                created_at: now,
                updated_at: now,
            };
            jobs.push(job.clone());
            if jobs.len() > MAX_JOBS {
                if let Some(i) = jobs.iter().position(|j| matches!(j.status, JobStatus::Done | JobStatus::Failed)) {
                    jobs.remove(i);
                }
            }
            job
        };
        self.update_job(job.id, |_| {});
        self.set_stem_status(track_id, StemStatus::Queued);

        let app = self.clone();
        let (job_id, tid) = (job.id, track_id.to_string());
        tokio::spawn(async move {
            let reporter = app.clone();
            let rid = tid.clone();
            let progress = Arc::new(move |stage: String, fraction: f32| {
                // Still waiting behind another track: keep the job "queued".
                let queued = fraction <= 0.0 && stage.starts_with("Waiting");
                if !queued && reporter.library.get(&rid).map(|t| t.stems) != Some(StemStatus::Running) {
                    reporter.set_stem_status(&rid, StemStatus::Running);
                }
                reporter.update_job(job_id, |j| {
                    j.status = if queued { JobStatus::Queued } else { JobStatus::Running };
                    j.stage = stage;
                    j.progress = fraction.clamp(0.0, 1.0);
                });
            });
            match app.stems.separate(&tid, &input, progress).await {
                Ok(paths) => {
                    app.update_job(job_id, |j| {
                        j.status = JobStatus::Done;
                        j.stage = "Done".into();
                        j.progress = 1.0;
                    });
                    app.set_stem_status(&tid, StemStatus::Ready);
                    app.log(LogLevel::Info, format!("Stems ready for \"{}\"", track.title));
                    for app in app.all() {
                        app.attach_stems(&tid, &paths).await;
                    }
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    app.update_job(job_id, |j| {
                        j.status = JobStatus::Failed;
                        j.error = Some(msg.clone());
                    });
                    app.set_stem_status(&tid, StemStatus::Failed);
                    app.log(LogLevel::Error, format!("Stem separation failed: {msg}"));
                }
            }
        });
        Ok(job)
    }

    /// Hot-swap freshly separated stems into any deck that already has the track loaded.
    async fn attach_stems(self: &Arc<Self>, track_id: &str, paths: &StemPaths) {
        let loaded: Vec<DeckId> = {
            let e = self.engine.lock();
            DeckId::ALL.into_iter().filter(|d| e.loaded_track_id(*d) == Some(track_id)).collect()
        };
        if loaded.is_empty() {
            return;
        }
        let (app, track_id, paths) = (self.clone(), track_id.to_string(), paths.clone());
        let _ = tokio::task::spawn_blocking(move || {
            let sr = app.engine.lock().sample_rate();
            match decode_stems(&paths, sr) {
                Ok(stems) => {
                    let stems = Arc::new(stems);
                    for d in loaded {
                        app.engine.lock().install_stems(d, &track_id, stems.clone());
                    }
                }
                Err(e) => app.log(LogLevel::Error, format!("Could not load stems: {e:#}")),
            }
        })
        .await;
    }
}

fn decode_pcm(path: &std::path::Path, sr: u32) -> Result<PcmBuffer> {
    Ok(PcmBuffer::from_decoded(&resample(decode_file(path)?, sr)?))
}

/// The separation script turns all stems down equally if one would clip. Undo that:
/// the engine mixes in floating point and has the headroom.
fn stem_gain(paths: &StemPaths) -> f32 {
    std::fs::read(paths.vocals.with_file_name("stems.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("gain")?.as_f64())
        .filter(|g| (0.05..=1.0).contains(g))
        .map_or(1.0, |g| 1.0 / g as f32)
}

/// Decode the three stems in parallel.
fn decode_stems(paths: &StemPaths, sr: u32) -> Result<StemBuffers> {
    std::thread::scope(|s| {
        let v = s.spawn(|| decode_pcm(&paths.vocals, sr));
        let d = s.spawn(|| decode_pcm(&paths.drums, sr));
        let i = s.spawn(|| decode_pcm(&paths.inst, sr));
        let join = |h: std::thread::ScopedJoinHandle<'_, Result<PcmBuffer>>| {
            h.join().map_err(|_| anyhow::anyhow!("stem decoder panicked"))?
        };
        Ok(StemBuffers { stems: [join(v)?, join(d)?, join(i)?], gain: stem_gain(paths) })
    })
}
