//! How long planning takes and how much music there is for it. Every deadline is derived from
//! these two, so a slow specialist or a long nap can't quietly use up the set.

use std::time::Duration;

use dj_core::performance;
use dj_core::protocol::DeckTrack;
use dj_core::Engine;
use serde_json::{json, Value};

use super::window::shorter_song;
use super::{booth, depart, landing, mashup_blocker, Departure, Facts, Mode, MAX_QUEUE, MIN_LEAD_SECONDS};
use crate::agent::{clip, Inner, Planned};
use crate::app::App;

/// What the resident DJ needs to take in a failure and commission something else.
const REACTION_SECONDS: f64 = 10.0;
/// An assignment may take this many times as long as expected, corrections included.
const PATIENCE: f64 = 3.0;
/// How long a correction takes compared to the first answer.
pub(super) const CORRECTION: f64 = 0.75;
/// Share of the shorter song that should still be there for a mashup once it is planned, even if
/// the first answer needs correcting. The engine's own minimum is half.
const MASHUP_ROOM: f64 = 2.0 / 3.0;

/// What a specialist is commissioned for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Work {
    Handoff,
    Performance,
    Mashup,
    /// An entrance and the long piece behind it.
    Sequence,
}

impl From<Mode> for Work {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Transition => Self::Handoff,
            Mode::Performance => Self::Performance,
            Mode::Mashup => Self::Mashup,
        }
    }
}

/// Expected seconds from commissioning a score to its submission, learned from this session.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    pub(crate) handoff: f64,
    /// Mashups and performances.
    pub(crate) long: f64,
    pub(crate) sequence: f64,
}

impl Default for Pace {
    fn default() -> Self {
        Self { handoff: 40.0, long: 90.0, sequence: 120.0 }
    }
}

impl Pace {
    pub(super) fn seconds(&self, work: Work) -> f64 {
        match work {
            Work::Handoff => self.handoff,
            Work::Performance | Work::Mashup => self.long,
            Work::Sequence => self.sequence,
        }
    }

    /// The same if the first answer has to be corrected.
    fn corrected(&self, work: Work) -> f64 {
        self.seconds(work) * (1.0 + CORRECTION)
    }

    /// From commissioning a score to its first move, with the review and the decode.
    pub(crate) fn lead(&self, work: Work) -> f64 {
        self.seconds(work) + MIN_LEAD_SECONDS
    }

    /// Music a sequence needs in front of it: one correction, and a plain handoff if it fails.
    fn runway(&self) -> f64 {
        self.corrected(Work::Sequence) + self.lead(Work::Handoff) + REACTION_SECONDS
    }

    pub(super) fn observe(&mut self, work: Work, seconds: f64) {
        let known = match work {
            Work::Handoff => &mut self.handoff,
            Work::Performance | Work::Mashup => &mut self.long,
            Work::Sequence => &mut self.sequence,
        };
        *known = (*known + seconds.clamp(35.0, 180.0)) / 2.0;
    }
}

/// When a planned mix happens, in seconds from now, and the state it leaves its new song in.
pub(super) struct Leg {
    pub(super) starts_in: f64,
    pub(super) lands_in: f64,
    /// Tempo fader of the new song, in percent.
    pub(super) tempo: f64,
    /// Where the new song is when it plays alone.
    pub(super) from_beat: f64,
}

/// Follow the queue through to its end.
pub(super) fn timeline(app: &App, engine: &Engine, queue: &[Planned]) -> Result<Vec<Leg>, String> {
    let mut legs: Vec<Leg> = Vec::with_capacity(queue.len());
    for p in queue {
        let song = app.library.get(&p.track_id).ok_or("a planned song is no longer in the library")?;
        let own = app.library.get(&p.source_id).map_or_else(|| engine.deck(p.from).track_bpm(), |t| t.bpm);
        let (tempo, from_beat) = landing(own, p.start_bpm, &p.plan, p.from.other(), &song);
        let (starts_in, lands_in) = match legs.last() {
            None => {
                let d = engine.deck(p.from);
                let beats = p.plan.start_beat - d.beat();
                (beats.max(0.0) * 60.0 / d.effective_bpm().max(1.0), lands_in(engine, p))
            }
            Some(before) => {
                let seconds = |beats: f64| beats.max(0.0) * 60.0 / p.start_bpm.max(1.0);
                let starts = before.lands_in + seconds(p.plan.start_beat - before.from_beat);
                (starts, starts + seconds(p.plan.length_beats))
            }
        };
        legs.push(Leg { starts_in, lands_in, tempo, from_beat });
    }
    Ok(legs)
}

