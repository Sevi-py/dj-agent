//! Plays a vetted [`Plan`] on the decks. Beats are counted on the outgoing deck as
//! distance travelled, so moves keep coming while it loops. All alignment is done
//! here: a plan can't move the incoming deck off the beat.
use std::sync::Arc;

use super::{Deck, Engine, LoopRegion, Ramp, BLOCK};
use crate::buffer::{StemBuffers, TrackBuffers};
use crate::deck::{ChannelParams, Smoothed, DECLICK_SECONDS};
use crate::dsp::ease;
use crate::performance::{
    channel_params, neutral, raises, vet, Automation, Move, Plan, Setup, Vetted, NEUTRAL_ECHO_BEATS,
    RELEASE_BEATS,
};
use crate::protocol::{Command, Curve, DeckId, DeckTrack, Param};

/// Beats the outgoing deck may be past the start. More means it was moved there.
const MAX_LATE: f64 = 0.1;
/// Beats over which the incoming channel settles to neutral after the handoff.
const SETTLE_BEATS: f64 = 4.0;
/// Seconds of listening time a guarded seek keeps clear of an armed start.
const SEEK_LEAD_SECONDS: f64 = 0.5;
/// Seconds of the song a guarded seek leaves at the end.
const SEEK_TAIL_SECONDS: f64 = 1.0;

pub(super) struct Performance {
    from: DeckId,
    start: f64,
    /// Incoming start in frames.
    cue: f64,
    beats: f64,
    matched: bool,
    moves: Vec<Move>,
    next: usize,
    live: Option<Live>,
}

/// Exists once the first beat is reached. Nothing is changed before that.
struct Live {
    /// Beats travelled since the start.
    elapsed: f64,
    /// Incoming beats per outgoing beat.
    ratio: f64,
    launched: bool,
    automation: Automation,
    saved: Saved,
}

struct Saved {
    channels: [SavedChannel; 2],
    master: Option<DeckId>,
    position: f64,
    crossfader: f32,
}

struct SavedChannel {
    params: [f32; 12],
    echo_beats: f64,
    loop_region: Option<LoopRegion>,
    sync_lock: bool,
}

impl Performance {
    /// Advance the beat count by a rendered block.
    pub(super) fn count(&mut self, decks: &[Deck; 2], frames: usize) {
        if let Some(live) = &mut self.live {
            let d = &decks[self.from.index()];
            if d.playing {
                live.elapsed += d.last_rate * frames as f64 / d.frames_per_beat();
            }
        }
    }
}

impl Engine {
    /// Check a plan before its track is loaded. `incoming` is the track that will go on
    /// the other deck and `has_stems` whether it has separated stems. Changes nothing.
    pub fn validate_performance(
        &self,
        from: DeckId,
        source_id: &str,
        incoming: &DeckTrack,
        has_stems: bool,
        plan: &Plan,
    ) -> Result<(), String> {
        self.vet_performance(from, source_id, incoming, incoming.duration, has_stems, plan, false).map(|_| ())
    }

    /// Like [`Engine::validate_performance`], for a plan meant as a long two-deck mashup: the
    /// songs must beatmatch and play together for most of the score and half of one song.
    /// A plan that passes is installed or armed like any other.
    pub fn validate_mashup(
        &self,
        from: DeckId,
        source_id: &str,
        incoming: &DeckTrack,
        has_stems: bool,
        plan: &Plan,
    ) -> Result<(), String> {
        self.vet_performance(from, source_id, incoming, incoming.duration, has_stems, plan, true).map(|_| ())
    }

    /// Queue a plan once the incoming track (and its stems, if used) is installed.
    /// Everything is checked again, since the outgoing deck has moved on.
    pub fn arm_performance(
        &mut self,
        from: DeckId,
        source_id: &str,
        incoming_id: &str,
        plan: Plan,
    ) -> Result<(), String> {
        let d = self.deck(from.other());
        let (Some(track), Some(audio)) = (&d.track, &d.audio) else {
            return Err(format!("deck {:?} has no track loaded", from.other()));
        };
        if track.id != incoming_id {
            return Err(format!("deck {:?} has '{}' loaded instead of '{incoming_id}'", from.other(), track.id));
        }
        if d.loading {
            return Err(format!("deck {:?} is still loading", from.other()));
        }
        let has_stems = d.stems.is_some();
        self.performance = Some(self.build_performance(from, source_id, track, audio, has_stems, &plan)?);
        Ok(())
    }

