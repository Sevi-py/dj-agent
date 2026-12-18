//! Library-level types shared by the server and clients.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::protocol::{CommandResult, EngineState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StemStatus {
    #[default]
    None,
    Queued,
    Running,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    pub file_name: String,
    pub duration: f64,
    pub bpm: f64,
    /// Seconds of the first downbeat.
    pub beat_offset: f64,
    /// Musical key, e.g. "A minor".
    pub key: Option<String>,
    /// Camelot notation, e.g. "8A".
    pub camelot: Option<String>,
    /// Rough loudness/energy 0..1 (useful for set planning).
    pub energy: f32,
    pub analyzed: bool,
    pub analysis_error: Option<String>,
    pub stems: StemStatus,
}

/// Waveform summary for drawing. Each array has one value (0..255) per point.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Waveform {
    pub points_per_second: f32,
    pub peak: Vec<u8>,
    pub low: Vec<u8>,
    pub mid: Vec<u8>,
    pub high: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Job {
    pub id: u64,
    pub track_id: String,
    pub kind: String,
    pub status: JobStatus,
    /// Human readable current step, e.g. "Uploading to Colab".
    pub stage: String,
    /// 0..1, approximate.
    pub progress: f32,
    pub error: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StemBackendInfo {
    pub colab_installed: bool,
    pub colab_version: Option<String>,
    /// Name of the Colab session used for separation, if one is running.
    pub session: Option<String>,
    pub gpu: String,
    pub vocal_model: String,
    pub drum_model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Messages pushed from server to clients over the WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    State { state: EngineState },
    Library { tracks: Vec<Track> },
    Jobs { jobs: Vec<Job> },
    Log { level: LogLevel, message: String, ts: u64 },
    Ack { id: String, result: CommandResult },
}

/// Messages sent from clients to the server over the WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Command {
        #[serde(default)]
        id: Option<String>,
        command: crate::protocol::Command,
    },
}
