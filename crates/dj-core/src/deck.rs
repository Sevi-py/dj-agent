//! A single deck: transport, beatgrid math, loops, cues and its channel strip.

use std::sync::Arc;

use crate::buffer::{Frame, StemBuffers, TrackBuffers};
use crate::dsp::{db_to_gain, DjFilter, Echo, IsolatorEq};
use crate::protocol::{
    DeckId, DeckState, DeckTrack, EchoState, EqState, LoopState, StemLevels, HOT_CUE_SLOTS,
};
use crate::stretch::Wsola;

/// A parameter that glides towards its target to avoid zipper noise.
#[derive(Debug, Clone, Copy)]
pub struct Smoothed {
    pub target: f32,
    pub current: f32,
}

impl Smoothed {
    pub fn new(v: f32) -> Self {
        Self { target: v, current: v }
    }

    /// Advance one block; returns (start, end) values for per-frame interpolation.
    #[inline]
    pub fn step(&mut self, coeff: f32) -> (f32, f32) {
        let start = self.current;
        let diff = self.target - self.current;
        if diff.abs() < 1e-5 {
            self.current = self.target;
        } else {
            self.current += diff * coeff;
        }
        (start, self.current)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LoopRegion {
    /// Frames.
    pub start: f64,
    pub end: f64,
    pub beats: Option<f64>,
    pub active: bool,
}

impl LoopRegion {
    pub fn len(&self) -> f64 {
        (self.end - self.start).max(1.0)
    }
}

#[derive(Debug, Clone, Copy)]
enum Pending {
    Pause,
    Jump(f64),
    JumpAndPause(f64),
}

pub struct ChannelParams {
    pub volume: Smoothed,
    pub trim: Smoothed,
    pub eq_low: Smoothed,
    pub eq_mid: Smoothed,
    pub eq_high: Smoothed,
    pub filter: Smoothed,
    pub stems: [Smoothed; 3],
    pub echo_wet: Smoothed,
    pub echo_feedback: Smoothed,
    pub xfade: Smoothed,
}

impl Default for ChannelParams {
    fn default() -> Self {
        Self {
            volume: Smoothed::new(1.0),
            trim: Smoothed::new(0.0),
            eq_low: Smoothed::new(0.0),
            eq_mid: Smoothed::new(0.0),
            eq_high: Smoothed::new(0.0),
            filter: Smoothed::new(0.0),
            stems: [Smoothed::new(1.0); 3],
            echo_wet: Smoothed::new(0.0),
            echo_feedback: Smoothed::new(0.55),
            xfade: Smoothed::new(1.0),
        }
    }
}

pub struct Deck {
    pub id: DeckId,
    sr: f64,
    pub track: Option<DeckTrack>,
    pub audio: Option<Arc<TrackBuffers>>,
    pub stems: Option<Arc<StemBuffers>>,
    pub loading: bool,

    pub playing: bool,
    /// Playhead in frames (engine sample rate).
    pub pos: f64,
    pub tempo: f32,
    pub keylock: bool,
    pub sync_lock: bool,
    /// Extra rate from sync-lock phase correction.
    pub sync_correction: f64,
    /// Jog movement still to be applied while playing (frames).
    pub jog_pending: f64,
    /// Rate during the last rendered block (incl. nudges), for display.
    pub last_rate: f64,

    pub cue: f64,
    pub hot_cues: [Option<f64>; HOT_CUE_SLOTS],
    pub loop_region: Option<LoopRegion>,
    pub loop_in: Option<f64>,

    pub params: ChannelParams,
    pub echo_beats: f64,
    /// Keep the delay time while the echo rings out after a handoff, so it doesn't bend.
    echo_hold: bool,
    /// 0 = the original file is playing, 1 = the stems are.
    stem_blend: f32,

    eq: IsolatorEq,
    filter: DjFilter,
    echo: Echo,
    wsola: Wsola,
    wsola_active: bool,

    declick: f32,
    declick_target: f32,
    pending: Option<Pending>,

    pub peak: [f32; 2],
}

pub(crate) const DECLICK_SECONDS: f32 = 0.004;
/// Blend time between the original file and the stems: long enough to hide the small
/// differences between them, short enough that muting a stem still feels instant.
const STEM_BLEND_SECONDS: f32 = 0.02;
/// Stem levels at or above this count as 100%.
const STEM_FULL: f32 = 0.9995;

impl Deck {
    pub fn new(id: DeckId, sr: u32) -> Self {
        let srf = sr as f32;
        Self {
            id,
            sr: sr as f64,
            track: None,
            audio: None,
            stems: None,
            loading: false,
            playing: false,
            pos: 0.0,
            tempo: 0.0,
            keylock: true,
            sync_lock: false,
            sync_correction: 0.0,
            jog_pending: 0.0,
            last_rate: 1.0,
            cue: 0.0,
            hot_cues: [None; HOT_CUE_SLOTS],
            loop_region: None,
            loop_in: None,
            params: ChannelParams::default(),
            echo_beats: 0.75,
            echo_hold: false,
            stem_blend: 0.0,
            eq: IsolatorEq::new(srf),
            filter: DjFilter::new(srf),
            echo: Echo::new(srf, 4.0),
            wsola: Wsola::new(),
            wsola_active: false,
            declick: 0.0,
            declick_target: 0.0,
            pending: None,
            peak: [0.0; 2],
        }
    }

    // ---------------------------------------------------------------- beat math

    pub fn has_track(&self) -> bool {
        self.audio.is_some() && self.track.is_some()
    }

    pub fn frames(&self) -> f64 {
        self.audio.as_ref().map(|a| a.frames() as f64).unwrap_or(0.0)
    }

    pub fn track_bpm(&self) -> f64 {
        self.track.as_ref().map(|t| t.bpm).filter(|b| *b > 0.0).unwrap_or(120.0)
    }

    /// Tempo fader rate (without nudges / sync correction).
    pub fn base_rate(&self) -> f64 {
        1.0 + self.tempo as f64 / 100.0
    }

    pub fn effective_bpm(&self) -> f64 {
        self.track_bpm() * self.base_rate()
    }

    /// Frames per beat in track time.
    pub fn frames_per_beat(&self) -> f64 {
        self.sr * 60.0 / self.track_bpm()
    }

    fn offset_frames(&self) -> f64 {
        self.track.as_ref().map(|t| t.beat_offset).unwrap_or(0.0) * self.sr
    }

    pub fn beat_at(&self, frames: f64) -> f64 {
        (frames - self.offset_frames()) / self.frames_per_beat()
    }

    pub fn frames_at_beat(&self, beat: f64) -> f64 {
        self.offset_frames() + beat * self.frames_per_beat()
    }

    pub fn beat(&self) -> f64 {
        self.beat_at(self.pos)
    }

    pub fn snap(&self, frames: f64) -> f64 {
        self.frames_at_beat(self.beat_at(frames).round())
    }

    pub fn secs(&self, frames: f64) -> f64 {
        frames / self.sr
    }

    pub fn frames_of(&self, secs: f64) -> f64 {
        secs * self.sr
    }

    // ---------------------------------------------------------------- transport

    pub fn load(&mut self, track: DeckTrack, audio: Arc<TrackBuffers>, stems: Option<Arc<StemBuffers>>) {
        let first_beat = (track.beat_offset * self.sr).max(0.0);
        self.track = Some(track);
        self.audio = Some(audio);
        self.stems = stems;
        self.loading = false;
        self.playing = false;
        self.pending = None;
        self.declick = 0.0;
        self.declick_target = 0.0;
        self.pos = first_beat;
        self.cue = first_beat;
        self.hot_cues = [None; HOT_CUE_SLOTS];
        self.loop_region = None;
        self.loop_in = None;
        self.jog_pending = 0.0;
        self.sync_correction = 0.0;
        self.params.stems = [Smoothed::new(1.0); 3];
        self.stem_blend = 0.0;
        self.wsola.reset();
        self.eq.reset();
    }

    pub fn eject(&mut self) {
        self.track = None;
        self.audio = None;
        self.stems = None;
        self.playing = false;
        self.pending = None;
        self.pos = 0.0;
        self.loop_region = None;
        self.hot_cues = [None; HOT_CUE_SLOTS];
    }

    pub fn play(&mut self) {
        if !self.has_track() {
            return;
        }
        if self.pos >= self.frames() - 1.0 {
            self.pos = self.cue;
        }
        self.pending = match self.pending {
            Some(Pending::Pause) => None,
            Some(Pending::JumpAndPause(to)) => Some(Pending::Jump(to)),
            other => other,
        };
        if !self.playing {
            self.playing = true;
            self.declick = 0.0;
            self.wsola.reset();
        }
        self.echo_hold = false;
        // A pending jump still has to fade out first; it fades back in by itself.
        self.declick_target = if self.pending.is_some() { 0.0 } else { 1.0 };
    }

    pub fn pause(&mut self) {
        if self.playing {
            self.pending = Some(match self.pending {
                Some(Pending::Jump(to) | Pending::JumpAndPause(to)) => Pending::JumpAndPause(to),
                _ => Pending::Pause,
            });
            self.declick_target = 0.0;
        }
    }

    /// Pause with the echo ringing out unchanged, whatever happens to the knobs.
    pub fn pause_with_tail(&mut self) {
        self.pause();
        self.echo_hold = true;
    }

    pub fn set_echo_beats(&mut self, beats: f64) {
        self.echo_beats = beats;
        self.echo_hold = false;
    }

    /// Jump the playhead, crossfading through silence when playing.
    pub fn jump_to(&mut self, frames: f64) {
        let max = (self.frames() - 1.0).max(0.0);
        let target = frames.clamp(0.0, max);
        if self.playing {
            self.pending = Some(match self.pending {
                Some(Pending::Pause | Pending::JumpAndPause(_)) => Pending::JumpAndPause(target),
                _ => Pending::Jump(target),
            });
            self.declick_target = 0.0;
        } else {
            self.pos = target;
        }
    }

    pub fn is_jumping(&self) -> bool {
        self.pending.is_some()
    }

    pub fn jog(&mut self, frames: f64) {
        if self.playing {
            self.jog_pending += frames;
        } else {
            let max = (self.frames() - 1.0).max(0.0);
            self.pos = (self.pos + frames).clamp(0.0, max);
        }
    }

    // ---------------------------------------------------------------- state

    pub fn state(&self) -> DeckState {
        let sr = self.sr;
        let to_s = |f: f64| f / sr;
        let beat = if self.has_track() { self.beat() } else { 0.0 };
        let p = &self.params;
        DeckState {
            id: self.id,
            track: self.track.clone(),
            loading: self.loading,
            playing: self.playing,
            position: to_s(self.pos),
            duration: to_s(self.frames()),
            tempo: self.tempo,
            rate: if self.playing { self.last_rate } else { self.base_rate() },
            bpm: if self.track.is_some() { self.effective_bpm() } else { 0.0 },
            beat_phase: beat.rem_euclid(1.0),
            beat,
            keylock: self.keylock,
            sync_lock: self.sync_lock,
            cue_point: to_s(self.cue),
            hot_cues: self.hot_cues.iter().map(|c| c.map(to_s)).collect(),
            loop_state: self.loop_region.map(|l| LoopState {
                start: to_s(l.start),
                end: to_s(l.end),
                beats: l.beats,
                active: l.active,
            }),
            volume: p.volume.target,
            trim: p.trim.target,
            eq: EqState { low: p.eq_low.target, mid: p.eq_mid.target, high: p.eq_high.target },
            filter: p.filter.target,
            stems_loaded: self.stems.is_some(),
            stems: StemLevels {
                vocals: p.stems[0].target,
                drums: p.stems[1].target,
                inst: p.stems[2].target,
            },
            echo: EchoState { wet: p.echo_wet.target, feedback: p.echo_feedback.target, beats: self.echo_beats },
            level: self.peak,
        }
    }

    // ---------------------------------------------------------------- rendering

    /// Separation is never perfect, so the original file plays whenever every stem is at
    /// 100%, and the stems only while at least one is turned down. Moves the blend between
    /// the two by one block and returns its (start, end).
    fn step_stem_blend(&mut self, frames: usize) -> (f32, f32) {
        let start = self.stem_blend;
        let full = |s: &Smoothed| s.target >= STEM_FULL && s.current >= STEM_FULL;
        let target = if self.stems.is_some() && !self.params.stems.iter().all(full) { 1.0 } else { 0.0 };
        let max_step = if self.playing {
            frames as f32 / (STEM_BLEND_SECONDS * self.sr as f32)
        } else {
            1.0 // Nothing is audible: be ready before playback starts.
        };
        self.stem_blend += (target - start).clamp(-max_step, max_step);
        (start, self.stem_blend)
    }

    /// Read the loop-mapped source at an integer frame: the original file, the stem mix,
    /// or a blend of both. The two are in phase, so a linear blend keeps the level steady.
    #[inline]
    fn read_source(
        audio: &TrackBuffers,
        stems: Option<&StemBuffers>,
        stem_gains: [f32; 3],
        stem_blend: f32,
        loop_map: Option<(i64, i64)>,
        i: i64,
    ) -> Frame {
        let mut i = i;
        if let Some((start, end)) = loop_map {
            if i >= end {
                let len = (end - start).max(1);
                i = start + (i - start).rem_euclid(len);
            }
        }
        let Some(s) = stems.filter(|_| stem_blend > 0.0) else {
            return audio.main.frame(i);
        };
        let dry = 1.0 - stem_blend;
        let mut out = if dry > 0.0 { audio.main.frame(i).map(|x| x * dry) } else { [0.0; 2] };
        for (k, buf) in s.stems.iter().enumerate() {
            let g = stem_gains[k] * s.gain * stem_blend;
            if g > 0.0001 {
                let f = buf.frame(i);
                out[0] += f[0] * g;
                out[1] += f[1] * g;
            }
        }
        out
    }

    /// Render `out.len()` frames, *adding* into `out`. `xf` is the crossfader gain
    /// for this channel at block start/end.
    pub fn render(&mut self, out: &mut [Frame], xf: (f32, f32), smooth_coeff: f32) {
        let n = out.len();
        if n == 0 {
            return;
        }
        // Hold the channel strip during the few ms of fading out to a pause. Settings
        // restored at the same moment would otherwise leak into the fade.
        let stopping = matches!(self.pending, Some(Pending::Pause | Pending::JumpAndPause(_)));
        let smooth_coeff = if stopping { 0.0 } else { smooth_coeff };
        let p = &mut self.params;
        let vol = p.volume.step(smooth_coeff);
        let trim = p.trim.step(smooth_coeff);
        let eq = [
            p.eq_low.step(smooth_coeff),
            p.eq_mid.step(smooth_coeff),
            p.eq_high.step(smooth_coeff),
        ]
        .map(|(a, b)| (eq_gain(a), eq_gain(b)));
        let filt = p.filter.step(smooth_coeff).1;
        let wet = p.echo_wet.step(smooth_coeff);
        let feedback = p.echo_feedback.step(smooth_coeff).1;
        let stem_ramp = [
            p.stems[0].step(smooth_coeff),
            p.stems[1].step(smooth_coeff),
            p.stems[2].step(smooth_coeff),
        ];
        let stem_blend = self.step_stem_blend(n);

        let trim_g = (db_to_gain(trim.0), db_to_gain(trim.1));
        self.filter.set(if filt.abs() < 0.02 { 0.0 } else { filt });

        if !self.echo_hold {
            let spb_out = 60.0 / self.effective_bpm().max(1.0);
            self.echo.set_delay_frames((self.echo_beats * spb_out * self.sr) as f32);
        }

        let active = self.playing && self.audio.is_some();
        if !active && self.echo.is_silent() && wet.1 < 1e-4 {
            self.declick = 0.0;
            return;
        }

        let audio = self.audio.clone();
        let stems = self.stems.clone();
        let frames_total = self.frames();
        let base_rate = self.base_rate() + self.sync_correction;
        let declick_step = 1.0 / (DECLICK_SECONDS * self.sr as f32);
        let inv_n = 1.0 / n as f32;
        let mut rate_sum = 0.0;

        for (k, slot) in out.iter_mut().enumerate() {
            let t = k as f32 * inv_n;
            let mut src = [0.0f32; 2];

            if self.playing {
                if let Some(audio) = audio.as_deref() {
                    // Jog nudges as a short-lived speed change.
                    let jog_step = self.jog_pending * 0.0025;
                    self.jog_pending -= jog_step;
                    if self.jog_pending.abs() < 0.01 {
                        self.jog_pending = 0.0;
                    }
                    let rate = base_rate.max(0.0);
                    let loop_map = self
                        .loop_region
                        .filter(|l| l.active && self.pos < l.end)
                        .map(|l| (l.start.round() as i64, l.end.round() as i64));
                    let stem_ref = stems.as_deref();
                    let stem_gains = stem_ramp.map(|g| lerp(g, t));
                    let blend = lerp(stem_blend, t);
                    let reader = |i: i64| Self::read_source(audio, stem_ref, stem_gains, blend, loop_map, i);

                    let use_wsola = self.keylock && (rate - 1.0).abs() > 0.0005;
                    if use_wsola != self.wsola_active {
                        self.wsola.reset();
                        self.wsola_active = use_wsola;
                    }
                    src = if use_wsola {
                        self.wsola.next_frame(self.pos, &reader)
                    } else {
                        cubic(&reader, self.pos)
                    };

                    let advance = rate + jog_step;
                    rate_sum += advance;
                    let prev = self.pos;
                    self.pos += advance;
                    if let Some(l) = self.loop_region {
                        if l.active && prev < l.end && self.pos >= l.end {
                            self.pos -= l.len();
                        }
                    }
                    if self.pos >= frames_total - 1.0 {
                        self.pos = (frames_total - 1.0).max(0.0);
                        // A cue or jump may still be fading out when we reach EOF.
                        self.pending.get_or_insert(Pending::Pause);
                        self.declick_target = 0.0;
                    }
                    if self.pos < 0.0 {
                        self.pos = 0.0;
                    }
                }

                // Declick envelope + deferred actions.
                if self.declick < self.declick_target {
                    self.declick = (self.declick + declick_step).min(self.declick_target);
                } else if self.declick > self.declick_target {
                    self.declick = (self.declick - declick_step).max(self.declick_target);
                }
                if self.declick <= 0.0 {
                    if let Some(p) = self.pending.take() {
                        match p {
                            Pending::Pause => {
                                self.playing = false;
                            }
                            Pending::Jump(to) => {
                                self.pos = to;
                                self.wsola.reset();
                                self.declick_target = 1.0;
                            }
                            Pending::JumpAndPause(to) => {
                                self.pos = to;
                                self.playing = false;
                            }
                        }
                    }
                }
                src[0] *= self.declick;
                src[1] *= self.declick;
            }

            // Channel strip.
            let tg = lerp(trim_g, t);
            let fader = lerp(vol, t) * lerp(xf, t);
            let w = lerp(wet, t);
            let [low_g, mid_g, high_g] = eq.map(|g| lerp(g, t));
            let mut x = [0.0f32; 2];
            for ch in 0..2 {
                let s = src[ch] * tg;
                let s = self.eq.process(ch, s, low_g, mid_g, high_g);
                x[ch] = self.filter.process(ch, s);
            }
            let send = [x[0] * w * fader, x[1] * w * fader];
            let echo = self.echo.process(send, feedback);
            let y = [x[0] * fader + echo[0], x[1] * fader + echo[1]];
            self.peak[0] = self.peak[0].max(y[0].abs());
            self.peak[1] = self.peak[1].max(y[1].abs());
            slot[0] += y[0];
            slot[1] += y[1];
        }

        self.last_rate = if active { rate_sum / n as f64 } else { self.base_rate() };
    }
}

#[inline]
fn lerp((a, b): (f32, f32), t: f32) -> f32 {
    a + (b - a) * t
}

/// EQ knob dB → gain; fully left is a true kill.
#[inline]
fn eq_gain(db: f32) -> f32 {
    if db <= -39.5 {
        0.0
    } else {
        db_to_gain(db)
    }
}

/// 4-point cubic Hermite interpolation at a fractional position.
#[inline]
fn cubic<F: Fn(i64) -> Frame>(read: &F, pos: f64) -> Frame {
    let i = pos.floor() as i64;
    let t = (pos - pos.floor()) as f32;
    let (xm1, x0, x1, x2) = (read(i - 1), read(i), read(i + 1), read(i + 2));
    let mut out = [0.0; 2];
    for ch in 0..2 {
        let c0 = x0[ch];
        let c1 = 0.5 * (x1[ch] - xm1[ch]);
        let c2 = xm1[ch] - 2.5 * x0[ch] + 2.0 * x1[ch] - 0.5 * x2[ch];
        let c3 = 0.5 * (x2[ch] - xm1[ch]) + 1.5 * (x0[ch] - x1[ch]);
        out[ch] = ((c3 * t + c2) * t + c1) * t + c0;
    }
    out
}