    /// Check a plan against the decoded audio, then install the track and arm the plan in
    /// one step. On an error nothing has changed, on the decks or otherwise. Returns the
    /// replaced buffers like [`Engine::install_track`]. Keep clones of `audio` and `stems`
    /// until the audio lock is released, so a rejected song isn't freed under it.
    #[allow(clippy::type_complexity)]
    pub fn install_performance(
        &mut self,
        from: DeckId,
        source_id: &str,
        track: DeckTrack,
        audio: Arc<TrackBuffers>,
        stems: Option<Arc<StemBuffers>>,
        plan: Plan,
    ) -> Result<(Option<Arc<TrackBuffers>>, Option<Arc<StemBuffers>>), String> {
        let performance =
            self.build_performance(from, source_id, &track, &audio, stems.is_some(), &plan)?;
        let old = self.install_track(from.other(), track, audio, stems);
        self.performance = Some(performance);
        Ok(old)
    }

    /// Whether [`Engine::install_opening`] may replace both decks: nothing plays, loads or is
    /// about to happen. Only a master volume fade may be running.
    pub fn ready_for_opening(&self) -> Result<(), String> {
        let why = if self.decks.iter().any(|d| d.playing || d.is_jumping()) {
            "a song is already playing"
        } else if self.decks.iter().any(|d| d.loading) {
            "a song is still loading"
        } else if self.mix.is_some() || self.performance.is_some() {
            "another transition is already planned"
        } else if !self.scheduled.is_empty() {
            "clear the scheduled commands first, they would interrupt the mix"
        } else if self.ramps.iter().any(|r| r.param != Param::MasterVolume) {
            "a fade is still running, wait for it to finish or cancel it"
        } else {
            return Ok(());
        };
        Err(why.into())
    }

    /// Start a set straight into an armed plan. `staged` is a private engine whose outgoing deck
    /// already plays, with the plan installed but not begun. This swaps in its decks and plan, with
    /// the crossfader centred and the outgoing deck as master. Master volume, quantize, keylock and
    /// the output stay as they are. On an error nothing has changed. Afterwards `staged` holds the
    /// replaced decks: drop it once the audio lock is released.
    pub fn install_opening(&mut self, staged: &mut Engine) -> Result<(), String> {
        self.ready_for_opening()?;
        let from = match &staged.performance {
            Some(p) if p.live.is_none() => p.from,
            _ => return Err("the opening has no plan waiting to start".into()),
        };
        let (a, b) = (staged.deck(from), staged.deck(from.other()));
        if staged.sr != self.sr
            || !a.has_track()
            || !a.playing
            || a.is_jumping()
            || !b.has_track()
            || b.playing
            || staged.mix.is_some()
            || !staged.scheduled.is_empty()
            || !staged.ramps.is_empty()
        {
            return Err("the opening isn't ready to play".into());
        }
        std::mem::swap(&mut self.decks, &mut staged.decks);
        for (d, old) in self.decks.iter_mut().zip(&staged.decks) {
            d.keylock = old.keylock;
        }
        self.performance = staged.performance.take();
        // Nothing is audible yet, so it can snap.
        self.crossfader = Smoothed::new(0.0);
        self.master_deck = Some(from);
        Ok(())
    }

