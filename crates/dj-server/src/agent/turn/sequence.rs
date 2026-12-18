//! A long piece and the way into it, written by one specialist and approved as one.
//!
//! The entrance brings in the first song of the pair. The arrangement then mixes that song with the
//! second, which needs the deck the entrance frees. So only the entrance can be armed at first.
//! `follow_through` loads and arms the rest once it has landed, without asking the DJ again.

use std::sync::Arc;

use dj_core::library::Track;
use dj_core::performance::{self, Plan};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    arm, bar, check as check_part, clock_tool, function, landing, mashup_blocker, parse, plan_schema, timing, tool as
    derive_tool, window, Alignment, Departure, Draft, Job, Mode, MIN_LEAD_SECONDS, REJECTED,
};
use crate::agent::booth::Facts;
use crate::agent::{clip, Planned, POLL};
use crate::app::{deck_track, App};

pub(super) const PROMPT: &str = include_str!("../../../../../prompts/sequence.md");

/// Entrance the first look at the arrangement assumes. The specialist is free to write another.
const ASSUMED_ENTRANCE_BEATS: f64 = 16.0;

/// How the two songs of the pair work together.
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Piece {
    #[default]
    Mashup,
    Performance,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanSequence {
    /// The first song of the pair. It follows the song that is playing or planned last, and must not
    /// be playing or planned itself.
    first_track_id: String,
    /// The song that joins it and plays on alone afterwards.
    second_track_id: String,
    /// What the user asked for, such as roles, timing or texture. Leave it out otherwise.
    #[serde(default)]
    request: Option<String>,
    /// mashup (default): both songs audible together for most of a song, for tempos within 8 %.
    /// performance: free-form work with the two, at any tempo.
    #[serde(default)]
    mode: Piece,
}

impl From<PlanSequence> for Job {
    fn from(a: PlanSequence) -> Self {
        let mode = match a.mode {
            Piece::Mashup => Mode::Mashup,
            Piece::Performance => Mode::Performance,
        };
        Self {
            opener: None,
            first: a.first_track_id,
            then: Some((a.second_track_id, mode)),
            request: a.request,
            mode: Mode::Transition,
            allow_short: false,
        }
    }
}

pub(super) fn tool() -> Value {
    derive_tool::<PlanSequence>(
        "plan_sequence",
        "The way to a song-length mashup or performance while music plays. One specialist hears the outgoing song and the pair, and writes both the entrance of the first song and the whole piece with the second. You review and approve them together before any of it starts. The server loads and starts each part on time. Takes two places in the queue and can take some minutes, so commission it well ahead, behind a song that is already secured. Changes nothing on the decks.",
    )
}

pub(super) fn child_tools(mode: Mode) -> Vec<Value> {
    let submit = function(
        "submit_sequence",
        "Submit the complete entrance and the complete arrangement.",
        json!({
            "type": "object",
            "properties": {
                "entrance_idea": { "type": "string", "description": "The idea of the entrance in one short sentence for the user." },
                "entrance": plan_schema(Mode::Transition),
                "idea": { "type": "string", "description": "The idea of the arrangement in one short sentence for the user." },
                "arrangement": plan_schema(mode),
            },
            "required": ["entrance_idea", "entrance", "idea", "arrangement"],
        }),
    );
    vec![submit, clock_tool()]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    entrance_idea: String,
    entrance: Draft,
    idea: String,
    arrangement: Draft,
}

/// The second song of the pair and what to do with it.
pub(super) struct Second {
    pub(super) song: Track,
    pub(super) mode: Mode,
}

impl Departure {
    /// Where the song this plan brings in leaves from. Its own mix starts once there was time to
    /// load the next song onto the freed deck.
    fn after(&self, plan: &Plan, song: &Track) -> Self {
        let deck = self.deck.other();
        let (tempo, from_beat) = landing(self.source.bpm, self.bpm(), plan, deck, song);
        let beats = (plan.start_beat - self.from_beat).max(0.0) + plan.length_beats;
        let mut next = Self {
            opening: false,
            deck,
            source: song.clone(),
            tempo,
            playing_now: false,
            arrives: self.arrives + beats * 60.0 / self.bpm(),
            from_beat,
            per_second: song.bpm * (1.0 + tempo / 100.0) / 60.0,
            earliest: 0.0,
            min: 0.0,
            review_by: f64::INFINITY,
        };
        next.min = from_beat + MIN_LEAD_SECONDS * next.per_second;
        next.earliest = bar(next.min);
        next
    }
}

/// The room for the arrangement behind a compact entrance from the top of its first song, or why
/// the pair can't work at all.
pub(super) fn outlook(d: &Departure, first: &Track, then: &Second) -> Result<Value, String> {
    let entrance = Plan {
        start_beat: d.earliest,
        cue_seconds: performance::snap_cue(&deck_track(first), 0.0),
        length_beats: ASSUMED_ENTRANCE_BEATS,
        moves: Vec::new(),
    };
    let next = d.after(&entrance, first);
    let second = deck_track(&then.song);
    if let Some(why) = mashup_blocker(&next, &second, next.earliest).filter(|_| then.mode == Mode::Mashup) {
        // A tempo ramp in the entrance can still bring the first song in at its own speed.
        let own = Departure { tempo: 0.0, ..next.clone() };
        if mashup_blocker(&own, &second, next.earliest).is_some() {
            return Err(format!("these songs can't be a mashup: {why}"));
        }
    }
    Ok(json!({
        "mode": then.mode,
        "outgoing_deck": next.deck,
        "outgoing_bpm": next.bpm(),
        "incoming_deck": next.deck.other(),
        "loading_beats": (MIN_LEAD_SECONDS * next.per_second).ceil(),
        "assumes": { "entrance_cue_seconds": entrance.cue_seconds, "entrance_length_beats": entrance.length_beats },
        "window": window(then.mode, &next, &second, next.earliest),
    }))
}

/// Check both plans, the second against the state the first leaves behind.
pub(super) fn check(
    app: &App,
    d: &Departure,
    first: &Track,
    then: &Second,
    args: &str,
) -> Result<Vec<(Planned, Alignment)>, String> {
    let s: Submission = parse(args)?;
    let entrance = check_part(app, Mode::Transition, d, first, &s.entrance_idea, s.entrance)
        .map_err(|e| format!("entrance: {e}"))?;
    let next = d.after(&entrance.0.plan, first);
    let arrangement = check_part(app, then.mode, &next, &then.song, &s.idea, s.arrangement).map_err(|e| {
        format!(
            "arrangement (the entrance is fine and leaves '{}' alone at its beat {:.0}): {e}",
            first.title, next.from_beat
        )
    })?;
    Ok(vec![entrance, arrangement])
}

/// What the DJ reviews.
pub(super) fn proposal(id: u64, parts: Vec<Value>) -> Value {
    let last = parts.last().cloned().unwrap_or_default();
    json!({
        "id": id,
        "title": format!("{} → {}", last["from"].as_str().unwrap_or_default(), last["to"].as_str().unwrap_or_default()),
        "idea": last["idea"],
        "status": "proposed",
        "parts": parts,
    })
}

// ---------------------------------------------------------------- approval

pub(super) enum Verdict {
    /// It is next, so it can be armed right away.
    Arm(u64),
    /// Approved. `follow_through` does the rest.
    Later(Value),
}

/// Work out what an approval means. Only a sequence can be approved behind another mix: its start
/// is as good as it will ever get, and each part is checked again when it is armed.
pub(super) fn approve(app: &App, epoch: u64, id: u64) -> Result<Verdict, String> {
    let engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    if *app.agent.epoch.borrow() != epoch {
        return Err("this approval was interrupted".into());
    }
    i.reconcile(&Facts::read(&engine));
    let p = i.queue.iter().find(|p| p.id == id).ok_or("no such transition; it may have been dropped")?;
    let sequence = p.sequence;
    // Either id stands for all of it. The entrance may have been played already.
    let same = |p: &Planned| p.id == id || sequence.is_some() && p.sequence == sequence;
    let Some(slot) = i.queue.iter().position(|p| same(p) && !p.armed) else {
        return Err("already armed".into());
    };
    if i.queue[slot].approved {
        return Err("already approved; the server arms it when the mix before it has landed".into());
    }
    if slot == 0 {
        return Ok(Verdict::Arm(i.queue[0].id));
    }
    if sequence.is_none() {
        return Err("approve this once the transition before it has finished".into());
    }
    if i.queue[..slot].iter().any(|p| !p.armed) {
        return Err("approve or discard the plan before it first".into());
    }
    let starts_in = timing::timeline(app, &engine, &i.queue)?[slot].starts_in;
    i.queue[slot..].iter_mut().filter(|p| p.sequence == sequence).for_each(|p| p.approved = true);
    i.held = None;
    app.agent.publish(&mut i);
    Ok(Verdict::Later(json!({
        "approved": true,
        "armed": false,
        "note": "Nothing more to do for it. The server loads and arms each part when the mix before it has landed.",
        "starts_in_seconds": starts_in.round(),
    })))
}

/// The approved plan whose turn has come, if the decks are ready for it.
fn due(app: &App) -> Option<(u64, u64)> {
    let waiting = |i: &crate::agent::Inner| i.queue.iter().any(|p| p.approved && !p.armed);
    // Most of the time there is none, and the audio shares the engine lock.
    if !waiting(&app.agent.inner.lock()) {
        return None;
    }
    let facts = Facts::read(&app.engine.lock());
    let mut i = app.agent.inner.lock();
    let queued = i.queue.len();
    i.reconcile(&facts);
    if i.queue.len() != queued {
        app.agent.publish(&mut i);
    }
    let p = i.queue.first().filter(|p| p.approved && !p.armed)?;
    let free = facts.deck(p.from.other());
    let ready = i.current(&facts).is_ok_and(|d| d == p.from) && !(free.playing || free.loading || free.jumping);
    ready.then(|| (*app.agent.epoch.borrow(), p.id))
}

/// Load and arm approved plans as soon as the mix before them has landed, for as long as the server
/// runs. An interruption, like a chat message, only means another try.
pub(crate) async fn follow_through(app: &Arc<App>) {
    loop {
        tokio::time::sleep(POLL).await;
        let Some((epoch, id)) = due(app) else { continue };
        let Err(why) = arm(app, epoch, id).await else { continue };
        tracing::warn!("AI DJ: approved plan {id}: {why}");
        if why.starts_with(REJECTED) {
            let mut i = app.agent.inner.lock();
            i.reason = format!("An approved plan could not be armed and is gone: {}", clip(&why, 300));
            i.error = Some(clip(&why, 300));
            i.not_before = std::time::Instant::now();
            app.agent.publish(&mut i);
        }
    }
}