/// Seconds until a planned mix has played out, counting from now.
fn lands_in(engine: &Engine, p: &Planned) -> f64 {
    let d = engine.deck(p.from);
    let beats = match engine.performance_elapsed().filter(|_| p.armed) {
        Some(elapsed) => p.plan.length_beats - elapsed,
        None => p.plan.start_beat - d.beat() + p.plan.length_beats,
    };
    beats.max(0.0) * 60.0 / d.effective_bpm().max(1.0)
}

/// Whether a score in this mode still has room when it starts at this beat.
pub(super) fn fits(mode: Mode, d: &Departure, incoming: &DeckTrack, start: f64) -> Result<(), String> {
    if start + performance::MIN_LENGTH_BEATS > booth::end_beat(&d.source) {
        return Err("too late: too little of the outgoing song would be left to play the score".into());
    }
    match mode {
        Mode::Mashup => mashup_blocker(d, incoming, start).map_or(Ok(()), |why| {
            let late = if mashup_blocker(d, incoming, 0.0).is_none() {
                ". The pair itself works. Planned before its first song starts, it has far more room"
            } else {
                ""
            };
            Err(format!("these songs can't be a mashup from here: {why}{late}"))
        }),
        _ => Ok(()),
    }
}

/// Beats left of the first song for a mashup that starts here, and the beats worth having.
fn mashup_room(d: &Departure, incoming: &DeckTrack, start: f64) -> (f64, f64) {
    let left = (booth::last_beat(&d.source) - start.ceil()).max(0.0);
    (left, (shorter_song(d, incoming) * MASHUP_ROOM).ceil())
}

/// `fits`, and unless `short` is fine, with enough of the first song left to make a mashup of it.
pub(super) fn pays_off(
    mode: Mode,
    short: bool,
    d: &Departure,
    incoming: &DeckTrack,
    start: f64,
) -> Result<(), String> {
    fits(mode, d, incoming, start)?;
    if mode != Mode::Mashup || short || d.opening {
        return Ok(());
    }
    let (left, wanted) = mashup_room(d, incoming, start);
    if left >= wanted {
        return Ok(());
    }
    Err(format!("only {left:.0} beats of '{}' would be left, a full mashup wants {wanted:.0}", d.source.title))
}

/// Refuse a mashup before it costs anything if planning it would eat up its own first song.
pub(super) fn mashup_gate(pace: &Pace, short: bool, d: &Departure, incoming: &DeckTrack) -> Result<(), String> {
    let (first, worst) = (pace.seconds(Work::Mashup), pace.corrected(Work::Mashup));
    pays_off(Mode::Mashup, short, d, incoming, d.beat_after(worst)).map_err(|why| {
        format!(
            "{why}: planning takes about {first:.0} s, or {worst:.0} s with a correction, and the song plays alone \
             {}. Use plan_sequence with a first song that hasn't started, so all of it is left. If the user wants \
             exactly this song now, repeat the call with allow_short",
            if d.arrives > 0.0 { format!("in {:.0} s already", d.arrives) } else { "already".into() },
        )
    })
}

/// Refuse a sequence that the music in front of it can't cover.
pub(super) fn sequence_gate(pace: &Pace, d: &Departure) -> Result<(), String> {
    let (left, needs) = (d.seconds_left(), pace.runway());
    if left >= needs {
        return Ok(());
    }
    Err(format!(
        "a sequence needs {needs:.0} s of music in front of it, enough to correct it once or replace it, and there \
         are {left:.0} s until '{}' ends. Plan and approve a handoff to another song first, then commission the \
         sequence behind that one",
        d.source.title
    ))
}