    fn build_performance(
        &self,
        from: DeckId,
        source_id: &str,
        track: &DeckTrack,
        audio: &TrackBuffers,
        has_stems: bool,
        plan: &Plan,
    ) -> Result<Performance, String> {
        let Some((_, last)) = audio.main.active else {
            return Err("the incoming track is silent".into());
        };
        let sr = self.sr as f64;
        let Vetted { start_beat, cue_seconds, matched, moves } =
            self.vet_performance(from, source_id, track, audio.frames() as f64 / sr, has_stems, plan, false)?;
        let cue = cue_seconds * sr;
        if cue >= last as f64 {
            return Err("there is no music left after cue_seconds".into());
        }
        Ok(Performance {
            from,
            start: start_beat,
            cue,
            beats: plan.length_beats,
            matched,
            moves,
            next: 0,
            live: None,
        })
    }

    /// Score beats, independent of the file playhead during a loop.
    pub fn performance_elapsed(&self) -> Option<f64> {
        self.performance.as_ref()?.live.as_ref().map(|live| live.elapsed)
    }

    pub fn performance_active(&self) -> bool {
        self.performance.is_some()
    }

    /// Move a deck to a position in seconds of its song. Unlike [`Command::Seek`] this keeps an
    /// armed plan, and refuses whatever could disturb it. On an error nothing has changed.
    pub fn seek_guarded(&mut self, deck: DeckId, track_id: &str, seconds: f64) -> Result<(), String> {
        let d = self.deck(deck);
        if !d.has_track() || self.loaded_track_id(deck) != Some(track_id) {
            return Err(format!("deck {deck:?} no longer has '{track_id}' loaded"));
        }
        if d.loading {
            return Err(format!("deck {deck:?} is still loading"));
        }
        if d.is_jumping() {
            return Err(format!("deck {deck:?} is still jumping or stopping, try again in a moment"));
        }
        if self.mix.is_some() {
            return Err("the Auto DJ has a mix planned, cancel it first".into());
        }
        if !self.scheduled.is_empty() {
            return Err("clear the scheduled commands first, a jump could set them off".into());
        }
        if d.loop_region.is_some_and(|l| l.active) {
            return Err(format!("exit the loop on deck {deck:?} first"));
        }
        // Also the other deck's: this one may be following it.
        if self.ramps.iter().any(|r| matches!(r.param, Param::Tempo { .. })) {
            return Err("a tempo fade is still running, wait for it to finish".into());
        }
        let last = d.secs(d.frames()) - SEEK_TAIL_SECONDS;
        if !(0.0..=last).contains(&seconds) {
            return Err(format!("the position must be from 0 to {last:.1} s of the song"));
        }
        if let Some(p) = &self.performance {
            if p.live.is_some() {
                return Err("a transition is running".into());
            }
            if p.from != deck {
                return Err(format!("deck {deck:?} is cued for the armed transition"));
            }
            let start = d.secs(d.frames_at_beat(p.start));
            let latest = start - SEEK_LEAD_SECONDS * d.base_rate();
            // The playhead still moves while it fades out for the jump.
            if d.secs(d.pos) > latest {
                return Err("the armed transition is about to start".into());
            }
            if seconds > latest {
                return Err(format!("the armed transition starts at {start:.1} s, stay before that or cancel it first"));
            }
            // Arming made sure that fades end before the start. Keep it that way.
            let wait = (start - seconds) / d.base_rate() * self.sr as f64;
            if self.ramps.iter().any(|r| {
                r.param != Param::MasterVolume && (r.start + r.frames).saturating_sub(self.clock) as f64 > wait
            }) {
                return Err("a fade would still be running when the armed transition starts".into());
            }
        }
        let d = self.deck_mut(deck);
        d.jump_to(d.frames_of(seconds));
        Ok(())
    }

    /// Drop the plan. If it is already playing, the outgoing deck gets its settings back
    /// and the incoming deck returns to where it was, paused.
    pub fn cancel_performance(&mut self) {
        let Some(Performance { from, live: Some(live), .. }) = self.performance.take() else { return };
        let to = from.other();
        let saved = live.saved;
        self.master_deck = saved.master;
        self.crossfader.target = saved.crossfader;
        for id in DeckId::ALL {
            let s = &saved.channels[id.index()];
            self.restore_channel(id, s);
            self.deck_mut(id).sync_lock = s.sync_lock;
        }
        self.deck_mut(from).set_echo_beats(saved.channels[from.index()].echo_beats);
        let b = self.deck_mut(to);
        b.jump_to(saved.position);
        b.pause_with_tail();
    }

