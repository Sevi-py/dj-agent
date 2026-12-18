//! Planned two-deck transitions and mashups: a list of timed moves the engine plays on the
//! outgoing deck's beat. This module holds the plan types, the channel automation
//! and the dry run that vets a plan. `engine/performance.rs` drives the decks.
//! The rules are documented for planners in `docs/PERFORMANCE.md`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::dsp::{db_to_gain, ease};
use crate::protocol::{Command, Curve, DeckId, DeckTrack, Duration, Param};

pub const MIN_LENGTH_BEATS: f64 = 4.0;
pub const MAX_LENGTH_BEATS: f64 = 1024.0;
pub const MAX_MOVES: usize = 64;
/// The plan has to start at least this many beats after the playhead.
pub const MIN_LEAD_BEATS: f64 = 0.25;
/// Tempo change (percent) up to which the incoming deck is beatmatched.
pub const MATCH_LIMIT: f64 = 8.0;
/// Incoming music that must remain after the handoff, in incoming beats.
pub const MIN_REMAINING_BEATS: f64 = 16.0;
/// Outgoing music kept in reserve at the end of the file, in beats.
pub const OUTGOING_TAIL_BEATS: f64 = 0.25;
/// Shortest score that counts as a mashup.
pub const MIN_MASHUP_BEATS: f64 = 64.0;
/// Share of a mashup's score during which both decks have to contribute.
pub const MIN_MASHUP_OVERLAP: f64 = 0.6;
/// Share of one of the two songs that a mashup has to play together with the other.
pub const MIN_MASHUP_COVERAGE: f64 = 0.5;
/// Gain (about -14 dB) below which a deck does not count as contributing to a mashup.
const MIN_CONTRIBUTION: f32 = 0.2;
/// The outgoing channel is released over the last part of the plan.
pub(crate) const RELEASE_BEATS: f64 = 0.5;

