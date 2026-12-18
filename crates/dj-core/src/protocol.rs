//! The public control surface of the DJ engine.
//!
//! Every action a human (via the UI) or an AI agent (via tool calls) can take is a
//! [`Command`]. Every observable fact about the engine is in [`EngineState`].
//! Both are plain serde types so they can travel over HTTP/WebSocket and their
//! JSON schema (see `GET /api/schema`) can be handed to an LLM as tool definitions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const HOT_CUE_SLOTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DeckId {
    A,
    B,
}

impl DeckId {
    pub const ALL: [DeckId; 2] = [DeckId::A, DeckId::B];

    pub fn index(self) -> usize {
        match self {
            DeckId::A => 0,
            DeckId::B => 1,
        }
    }

    pub fn other(self) -> DeckId {
        match self {
            DeckId::A => DeckId::B,
            DeckId::B => DeckId::A,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Stem {
    Vocals,
    Drums,
    Inst,
}

/// A continuously variable engine parameter. Used by `set_param` and `ramp`.
///
/// Ranges:
/// - `volume`: channel fader, 0..1
/// - `trim`: input gain in dB, -24..+12
/// - `eq_low` / `eq_mid` / `eq_high`: dB, -40 (kill) .. +6
/// - `filter`: -1 (full low-pass) .. 0 (off) .. +1 (full high-pass)
/// - `stem_vocals` / `stem_drums` / `stem_inst`: stem level, 0..1
///   (the original file plays while all three are at 1; any lower level blends over to the stems)
/// - `echo_wet`: beat-synced echo send, 0..1
/// - `echo_feedback`: 0..0.95
/// - `tempo`: pitch fader in percent, -50..+50
/// - `crossfader`: -1 (deck A) .. +1 (deck B)
/// - `master_volume`: 0..1.5
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Param {
    Volume { deck: DeckId },
    Trim { deck: DeckId },
    EqLow { deck: DeckId },
    EqMid { deck: DeckId },
    EqHigh { deck: DeckId },
    Filter { deck: DeckId },
    StemVocals { deck: DeckId },
    StemDrums { deck: DeckId },
    StemInst { deck: DeckId },
    EchoWet { deck: DeckId },
    EchoFeedback { deck: DeckId },
    Tempo { deck: DeckId },
    Crossfader,
    MasterVolume,
}

impl Param {
    pub fn range(&self) -> (f32, f32) {
        match self {
            Param::Volume { .. } => (0.0, 1.0),
            Param::Trim { .. } => (-24.0, 12.0),
            Param::EqLow { .. } | Param::EqMid { .. } | Param::EqHigh { .. } => (-40.0, 6.0),
            Param::Filter { .. } => (-1.0, 1.0),
            Param::StemVocals { .. } | Param::StemDrums { .. } | Param::StemInst { .. } => (0.0, 1.0),
            Param::EchoWet { .. } => (0.0, 1.0),
            Param::EchoFeedback { .. } => (0.0, 0.95),
            Param::Tempo { .. } => (-50.0, 50.0),
            Param::Crossfader => (-1.0, 1.0),
            Param::MasterVolume => (0.0, 1.5),
        }
    }

    pub fn deck(&self) -> Option<DeckId> {
        match *self {
            Param::Volume { deck }
            | Param::Trim { deck }
            | Param::EqLow { deck }
            | Param::EqMid { deck }
            | Param::EqHigh { deck }
            | Param::Filter { deck }
            | Param::StemVocals { deck }
            | Param::StemDrums { deck }
            | Param::StemInst { deck }
            | Param::EchoWet { deck }
            | Param::EchoFeedback { deck }
            | Param::Tempo { deck } => Some(deck),
            Param::Crossfader | Param::MasterVolume => None,
        }
    }

    pub fn stem(stem: Stem, deck: DeckId) -> Param {
        match stem {
            Stem::Vocals => Param::StemVocals { deck },
            Stem::Drums => Param::StemDrums { deck },
            Stem::Inst => Param::StemInst { deck },
        }
    }
}

/// A span of time, either musical (beats of the reference deck) or absolute.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "unit", rename_all = "snake_case")]
pub enum Duration {
    /// Beats at the tempo of `deck` (or the master deck when omitted).
    Beats {
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deck: Option<DeckId>,
    },
    Seconds {
        value: f64,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Linear,
    /// Smooth S-curve (ease in/out).
    Smooth,
    /// Slow start, fast end. Good for fading things in.
    EaseIn,
    /// Fast start, slow end. Good for fading things out.
    EaseOut,
}

/// When a scheduled command fires.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Trigger {
    /// When `deck` reaches absolute beat number `beat` of its beatgrid (beat 0 = first downbeat).
    DeckBeat { deck: DeckId, beat: f64 },
    /// On the next multiple of `every` beats of `deck` (e.g. every=16 → next phrase boundary).
    NextBeatMultiple { deck: DeckId, every: f64 },
    /// After a delay from now.
    After { delay: Duration },
}

/// Every action the engine supports. Serialized as `{ "type": "<snake_case>", ...fields }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Mix the playing deck into the cued deck, on the next bar or near the end.
    AutoMix { outro: bool },
    CancelMix,
    /// Load a library track onto a deck (stops the deck).
    Load { deck: DeckId, track_id: String },
    /// Unload the deck.
    Eject { deck: DeckId },
    Play { deck: DeckId },
    Pause { deck: DeckId },
    TogglePlay { deck: DeckId },
    /// CDJ-style cue: while playing, jump back to the cue point and pause.
    /// While paused, set the cue point at the current position (quantized if enabled).
    Cue { deck: DeckId },
    /// Set the cue point explicitly (seconds). Omit `position` to use the playhead.
    SetCue {
        deck: DeckId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<f64>,
    },
    /// Jump to an absolute position in seconds.
    Seek { deck: DeckId, position: f64 },
    /// Jump to an absolute beat number on the deck's beatgrid.
    SeekBeat { deck: DeckId, beat: f64 },
    /// Jump forward/backward by a number of beats, keeping phase.
    BeatJump { deck: DeckId, beats: f64 },
    /// Move the playhead by `seconds` (jog wheel). While playing this is a smooth
    /// pitch-bend nudge, while paused it is a direct scrub.
    Jog { deck: DeckId, seconds: f64 },
    /// Enable/disable key lock (master tempo): tempo changes don't change pitch.
    SetKeylock { deck: DeckId, enabled: bool },
    /// One-shot: match tempo and beat phase to the other (master) deck.
    Sync { deck: DeckId },
    /// Keep tempo and phase locked to the master deck continuously.
    SetSyncLock { deck: DeckId, enabled: bool },
    /// Make this deck the tempo master.
    SetMaster { deck: DeckId },
    /// Auto-loop `beats` beats starting at the current (quantized) beat.
    SetLoop { deck: DeckId, beats: f64 },
    LoopIn { deck: DeckId },
    LoopOut { deck: DeckId },
    /// Exit the active loop (keeps it stored so `reloop` can re-enable it).
    ExitLoop { deck: DeckId },
    Reloop { deck: DeckId },
    /// Multiply the loop length (0.5 = halve, 2 = double).
    ResizeLoop { deck: DeckId, factor: f64 },
    /// Store a hot cue in `slot` (0..7). Omit `position` to use the playhead.
    SetHotCue {
        deck: DeckId,
        slot: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        position: Option<f64>,
    },
    /// Jump to a hot cue (and start playing if paused).
    TriggerHotCue { deck: DeckId, slot: usize },
    ClearHotCue { deck: DeckId, slot: usize },
    /// Configure the beat-synced echo of a deck. `beats` is the delay time.
    SetEcho { deck: DeckId, beats: f64 },
    /// Set a continuous parameter immediately (cancels any ramp on it).
    SetParam { param: Param, value: f32 },
    /// Glide a parameter to `to` over `duration` (e.g. a 16-beat crossfade).
    Ramp {
        param: Param,
        to: f32,
        duration: Duration,
        #[serde(default)]
        curve: Curve,
    },
    /// Cancel ramps. Omit `param` to cancel all.
    CancelRamps {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        param: Option<Param>,
    },
    /// Put a channel back to neutral: volume 1, trim/EQ/filter 0, all stems 1, echo off
    /// (feedback 0.55, 3/4 beat) and cancel ramps on those. Doesn't touch playback,
    /// tempo, sync, loops, cues, keylock or the crossfader.
    ResetChannel { deck: DeckId },
    /// Toggle a stem on/off (shortcut for setting its level to 0 or 1).
    ToggleStem { deck: DeckId, stem: Stem },
    /// Snap cue/loop/hot-cue actions to the beatgrid.
    SetQuantize { enabled: bool },
    /// Run `command` later at a musically meaningful moment.
    Schedule {
        trigger: Trigger,
        command: Box<Command>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Remove a scheduled command by id, or all of them when `id` is omitted.
    Unschedule {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Default)]
pub struct EngineState {
    pub mix: Option<MixInfo>,
    /// Monotonic engine clock in seconds (audio frames rendered / sample rate).
    pub clock: f64,
    pub sample_rate: u32,
    pub decks: Vec<DeckState>,
    pub crossfader: f32,
    pub master_volume: f32,
    /// Peak level of the master bus since last snapshot, per channel (1.0 = 0 dBFS).
    pub master_level: [f32; 2],
    pub master_deck: Option<DeckId>,
    pub quantize: bool,
    pub ramps: Vec<RampInfo>,
    pub scheduled: Vec<ScheduledInfo>,
    /// False when no audio output device could be opened.
    pub audio_ok: bool,
    pub audio_device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DeckTrack {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub duration: f64,
    /// Original track BPM from analysis.
    pub bpm: f64,
    /// Time in seconds of the first downbeat of the beatgrid.
    pub beat_offset: f64,
    pub key: Option<String>,
    pub camelot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LoopState {
    pub start: f64,
    pub end: f64,
    /// Length in beats when known.
    pub beats: Option<f64>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EqState {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StemLevels {
    pub vocals: f32,
    pub drums: f32,
    pub inst: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EchoState {
    pub wet: f32,
    pub feedback: f32,
    pub beats: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DeckState {
    pub id: DeckId,
    pub track: Option<DeckTrack>,
    /// True while a track (or its stems) is being decoded.
    pub loading: bool,
    pub playing: bool,
    /// Playhead in seconds.
    pub position: f64,
    pub duration: f64,
    /// Pitch fader in percent.
    pub tempo: f32,
    /// Current effective playback rate (1.0 = original speed), including nudges.
    pub rate: f64,
    /// Current effective BPM (track BPM * rate).
    pub bpm: f64,
    /// Position within the current beat, 0..1.
    pub beat_phase: f64,
    /// Absolute beat number at the playhead (fractional).
    pub beat: f64,
    pub keylock: bool,
    pub sync_lock: bool,
    pub cue_point: f64,
    pub hot_cues: Vec<Option<f64>>,
    pub loop_state: Option<LoopState>,
    pub volume: f32,
    pub trim: f32,
    pub eq: EqState,
    pub filter: f32,
    pub stems_loaded: bool,
    pub stems: StemLevels,
    pub echo: EchoState,
    /// Post-fader peak level since last snapshot, per channel.
    pub level: [f32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RampInfo {
    pub param: Param,
    pub from: f32,
    pub to: f32,
    /// 0..1
    pub progress: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScheduledInfo {
    pub id: u64,
    pub label: Option<String>,
    pub trigger: Trigger,
    pub command: Command,
}

/// Result of applying a command.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommandResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Set for `schedule`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_id: Option<u64>,
}

impl CommandResult {
    pub fn ok() -> Self {
        Self { ok: true, error: None, scheduled_id: None }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(msg.into()), scheduled_id: None }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MixStyle {
    BeatTrade,
    BassSwap,
    VocalRelay,
    EchoDrop,
    TempoBlend,
    TempoBridge,
    FilterSweep,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub struct MixInfo {
    pub from: DeckId,
    pub style: MixStyle,
    pub beats: f64,
    pub starts_in: f64,
    pub cue_seconds: f64,
    pub progress: f32,
}
