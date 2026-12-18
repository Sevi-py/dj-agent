//! Plan once from the two tracks. Drive envelopes from the outgoing playhead,
//! so neither network latency nor a throttled browser affects the handoff.
use super::{CommandResult, Deck, DeckId, Engine, Param};
use crate::protocol::{MixInfo, MixStyle};

#[derive(Clone, Copy)]
pub(super) struct Mix {
    from: DeckId,
    start: f64,
    beats: f64,
    style: MixStyle,
    cue: f64,
    tempo: f32,
    landing_tempo: f32,
    saved: Option<Saved>,
}

#[derive(Clone, Copy)]
struct Saved {
    params: [(Param, f32); 8],
    master: Option<DeckId>,
    locks: [bool; 2],
    position: f64,
    tempo: f32,
    outgoing_tempo: f32,
    crossfader: f32,
}

// Sparse stereo energy estimate over a bar. Bounded work even for long songs.
fn energy(d: &Deck, beat: f64) -> f32 {
    let audio = &d.audio.as_ref().unwrap().main;
    (0..128)
        .map(|i| {
            let [l, r] = audio.frame(
                d.frames_at_beat(beat + (i as f64 + (i * 37 % 101) as f64 / 101.0) / 32.0) as i64,
            );
            l * l + r * r
        })
        .sum::<f32>()
        / 256.0
}

// A manually selected cue wins. For the default cue, prefer the first
// sustained attack over a grid estimate that can land in a quiet pickup.
fn entry(d: &Deck) -> Option<f64> {
    let (attack, _) = d.audio.as_ref()?.main.active?;
    if d.pos > 0.0 && d.pos != d.frames_at_beat(0.0).max(0.0) {
        return Some(d.snap(d.pos).max(0.0));
    }
    let first = d.frames_at_beat(0.0).max(0.0);
    let attack = attack as f64;
    if attack <= first && first - attack <= d.frames_per_beat() * 4.0 {
        return Some(first);
    }
    // Preserve the transient even when the beat tracker is slightly late.
    let grid = d.snap(attack).max(0.0);
    Some(
        if grid <= attack && attack - grid <= d.frames_per_beat() * 0.07 {
            grid
        } else {
            attack
        },
    )
}

fn compatible(a: &str, b: &str) -> bool {
    let parse = |s: &str| {
        Some((
            s.get(..s.len().checked_sub(1)?)?.parse::<i32>().ok()?,
            s.chars().last()?,
        ))
    };
    match (parse(a), parse(b)) {
        (Some((x, m)), Some((y, n))) => x == y || (m == n && matches!(x.abs_diff(y), 1 | 11)),
        _ => false,
    }
}