const LOOP_BEATS: [f64; 9] = [0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
const EPS: f64 = 1e-6;

/// One transition, from the playing deck into a freshly loaded one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    /// Absolute whole beat of the outgoing deck's beatgrid where the plan starts.
    /// Must still be ahead of the playhead. Use multiples of 4 to start on a bar.
    pub start_beat: f64,
    /// Where the incoming song starts, in seconds. Snapped to its nearest beat.
    pub cue_seconds: f64,
    /// Whole number of beats until the handoff, 4..1024.
    pub length_beats: f64,
    /// Timed moves, at most 64.
    pub moves: Vec<Move>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Move {
    /// Beats after the start of the plan, 0..length_beats. Keeps counting while the
    /// outgoing deck loops.
    pub at: f64,
    /// One of set_param, ramp, set_echo, reset_channel, set_loop, resize_loop, exit_loop.
    pub command: Command,
}

/// Every automatable parameter of a channel. `slot` relies on this order.
pub(crate) fn channel_params(deck: DeckId) -> [Param; 12] {
    [
        Param::Volume { deck },
        Param::Trim { deck },
        Param::EqLow { deck },
        Param::EqMid { deck },
        Param::EqHigh { deck },
        Param::Filter { deck },
        Param::StemVocals { deck },
        Param::StemDrums { deck },
        Param::StemInst { deck },
        Param::EchoWet { deck },
        Param::EchoFeedback { deck },
        Param::Tempo { deck },
    ]
}

/// The value a parameter has on an untouched channel.
pub(crate) fn neutral(p: Param) -> f32 {
    match p {
        Param::Volume { .. }
        | Param::StemVocals { .. }
        | Param::StemDrums { .. }
        | Param::StemInst { .. } => 1.0,
        Param::EchoFeedback { .. } => 0.55,
        _ => 0.0,
    }
}

pub(crate) const NEUTRAL_ECHO_BEATS: f64 = 0.75;

/// Tempo (percent) that plays a track of `own` BPM at `bpm`, folding half/double time.
/// Up to [`MATCH_LIMIT`] either way the engine beatmatches. 0 without a usable BPM.
pub fn match_tempo(own: f64, bpm: f64) -> f64 {
    let usable = |x: f64| x.is_finite() && x > 0.0;
    if !usable(own) || !usable(bpm) {
        return 0.0;
    }
    let mut target = bpm;
    while target / own > 1.42 {
        target /= 2.0;
    }
    while target / own < 0.7 {
        target *= 2.0;
    }
    (target / own - 1.0) * 100.0
}

/// Start of the incoming song in seconds: the beat nearest to `seconds`, not before
/// the file begins. This is where the engine starts a plan's `cue_seconds`.
pub fn snap_cue(track: &DeckTrack, seconds: f64) -> f64 {
    if !(track.bpm.is_finite() && track.bpm > 0.0 && track.beat_offset.is_finite()) {
        return seconds.max(0.0);
    }
    let spb = 60.0 / track.bpm;
    let beat = ((seconds - track.beat_offset) / spb).round();
    let first = (-track.beat_offset / spb - EPS).ceil();
    (track.beat_offset + beat.max(first) * spb).max(0.0)
}

// ------------------------------------------------------------------ automation

#[derive(Debug, Clone)]
struct Lane {
    param: Param,
    from: f32,
    to: f32,
    start: f64,
    beats: f64,
    curve: Curve,
}

/// Channel values over the plan's beats. The dry run and the engine share this code,
/// so what was vetted is what plays.
#[derive(Debug, Clone)]
pub(crate) struct Automation {
    values: [[f32; 12]; 2],
    lanes: Vec<Lane>,
}

fn slot(p: Param) -> Option<(usize, usize)> {
    let i = match p {
        Param::Volume { .. } => 0,
        Param::Trim { .. } => 1,
        Param::EqLow { .. } => 2,
        Param::EqMid { .. } => 3,
        Param::EqHigh { .. } => 4,
        Param::Filter { .. } => 5,
        Param::StemVocals { .. } => 6,
        Param::StemDrums { .. } => 7,
        Param::StemInst { .. } => 8,
        Param::EchoWet { .. } => 9,
        Param::EchoFeedback { .. } => 10,
        Param::Tempo { .. } => 11,
        Param::Crossfader | Param::MasterVolume => return None,
    };
    Some((p.deck()?.index(), i))
}

impl Automation {
    /// `value` gives the starting point of every parameter.
    pub fn new(value: impl Fn(Param) -> f32) -> Self {
        Self { values: DeckId::ALL.map(|d| channel_params(d).map(&value)), lanes: Vec::new() }
    }

    pub fn get(&self, p: Param) -> f32 {
        slot(p).map_or(0.0, |(d, i)| self.values[d][i])
    }

    fn put(&mut self, p: Param, v: f32) {
        if let Some((d, i)) = slot(p) {
            self.values[d][i] = v;
        }
    }

    /// Move all running ramps to beat `t`.
    pub fn seek(&mut self, t: f64) {
        let mut lanes = std::mem::take(&mut self.lanes);
        lanes.retain(|l| {
            let x = ((t - l.start) / l.beats).clamp(0.0, 1.0);
            self.put(l.param, l.from + (l.to - l.from) * ease(l.curve, x as f32));
            x < 1.0
        });
        self.lanes = lanes;
    }

    /// Apply a parameter move at beat `at`. The caller has to `seek` there first.
    pub fn apply(&mut self, at: f64, command: &Command) {
        match *command {
            Command::SetParam { param, value } => {
                self.lanes.retain(|l| l.param != param);
                self.put(param, value);
            }
            Command::Ramp { param, to, duration: Duration::Beats { value, .. }, curve } => {
                self.lanes.retain(|l| l.param != param);
                let from = self.get(param);
                self.lanes.push(Lane { param, from, to, start: at, beats: value, curve });
            }
            Command::ResetChannel { deck } => {
                for p in channel_params(deck) {
                    if !matches!(p, Param::Tempo { .. }) {
                        self.lanes.retain(|l| l.param != p);
                        self.put(p, neutral(p));
                    }
                }
            }
            _ => {}
        }
    }

    /// Fader times the loudest stem: is anything of this deck coming through?
    fn audible(&self, deck: DeckId) -> f32 {
        let stems = self
            .get(Param::StemVocals { deck })
            .max(self.get(Param::StemDrums { deck }))
            .max(self.get(Param::StemInst { deck }));
        self.get(Param::Volume { deck }) * stems
    }

    /// Like `audible`, but also sees through a deck hidden by its trim, EQ or filter.
    fn contributes(&self, deck: DeckId) -> bool {
        let eq = self
            .get(Param::EqLow { deck })
            .max(self.get(Param::EqMid { deck }))
            .max(self.get(Param::EqHigh { deck }));
        let cut = (self.get(Param::Trim { deck }) + eq).min(0.0);
        // Close to either end the filter leaves only sub-bass or hiss.
        self.get(Param::Filter { deck }).abs() < 0.9
            && self.audible(deck) * db_to_gain(cut) >= MIN_CONTRIBUTION
    }
}

/// True if this move brings up the fader of `deck`.
pub(crate) fn raises(command: &Command, deck: DeckId) -> bool {
    match *command {
        Command::SetParam { param, value } => param == (Param::Volume { deck }) && value > 0.0,
        Command::Ramp { param, to, .. } => param == (Param::Volume { deck }) && to > 0.0,
        Command::ResetChannel { deck: d } => d == deck,
        _ => false,
    }
}

/// Order of execution. An exit comes first on its beat, so a loop ending there plays on.
pub(crate) fn sorted(moves: &[Move]) -> Vec<Move> {
    let mut moves = moves.to_vec();
    let key = |m: &Move| !matches!(m.command, Command::ExitLoop { .. });
    moves.sort_by(|a, b| a.at.total_cmp(&b.at).then(key(a).cmp(&key(b))));
    moves
}

// --------------------------------------------------------------------- dry run

/// The outgoing playhead in beats since the start of the plan.
struct Head {
    at: f64,
    pos: f64,
    /// Start, length.
    region: Option<(f64, f64)>,
    furthest: f64,
}

impl Head {
    fn seek(&mut self, t: f64) {
        self.pos += t - self.at;
        self.at = t;
        if let Some((start, len)) = self.region {
            if self.pos >= start + len - EPS {
                self.furthest = self.furthest.max(start + len);
                self.wrap(start, len);
            }
        }
        self.furthest = self.furthest.max(self.pos);
    }

    fn wrap(&mut self, start: f64, len: f64) {
        let into = (self.pos - start).rem_euclid(len);
        self.pos = start + if len - into < EPS { 0.0 } else { into };
    }

    /// Back on the beat count, or still inside a loop shorter than a beat?
    fn in_phase(&self) -> bool {
        let off = self.at - self.pos;
        self.region.is_some_and(|(_, len)| len < 1.0) || (off - off.round()).abs() < 1e-3
    }
}

/// What the dry run needs to know about the decks.
pub(crate) struct Setup<'a> {
    pub from: DeckId,
    pub incoming: &'a DeckTrack,
    /// Playable seconds of the incoming song.
    pub incoming_seconds: f64,
    pub from_bpm: f64,
    /// Outgoing playhead and end of the song, in absolute beats.
    pub now: f64,
    pub end: f64,
    /// Length of the whole outgoing song in beats.
    pub from_beats: f64,
    /// By deck index.
    pub stems: [bool; 2],
    /// Outgoing channel as it is, incoming channel muted and neutral.
    pub automation: Automation,
}

