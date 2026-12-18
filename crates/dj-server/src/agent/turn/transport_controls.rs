//! Simple skips the user asks for while a song plays. Anything that mixes is the specialist's job.
//!
//! `Engine::seek_guarded` has the last word, so an armed transition is never moved, crossed or
//! cancelled here. The caller only offers these tools while it answers a user message.

use std::sync::Arc;

use dj_core::protocol::DeckId;
use dj_core::Engine;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{parse, tool};
use crate::agent::{Inner, Planned};
use crate::app::App;

const DEFAULT_SECONDS_BEFORE: f64 = 5.0;
const SECONDS_BEFORE: std::ops::RangeInclusive<f64> = 1.0..=300.0;

/// A skip that waits for the next approved transition.
#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct Skip {
    /// Listening time left before the transition starts.
    pub(crate) seconds_before: f64,
    /// Skip before every transition, not just the next one.
    pub(crate) repeat: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SeekSong {
    /// Absolute position in seconds of the song. Give this or by_seconds.
    #[serde(default)]
    to_seconds: Option<f64>,
    /// Move by this many seconds of the song, negative to go back.
    #[serde(default)]
    by_seconds: Option<f64>,
    /// Leave it out for the playing deck.
    #[serde(default)]
    deck: Option<DeckId>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SkipToTransition {
    /// Seconds to hear before the transition starts, 1 to 300. Defaults to 5.
    #[serde(default)]
    seconds_before: Option<f64>,
    /// true: do this before every transition from now on. Defaults to false, just once.
    #[serde(default)]
    repeat: bool,
    /// true: forget the waiting or repeating skip. Moves nothing.
    #[serde(default)]
    off: bool,
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        tool::<SeekSong>(
            "seek_song",
            "Skip within a song, only when the user asks. Keeps an armed transition and can't pass its start.",
        ),
        tool::<SkipToTransition>(
            "skip_to_transition",
            "Skip ahead to shortly before the armed transition, only when the user asks. Without an armed one it waits for the next approval. Never goes back.",
        ),
    ]
}

pub(super) fn call(app: &Arc<App>, epoch: u64, name: &str, args: &str) -> Result<Value, String> {
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    if *app.agent.epoch.borrow() != epoch {
        return Err("this request was interrupted".into());
    }
    match name {
        "seek_song" => seek(&mut engine, &i, parse(args)?),
        "skip_to_transition" => skip(&mut engine, &mut i, parse(args)?),
        _ => Err("unknown transport tool".into()),
    }
}

/// Run the waiting skip for the transition that was just armed, unless it is held. `None` if there
/// is none. A one-time skip is used up even if it fails. The result says why.
pub(super) fn after_approval(engine: &mut Engine, i: &mut Inner) -> Option<Value> {
    let wanted = i.skip?;
    let p = i.queue.first().filter(|p| p.armed)?;
    if i.held == Some(p.id) && i.queue.len() < 2 {
        let d = engine.deck(p.from);
        let starts_in = (p.plan.start_beat - d.beat()) * 60.0 / d.effective_bpm().max(1.0);
        return Some(json!({
            "skipped": false,
            "held": format!(
                "no skip until the next plan is ready or this turn ends. The mix still starts by itself in {starts_in:.0} s"
            ),
        }));
    }
    let mut done = skip_to(engine, p, wanted.seconds_before).unwrap_or_else(failed);
    done["repeat"] = json!(wanted.repeat);
    if !wanted.repeat {
        i.skip = None;
    }
    Some(done)
}

/// Run a skip that was held for the plan after it. If the mix began on its own there's nothing left
/// to skip, and a one-time request stays for the next.
pub(super) fn release(engine: &mut Engine, i: &mut Inner) -> Option<Value> {
    let id = i.held.take()?;
    let p = i.queue.first().filter(|p| p.id == id && p.armed)?;
    if !engine.performance_active() || p.started(engine) {
        return None;
    }
    after_approval(engine, i)
}