/// How long an assignment may run. It ends once its score couldn't be played any more, or an
/// earlier plan needs its approval, and, if that leaves a fair chance to finish, early enough to
/// commission a simple handoff instead.
pub(super) fn allowance(
    pace: &Pace,
    work: Work,
    mode: Mode,
    short: bool,
    d: &Departure,
    incoming: &DeckTrack,
) -> Duration {
    const STEP: f64 = 2.0;
    let expected = pace.seconds(work);
    let longest = (expected * PATIENCE).min(d.review_by.max(0.0));
    let mut seconds = 0.0;
    while seconds < longest && pays_off(mode, short, d, incoming, d.beat_after(seconds + STEP)).is_ok() {
        seconds += STEP;
    }
    let reserve = d.seconds_left() - pace.lead(Work::Handoff) - REACTION_SECONDS;
    if reserve >= expected {
        seconds = seconds.min(reserve);
    }
    Duration::from_secs_f64(seconds.clamp(0.0, longest))
}

/// Seconds the DJ may spend on other things before a plan that starts in this time needs its review.
pub(super) fn review_by(starts_in: f64) -> f64 {
    starts_in - MIN_LEAD_SECONDS - REACTION_SECONDS
}

/// Shorten a wait so there's time left to plan the next mix, and to plan another one should that
/// fail. Both a nap and a slow answer of the resident DJ use up the same music.
pub(crate) fn rest(app: &App, wanted: f64) -> f64 {
    let engine = app.engine.lock();
    let i = app.agent.inner.lock();
    rest_locked(app, &engine, &i, wanted)
}

fn rest_locked(app: &App, engine: &Engine, i: &Inner, wanted: f64) -> f64 {
    let facts = Facts::read(engine);
    // A proposal is worthless once its cue has passed.
    if let Some(p) = i.queue.first().filter(|p| i.needs_review() && !p.opening) {
        let d = engine.deck(p.from);
        let cue = (p.plan.start_beat - d.beat()) * 60.0 / d.effective_bpm().max(1.0);
        // Once missed, it is up to the DJ to drop it. Look again soon, but not all the time.
        let spare = cue - MIN_LEAD_SECONDS;
        return wanted.min(if spare > 0.0 { spare.max(5.0) } else { 15.0 });
    }
    if !i.enabled || i.queue.len() >= 2 {
        return wanted;
    }
    let Ok(d) = depart(app, engine, i, &facts, Work::Handoff) else { return wanted };
    let (left, lead) = (d.seconds_left(), i.pace.lead(Work::Handoff));
    let spare = left - 2.0 * lead - REACTION_SECONDS;
    if spare > 0.0 {
        wanted.min(spare.max(5.0))
    } else if left > lead {
        wanted.min(((left - lead) / 2.0).max(5.0))
    } else {
        // Nothing can be planned here any more. The end of the song wakes the DJ.
        wanted
    }
}

/// What a failed assignment leaves room for, so the next decision starts from the clock.
pub(super) fn outlook(app: &App) -> String {
    let engine = app.engine.lock();
    let i = app.agent.inner.lock();
    let facts = Facts::read(&engine);
    let Ok(d) = depart(app, &engine, &i, &facts, Work::Handoff) else {
        return "Check the decks before planning again.".into();
    };
    let (left, lead) = (d.seconds_left(), i.pace.lead(Work::Handoff));
    let covered = format!("The music is covered for {left:.0} s");
    if left >= i.pace.runway() {
        format!("{covered}, enough for anything, a sequence included.")
    } else if left > i.pace.lead(Work::Mashup) + lead {
        format!("{covered}. That's enough for a handoff or a performance, but a sequence needs another song in front of it first.")
    } else if left > lead {
        format!("{covered}. A compact handoff still fits if you commission it now, a long score doesn't.")
    } else {
        format!("{covered}, too little for another assignment. Let the song play out.")
    }
}

/// Where the next plan leaves from and what there is time for.
pub(in crate::agent) fn next_plan(app: &App, engine: &Engine, i: &Inner) -> Value {
    let free = MAX_QUEUE.saturating_sub(i.queue.len());
    let d = match depart(app, engine, i, &Facts::read(engine), Work::Handoff) {
        Ok(d) if free > 0 => d,
        _ => return json!({ "free_slots": free }),
    };
    let left = d.seconds_left();
    json!({
        "free_slots": free,
        "leaves": clip(&d.source.title, 100),
        "plays_alone_in_seconds": d.arrives,
        "music_left_seconds": left,
        "handoff_fits": left > i.pace.lead(Work::Handoff),
        "sequence_needs_seconds": i.pace.runway(),
        "sequence_fits": free >= 2 && left >= i.pace.runway(),
    })
}