/// A vetted plan.
pub(crate) struct Vetted {
    pub start_beat: f64,
    pub cue_seconds: f64,
    pub matched: bool,
    pub moves: Vec<Move>,
}

/// Check a plan against every rule, and with `mashup` against those for mashups too.
pub(crate) fn vet(setup: Setup, plan: &Plan, mashup: bool) -> Result<Vetted, String> {
    let Setup { from, incoming, incoming_seconds, from_bpm, now, end, from_beats, stems, mut automation } = setup;
    let to = from.other();
    let length = plan.length_beats;

    if ![plan.start_beat, plan.cue_seconds, length].into_iter().all(f64::is_finite) {
        return Err("start_beat, cue_seconds and length_beats must be finite numbers".into());
    }
    if length.fract() != 0.0 || !(MIN_LENGTH_BEATS..=MAX_LENGTH_BEATS).contains(&length) {
        return Err(format!(
            "length_beats must be a whole number from {MIN_LENGTH_BEATS} to {MAX_LENGTH_BEATS}"
        ));
    }
    if mashup && length < MIN_MASHUP_BEATS {
        return Err(format!("a mashup needs length_beats of at least {MIN_MASHUP_BEATS}"));
    }
    let start_beat = plan.start_beat.round();
    if (plan.start_beat - start_beat).abs() > 1e-3 {
        return Err(format!("start_beat {} must be a whole beat of the outgoing beatgrid", plan.start_beat));
    }
    if start_beat < now + MIN_LEAD_BEATS {
        return Err(format!("start_beat {start_beat} is not in the future: the outgoing deck is at beat {now:.2}"));
    }
    let grid = |bpm: f64| bpm.is_finite() && (20.0..=400.0).contains(&bpm);
    if !grid(incoming.bpm) || !incoming.beat_offset.is_finite() || !incoming_seconds.is_finite() {
        return Err("the incoming track has no usable beatgrid: analyze it first".into());
    }
    if plan.cue_seconds < 0.0 || plan.cue_seconds >= incoming_seconds {
        return Err(format!("cue_seconds must be inside the incoming track (0 to {incoming_seconds:.1})"));
    }
    let cue_seconds = snap_cue(incoming, plan.cue_seconds);
    if plan.moves.is_empty() || plan.moves.len() > MAX_MOVES {
        return Err(format!("a plan needs 1 to {MAX_MOVES} moves"));
    }
    for (i, m) in plan.moves.iter().enumerate() {
        check_move(m, from, length, stems).map_err(|e| format!("move {i} (at beat {}): {e}", m.at))?;
    }

    // Play the plan through on paper, in quarter beats.
    let moves = sorted(&plan.moves);
    let bpm_at = |a: &Automation| from_bpm * (1.0 + a.get(Param::Tempo { deck: from }) as f64 / 100.0);
    let first_tempo = match_tempo(incoming.bpm, bpm_at(&automation));
    let matched = first_tempo.abs() <= MATCH_LIMIT;
    if mashup && !matched {
        return Err(format!(
            "a mashup needs songs that can be beatmatched: the incoming one would have to change its \
             tempo by {first_tempo:.1} %, the limit is {MATCH_LIMIT}"
        ));
    }
    // Incoming beats per outgoing beat: 1, or a power of two for half/double time.
    let ratio = incoming.bpm * (1.0 + first_tempo / 100.0) / bpm_at(&automation);

    let mut head = Head { at: 0.0, pos: 0.0, region: None, furthest: 0.0 };
    let mut launched = matched;
    let (mut incoming_beats, mut silence, mut clash) = (0.0, 0.0, 0.0);
    let bends = matched && bends_tempo(&moves);
    // Beats with both decks contributing, and how much new outgoing music they cover.
    let (mut together, mut overlap, mut covered, mut heard) = (false, 0.0, 0.0, 0.0);
    let mut shaped = false;
    let mut next = 0;
    for step in 0..=(length * 4.0) as usize {
        let t = step as f64 / 4.0;
        while let Some(m) = moves.get(next).filter(|m| m.at <= t) {
            next += 1;
            let fail = |e: &str| Err(format!("{} at beat {}: {e}", name(&m.command), m.at));
            automation.seek(m.at);
            shaped |= shapes(&automation, &m.command);
            launched |= raises(&m.command, to);
            automation.apply(m.at, &m.command);

            head.seek(m.at);
            match m.command {
                Command::SetLoop { beats, .. } => head.region = Some((head.pos, beats)),
                Command::ResizeLoop { factor, .. } => {
                    let Some((start, len)) = head.region else {
                        return fail("no loop is running, use set_loop first");
                    };
                    let len = len * factor;
                    if !LOOP_BEATS.contains(&len) {
                        return fail(&format!("the loop would be {len} beats long, allowed are {LOOP_BEATS:?}"));
                    }
                    head.region = Some((start, len));
                    if head.pos >= start + len - EPS {
                        head.wrap(start, len);
                    }
                }
                Command::ExitLoop { .. } => {
                    let Some((start, len)) = head.region.take() else {
                        return fail("no loop is running, use set_loop first");
                    };
                    // Back at the start means a lap just ended: play on instead of repeating.
                    if len >= 1.0 && (head.pos - start).abs() < EPS {
                        head.pos += len;
                    }
                }
                _ => {}
            }
            if !head.in_phase() {
                return fail("this leaves the outgoing deck off the beat, do it a whole number of beats after the loop started");
            }
        }
        automation.seek(t);
        head.seek(t);
        if together {
            covered += head.furthest - heard;
        }
        heard = head.furthest;

        if bends {
            let follow = (ratio * bpm_at(&automation) / incoming.bpm - 1.0) * 100.0;
            if follow.abs() > 12.0 {
                return Err(format!("the outgoing tempo at beat {t} would bend the beatmatched incoming deck by {follow:.1} %, the limit is 12"));
            }
        }
        if step as f64 == length * 4.0 {
            break;
        }
        together = mashup && automation.contributes(from) && automation.contributes(to);
        if together {
            overlap += 0.25;
        }
        let (out, inc) = (automation.audible(from), if launched { automation.audible(to) } else { 0.0 });
        silence = if out < 0.05 && inc < 0.05 { silence + 0.25 } else { 0.0 };
        if silence > 4.0 {
            return Err(format!("both decks are silent for more than 4 beats up to beat {t}"));
        }
        if !matched
            && out > 0.1
            && inc > 0.1
            && match_tempo(incoming.bpm, bpm_at(&automation)).abs() > 2.0
        {
            clash += 0.25;
            if clash > 2.0 {
                return Err(format!(
                    "the tempos are too far apart to beatmatch ({first_tempo:.1} %, limit {MATCH_LIMIT}): \
                     overlap the decks for at most 2 beats or ramp the outgoing tempo onto the incoming BPM first"
                ));
            }
        }
        if launched {
            incoming_beats += 0.25 * if matched { ratio } else { incoming.bpm / bpm_at(&automation) };
        }
    }

    if !shaped {
        return Err("this is a bare crossfade: shape it with a loop, EQ, filter, stems or echo".into());
    }
    if automation.audible(to) < 0.7 {
        return Err("the incoming deck must be up by the end: raise its volume to 1 before length_beats".into());
    }
    let reached = start_beat + head.furthest;
    let over = reached - (end - OUTGOING_TAIL_BEATS);
    if over > 0.0 {
        return Err(format!(
            "the outgoing track ends at beat {end:.2}. A plan may play it up to beat {}, but this one reaches beat \
             {reached}, {} too many, with loops already holding it back for {} beats. Start that much earlier, \
             shorten the plan or repeat a loop for longer",
            (end - OUTGOING_TAIL_BEATS).floor(),
            over.ceil(),
            length - head.furthest
        ));
    }
    let left = (incoming_seconds - cue_seconds) * incoming.bpm / 60.0 - incoming_beats;
    if left < MIN_REMAINING_BEATS {
        return Err(format!(
            "cue_seconds leaves only {:.0} incoming beats after the handoff, at least {MIN_REMAINING_BEATS} are needed",
            left.max(0.0)
        ));
    }
    if mashup {
        if overlap < MIN_MASHUP_OVERLAP * length {
            return Err(format!(
                "both decks contribute together for only {overlap} of {length} beats, a mashup needs at least {:.0} %: \
                 bring the quieter deck up sooner (volume, stems, EQ, filter) and keep it up longer",
                MIN_MASHUP_OVERLAP * 100.0
            ));
        }
        // Both songs in outgoing beats. Without loops, half of the shorter one is enough.
        let incoming_total = incoming_seconds * incoming.bpm / 60.0 / ratio;
        let (out, inc) = (covered / from_beats, overlap / incoming_total);
        if out.max(inc) < MIN_MASHUP_COVERAGE - EPS {
            return Err(format!(
                "the overlap covers only {:.0} % of the outgoing and {:.0} % of the incoming song (a repeating loop \
                 adds nothing to the outgoing one), a mashup needs {:.0} % of either: overlap about {:.0} beats, \
                 half of the shorter song, and start early enough in both",
                out * 100.0,
                inc * 100.0,
                MIN_MASHUP_COVERAGE * 100.0,
                (MIN_MASHUP_COVERAGE * from_beats.min(incoming_total)).ceil()
            ));
        }
    }
    Ok(Vetted { start_beat, cue_seconds, matched, moves })
}

