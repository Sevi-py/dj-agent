//! Small, allocation-free DSP building blocks used on the audio thread.

use std::f32::consts::PI;

#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    if db <= -60.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// Biquad coefficients (normalized, a0 = 1).
#[derive(Debug, Clone, Copy)]
pub struct Coeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coeffs {
    pub const IDENTITY: Coeffs = Coeffs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    pub fn lowpass(sr: f32, freq: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * (freq / sr).clamp(1e-5, 0.49);
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Coeffs {
            b0: (1.0 - c) / 2.0 / a0,
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    pub fn highpass(sr: f32, freq: f32, q: f32) -> Self {
        let w0 = 2.0 * PI * (freq / sr).clamp(1e-5, 0.49);
        let (s, c) = w0.sin_cos();
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Coeffs {
            b0: (1.0 + c) / 2.0 / a0,
            b1: -(1.0 + c) / a0,
            b2: (1.0 + c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
        }
    }
}

/// Stereo biquad, transposed direct form II.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    pub c: Coeffs,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    pub fn new(c: Coeffs) -> Self {
        Self { c, z1: [0.0; 2], z2: [0.0; 2] }
    }

    #[inline]
    pub fn process(&mut self, ch: usize, x: f32) -> f32 {
        let c = &self.c;
        let y = c.b0 * x + self.z1[ch];
        self.z1[ch] = c.b1 * x - c.a1 * y + self.z2[ch];
        self.z2[ch] = c.b2 * x - c.a2 * y;
        y
    }

    pub fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }
}

const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// DJ-mixer style 3-band isolator EQ.
///
/// Splits the signal with 4th-order Linkwitz-Riley filters into low (< ~220 Hz) and
/// high (> ~2.4 kHz) bands; the mid band is the remainder, so at unity gain the
/// output is bit-identical to the input and each band can be fully killed.
#[derive(Debug, Clone)]
pub struct IsolatorEq {
    lp: [Biquad; 2],
    hp: [Biquad; 2],
}

impl IsolatorEq {
    pub const LOW_XOVER: f32 = 220.0;
    pub const HIGH_XOVER: f32 = 2400.0;

    pub fn new(sr: f32) -> Self {
        let lp = Coeffs::lowpass(sr, Self::LOW_XOVER, BUTTERWORTH_Q);
        let hp = Coeffs::highpass(sr, Self::HIGH_XOVER, BUTTERWORTH_Q);
        Self { lp: [Biquad::new(lp); 2], hp: [Biquad::new(hp); 2] }
    }

    /// Gains are linear.
    #[inline]
    pub fn process(&mut self, ch: usize, x: f32, low: f32, mid: f32, high: f32) -> f32 {
        let l0 = self.lp[0].process(ch, x);
        let l = self.lp[1].process(ch, l0);
        let h0 = self.hp[0].process(ch, x);
        let h = self.hp[1].process(ch, h0);
        let m = x - l - h;
        l * low + m * mid + h * high
    }

    pub fn reset(&mut self) {
        for f in self.lp.iter_mut().chain(self.hp.iter_mut()) {
            f.reset();
        }
    }
}

/// Bipolar DJ filter: negative = low-pass sweep, positive = high-pass sweep.
#[derive(Debug, Clone)]
pub struct DjFilter {
    sr: f32,
    lp: [Biquad; 2],
    hp: [Biquad; 2],
    last_value: f32,
}