impl Engine {
    pub(super) fn plan_mix(&mut self, outro: bool) -> Result<CommandResult, CommandResult> {
        if self.mix.is_some()
            || self.decks.iter().filter(|d| d.playing).count() != 1
            || self.decks.iter().any(|d| {
                !d.has_track()
                    || d.loading
                    || d.is_jumping()
                    || d.params.volume.target <= 0.0
                    || d.loop_region.is_some_and(|l| l.active)
            })
            || self.ramps.iter().any(|r| r.param != Param::MasterVolume)
        {
            return Err(CommandResult::err(
                "Load both decks, play just one and finish any loops or fades.",
            ));
        }
        let from = if self.decks[0].playing {
            DeckId::A
        } else {
            DeckId::B
        };
        let a = self.deck(from);
        let b = self.deck(from.other());
        let end = a.beat_at(a.frames());
        let now = a.beat();
        let cue =
            entry(b).ok_or_else(|| CommandResult::err("Choose a song with audible music."))?;
        let music_end = a
            .audio
            .as_ref()
            .unwrap()
            .main
            .active
            .map(|(_, last)| a.beat_at(last as f64))
            .unwrap_or(end);
        let matched = self.tempo_to_match(b.id, a.effective_bpm());
        // Moderate gaps can be closed while both decks play in lockstep.
        let distant = matched.abs() > 8.0;
        let landing_tempo = self.tempo_to_match(a.id, b.track_bpm());
        let bridge = distant && (landing_tempo - a.tempo).abs() <= 23.0;
        let overlap = bridge && matched.abs() <= 14.0;
        let tempo = if distant && !overlap { 0.0 } else { matched };
        let available =
            b.secs(b.frames() - cue) / (1.0 + tempo as f64 / 100.0) * a.effective_bpm() / 60.0;
        let room = (end - now - 0.25).min(available - 1.0);
        if room < 1.0 {
            return Err(CommandResult::err(
                "Cue both tracks with more music remaining.",
            ));
        }
        let harmonic = a
            .track
            .as_ref()
            .unwrap()
            .camelot
            .as_deref()
            .zip(b.track.as_ref().unwrap().camelot.as_deref())
            .is_some_and(|(x, y)| compatible(x, y));
        let desired = if overlap {
            16.0
        } else if bridge {
            8.0
        } else if distant {
            4.0
        } else if harmonic {
            32.0
        } else {
            16.0
        };
        let next = (now / 4.0).ceil() * 4.0;
        // End on the last usable bar, allowing a short decay past the last attack.
        let landing = ((music_end + 0.5).min(end - 0.25) / 4.0).floor() * 4.0;
        let start = if outro && landing - desired >= next {
            landing - desired
        } else if next - now + 1.0 <= room {
            next
        } else {
            now
        };
        let room = (end - start - 0.25).min(available - 1.0);
        let beats = if room >= 4.0 {
            desired.min((room / 4.0).floor() * 4.0)
        } else {
            room
        };
        let incoming = energy(b, b.beat_at(cue));
        let outgoing = energy(a, start);
        let style = if overlap && beats >= 8.0 {
            MixStyle::TempoBlend
        } else if bridge && beats >= 8.0 {
            MixStyle::TempoBridge
        } else if distant || beats < 8.0 {
            MixStyle::EchoDrop
        } else if harmonic
            && matched.abs() <= 3.0
            && beats >= 16.0
            && incoming.min(outgoing) > 0.003
            && incoming.min(outgoing) > incoming.max(outgoing) * 0.25
        {
            MixStyle::BeatTrade
        } else if a.stems.is_some() && b.stems.is_some() {
            MixStyle::VocalRelay
        } else if harmonic || incoming > outgoing * 1.35 {
            MixStyle::BassSwap
        } else {
            MixStyle::FilterSweep
        };
        self.mix = Some(Mix {
            from,
            start,
            beats,
            style,
            cue,
            tempo: if distant && beats < 8.0 { 0.0 } else { tempo },
            landing_tempo,
            saved: None,
        });
        Ok(CommandResult::ok())
    }

    pub(super) fn mix_info(&self) -> Option<MixInfo> {
        let m = self.mix?;
        let elapsed = self.deck(m.from).beat() - m.start;
        Some(MixInfo {
            from: m.from,
            style: m.style,
            beats: m.beats,
            cue_seconds: self.deck(m.from.other()).secs(m.cue),
            starts_in: (-elapsed).max(0.0),
            progress: (elapsed / m.beats).clamp(0.0, 1.0) as f32,
        })
    }

    pub(super) fn cancel_mix(&mut self) {
        if let Some(m) = self.mix.take() {
            if let Some(saved) = m.saved {
                self.restore_mix(m.from, saved, true);
            }
        }
    }

    fn restore_mix(&mut self, from: DeckId, saved: Saved, cancel: bool) {
        for (p, v) in saved.params {
            self.set_param_value(p, v);
        }
        let to = from.other();
        self.deck_mut(from).tempo = saved.outgoing_tempo;
        if cancel {
            self.master_deck = saved.master;
            self.crossfader.target = saved.crossfader;
            self.deck_mut(from).sync_lock = saved.locks[0];
            let b = self.deck_mut(to);
            b.sync_lock = saved.locks[1];
            b.tempo = saved.tempo;
            b.jump_to(saved.position);
            b.pause();
        } else {
            self.deck_mut(from).pause();
            self.master_deck = Some(to);
        }
    }

