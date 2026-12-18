//! WSOLA (waveform-similarity overlap-add) time stretcher for key lock.
//!
//! The deck's playhead stays the source of truth: every `HOP` output frames the
//! stretcher takes a grain from around the current playhead, choosing the offset
//! whose waveform best continues the previous grain, and overlap-adds it with a
//! Hann window. Tempo changes therefore never change pitch.

use std::collections::VecDeque;

use crate::buffer::Frame;

const GRAIN: usize = 2048;
const HOP: usize = GRAIN / 2;
const TOLERANCE: i64 = 480;
const DECIMATE: usize = 4;

pub struct Wsola {
    window: Vec<f32>,
    accum: Vec<Frame>,
    ready: VecDeque<Frame>,
    prev_start: Option<i64>,
    natural: Vec<f32>,
    /// Mono source around the nominal position, read once per grain.
    region: Vec<f32>,
}

impl Default for Wsola {
    fn default() -> Self {
        Self::new()
    }
}

impl Wsola {
    pub fn new() -> Self {
        // Periodic Hann: sums to exactly 1 at 50% overlap.
        let window = (0..GRAIN)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / GRAIN as f32).cos())
            .collect();
        Self {
            window,
            accum: vec![[0.0; 2]; GRAIN],
            ready: VecDeque::with_capacity(HOP * 2),
            prev_start: None,
            natural: vec![0.0; HOP / DECIMATE],
            region: vec![0.0; HOP + 2 * TOLERANCE as usize + 1],
        }
    }

    /// Forget continuity (after a jump or when (re)entering key lock mode).
    pub fn reset(&mut self) {
        self.prev_start = None;
        self.ready.clear();
        self.accum.iter_mut().for_each(|f| *f = [0.0; 2]);
    }

    /// Produce the next output frame. `playhead` is the deck's current input position,
    /// `read` returns the (loop-mapped) source frame at an integer position.
    #[inline]
    pub fn next_frame<F: Fn(i64) -> Frame>(&mut self, playhead: f64, read: &F) -> Frame {
        if self.ready.is_empty() {
            self.produce_grain(playhead.round() as i64, read);
        }
        self.ready.pop_front().unwrap_or([0.0; 2])
    }

    fn produce_grain<F: Fn(i64) -> Frame>(&mut self, nominal: i64, read: &F) {
        let start = match self.prev_start {
            None => nominal,
            Some(prev) => {
                // The "natural continuation" of the previous grain.
                let natural_start = prev + HOP as i64;
                let mut energy_nat = 0.0f32;
                for (k, slot) in self.natural.iter_mut().enumerate() {
                    let f = read(natural_start + (k * DECIMATE) as i64);
                    *slot = f[0] + f[1];
                    energy_nat += *slot * *slot;
                }
                if energy_nat < 1e-9 {
                    nominal
                } else {
                    let region_start = nominal - TOLERANCE;
                    for (k, slot) in self.region.iter_mut().enumerate() {
                        let f = read(region_start + k as i64);
                        *slot = f[0] + f[1];
                    }
                    let (natural, region) = (&self.natural, &self.region);
                    let score = |at: usize| -> f32 {
                        let (mut dot, mut energy) = (0.0f32, 1e-9f32);
                        for (n, s) in natural.iter().zip(region[at..].iter().step_by(DECIMATE)) {
                            dot += n * s;
                            energy += s * s;
                        }
                        dot / energy.sqrt()
                    };
                    // Coarse search, then refine to the exact sample.
                    let last = 2 * TOLERANCE as usize;
                    let mut best_at = TOLERANCE as usize;
                    let mut best_score = score(best_at);
                    for at in (0..=last).step_by(4) {
                        let s = score(at);
                        if s > best_score {
                            (best_at, best_score) = (at, s);
                        }
                    }
                    for at in best_at.saturating_sub(3)..=(best_at + 3).min(last) {
                        let s = score(at);
                        if s > best_score {
                            (best_at, best_score) = (at, s);
                        }
                    }
                    let best = region_start + best_at as i64;
                    best
                }
            }
        };

        for k in 0..GRAIN {
            let f = read(start + k as i64);
            let w = self.window[k];
            self.accum[k][0] += f[0] * w;
            self.accum[k][1] += f[1] * w;
        }
        for k in 0..HOP {
            self.ready.push_back(self.accum[k]);
        }
        self.accum.copy_within(HOP.., 0);
        for f in &mut self.accum[GRAIN - HOP..] {
            *f = [0.0; 2];
        }
        self.prev_start = Some(start);
    }
}