    pub(super) fn cancel_transition(&mut self) {
        self.cancel_mix();
        self.cancel_performance();
    }

    pub(super) fn reset_channel(&mut self, deck: DeckId) {
        for p in channel_params(deck) {
            if !matches!(p, Param::Tempo { .. }) {
                self.ramps.retain(|r| r.param != p);
                self.set_param_value(p, neutral(p));
            }
        }
        self.deck_mut(deck).set_echo_beats(NEUTRAL_ECHO_BEATS);
    }

    #[allow(clippy::too_many_arguments)]
    fn vet_performance(
        &self,
        from: DeckId,
        source_id: &str,
        incoming: &DeckTrack,
        incoming_seconds: f64,
        has_stems: bool,
        plan: &Plan,
        mashup: bool,
    ) -> Result<Vetted, String> {
        if self.mix.is_some() || self.performance.is_some() {
            return Err("another transition is already running".into());
        }
        let (a, b) = (self.deck(from), self.deck(from.other()));
        let Some(track) = a.track.as_ref().filter(|_| a.has_track()) else {
            return Err(format!("deck {from:?} has no track loaded"));
        };
        if track.id != source_id {
            return Err(format!("deck {from:?} is playing '{}', not '{source_id}'", track.id));
        }
        if !a.playing || a.loading || a.is_jumping() {
            return Err(format!("the outgoing deck {from:?} must be playing"));
        }
        if b.playing {
            return Err(format!("the incoming deck {:?} must be stopped", from.other()));
        }
        if a.loop_region.is_some_and(|l| l.active) {
            return Err("exit the loop on the outgoing deck first".into());
        }
        if !(track.bpm.is_finite() && (20.0..=400.0).contains(&track.bpm) && track.beat_offset.is_finite()) {
            return Err("the outgoing track has no usable beatgrid: analyze it first".into());
        }
        if a.params.volume.target * self.outgoing_gain(from) < 0.05 {
            return Err("the outgoing deck is faded out, bring up its volume or the crossfader first".into());
        }
        if !self.scheduled.is_empty() {
            return Err("clear the scheduled commands first, they would interrupt the transition".into());
        }
        let wait = (plan.start_beat - a.beat()) * 60.0 / a.effective_bpm() * self.sr as f64;
        if self.ramps.iter().any(|r| {
            r.param != Param::MasterVolume && (r.start + r.frames).saturating_sub(self.clock) as f64 > wait
        }) {
            return Err("a fade is still running at start_beat, start later or cancel it first".into());
        }
        // Fades that finish in time count with where they end.
        let settled = |p| self.ramps.iter().find(|r| r.param == p).map_or(self.param_value(p), |r| r.to);
        let mut stems = [has_stems; 2];
        stems[from.index()] = a.stems.is_some();
        let setup = Setup {
            from,
            incoming,
            incoming_seconds,
            from_bpm: track.bpm,
            now: a.beat(),
            end: a.beat_at(a.frames()),
            from_beats: a.frames() / a.frames_per_beat(),
            stems,
            automation: opening(from, settled),
        };
        vet(setup, plan, mashup)
    }

    /// How much the crossfader lets through of the outgoing deck.
    fn outgoing_gain(&self, from: DeckId) -> f32 {
        let x = self.crossfader.target * if from == DeckId::A { 1.0 } else { -1.0 };
        (x.max(0.0) * std::f32::consts::FRAC_PI_2).cos()
    }

    fn save_channel(&self, deck: DeckId) -> SavedChannel {
        let d = self.deck(deck);
        SavedChannel {
            params: channel_params(deck).map(|p| self.param_value(p)),
            echo_beats: d.echo_beats,
            loop_region: d.loop_region,
            sync_lock: d.sync_lock,
        }
    }

    fn restore_channel(&mut self, deck: DeckId, saved: &SavedChannel) {
        for (p, v) in channel_params(deck).into_iter().zip(saved.params) {
            self.set_param_value(p, v);
        }
        let d = self.deck_mut(deck);
        d.echo_beats = saved.echo_beats;
        d.loop_region = saved.loop_region;
    }

