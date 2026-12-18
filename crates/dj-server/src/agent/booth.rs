//! What is happening on the decks, for the conductor (`Facts`) and for the models (`view`).

use dj_core::library::Track;
use dj_core::performance;
use dj_core::protocol::{DeckId, DeckState};
use dj_core::Engine;
use serde_json::{json, Value};

use super::{clip, songs, turn, Inner, Planned};
use crate::app::App;

const MAX_RAMPS: usize = 8;
const MAX_SCHEDULED: usize = 4;

pub struct DeckFacts {
    pub track: Option<String>,
    pub playing: bool,
    /// Fading out to pause or jump.
    pub jumping: bool,
    pub loading: bool,
    pub beat: f64,
    /// At its current tempo.
    pub seconds_left: f64,
    /// Stopped because the song is over.
    pub ended: bool,
}

pub struct Facts {
    pub decks: [DeckFacts; 2],
    /// A custom transition is armed or running.
    pub performing: bool,
    /// The built-in Auto DJ is armed or mixing.
    pub mixing: bool,
}

impl Facts {
    pub fn read(e: &Engine) -> Self {
        Self {
            decks: DeckId::ALL.map(|id| {
                let d = e.deck(id);
                DeckFacts {
                    track: e.loaded_track_id(id).map(String::from),
                    playing: d.playing,
                    jumping: d.is_jumping(),
                    loading: d.loading,
                    seconds_left: d.secs(d.frames() - d.pos) / d.base_rate(),
                    ended: d.has_track() && !d.playing && d.pos >= d.frames() - 2.0,
                    beat: if d.has_track() { d.beat() } else { 0.0 },
                }
            }),
            performing: e.performance_active(),
            mixing: e.peek().mix.is_some(),
        }
    }

    pub fn deck(&self, id: DeckId) -> &DeckFacts {
        &self.decks[id.index()]
    }
}

impl Planned {
    pub fn started(&self, e: &Engine) -> bool {
        e.deck(self.from).beat() >= self.plan.start_beat
    }

    /// Without the plan itself, which is long.
    pub fn json(&self, running: bool) -> Value {
        let status = match (self.armed, running) {
            (true, true) => "running",
            (true, false) => "armed",
            _ if self.approved => "approved",
            _ => "proposed",
        };
        let mut v = json!({
            "id": self.id,
            "mode": self.mode,
            "opening": self.opening,
            "from": self.source_title,
            "to": self.title,
            "idea": self.idea,
            "start_beat": self.plan.start_beat,
            "length_beats": self.plan.length_beats,
            "status": status,
        });
        if let Some(id) = self.sequence {
            v["sequence"] = json!(id);
        }
        v
    }
}

pub fn beat_at(track: &Track, seconds: f64) -> f64 {
    (seconds - track.beat_offset) * track.bpm / 60.0
}

pub fn seconds_at(track: &Track, beat: f64) -> f64 {
    track.beat_offset + beat * 60.0 / track.bpm
}

/// Where the song ends on its own grid.
pub fn end_beat(track: &Track) -> f64 {
    beat_at(track, track.duration)
}

/// The last whole beat a score may play this song up to.
pub fn last_beat(track: &Track) -> f64 {
    (end_beat(track) - performance::OUTGOING_TAIL_BEATS).floor()
}

/// Three decimals are plenty for a model.
fn tidy(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => *v = json!((n.as_f64().unwrap_or(0.0) * 1000.0).round() / 1000.0),
        Value::Array(a) => a.iter_mut().for_each(tidy),
        Value::Object(o) => o.values_mut().for_each(tidy),
        _ => {}
    }
}

/// Every setting of a deck, its song and the time left.
fn deck(app: &App, i: &Inner, d: &DeckState) -> Value {
    let mut v = json!(d);
    v["track"] = Value::Null;
    if let Some(t) = &d.track {
        let end = (d.duration - t.beat_offset) * t.bpm / 60.0;
        let left = (d.duration - d.position).max(0.0);
        v["track"] = app.library.get(&t.id).map_or(Value::Null, |t| songs::json(&t, i.played.contains(&t.id)));
        v["seconds_left"] = json!(left / (1.0 + d.tempo as f64 / 100.0).max(0.01));
        v["beats_left"] = json!((end - d.beat).max(0.0));
    }
    v
}

