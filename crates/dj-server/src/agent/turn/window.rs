//! How much room a pair of songs leaves for a score, worked out so the specialist needn't guess.
//! The engine still checks every plan. This only mirrors its length limits.

use dj_core::performance;
use dj_core::protocol::DeckTrack;
use serde::Serialize;

use super::{beatmatch, booth, Departure, Mode};

/// Outgoing music the engine keeps in reserve at the end of the file.
const OUTGOING_TAIL_BEATS: f64 = 0.25;
const EPS: f64 = 1e-6;

/// Possible lengths from one start and cue, in whole beats of the outgoing deck.
#[derive(Debug, Serialize)]
pub(super) struct Window {
    min_beats: f64,
    /// Without loops. Nothing fits while this is below `min_beats`.
    max_beats: f64,
    /// With loops on the outgoing deck. The incoming one can't loop.
    max_beats_looped: f64,
    /// Mashups only: the least overlap that can pass from here, half of the shorter song. Or of the
    /// incoming one if too little of the outgoing song is left, since repeats of a loop don't count for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    min_overlap_beats: Option<f64>,
}

impl Window {
    /// `cue_seconds` has to be snapped already.
    pub(super) fn new(mode: Mode, d: &Departure, incoming: &DeckTrack, start_beat: f64, cue_seconds: f64) -> Self {
        let (min, max) = mode.beats();
        let (change, matched) = beatmatch(incoming.bpm, d.bpm());
        // Incoming beats per outgoing beat: 1, or a power of two for half and double time.
        let ratio = incoming.bpm * (1.0 + change / 100.0) / d.bpm();
        let incoming_beats = |seconds: f64| seconds * incoming.bpm / 60.0;
        // Unmatched, the song waits for its first volume move, so it doesn't limit the length.
        let looped = if matched {
            let left = incoming_beats(incoming.duration - cue_seconds) - performance::MIN_REMAINING_BEATS;
            max.min(left / ratio)
        } else {
            max
        };
        let outgoing = booth::end_beat(&d.source) - OUTGOING_TAIL_BEATS - start_beat;
        let overlap = || {
            let own = d.source.duration * d.source.bpm / 60.0 * performance::MIN_MASHUP_COVERAGE;
            let other = incoming_beats(incoming.duration) / ratio * performance::MIN_MASHUP_COVERAGE;
            let covered = if own <= outgoing { own.min(other) } else { other };
            (covered.max(min * performance::MIN_MASHUP_OVERLAP) - EPS).ceil()
        };
        let whole = |beats: f64| (beats + EPS).floor().max(0.0);
        Self {
            min_beats: min,
            max_beats: whole(looped.min(outgoing)),
            max_beats_looped: whole(looped),
            min_overlap_beats: (mode == Mode::Mashup).then(overlap),
        }
    }
}

/// Why no mashup of these songs can pass from this beat on. Worth knowing before paying for audio.
pub(super) fn mashup_blocker(d: &Departure, incoming: &DeckTrack, start: f64) -> Option<String> {
    let (change, matched) = beatmatch(incoming.bpm, d.bpm());
    if !matched {
        return Some(format!(
            "the incoming song needs a tempo change of {change:.1} %, the limit is {}",
            performance::MATCH_LIMIT
        ));
    }
    let start = start.ceil();
    if start >= booth::end_beat(&d.source) - OUTGOING_TAIL_BEATS {
        return Some("the outgoing song is almost over".into());
    }
    let w = Window::new(Mode::Mashup, d, incoming, start, performance::snap_cue(incoming, 0.0));
    let needed = w.min_overlap_beats.unwrap_or(0.0).max(w.min_beats);
    (w.max_beats_looped < needed)
        .then(|| format!("it takes at least {needed} beats, but only {} fit", w.max_beats_looped))
}
