//! The mixer/engine: owns both decks, applies commands, runs ramps and scheduled
//! commands, and renders the master output.

use std::sync::Arc;

use crate::buffer::{Frame, StemBuffers, TrackBuffers};
use crate::deck::{Deck, LoopRegion, Smoothed};
use crate::dsp::{ease, soft_clip};
use crate::performance::match_tempo;
use crate::protocol::{
    Command, CommandResult, Curve, DeckId, DeckTrack, Duration, EngineState, Param, RampInfo,
    ScheduledInfo, Stem, Trigger, HOT_CUE_SLOTS,
};

mod mix;
mod performance;

const BLOCK: usize = 64;

struct Ramp {
    param: Param,
    from: f32,
    to: f32,
    start: u64,
    frames: u64,
    curve: Curve,
}

#[derive(Clone, Copy)]
enum ResolvedTrigger {
    DeckBeat { deck: DeckId, beat: f64 },
    Clock(u64),
}

struct Scheduled {
    id: u64,
    label: Option<String>,
    trigger: Trigger,
    resolved: ResolvedTrigger,
    command: Command,
}

/// Something the engine wants the outside world to know or do.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Log(String),
    /// A scheduled command the engine can't run itself (e.g. `load`).
    Deferred(Command),
}

pub struct Engine {
    monitor: Option<Vec<Frame>>,
    mix: Option<mix::Mix>,
    performance: Option<performance::Performance>,
    sr: u32,
    clock: u64,
    decks: [Deck; 2],
    crossfader: Smoothed,
    master_volume: Smoothed,
    master_peak: [f32; 2],
    master_deck: Option<DeckId>,
    quantize: bool,
    ramps: Vec<Ramp>,
    scheduled: Vec<Scheduled>,
    next_id: u64,
    events: Vec<EngineEvent>,
    smooth_coeff: f32,
    scratch: Vec<Frame>,
    pub audio_ok: bool,
    pub audio_device: Option<String>,
}

impl Engine {
    pub fn new(sample_rate: u32) -> Self {
        // ~8 ms smoothing time constant per block.
        let smooth_coeff = 1.0 - (-(BLOCK as f32) / (0.008 * sample_rate as f32)).exp();
        Self {
            monitor: None,
            mix: None,
            performance: None,
            sr: sample_rate,
            clock: 0,
            decks: [Deck::new(DeckId::A, sample_rate), Deck::new(DeckId::B, sample_rate)],
            crossfader: Smoothed::new(0.0),
            master_volume: Smoothed::new(0.9),
            master_peak: [0.0; 2],
            master_deck: None,
            quantize: true,
            ramps: Vec::new(),
            scheduled: Vec::new(),
            next_id: 1,
            events: Vec::new(),
            smooth_coeff,
            scratch: vec![[0.0; 2]; BLOCK],
            audio_ok: false,
            audio_device: None,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sr
    }

    pub fn deck(&self, id: DeckId) -> &Deck {
        &self.decks[id.index()]
    }

    fn deck_mut(&mut self, id: DeckId) -> &mut Deck {
        &mut self.decks[id.index()]
    }

    pub fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.events.push(EngineEvent::Log(msg.into()));
    }

    // ------------------------------------------------------------------ loading

    pub fn set_loading(&mut self, deck: DeckId, loading: bool) {
        if loading { self.cancel_transition(); }
        self.deck_mut(deck).loading = loading;
    }

    /// Install decoded audio on a deck. Returns the previous buffers so the caller can
    /// drop them outside the audio lock.
    pub fn install_track(
        &mut self,
        deck: DeckId,
        track: DeckTrack,
        audio: Arc<TrackBuffers>,
        stems: Option<Arc<StemBuffers>>,
    ) -> (Option<Arc<TrackBuffers>>, Option<Arc<StemBuffers>>) {
        self.cancel_transition();
        let d = self.deck_mut(deck);
        let old = (d.audio.take(), d.stems.take());
        d.load(track, audio, stems);
        self.cancel_ramps_for_deck(deck);
        old
    }

