//! How long planning takes and how much music there is for it. Every deadline is derived from
//! these two, so a slow specialist or a long nap can't quietly use up the set.

use std::time::Duration;

use dj_core::performance;
use dj_core::protocol::DeckTrack;
use dj_core::Engine;

use super::{booth, depart, mashup_blocker, Departure, Facts, Mode, MIN_LEAD_SECONDS};
use crate::agent::{Inner, Planned};
use crate::app::App;

/// What the resident DJ needs to take in a failure and commission something else.
const REACTION_SECONDS: f64 = 10.0;
/// An assignment may take this many times as long as expected, corrections included.
const PATIENCE: f64 = 3.0;

/// Expected seconds from commissioning a score to its submission, learned from this session.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    pub(crate) handoff: f64,
    /// Mashups and performances.
    pub(crate) long: f64,
}

impl Default for Pace {
    fn default() -> Self {
        Self { handoff: 40.0, long: 90.0 }
    }
}

impl Pace {
    pub(super) fn seconds(&self, mode: Mode) -> f64 {
        if mode == Mode::Transition { self.handoff } else { self.long }
    }

    /// From commissioning a score to its first move, with the review and the decode.
    pub(crate) fn lead(&self, mode: Mode) -> f64 {
        self.seconds(mode) + MIN_LEAD_SECONDS
    }

    pub(super) fn observe(&mut self, mode: Mode, seconds: f64) {
        let known = if mode == Mode::Transition { &mut self.handoff } else { &mut self.long };
        *known = (*known + seconds.clamp(35.0, 180.0)) / 2.0;
    }
}

/// Seconds until a planned mix has played out, counting from now.
pub(super) fn lands_in(engine: &Engine, p: &Planned) -> f64 {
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

/// How long an assignment may run. It ends once its score couldn't be played any more, and, if
/// that leaves a fair chance to finish, early enough to commission a simple handoff instead.
pub(super) fn allowance(pace: &Pace, mode: Mode, d: &Departure, incoming: &DeckTrack) -> Duration {
    const STEP: f64 = 2.0;
    let expected = pace.seconds(mode);
    let longest = expected * PATIENCE;
    let mut seconds = 0.0;
    while seconds < longest && fits(mode, d, incoming, d.beat_after(seconds + STEP)).is_ok() {
        seconds += STEP;
    }
    let reserve = d.seconds_left() - pace.lead(Mode::Transition) - REACTION_SECONDS;
    if reserve >= expected {
        seconds = seconds.min(reserve);
    }
    Duration::from_secs_f64(seconds.clamp(0.0, longest))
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
    if let Some(p) = i.queue.first().filter(|p| !p.armed && !p.opening) {
        let d = engine.deck(p.from);
        let cue = (p.plan.start_beat - d.beat()) * 60.0 / d.effective_bpm().max(1.0);
        // Once missed, it is up to the DJ to drop it. Look again soon, but not all the time.
        let spare = cue - MIN_LEAD_SECONDS;
        return wanted.min(if spare > 0.0 { spare.max(5.0) } else { 15.0 });
    }
    if !i.enabled || i.queue.len() >= 2 {
        return wanted;
    }
    let Ok(d) = depart(app, engine, i, &facts, Mode::Transition) else { return wanted };
    let (left, lead) = (d.seconds_left(), i.pace.lead(Mode::Transition));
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
    let Ok(d) = depart(app, &engine, &i, &facts, Mode::Transition) else {
        return "Check the decks before planning again.".into();
    };
    let (left, lead) = (d.seconds_left(), i.pace.lead(Mode::Transition));
    if left > i.pace.lead(Mode::Mashup) + lead {
        format!("The music is covered for {left:.0} s, so there is time for another idea.")
    } else if left > lead {
        format!("The music is covered for {left:.0} s. A compact handoff still fits if you commission it now, a long score doesn't.")
    } else {
        format!("The music is covered for {left:.0} s, too little for another assignment. Let the song play out.")
    }
}