    /// First beat: take over both channels. `elapsed` is how far into the block it fell.
    fn begin_performance(&mut self, p: &Performance, elapsed: f64) -> Live {
        let (from, to) = (p.from, p.from.other());
        let saved = Saved {
            channels: DeckId::ALL.map(|d| self.save_channel(d)),
            master: self.master_deck,
            position: self.deck(to).pos,
            crossfader: self.crossfader.target,
        };
        self.master_deck = Some(from);
        for d in &mut self.decks {
            d.sync_lock = false;
            d.sync_correction = 0.0;
        }
        let bpm = self.deck(from).effective_bpm();
        let b = self.deck_mut(to);
        // Stopped and silent, so the strip can snap to muted and neutral.
        b.params = ChannelParams { volume: Smoothed::new(0.0), ..Default::default() };
        b.set_echo_beats(NEUTRAL_ECHO_BEATS);
        b.loop_region = None;
        b.jog_pending = 0.0;
        b.tempo = 0.0;
        if p.matched {
            let tempo = self.tempo_to_match(to, bpm);
            self.deck_mut(to).tempo = tempo;
        }
        let ratio = self.deck(to).effective_bpm() / bpm;
        if p.matched {
            self.launch(to, p.cue, elapsed * ratio);
        }
        Live {
            elapsed,
            ratio,
            launched: p.matched,
            automation: opening(from, |q| self.param_value(q)),
            saved,
        }
    }

    /// Start the incoming deck at its cue, `late` incoming beats ago.
    fn launch(&mut self, to: DeckId, cue: f64, late: f64) {
        let b = self.deck_mut(to);
        b.jump_to(cue + late * b.frames_per_beat());
        b.play();
    }

    /// Loop moves, placed exactly on their beat, which was `late` beats ago.
    fn perform_loop(&mut self, from: DeckId, command: &Command, late: f64) {
        let d = self.deck_mut(from);
        let fpb = d.frames_per_beat();
        // Rounding can leave the playhead a hair before a loop end it has reached.
        if let Some(l) = d.loop_region.filter(|l| l.active && late >= 0.0) {
            if (l.end - 1.0..l.end).contains(&d.pos) {
                d.pos -= l.len();
            }
        }
        match *command {
            Command::SetLoop { beats, .. } => {
                let start = d.pos - late * fpb;
                let end = start + beats * fpb;
                d.loop_region = Some(LoopRegion { start, end, beats: Some(beats), active: true });
            }
            Command::ResizeLoop { factor, .. } => {
                let pos = d.pos;
                // The jump happens after a short fade. Include it to stay in time.
                let fade = DECLICK_SECONDS as f64 * self.sr as f64 * self.deck(from).base_rate();
                let d = self.deck_mut(from);
                let Some(l) = d.loop_region.as_mut() else { return };
                let len = l.len() * factor;
                l.end = l.start + len;
                l.beats = Some(len / fpb);
                let start = l.start;
                if pos >= start + len {
                    d.jump_to(start + (pos + fade - start).rem_euclid(len));
                }
            }
            Command::ExitLoop { .. } => {
                if let Some(l) = d.loop_region.as_mut() {
                    l.active = false;
                }
            }
            _ => {}
        }
    }