    pub fn install_stems(&mut self, deck: DeckId, track_id: &str, stems: Arc<StemBuffers>) -> bool {
        let d = self.deck_mut(deck);
        if d.track.as_ref().map(|t| t.id.as_str()) == Some(track_id) {
            d.stems = Some(stems);
            true
        } else {
            false
        }
    }

    pub fn loaded_track_id(&self, deck: DeckId) -> Option<&str> {
        self.deck(deck).track.as_ref().map(|t| t.id.as_str())
    }

    // ------------------------------------------------------------------ master

    /// The deck everything syncs to: explicit master if loaded, else the first playing deck.
    pub fn effective_master(&self) -> Option<DeckId> {
        if let Some(m) = self.master_deck {
            if self.deck(m).has_track() {
                return Some(m);
            }
        }
        DeckId::ALL
            .into_iter()
            .find(|d| self.deck(*d).has_track() && self.deck(*d).playing)
            .or_else(|| DeckId::ALL.into_iter().find(|d| self.deck(*d).has_track()))
    }

    fn reference_bpm(&self, deck: Option<DeckId>) -> f64 {
        deck.or_else(|| self.effective_master())
            .map(|d| self.deck(d))
            .filter(|d| d.has_track())
            .map(|d| d.effective_bpm())
            .unwrap_or(120.0)
    }

    fn duration_frames(&self, d: Duration) -> u64 {
        let secs = match d {
            Duration::Seconds { value } => value,
            Duration::Beats { value, deck } => value * 60.0 / self.reference_bpm(deck),
        };
        (secs.max(0.0) * self.sr as f64) as u64
    }

    /// Tempo (percent) that makes `deck` match `bpm`, folding half/double time.
    fn tempo_to_match(&self, deck: DeckId, bpm: f64) -> f32 {
        match_tempo(self.deck(deck).track_bpm(), bpm).clamp(-50.0, 50.0) as f32
    }

    fn phase_error_beats(&self, deck: DeckId, master: DeckId) -> f64 {
        let d = self.deck(deck);
        let m = self.deck(master);
        // Half/double time pairs: express the master's position in this deck's beats.
        let ratio = m.effective_bpm() / d.effective_bpm().max(1.0);
        let scale = if ratio >= 1.0 { 1.0 / ratio.round() } else { (1.0 / ratio.max(0.01)).round() };
        let mb = m.beat() * scale;
        let diff = mb.rem_euclid(1.0) - d.beat().rem_euclid(1.0);
        let mut diff = diff.rem_euclid(1.0);
        if diff > 0.5 {
            diff -= 1.0;
        }
        diff
    }

    /// Move a deck onto the master's beat: bend for tiny errors, a clean cut otherwise.
    fn align_phase(&mut self, deck: DeckId, master: DeckId) {
        let shift = self.phase_error_beats(deck, master) * self.deck(deck).frames_per_beat();
        let bend_limit = 0.01 * self.sr as f64;
        let d = self.deck_mut(deck);
        if d.playing && shift.abs() < bend_limit {
            d.jog_pending += shift;
        } else {
            let mut to = d.pos + shift;
            if to < 0.0 {
                to += d.frames_per_beat();
            }
            d.jump_to(to);
        }
    }

    fn play_deck(&mut self, deck: DeckId) {
        let master = self.effective_master().filter(|m| *m != deck && self.deck(*m).playing);
        let d = self.deck(deck);
        if let (true, false, Some(m)) = (d.sync_lock, d.playing, master) {
            self.align_phase(deck, m);
        }
        self.deck_mut(deck).play();
    }

    fn sync_once(&mut self, deck: DeckId) -> CommandResult {
        let master = match self.effective_master() {
            Some(m) if m != deck => m,
            _ => {
                let other = deck.other();
                if self.deck(other).has_track() {
                    other
                } else {
                    return CommandResult::err("nothing to sync to: load a track on the other deck");
                }
            }
        };
        if !self.deck(deck).has_track() {
            return CommandResult::err("deck has no track");
        }
        let bpm = self.deck(master).effective_bpm();
        let tempo = self.tempo_to_match(deck, bpm);
        self.set_param_value(Param::Tempo { deck }, tempo);
        // A paused deck keeps its exact start point; `play` lines it up with the master.
        if self.deck(deck).playing && self.deck(master).playing {
            self.align_phase(deck, master);
        }
        if self.master_deck.is_none() {
            self.master_deck = Some(master);
        }
        CommandResult::ok()
    }