impl DjFilter {
    const Q: f32 = 0.9;

    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            lp: [Biquad::new(Coeffs::IDENTITY); 2],
            hp: [Biquad::new(Coeffs::IDENTITY); 2],
            last_value: f32::NAN,
        }
    }

    /// Update coefficients for a filter position in -1..1. Call once per block.
    pub fn set(&mut self, value: f32) {
        if value == self.last_value {
            return;
        }
        self.last_value = value;
        let v = value.clamp(-1.0, 1.0);
        if v < 0.0 {
            // 20 kHz → 60 Hz, exponential.
            let t = -v;
            let freq = 20_000.0 * (60.0f32 / 20_000.0).powf(t);
            let c = Coeffs::lowpass(self.sr, freq, Self::Q);
            self.lp.iter_mut().for_each(|b| b.c = c);
            self.hp.iter_mut().for_each(|b| b.c = Coeffs::IDENTITY);
        } else if v > 0.0 {
            // 15 Hz → 9 kHz.
            let freq = 15.0 * (9_000.0f32 / 15.0).powf(v);
            let c = Coeffs::highpass(self.sr, freq, Self::Q);
            self.hp.iter_mut().for_each(|b| b.c = c);
            self.lp.iter_mut().for_each(|b| b.c = Coeffs::IDENTITY);
        } else {
            self.lp.iter_mut().for_each(|b| b.c = Coeffs::IDENTITY);
            self.hp.iter_mut().for_each(|b| b.c = Coeffs::IDENTITY);
        }
    }

    #[inline]
    pub fn process(&mut self, ch: usize, x: f32) -> f32 {
        let y0 = self.lp[0].process(ch, x);
        let y = self.lp[1].process(ch, y0);
        let z0 = self.hp[0].process(ch, y);
        self.hp[1].process(ch, z0)
    }
}

/// Stereo feedback delay with smoothly varying delay time (tape-style), used as a
/// beat-synced echo send.
#[derive(Debug, Clone)]
pub struct Echo {
    buf: Vec<[f32; 2]>,
    write: usize,
    delay: f32,
    target_delay: f32,
    tone: [f32; 2],
}

impl Echo {
    pub fn new(sr: f32, max_seconds: f32) -> Self {
        let len = (sr * max_seconds) as usize + 2;
        Self { buf: vec![[0.0; 2]; len], write: 0, delay: sr * 0.5, target_delay: sr * 0.5, tone: [0.0; 2] }
    }

    pub fn set_delay_frames(&mut self, frames: f32) {
        self.target_delay = frames.clamp(16.0, (self.buf.len() - 2) as f32);
    }

    /// Returns the wet output for this frame. `send` is the input to the delay line.
    #[inline]
    pub fn process(&mut self, send: [f32; 2], feedback: f32) -> [f32; 2] {
        // Glide the delay time to avoid clicks when the tempo changes.
        self.delay += (self.target_delay - self.delay) * 0.0005;
        let len = self.buf.len();
        let read_pos = self.write as f32 - self.delay;
        let read_pos = if read_pos < 0.0 { read_pos + len as f32 } else { read_pos };
        let i0 = read_pos as usize % len;
        let i1 = (i0 + 1) % len;
        let frac = read_pos - read_pos.floor();
        let mut out = [0.0; 2];
        for ch in 0..2 {
            let d = self.buf[i0][ch] * (1.0 - frac) + self.buf[i1][ch] * frac;
            // Gentle low-pass in the feedback path so repeats darken like a real echo.
            self.tone[ch] += (d - self.tone[ch]) * 0.45;
            out[ch] = self.tone[ch];
        }
        self.buf[self.write] = [send[0] + out[0] * feedback, send[1] + out[1] * feedback];
        self.write = (self.write + 1) % len;
        out
    }

    pub fn is_silent(&self) -> bool {
        self.tone[0].abs() < 1e-6 && self.tone[1].abs() < 1e-6
    }
}

/// Soft limiter for the master bus: transparent below ~-1 dBFS, smooth saturation above.
#[inline]
pub fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.89;
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        let over = (a - KNEE) / (1.0 - KNEE);
        let y = KNEE + (1.0 - KNEE) * (over / (1.0 + over));
        y.copysign(x)
    }
}

/// Apply an easing curve to a 0..1 progress value.
pub fn ease(curve: crate::protocol::Curve, t: f32) -> f32 {
    use crate::protocol::Curve;
    let t = t.clamp(0.0, 1.0);
    match curve {
        Curve::Linear => t,
        Curve::Smooth => t * t * (3.0 - 2.0 * t),
        Curve::EaseIn => t * t,
        Curve::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
    }
}