fn seek(engine: &mut Engine, i: &Inner, a: SeekSong) -> Result<Value, String> {
    let deck = match a.deck {
        Some(deck) => deck,
        None => playing(engine, i)?,
    };
    let track = engine.loaded_track_id(deck).ok_or_else(|| format!("deck {deck:?} has no song"))?.to_string();
    let d = engine.deck(deck);
    let now = d.secs(d.pos);
    let to = match (a.to_seconds, a.by_seconds) {
        (Some(to), None) => to,
        // Going back too far means the top of the song.
        (None, Some(by)) if by < 0.0 => (now + by).max(0.0),
        (None, Some(by)) => now + by,
        _ => return Err("give either to_seconds or by_seconds".into()),
    };
    let planned = i.queue.first().filter(|p| p.from == deck && p.source_id == track);
    let start = planned.map(|p| d.secs(d.frames_at_beat(p.plan.start_beat)));
    // The engine doesn't know about proposals.
    if let (Some(p), Some(start)) = (planned.filter(|p| !p.armed), start) {
        if now < start && to >= start {
            return Err(format!(
                "proposal {} starts at {start:.1} s; stay before that or discard it first",
                p.id
            ));
        }
    }
    let rate = d.base_rate();
    engine.seek_guarded(deck, &track, to)?;
    let mut done = json!({ "deck": deck, "from_seconds": tenths(now), "to_seconds": tenths(to) });
    if let Some(start) = start.filter(|s| *s > to) {
        done["transition_in_seconds"] = json!(tenths((start - to) / rate));
    }
    Ok(done)
}

/// The deck an unspecific request means.
fn playing(engine: &Engine, i: &Inner) -> Result<DeckId, String> {
    if let Some(p) = i.queue.first().filter(|p| p.armed && engine.performance_active()) {
        return Ok(p.from);
    }
    let mut decks = DeckId::ALL.into_iter().filter(|d| engine.deck(*d).playing);
    match (decks.next(), decks.next()) {
        (Some(d), None) => Ok(d),
        (None, _) => Err("no song is playing; name the deck".into()),
        _ => Err("both decks are playing; name the deck".into()),
    }
}

fn skip(engine: &mut Engine, i: &mut Inner, a: SkipToTransition) -> Result<Value, String> {
    // A direct request beats a hold.
    i.held = None;
    if a.off {
        return Ok(json!({ "off": true, "was_set": i.skip.take().is_some() }));
    }
    let seconds_before = a.seconds_before.unwrap_or(DEFAULT_SECONDS_BEFORE);
    if !SECONDS_BEFORE.contains(&seconds_before) {
        return Err(format!("seconds_before must be {} to {}", SECONDS_BEFORE.start(), SECONDS_BEFORE.end()));
    }
    let wanted = Skip { seconds_before, repeat: a.repeat };
    // Once it runs, the request is about the transition after it.
    let armed = i.queue.first().filter(|p| p.armed && engine.performance_active() && !p.started(engine));
    let Some(p) = armed else {
        if let Some(set) = i.skip.filter(|s| s.repeat && !a.repeat) {
            return Err(format!(
                "already set to skip to {} s before every transition; use repeat to change it or off to stop it",
                set.seconds_before
            ));
        }
        i.skip = Some(wanted);
        return Ok(json!({ "waiting_for_approval": true, "seconds_before": seconds_before, "repeat": a.repeat }));
    };
    let done = skip_to(engine, p, seconds_before);
    if !a.repeat {
        return done;
    }
    // Keep the setting even if this one can't be skipped to.
    i.skip = Some(wanted);
    let mut done = done.unwrap_or_else(failed);
    done["repeat"] = json!(true);
    Ok(done)
}

/// Jump ahead on the outgoing deck of an armed transition, or stay if it is that close already.
fn skip_to(engine: &mut Engine, p: &Planned, seconds_before: f64) -> Result<Value, String> {
    let d = engine.deck(p.from);
    // Song seconds per second of listening.
    let rate = d.base_rate();
    let now = d.secs(d.pos);
    let start = d.secs(d.frames_at_beat(p.plan.start_beat));
    let to = start - seconds_before * rate;
    if to <= now {
        return Ok(json!({
            "skipped": false,
            "reason": "already that close",
            "transition_in_seconds": tenths((start - now) / rate),
        }));
    }
    engine.seek_guarded(p.from, &p.source_id, to)?;
    Ok(json!({ "skipped": true, "to_seconds": tenths(to), "transition_in_seconds": tenths(seconds_before) }))
}

fn failed(why: String) -> Value {
    json!({ "skipped": false, "reason": why })
}

fn tenths(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}