    // ------------------------------------------------------------------ params

    pub fn param_value(&self, p: Param) -> f32 {
        match p {
            Param::Crossfader => self.crossfader.target,
            Param::MasterVolume => self.master_volume.target,
            _ => {
                let deck = p.deck().unwrap();
                let d = self.deck(deck);
                let c = &d.params;
                match p {
                    Param::Volume { .. } => c.volume.target,
                    Param::Trim { .. } => c.trim.target,
                    Param::EqLow { .. } => c.eq_low.target,
                    Param::EqMid { .. } => c.eq_mid.target,
                    Param::EqHigh { .. } => c.eq_high.target,
                    Param::Filter { .. } => c.filter.target,
                    Param::StemVocals { .. } => c.stems[0].target,
                    Param::StemDrums { .. } => c.stems[1].target,
                    Param::StemInst { .. } => c.stems[2].target,
                    Param::EchoWet { .. } => c.echo_wet.target,
                    Param::EchoFeedback { .. } => c.echo_feedback.target,
                    Param::Tempo { .. } => d.tempo,
                    Param::Crossfader | Param::MasterVolume => unreachable!(),
                }
            }
        }
    }

    fn set_param_value(&mut self, p: Param, value: f32) {
        let (lo, hi) = p.range();
        let v = if value.is_finite() { value.clamp(lo, hi) } else { 0.0 };
        match p {
            Param::Crossfader => self.crossfader.target = v,
            Param::MasterVolume => self.master_volume.target = v,
            Param::Tempo { deck } => self.deck_mut(deck).tempo = v,
            _ => {
                let deck = p.deck().unwrap();
                let c = &mut self.deck_mut(deck).params;
                let slot = match p {
                    Param::Volume { .. } => &mut c.volume,
                    Param::Trim { .. } => &mut c.trim,
                    Param::EqLow { .. } => &mut c.eq_low,
                    Param::EqMid { .. } => &mut c.eq_mid,
                    Param::EqHigh { .. } => &mut c.eq_high,
                    Param::Filter { .. } => &mut c.filter,
                    Param::StemVocals { .. } => &mut c.stems[0],
                    Param::StemDrums { .. } => &mut c.stems[1],
                    Param::StemInst { .. } => &mut c.stems[2],
                    Param::EchoWet { .. } => &mut c.echo_wet,
                    Param::EchoFeedback { .. } => &mut c.echo_feedback,
                    _ => unreachable!(),
                };
                slot.target = v;
            }
        }
    }

    fn cancel_ramps_for_deck(&mut self, deck: DeckId) {
        self.ramps.retain(|r| r.param.deck() != Some(deck) || matches!(r.param, Param::Volume { .. }));
    }

    // ------------------------------------------------------------------ commands

    fn require_track(&self, deck: DeckId) -> Result<(), CommandResult> {
        if self.deck(deck).has_track() {
            Ok(())
        } else {
            Err(CommandResult::err(format!("deck {deck:?} has no track loaded")))
        }
    }

    /// Apply a command. `load` is handled by the controller (it needs the library),
    /// so the engine rejects it here.
    pub fn apply(&mut self, cmd: Command) -> CommandResult {
        match self.apply_inner(cmd) {
            Ok(r) => r,
            Err(r) => r,
        }
    }