    pub(super) fn advance_performance(&mut self) {
        let Some(mut p) = self.performance.take() else { return };
        let (from, to) = (p.from, p.from.other());
        let mut live = match p.live.take() {
            Some(live) => live,
            None => {
                let late = self.deck(from).beat() - p.start;
                if !self.deck(from).playing || late > MAX_LATE {
                    self.log("planned transition dropped: the outgoing deck missed its start");
                    return;
                }
                if late < 0.0 {
                    self.performance = Some(p);
                    return;
                }
                self.begin_performance(&p, late)
            }
        };

        let t = live.elapsed;
        let d = self.deck(from);
        let block = BLOCK as f64 * d.base_rate() / d.frames_per_beat();
        while let Some(m) = p.moves.get(p.next) {
            // Leave a loop right before its end, not after the first frames of a repeat.
            let exit = matches!(m.command, Command::ExitLoop { .. })
                && self.deck(from).loop_region.is_some_and(|l| l.beats.unwrap_or(0.0) >= 1.0);
            if m.at > t + if exit { block } else { 0.0 } {
                break;
            }
            p.next += 1;
            live.automation.seek(m.at);
            live.automation.apply(m.at, &m.command);
            match m.command {
                Command::SetEcho { deck, beats } => self.deck_mut(deck).set_echo_beats(beats),
                Command::ResetChannel { deck } => self.deck_mut(deck).set_echo_beats(NEUTRAL_ECHO_BEATS),
                _ => self.perform_loop(from, &m.command, t - m.at),
            }
            if !live.launched && raises(&m.command, to) {
                live.launched = true;
                let d = self.deck(from);
                let beats = (t - m.at).max(0.0) * self.deck(to).effective_bpm() / d.effective_bpm();
                self.launch(to, p.cue, beats);
                // Silent until now: open at once, or the fader would swallow the attack.
                let volume = live.automation.get(Param::Volume { deck: to });
                self.deck_mut(to).params.volume = Smoothed::new(volume);
            }
        }

        live.automation.seek(t);
        for q in channel_params(from).into_iter().chain(channel_params(to)) {
            if q != (Param::Tempo { deck: to }) {
                self.set_param_value(q, live.automation.get(q));
            }
        }
        if p.matched {
            // Same ratio at any outgoing tempo, so the beats stay together.
            let bpm = live.ratio * self.deck(from).effective_bpm();
            let b = self.deck_mut(to);
            b.tempo = ((bpm / b.track_bpm() - 1.0) * 100.0) as f32;
        }
        // Bring the crossfader to the centre, gently if that makes the outgoing deck louder.
        let side = if from == DeckId::A { 1.0 } else { -1.0 };
        let x = live.saved.crossfader;
        self.crossfader.target = if x * side > 0.0 { x * (1.0 - ease(Curve::Smooth, t as f32)) } else { 0.0 };

        if t >= p.beats || !self.deck(from).playing {
            self.hand_over(&p, live);
            return;
        }
        let release = (t - (p.beats - RELEASE_BEATS)) / RELEASE_BEATS;
        let volume = Param::Volume { deck: from };
        let v = live.automation.get(volume) * (1.0 - ease(Curve::Smooth, release as f32));
        self.set_param_value(volume, v);
        p.live = Some(live);
        self.performance = Some(p);
    }

    /// Last beat: stop the outgoing deck and leave the incoming one solo and neutral.
    fn hand_over(&mut self, p: &Performance, live: Live) {
        let (from, to) = (p.from, p.from.other());
        if !live.launched {
            self.launch(to, p.cue, 0.0);
        }
        self.crossfader.target = 0.0;
        self.deck_mut(from).pause_with_tail();
        self.restore_channel(from, &live.saved.channels[from.index()]);
        self.master_deck = Some(to);

        // Whatever the plan left off neutral glides there. The tempo stays.
        let d = self.deck(to);
        let frames = (SETTLE_BEATS * 60.0 / d.effective_bpm() * self.sr as f64) as u64;
        for param in channel_params(to) {
            let (value, goal) = (self.param_value(param), neutral(param));
            if !matches!(param, Param::Tempo { .. }) && value != goal {
                self.ramps.retain(|r| r.param != param);
                self.ramps.push(Ramp {
                    param,
                    from: value,
                    to: goal,
                    start: self.clock,
                    frames,
                    curve: Curve::Smooth,
                });
            }
        }
    }
}

/// Channel settings at the first beat: outgoing as it is, incoming muted and neutral.
fn opening(from: DeckId, outgoing: impl Fn(Param) -> f32) -> Automation {
    Automation::new(|p| match p {
        Param::Volume { deck } if deck != from => 0.0,
        p if p.deck() != Some(from) => neutral(p),
        p => outgoing(p),
    })
}