    pub(super) fn advance_mix(&mut self) {
        let Some(mut m) = self.mix else { return };
        let from = m.from;
        let to = from.other();
        if !self.deck(from).playing {
            self.cancel_mix();
            return;
        }
        let elapsed = self.deck(from).beat() - m.start;
        if elapsed < 0.0 {
            return;
        }
        let sign = if to == DeckId::B { 1.0 } else { -1.0 };
        let saved = match m.saved {
            Some(s) => s,
            None => {
                let params = [
                    Param::EqLow { deck: from },
                    Param::EqLow { deck: to },
                    Param::Filter { deck: from },
                    Param::Filter { deck: to },
                    Param::EchoWet { deck: from },
                    Param::StemVocals { deck: from },
                    Param::StemVocals { deck: to },
                    Param::StemInst { deck: from },
                ]
                .map(|p| (p, self.param_value(p)));
                let s = Saved {
                    params,
                    master: self.master_deck,
                    locks: [self.deck(from).sync_lock, self.deck(to).sync_lock],
                    position: self.deck(to).pos,
                    tempo: self.deck(to).tempo,
                    outgoing_tempo: self.deck(from).tempo,
                    crossfader: self.crossfader.target,
                };
                self.master_deck = Some(from);
                for d in &mut self.decks {
                    d.sync_lock = false;
                    d.sync_correction = 0.0;
                }
                let b = self.deck_mut(to);
                b.tempo = m.tempo;
                b.jump_to(m.cue);
                // An echo cut launches the cue on the landing beat. Playing it
                // behind a closed fader would swallow the first downbeat.
                if !matches!(m.style, MixStyle::EchoDrop | MixStyle::TempoBridge) {
                    b.play();
                }
                m.saved = Some(s);
                self.mix = Some(m);
                s
            }
        };
        let t = (elapsed / m.beats).min(1.0) as f32;
        let glide = |lo: f32, hi: f32| {
            let x = ((t - lo) / (hi - lo)).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        let [(low_a, la), (low_b, lb), (filter_a, fa), (filter_b, fb), (echo, wet), (voc_a, va), (voc_b, vb), (inst_a, ia)] =
            saved.params;
        let blend = match m.style {
            MixStyle::TempoBlend => {
                // Both rates follow the same BPM curve. Finish at the incoming
                // record's native speed and clear space for its instrumental.
                let shift = glide(0.08, 0.94);
                self.deck_mut(from).tempo =
                    saved.outgoing_tempo + (m.landing_tempo - saved.outgoing_tempo) * shift;
                self.deck_mut(to).tempo = m.tempo * (1.0 - shift);
                self.set_param_value(inst_a, ia * (1.0 - glide(0.10, 0.57)));
                self.set_param_value(low_a, la - 22.0 * glide(0.44, 0.80));
                self.set_param_value(low_b, lb - 20.0 * (1.0 - glide(0.38, 0.62)));
                self.set_param_value(voc_b, vb * glide(0.62, 0.88));
                self.set_param_value(echo, wet.max(0.22 * glide(0.62, 0.90)));
                0.5 * (glide(0.0, 0.47) + glide(0.58, 1.0))
            }
            MixStyle::TempoBridge | MixStyle::EchoDrop => {
                if matches!(m.style, MixStyle::TempoBridge) {
                    self.deck_mut(from).tempo = saved.outgoing_tempo
                        + (m.landing_tempo - saved.outgoing_tempo) * glide(0.0, 0.82);
                }
                self.set_param_value(echo, wet.max(0.46 * glide(0.3, 0.65)));
                self.set_param_value(filter_a, fa + (0.54 - fa) * glide(0.36, 0.98));
                if t >= 1.0 {
                    self.deck_mut(to).play();
                    1.0
                } else {
                    // Pre-open the silent side so fader smoothing preserves the kick.
                    0.5 * glide(1.0 - 0.12 / m.beats as f32, 1.0)
                }
            }
            MixStyle::BeatTrade => {
                // Both playheads keep running. Trade the last two bars in
                // two-beat answers, then one-beat cuts before the downbeat.
                let beat = (elapsed - (m.beats - 8.0)) as f32;
                let cut = |at: f32| ((beat - at + 0.06) / 0.06).clamp(0.0, 1.0);
                let answer =
                    cut(0.0) - cut(2.0) + cut(4.0) - cut(5.0) + cut(6.0) - cut(7.0) + cut(8.0);
                let tease = 0.26 * glide(0.0, 0.5) * (1.0 - cut(0.0));
                self.set_param_value(low_b, lb - 28.0 * (1.0 - cut(0.0)));
                self.set_param_value(echo, wet.max(0.24 * cut(7.0)));
                tease + answer
            }
            MixStyle::FilterSweep => {
                self.set_param_value(
                    filter_b,
                    fb * glide(0.0, 0.68) - 0.58 * (1.0 - glide(0.0, 0.68)),
                );
                self.set_param_value(filter_a, fa + (0.65 - fa) * glide(0.32, 1.0));
                glide(0.0, 1.0)
            }
            MixStyle::BassSwap | MixStyle::VocalRelay => {
                let swap = glide(0.46, 0.54);
                self.set_param_value(low_a, la - 32.0 * swap);
                self.set_param_value(low_b, lb - 32.0 * (1.0 - swap));
                if matches!(m.style, MixStyle::VocalRelay) {
                    self.set_param_value(voc_a, va * (1.0 - glide(0.25, 0.49)));
                    self.set_param_value(voc_b, vb * glide(0.5, 0.65));
                }
                0.5 * (glide(0.0, 0.43) + glide(0.57, 1.0))
            }
        };
        self.crossfader.target = sign * (2.0 * blend - 1.0);
        if t >= 1.0 {
            self.restore_mix(from, saved, false);
            self.mix = None;
        }
    }
}