    fn apply_inner(&mut self, cmd: Command) -> Result<CommandResult, CommandResult> {
        match &cmd {
            Command::AutoMix { .. } if self.performance_active() => {
                return Err(CommandResult::err("a planned transition is running, cancel it first"));
            }
            Command::AutoMix { outro } => return self.plan_mix(*outro),
            Command::CancelMix => { self.cancel_transition(); return Ok(CommandResult::ok()); }
            Command::SetParam { param: Param::MasterVolume, .. }
            | Command::Ramp { param: Param::MasterVolume, .. }
            | Command::Schedule { .. } | Command::Unschedule { .. }
            | Command::SetQuantize { .. } => {}
            _ => self.cancel_transition(),
        }
        let q = self.quantize;
        match cmd {
            Command::AutoMix { .. } | Command::CancelMix => unreachable!(),
            Command::Load { .. } => {
                return Err(CommandResult::err("load must go through the controller"));
            }
            Command::Eject { deck } => {
                let d = self.deck_mut(deck);
                if d.playing {
                    return Err(CommandResult::err("refusing to eject a playing deck"));
                }
                d.eject();
                if self.master_deck == Some(deck) {
                    self.master_deck = None;
                }
            }
            Command::Play { deck } => {
                self.require_track(deck)?;
                self.play_deck(deck);
            }
            Command::Pause { deck } => self.deck_mut(deck).pause(),
            Command::TogglePlay { deck } => {
                self.require_track(deck)?;
                if self.deck(deck).playing {
                    self.deck_mut(deck).pause()
                } else {
                    self.play_deck(deck)
                }
            }
            Command::Cue { deck } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                if d.playing {
                    let cue = d.cue;
                    d.jump_to(cue);
                    d.pause();
                } else {
                    let p = if q { d.snap(d.pos) } else { d.pos };
                    d.cue = p;
                    d.pos = p;
                }
            }
            Command::SetCue { deck, position } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let p = position.map(|s| d.frames_of(s)).unwrap_or(d.pos);
                d.cue = if q { d.snap(p) } else { p };
            }
            Command::Seek { deck, position } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let f = d.frames_of(position);
                d.jump_to(f);
            }
            Command::SeekBeat { deck, beat } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let f = d.frames_at_beat(beat);
                d.jump_to(f);
            }
            Command::BeatJump { deck, beats } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let shift = beats * d.frames_per_beat();
                if let Some(l) = d.loop_region.as_mut() {
                    if l.active {
                        l.start += shift;
                        l.end += shift;
                    }
                }
                let target = d.pos + shift;
                d.jump_to(target);
            }
            Command::Jog { deck, seconds } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let f = d.frames_of(seconds);
                d.jog(f);
            }
            Command::SetKeylock { deck, enabled } => self.deck_mut(deck).keylock = enabled,
            Command::Sync { deck } => return Ok(self.sync_once(deck)),
            Command::SetSyncLock { deck, enabled } => {
                if enabled {
                    let r = self.sync_once(deck);
                    if !r.ok {
                        return Err(r);
                    }
                }
                let d = self.deck_mut(deck);
                d.sync_lock = enabled;
                d.sync_correction = 0.0;
            }
            Command::SetMaster { deck } => {
                self.master_deck = Some(deck);
                self.deck_mut(deck).sync_lock = false;
            }
            Command::SetLoop { deck, beats } => {
                self.require_track(deck)?;
                if !(beats > 0.0) {
                    return Err(CommandResult::err("beats must be > 0"));
                }
                let d = self.deck_mut(deck);
                let start = if q { d.frames_at_beat(d.beat().floor()) } else { d.pos };
                let end = start + beats * d.frames_per_beat();
                d.loop_region = Some(LoopRegion { start, end, beats: Some(beats), active: true });
            }
            Command::LoopIn { deck } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                d.loop_in = Some(if q { d.snap(d.pos) } else { d.pos });
            }
            Command::LoopOut { deck } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let start = d.loop_in.or(d.loop_region.map(|l| l.start)).ok_or_else(|| {
                    CommandResult::err("set a loop-in point first")
                })?;
                let mut end = if q { d.snap(d.pos) } else { d.pos };
                let min = d.frames_per_beat() / 16.0;
                if end - start < min {
                    end = start + if q { d.frames_per_beat() } else { min };
                }
                let beats = (end - start) / d.frames_per_beat();
                d.loop_region = Some(LoopRegion { start, end, beats: Some(beats), active: true });
                d.loop_in = None;
            }
            Command::ExitLoop { deck } => {
                if let Some(l) = self.deck_mut(deck).loop_region.as_mut() {
                    l.active = false;
                }
            }
            Command::Reloop { deck } => {
                let d = self.deck_mut(deck);
                let Some(l) = d.loop_region.as_mut() else {
                    return Err(CommandResult::err("no stored loop"));
                };
                l.active = true;
                let (start, end) = (l.start, l.end);
                if d.pos < start || d.pos >= end {
                    d.jump_to(start);
                }
            }
            Command::ResizeLoop { deck, factor } => {
                if !(factor > 0.0) {
                    return Err(CommandResult::err("factor must be > 0"));
                }
                let d = self.deck_mut(deck);
                let fpb = d.frames_per_beat();
                let pos = d.pos;
                let Some(l) = d.loop_region.as_mut() else {
                    return Err(CommandResult::err("no loop"));
                };
                let new_len = (l.len() * factor).max(fpb / 32.0);
                l.end = l.start + new_len;
                l.beats = Some(new_len / fpb);
                if l.active && pos >= l.end {
                    let wrapped = l.start + (pos - l.start).rem_euclid(new_len);
                    d.jump_to(wrapped);
                }
            }
            Command::SetHotCue { deck, slot, position } => {
                self.require_track(deck)?;
                if slot >= HOT_CUE_SLOTS {
                    return Err(CommandResult::err("slot out of range (0..7)"));
                }
                let d = self.deck_mut(deck);
                let p = position.map(|s| d.frames_of(s)).unwrap_or(d.pos);
                d.hot_cues[slot] = Some(if q { d.snap(p) } else { p });
            }
            Command::TriggerHotCue { deck, slot } => {
                self.require_track(deck)?;
                let d = self.deck_mut(deck);
                let Some(Some(target)) = d.hot_cues.get(slot).copied() else {
                    return Err(CommandResult::err("hot cue is empty"));
                };
                let mut to = target;
                if q && d.playing {
                    // Keep the beat phase so the jump lands in time.
                    let mut diff = (d.beat() - d.beat_at(target)).rem_euclid(1.0);
                    if diff > 0.5 {
                        diff -= 1.0;
                    }
                    to = target + diff * d.frames_per_beat();
                }
                if let Some(l) = d.loop_region.as_mut() {
                    if l.active && (to < l.start || to >= l.end) {
                        l.active = false;
                    }
                }
                d.jump_to(to);
                d.play();
            }
            Command::ClearHotCue { deck, slot } => {
                if slot < HOT_CUE_SLOTS {
                    self.deck_mut(deck).hot_cues[slot] = None;
                }
            }
            Command::SetEcho { deck, beats } => {
                self.deck_mut(deck).set_echo_beats(beats.clamp(1.0 / 16.0, 8.0));
            }
            Command::SetParam { param, value } => {
                self.ramps.retain(|r| r.param != param);
                self.set_param_value(param, value);
            }
            Command::Ramp { param, to, duration, curve } => {
                self.ramps.retain(|r| r.param != param);
                let frames = self.duration_frames(duration).max(1);
                let from = self.param_value(param);
                let (lo, hi) = param.range();
                self.ramps.push(Ramp { param, from, to: to.clamp(lo, hi), start: self.clock, frames, curve });
            }
            Command::CancelRamps { param } => match param {
                Some(p) => self.ramps.retain(|r| r.param != p),
                None => self.ramps.clear(),
            },
            Command::ResetChannel { deck } => self.reset_channel(deck),
            Command::ToggleStem { deck, stem } => {
                let p = Param::stem(stem, deck);
                let v = self.param_value(p);
                self.ramps.retain(|r| r.param != p);
                self.set_param_value(p, if v > 0.5 { 0.0 } else { 1.0 });
                if self.deck(deck).stems.is_none() {
                    return Ok(CommandResult {
                        ok: true,
                        error: Some(format!(
                            "{} toggled, but this track has no separated stems yet",
                            stem_name(stem)
                        )),
                        scheduled_id: None,
                    });
                }
            }
            Command::SetQuantize { enabled } => self.quantize = enabled,
            Command::Schedule { trigger, command, label } => {
                let resolved = match trigger {
                    Trigger::DeckBeat { deck, beat } => ResolvedTrigger::DeckBeat { deck, beat },
                    Trigger::NextBeatMultiple { deck, every } => {
                        self.require_track(deck)?;
                        if !(every > 0.0) {
                            return Err(CommandResult::err("every must be > 0"));
                        }
                        let now = self.deck(deck).beat();
                        let mut next = (now / every).ceil() * every;
                        if next - now < 0.05 {
                            next += every;
                        }
                        ResolvedTrigger::DeckBeat { deck, beat: next }
                    }
                    Trigger::After { delay } => ResolvedTrigger::Clock(self.clock + self.duration_frames(delay)),
                };
                let id = self.next_id;
                self.next_id += 1;
                self.scheduled.push(Scheduled { id, label, trigger, resolved, command: *command });
                return Ok(CommandResult { ok: true, error: None, scheduled_id: Some(id) });
            }
            Command::Unschedule { id } => match id {
                Some(id) => self.scheduled.retain(|s| s.id != id),
                None => self.scheduled.clear(),
            },
        }
        Ok(CommandResult::ok())
    }

    // ------------------------------------------------------------------ render

    fn process_control(&mut self) {
        // Ramps.
        let clock = self.clock;
        let mut updates = Vec::new();
        self.ramps.retain(|r| {
            let t = (clock.saturating_sub(r.start)) as f32 / r.frames as f32;
            let v = r.from + (r.to - r.from) * ease(r.curve, t);
            updates.push((r.param, v));
            t < 1.0
        });
        for (p, v) in updates {
            self.set_param_value(p, v);
        }

        // Scheduled commands.
        if !self.scheduled.is_empty() {
            let mut fire = Vec::new();
            let decks = &self.decks;
            self.scheduled.retain(|s| {
                let due = match s.resolved {
                    ResolvedTrigger::Clock(at) => clock >= at,
                    ResolvedTrigger::DeckBeat { deck, beat } => {
                        let d = &decks[deck.index()];
                        d.has_track() && d.playing && d.beat() >= beat - 1e-3
                    }
                };
                if due {
                    fire.push((s.id, s.label.clone(), s.command.clone()));
                }
                !due
            });
            for (id, label, cmd) in fire {
                let name = label.unwrap_or_else(|| format!("#{id}"));
                if matches!(cmd, Command::Load { .. }) {
                    self.events.push(EngineEvent::Deferred(cmd));
                    self.log(format!("scheduled {name} fired"));
                } else {
                    let r = self.apply(cmd);
                    match r.error {
                        Some(e) if !r.ok => self.log(format!("scheduled {name} failed: {e}")),
                        _ => self.log(format!("scheduled {name} fired")),
                    }
                }
            }
        }

        // Sync lock: follow the master's tempo and gently pull phase into line.
        let master = self.effective_master();
        for id in DeckId::ALL {
            let d = self.deck(id);
            if !d.sync_lock || !d.has_track() {
                continue;
            }
            let Some(m) = master.filter(|m| *m != id) else {
                self.deck_mut(id).sync_correction = 0.0;
                continue;
            };
            let bpm = self.deck(m).effective_bpm();
            let tempo = self.tempo_to_match(id, bpm);
            let master_playing = self.deck(m).playing;
            let err = if master_playing && self.deck(id).playing {
                self.phase_error_beats(id, m)
            } else {
                0.0
            };
            // Thrown far off (jump, jog, loop): cut back onto the beat instead of drifting there.
            if err.abs() > 0.08 && !self.deck(id).is_jumping() {
                self.align_phase(id, m);
            }
            let d = self.deck_mut(id);
            d.tempo = tempo;
            // Correct the phase error over ~0.4 s, capped at ±2 % speed.
            let err_secs = err * 60.0 / d.effective_bpm().max(1.0);
            d.sync_correction = (err_secs / 0.4).clamp(-0.02, 0.02);
        }
    }

    /// Render interleaved stereo frames into `out` (overwrites).
    pub fn render(&mut self, out: &mut [Frame]) {
        let mut done = 0;
        while done < out.len() {
            let n = BLOCK.min(out.len() - done);
            self.process_control();
            self.advance_mix();
            self.advance_performance();

            let xf = self.crossfader.step(self.smooth_coeff);
            let xf_gain = |x: f32, deck: DeckId| -> f32 {
                // DJ curve: both decks at full level in the centre, smooth cut at the ends.
                let v = match deck {
                    DeckId::A => x.max(0.0),
                    DeckId::B => (-x).max(0.0),
                };
                (v * std::f32::consts::FRAC_PI_2).cos()
            };
            let master = self.master_volume.step(self.smooth_coeff);

            let block = &mut self.scratch[..n];
            block.iter_mut().for_each(|f| *f = [0.0; 2]);
            for deck in self.decks.iter_mut() {
                let g = (xf_gain(xf.0, deck.id), xf_gain(xf.1, deck.id));
                deck.render(block, g, self.smooth_coeff);
            }
            if let Some(p) = &mut self.performance {
                p.count(&self.decks, n);
            }
            let inv = 1.0 / n as f32;
            for (k, f) in block.iter().enumerate() {
                let m = master.0 + (master.1 - master.0) * k as f32 * inv;
                let l = soft_clip(f[0] * m);
                let r = soft_clip(f[1] * m);
                self.master_peak[0] = self.master_peak[0].max(l.abs());
                self.master_peak[1] = self.master_peak[1].max(r.abs());
                out[done + k] = [l, r];
            }
            done += n;
            self.clock += n as u64;
        }
        if let Some(buf) = &mut self.monitor {
            if buf.len() + out.len() > buf.capacity() {
                buf.clear();
            }
            buf.extend_from_slice(&out[out.len().saturating_sub(buf.capacity())..]);
        }
    }

    // Swap preallocated buffers so the render thread never waits for a listener.
    pub fn swap_monitor(&mut self, next: Option<Vec<Frame>>) -> Option<Vec<Frame>> {
        std::mem::replace(&mut self.monitor, next)
    }

    // ------------------------------------------------------------------ state

    /// Snapshot for streaming: includes peaks since the last call, then resets them.
    pub fn snapshot(&mut self) -> EngineState {
        let state = self.peek();
        self.master_peak = [0.0; 2];
        self.decks.iter_mut().for_each(|d| d.peak = [0.0; 2]);
        state
    }

    /// Current state without touching the level meters.
    pub fn peek(&self) -> EngineState {
        let master = self.effective_master();
        let ramps = self
            .ramps
            .iter()
            .map(|r| RampInfo {
                param: r.param,
                from: r.from,
                to: r.to,
                progress: ((self.clock.saturating_sub(r.start)) as f32 / r.frames as f32).min(1.0),
            })
            .collect();
        let scheduled = self
            .scheduled
            .iter()
            .map(|s| ScheduledInfo { id: s.id, label: s.label.clone(), trigger: s.trigger, command: s.command.clone() })
            .collect();
        let decks = self.decks.iter().map(|d| d.state()).collect();
        EngineState {
            mix: self.mix_info(),
            clock: self.clock as f64 / self.sr as f64,
            sample_rate: self.sr,
            decks,
            crossfader: self.crossfader.target,
            master_volume: self.master_volume.target,
            master_level: self.master_peak,
            master_deck: master,
            quantize: self.quantize,
            ramps,
            scheduled,
            audio_ok: self.audio_ok,
            audio_device: self.audio_device.clone(),
        }
    }
}

fn stem_name(s: Stem) -> &'static str {
    match s {
        Stem::Vocals => "vocals",
        Stem::Drums => "drums",
        Stem::Inst => "instrumental",
    }
}