/// Everything the models may know about the current moment. `shown` holds the transitions whose
/// full plan main has already seen this turn. The child gets `None` and sees no plans.
pub fn view(app: &App, shown: Option<&mut Vec<u64>>) -> Value {
    let engine = app.engine.lock();
    let s = engine.peek();
    let i = app.agent.inner.lock();
    let next_plan = shown.is_some().then(|| turn::next_plan(app, &engine, &i));
    drop(engine);
    let on = |id: DeckId| &s.decks[id.index()];
    let user_load = i
        .user_load
        .as_ref()
        .filter(|(d, id)| !on(*d).playing && on(*d).track.as_ref().is_some_and(|t| t.id == *id));
    let mut transitions: Vec<_> =
        i.queue.iter().map(|p| p.json(on(p.from).beat >= p.plan.start_beat)).collect();
    // What can be approved right now: the first plan, or both halves of a sequence wherever it is.
    let open = i.queue.iter().position(|p| !p.armed && !p.approved);
    if let (Some(shown), Some(n)) = (shown, open) {
        let sequence = i.queue[n].sequence;
        for (k, p) in i.queue.iter().enumerate().skip(n) {
            let reviewable = if sequence.is_some() { p.sequence == sequence } else { k == 0 };
            if reviewable && !shown.contains(&p.id) {
                shown.push(p.id);
                transitions[k]["plan"] = json!(p.plan);
            }
        }
    }
    let scheduled = s.scheduled.iter().take(MAX_SCHEDULED).map(|c| {
        json!({
            "id": c.id,
            "label": c.label.as_deref().map(|l| clip(l, 60)),
            "trigger": c.trigger,
            "command": json!(c.command)["type"],
        })
    });
    let mut v = json!({
        "decks": { "a": deck(app, &i, on(DeckId::A)), "b": deck(app, &i, on(DeckId::B)) },
        "mixer": {
            "crossfader": s.crossfader,
            "master_volume": s.master_volume,
            "master_level": s.master_level,
            "master_deck": s.master_deck,
            "quantize": s.quantize,
            "auto_mix": s.mix,
        },
        "ramps": s.ramps.iter().take(MAX_RAMPS).collect::<Vec<_>>(),
        "ramps_total": s.ramps.len(),
        "scheduled": scheduled.collect::<Vec<_>>(),
        "scheduled_total": s.scheduled.len(),
        "user_loaded_track_id": user_load.map(|(_, id)| id),
        "transitions": transitions,
        "skip_to_transition": i.skip,
        "preview_held_for_next_plan": i.held.is_some(),
    });
    if let Some(next) = next_plan {
        v["next_plan"] = next;
    }
    tidy(&mut v);
    v
}

/// A fresh, small clock for both roles. No library or per-beat arrays.
pub fn timing(app: &App) -> Value {
    let (state, elapsed) = {
        let engine = app.engine.lock();
        (engine.peek(), engine.performance_elapsed())
    };
    let i = app.agent.inner.lock();
    let lead = i.pace.lead(turn::Work::Handoff);
    let clock = |d: &DeckState| {
        let left = (d.duration - d.position).max(0.0) / (1.0 + d.tempo as f64 / 100.0).max(0.01);
        json!({
            "playing": d.playing, "position_seconds": d.position, "beat": d.beat,
            "effective_bpm": d.bpm, "duration_seconds": d.duration, "seconds_left": left,
            "seconds_to_request_new_plan": (left - lead).max(0.0),
            "has_planning_time": left > lead,
        })
    };
    let next = i.queue.first().map(|p| {
        let d = &state.decks[p.from.index()];
        let sec = 60.0 / d.bpm.max(1.0);
        let until = (p.plan.start_beat - d.beat) * sec;
        json!({
            "id":p.id, "armed":p.armed, "running":elapsed.is_some(),
            "starts_in_seconds":if elapsed.is_some() { 0.0 } else { until },
            "score_seconds_left":(p.plan.length_beats - elapsed.unwrap_or(0.0)).max(0.0) * sec,
        })
    });
    let mut time = json!({
        "a":clock(&state.decks[0]), "b":clock(&state.decks[1]), "next":next,
        "new_plan_lead_seconds": lead,
        "long_plan_lead_seconds": i.pace.lead(turn::Work::Mashup),
        "minimum_review_seconds": turn::MIN_LEAD_SECONDS,
    });
    tidy(&mut time);
    time
}