fn bends_tempo(moves: &[Move]) -> bool {
    moves.iter().any(|m| matches!(m.command, Command::Ramp { param: Param::Tempo { .. }, .. }))
}

/// Does this move audibly do more than ride a fader?
fn shapes(a: &Automation, command: &Command) -> bool {
    match *command {
        Command::SetLoop { .. } => true,
        Command::SetParam { param, value: to } | Command::Ramp { param, to, .. } => {
            let (lo, hi) = param.range();
            let effect = !matches!(
                param,
                Param::Volume { .. } | Param::Tempo { .. } | Param::EchoFeedback { .. }
            );
            effect && (to - a.get(param)).abs() >= 0.05 * (hi - lo)
        }
        _ => false,
    }
}

fn name(c: &Command) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.get("type")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "command".into())
}

/// Everything that can be said about a move on its own.
fn check_move(m: &Move, from: DeckId, length: f64, stems: [bool; 2]) -> Result<(), String> {
    if !(0.0..=length).contains(&m.at) {
        return Err(format!("`at` must be from 0 to length_beats ({length})"));
    }
    let check_param = |param: Param, value: f32| -> Result<(), String> {
        let (lo, hi) = param.range();
        if !(lo..=hi).contains(&value) {
            return Err(format!("{param:?} must be from {lo} to {hi}"));
        }
        match param {
            Param::Crossfader | Param::MasterVolume | Param::Trim { .. } => {
                Err(format!("{param:?} is off limits in a plan, use the channel volume"))
            }
            Param::StemVocals { deck } | Param::StemDrums { deck } | Param::StemInst { deck }
                if !stems[deck.index()] =>
            {
                Err(format!("deck {deck:?} has no separated stems, use the EQ instead"))
            }
            _ => Ok(()),
        }
    };
    let check_loop_deck = |deck: DeckId| {
        if deck == from {
            Ok(())
        } else {
            Err(format!("only the outgoing deck ({from:?}) can be looped"))
        }
    };
    match m.command {
        Command::SetParam { param: Param::Tempo { .. }, .. } => {
            Err("tempo can't jump, ramp it over at least 4 beats".into())
        }
        Command::SetParam { param, value } => check_param(param, value),
        Command::Ramp { param, to, duration, .. } => {
            check_param(param, to)?;
            let beats = match duration {
                Duration::Beats { value, deck } if deck.unwrap_or(from) == from => value,
                _ => return Err(format!("ramp durations must be in beats of the outgoing deck ({from:?})")),
            };
            if !(beats > 0.0 && m.at + beats <= length + EPS) {
                return Err(format!("the ramp must last longer than 0 beats and finish by beat {length}"));
            }
            if let Param::Tempo { deck } = param {
                if deck != from {
                    return Err("the engine sets the incoming tempo, only the outgoing one can be ramped".into());
                }
                if to.abs() > 20.0 || beats < 4.0 {
                    return Err("tempo ramps must stay within -20 to 20 % and last at least 4 beats".into());
                }
            }
            Ok(())
        }
        Command::SetEcho { beats, .. } => {
            if (0.0625..=4.0).contains(&beats) {
                Ok(())
            } else {
                Err("echo beats must be from 0.0625 to 4".into())
            }
        }
        Command::ResetChannel { .. } => Ok(()),
        Command::SetLoop { deck, beats } => {
            check_loop_deck(deck)?;
            if LOOP_BEATS.contains(&beats) {
                Ok(())
            } else {
                Err(format!("loop beats must be one of {LOOP_BEATS:?}"))
            }
        }
        Command::ResizeLoop { deck, factor } => {
            check_loop_deck(deck)?;
            if factor.is_finite() && factor > 0.0 {
                Ok(())
            } else {
                Err("factor must be > 0".into())
            }
        }
        Command::ExitLoop { deck } => check_loop_deck(deck),
        _ => Err(format!(
            "{} is not allowed in a plan, use set_param, ramp, set_echo, reset_channel, set_loop, resize_loop or exit_loop",
            name(&m.command)
        )),
    }
}
