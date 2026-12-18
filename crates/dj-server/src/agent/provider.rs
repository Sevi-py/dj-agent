//! Only a transition request can carry music. Keep audio out of the conversation,
//! including tool results, so it is never replayed to the conductor or the UI.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::app::App;

#[path = "transport.rs"]
mod transport;
pub use transport::{configured, moderate, Empty};

const MAX_SECONDS: f64 = 600.;
const MAX_BYTES: usize = 5_000_000;

pub async fn complete(
    app: &Arc<App>,
    messages: &[Value],
    tools: &[Value],
    audio_ids: &[String],
    on_delta: impl FnMut(&str) + Send,
) -> Result<Value> {
    let mut request = messages.to_vec();
    if !audio_ids.is_empty() {
        ensure!(
            tools
                .iter()
                .any(|t| t["function"]["name"] == "submit_transition")
                && tools.iter().all(|t| matches!(
                    t["function"]["name"].as_str(),
                    Some("submit_transition" | "preview_alignment" | "check_timing")
                )),
            "Audio is only available to the transition planner."
        );
        ensure!(
            audio_ids.len() == 2 && audio_ids[0] != audio_ids[1],
            "Expected two distinct songs"
        );
        let mut ids = audio_ids.to_vec();
        for deck in app.engine.lock().peek().decks {
            if let Some(track) = deck.track.filter(|_| deck.playing) {
                if !ids.contains(&track.id) {
                    ids.push(track.id);
                }
            }
        }
        let mut content = Vec::new();
        for id in ids {
            let path = app.library.path(&id).context("Missing planner audio")?;
            let track = app.library.get(&id).context("Missing planner track")?;
            ensure!(
                track.analyzed
                    && track.duration > 0.
                    && track.duration <= MAX_SECONDS
                    && track.bpm > 0.,
                "Planning needs an analyzed song of at most 10 minutes"
            );
            let role = if id == audio_ids[0] {
                "outgoing"
            } else if id == audio_ids[1] {
                "incoming"
            } else {
                "currently playing, reference only"
            };
            content.push(json!({"type":"text","text":format!("Full recording ({role}), track_id={id}. File clock starts at 0 seconds.")}));
            let data = encode(&path).await?;
            content.push(json!({"type":"input_audio","input_audio":{"data":data,"format":"mp3"}}));
        }
        request.push(json!({"role":"user","content":content}));
    }
    transport::complete(request, tools, on_delta).await
}

// Preserve the full arrangement and its time origin. Fixed bitrate bounds the
// request even for lossless sources. Reject oversize inputs instead of clipping.
async fn encode(path: &Path) -> Result<String> {
    let mut cmd = Command::new("ffmpeg");
    cmd.kill_on_drop(true)
        .env_remove("OPENROUTER_API_KEY")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-ac",
            "1",
            "-ar",
            "24000",
            "-codec:a",
            "libmp3lame",
            "-b:a",
            "64k",
            "-fs",
            "5100000",
            "-f",
            "mp3",
            "pipe:1",
        ]);
    let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .context("Audio conversion timed out")?
        .context("Install ffmpeg with libmp3lame for transition audio")?;
    ensure!(
        out.status.success() && !out.stdout.is_empty(),
        "Could not encode transition audio"
    );
    ensure!(
        out.stdout.len() <= MAX_BYTES,
        "Transition audio is too large"
    );
    Ok(STANDARD.encode(out.stdout))
}
