//! Offline track analysis: tempo + beatgrid, musical key, energy and a 3-band
//! waveform summary for drawing.

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;

use crate::dsp::{Biquad, Coeffs};
use crate::library::Waveform;

pub const WAVEFORM_PPS: f32 = 100.0;

#[derive(Debug, Clone)]
pub struct Analysis {
    pub bpm: f64,
    pub beat_offset: f64,
    pub key: Option<String>,
    pub camelot: Option<String>,
    pub energy: f32,
    pub waveform: Waveform,
}

/// Grid quality: how far (ms) the local beat phase of each ~12 s section is from the
/// grid, plus the share of sections that agree within 25 ms. Used for tests/diagnostics.
pub fn grid_residuals_ms(mono: &[f32], sr: u32, bpm: f64, offset: f64) -> (Vec<(f64, f64)>, f64) {
    let onset = onset_envelope(mono, sr);
    let fps = onset.fps;
    let period = 60.0 * fps / bpm;
    let base = (offset * fps).rem_euclid(period);
    let (win, hop) = ((fps * 12.0) as usize, (fps * 6.0) as usize);
    let mut out = Vec::new();
    let (mut ok, mut total) = (0.0, 0.0);
    let mut start = 0;
    while start + win <= onset.flux.len() {
        let (ph, contrast) = local_phase(&onset.flux, period, start, start + win);
        if contrast > 1.2 {
            let mut d = (ph - base).rem_euclid(period);
            if d > period / 2.0 {
                d -= period;
            }
            let ms = d / fps * 1000.0;
            out.push((start as f64 / fps, ms));
            total += 1.0;
            if ms.abs() < 25.0 {
                ok += 1.0;
            }
        }
        start += hop;
    }
    (out, if total > 0.0 { ok / total } else { 0.0 })
}

pub fn analyze(mono: &[f32], sr: u32) -> Analysis {
    let onset = onset_envelope(mono, sr);
    let (bpm, beat_offset) = estimate_beatgrid(&onset);
    let (key, camelot) = match detect_key(mono, sr) {
        Some((k, c)) => (Some(k), Some(c)),
        None => (None, None),
    };
    let waveform = waveform(mono, sr);
    let energy = energy(mono, &onset);
    Analysis { bpm, beat_offset, key, camelot, energy, waveform }
}

// ----------------------------------------------------------------------------
// Onset envelope
// ----------------------------------------------------------------------------

pub struct Onset {
    /// Frames per second of the envelopes.
    pub fps: f64,
    /// Full-band spectral flux (normalized).
    pub flux: Vec<f32>,
    /// Low-band (kick) flux.
    pub low: Vec<f32>,
    /// High-band (snare/hat) flux (normalized).
    pub high: Vec<f32>,
    /// Frame energy (dB-ish, smoothed later) for section-change detection.
    pub energy: Vec<f32>,
}

fn hann(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect()
}

fn onset_envelope(mono: &[f32], sr: u32) -> Onset {
    const N: usize = 2048;
    let hop = (sr as usize / 100).max(1);
    let fps = sr as f64 / hop as f64;
    let window = hann(N);
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let bins = N / 2;
    let low_bin = ((150.0 / sr as f32) * N as f32).ceil() as usize;
    let max_bin = (((11_000.0 / sr as f32) * N as f32) as usize).min(bins);

    let frames = mono.len() / hop + 1;
    let mut prev = vec![0.0f32; bins];
    let mut cur = vec![0.0f32; bins];
    let mut prev_s = vec![0.0f32; bins];
    let mut flux = Vec::with_capacity(frames);
    let mut low = Vec::with_capacity(frames);
    let mut high = Vec::with_capacity(frames);
    let mut energy = Vec::with_capacity(frames);
    let high_bin = ((2500.0 / sr as f32) * N as f32) as usize;
    let mut buf = vec![Complex32::new(0.0, 0.0); N];

    for f in 0..frames {
        // Centered frames: frame f is centered on sample f*hop.
        let center = (f * hop) as isize;
        let start = center - (N / 2) as isize;
        for (i, b) in buf.iter_mut().enumerate() {
            let idx = start + i as isize;
            let s = if idx >= 0 && (idx as usize) < mono.len() { mono[idx as usize] } else { 0.0 };
            *b = Complex32::new(s * window[i], 0.0);
        }
        fft.process(&mut buf);
        let mut total = 0.0f32;
        let mut low_total = 0.0f32;
        let mut high_total = 0.0f32;
        let mut e = 0.0f32;
        for k in 1..max_bin {
            let mag = (1.0 + 1000.0 * buf[k].norm()).ln();
            cur[k] = mag;
            let d = (mag - prev[k]).max(0.0);
            total += d;
            // Kick/snare bands use gentler compression so accents survive.
            let root = buf[k].norm().sqrt();
            let ds = (root - prev_s[k]).max(0.0);
            prev_s[k] = root;
            if k <= low_bin {
                low_total += ds;
            } else if k >= high_bin {
                high_total += ds;
            }
            e += buf[k].norm_sqr();
        }
        std::mem::swap(&mut prev, &mut cur);
        flux.push(total);
        low.push(low_total);
        high.push(high_total);
        energy.push((1e-9 + e).ln());
    }

    Onset {
        fps,
        flux: normalize_envelope(flux, fps),
        low: normalize_envelope(low, fps),
        high: normalize_envelope(high, fps),
        energy,
    }
}

/// Subtract a moving average and half-wave rectify, then scale to unit max.
fn normalize_envelope(env: Vec<f32>, fps: f64) -> Vec<f32> {
    let w = (fps * 0.4) as usize | 1;
    let n = env.len();
    let mut prefix = vec![0.0f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + env[i] as f64;
    }
    let mut out: Vec<f32> = (0..n)
        .map(|i| {
            let a = i.saturating_sub(w / 2);
            let b = (i + w / 2 + 1).min(n);
            let mean = (prefix[b] - prefix[a]) / (b - a) as f64;
            (env[i] as f64 - mean).max(0.0) as f32
        })
        .collect();
    let max = out.iter().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        out.iter_mut().for_each(|v| *v /= max);
    }
    out
}

// ----------------------------------------------------------------------------
// Tempo + beatgrid
// ----------------------------------------------------------------------------

#[inline]
fn interp(env: &[f32], x: f64) -> f32 {
    if x < 0.0 {
        return 0.0;
    }
    let i = x as usize;
    if i + 1 >= env.len() {
        return 0.0;
    }
    let t = (x - i as f64) as f32;
    env[i] * (1.0 - t) + env[i + 1] * t
}

fn autocorr(env: &[f32], lag: f64) -> f64 {
    let n = env.len();
    let l = lag.round() as usize;
    if l == 0 || l >= n {
        return 0.0;
    }
    let mut s = 0.0f64;
    for i in 0..n - l {
        s += (env[i] * env[i + l]) as f64;
    }
    s / (n - l) as f64
}

/// Best (score, phase) of a beat comb with fractional `period` frames.
fn comb_score(env: &[f32], period: f64) -> (f64, f64) {
    let n = env.len() as f64;
    let mut best = (0.0, 0.0);
    let mut phase = 0.0;
    while phase < period {
        let mut s = 0.0f64;
        let mut x = phase;
        let mut count = 0;
        while x < n - 1.0 {
            s += interp(env, x) as f64;
            x += period;
            count += 1;
        }
        let s = if count > 0 { s / count as f64 } else { 0.0 };
        if s > best.0 {
            best = (s, phase);
        }
        phase += 0.5;
    }
    best
}

/// How strongly the energy changes at bar boundaries starting at `start` (frames),
/// spaced `bar` frames apart: compares the bar before and after each boundary.
fn section_novelty(energy: &[f32], start: f64, bar: f64) -> f64 {
    let n = energy.len();
    let mut prefix = vec![0.0f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + energy[i] as f64;
    }
    let mean = |a: f64, b: f64| -> f64 {
        let (a, b) = (a.max(0.0) as usize, (b.max(0.0) as usize).min(n));
        if b <= a {
            0.0
        } else {
            (prefix[b] - prefix[a]) / (b - a) as f64
        }
    };
    let mut x = start + bar;
    let mut vals = Vec::new();
    while x + bar < n as f64 {
        vals.push((mean(x, x + bar) - mean(x - bar, x)).abs());
        x += bar;
    }
    if vals.is_empty() {
        return 0.0;
    }
    // Only the strongest changes matter (section boundaries), not every bar.
    vals.sort_by(|a, b| b.total_cmp(a));
    let top = (vals.len() / 8).max(1);
    vals[..top].iter().sum::<f64>() / top as f64
}

/// Best beat phase (frames, relative to frame 0) using only beats inside [start, end),
/// plus how much it stands out from the average phase (contrast).
fn local_phase(env: &[f32], period: f64, start: usize, end: usize) -> (f64, f64) {
    let mut best = (0.0, f64::MIN);
    let mut total = 0.0f64;
    let mut n = 0.0f64;
    let mut phase = 0.0;
    while phase < period {
        let k0 = ((start as f64 - phase) / period).ceil().max(0.0);
        let mut x = phase + k0 * period;
        let mut s = 0.0;
        let mut c = 0;
        while x < end as f64 {
            s += interp(env, x) as f64;
            x += period;
            c += 1;
        }
        let s = if c > 0 { s / c as f64 } else { 0.0 };
        total += s;
        n += 1.0;
        if s > best.1 {
            best = (phase, s);
        }
        phase += 0.25;
    }
    let mean = total / n.max(1.0);
    (best.0, if mean > 0.0 { best.1 / mean } else { 0.0 })
}

/// Common beat phase of the grid: weighted circular mean of the window phases that
/// agree with the majority.
fn grid_phase(env: &[f32], period: f64, fps: f64) -> f64 {
    let win = (fps * 12.0) as usize;
    let hop = (fps * 4.0) as usize;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut start = 0;
    while start + win <= env.len() {
        let (ph, contrast) = local_phase(env, period, start, start + win);
        let w = (contrast - 1.1).clamp(0.0, 1.5);
        if w > 0.0 {
            pts.push((ph, w));
        }
        start += hop;
    }
    if pts.is_empty() {
        return comb_score(env, period).1;
    }
    let tol = 0.03 * fps;
    let diff = |a: f64, b: f64| {
        let d = (a - b).rem_euclid(period);
        if d > period / 2.0 { d - period } else { d }
    };
    let center = pts
        .iter()
        .map(|&(c, _)| (c, pts.iter().filter(|(p, _)| diff(*p, c).abs() <= tol).map(|p| p.1).sum::<f64>()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
        .unwrap_or(0.0);
    let (mut num, mut den) = (0.0, 0.0);
    for &(p, w) in &pts {
        let d = diff(p, center);
        if d.abs() <= tol {
            num += w * d;
            den += w;
        }
    }
    (center + num / den.max(1e-9)).rem_euclid(period)
}

/// How well a grid with `period` fits the whole track: 0..1, dominated by the share
/// of ~12 s windows whose local beat phase agrees with one common phase, with a small
/// bonus for how tightly they agree. Circular, so it can't be derailed by wrap-around.
fn grid_agreement(env: &[f32], period: f64, fps: f64) -> f64 {
    let win = (fps * 12.0) as usize;
    let hop = (fps * 4.0) as usize;
    let mut pts: Vec<(f64, f64)> = Vec::new(); // (phase, weight)
    let mut start = 0;
    while start + win <= env.len() {
        let (ph, contrast) = local_phase(env, period, start, start + win);
        let w = (contrast - 1.1).clamp(0.0, 1.5);
        if w > 0.0 {
            pts.push((ph, w));
        }
        start += hop;
    }
    if pts.len() < 2 {
        let (s, _) = comb_score(env, period);
        return s * 0.01;
    }
    let total: f64 = pts.iter().map(|p| p.1).sum();
    let tol = 0.022 * fps; // 22 ms
    let mut best = 0.0f64;
    for &(center, _) in &pts {
        let mut inside = 0.0;
        let mut closeness = 0.0;
        for &(ph, w) in &pts {
            let mut d = (ph - center).rem_euclid(period);
            if d > period / 2.0 {
                d -= period;
            }
            let d = d.abs();
            if d <= tol {
                inside += w;
                closeness += w * (1.0 - d / tol);
            }
        }
        best = best.max((inside + 0.1 * closeness) / (1.1 * total));
    }
    best
}

fn estimate_beatgrid(onset: &Onset) -> (f64, f64) {
    let env = &onset.flux;
    let fps = onset.fps;
    if env.len() < (fps * 8.0) as usize {
        return (120.0, 0.0);
    }

    // 1. Coarse tempo from a harmonically weighted autocorrelation with a tempo prior.
    let mut best_bpm = 120.0;
    let mut best = f64::MIN;
    let mut bpm = 70.0;
    while bpm <= 180.0 {
        let lag = 60.0 * fps / bpm;
        let s = autocorr(env, lag) + 0.5 * autocorr(env, lag * 2.0) + 0.25 * autocorr(env, lag * 4.0);
        let prior = (-0.5 * ((bpm / 122.0f64).log2() / 0.9).powi(2)).exp();
        let score = s * prior;
        if score > best {
            best = score;
            best_bpm = bpm;
        }
        bpm += 0.25;
    }

    // 2. Find the tempo whose beat grid the most sections of the track agree on:
    //    measure local beat phase in ~12 s windows and maximize the share of windows
    //    that sit on one common grid. First coarse (also around the neighbours the
    //    autocorrelation may have confused), then finer and finer.
    let mut center = best_bpm;
    let mut best_fit = (f64::MIN, best_bpm);
    for (range, step) in [(2.0, 0.04), (0.06, 0.004), (0.006, 0.0005)] {
        let mut b = center - range;
        while b <= center + range + 1e-9 {
            let fit = grid_agreement(env, 60.0 * fps / b, fps);
            if fit > best_fit.0 {
                best_fit = (fit, b);
            }
            b += step;
        }
        center = best_fit.1;
    }
    let mut bpm = best_fit.1;

    // 3. Produced music usually sits on an integer (or half) BPM. Snap only if the
    //    rounded grid fits the track just as well, i.e. it would not drift.
    for step in [1.0, 0.5] {
        let snapped = (bpm / step).round() * step;
        if (bpm - snapped).abs() <= 0.06 {
            let fit = grid_agreement(env, 60.0 * fps / snapped, fps);
            if fit >= best_fit.0 - 0.012 {
                bpm = snapped;
                break;
            }
        }
    }
    bpm = (bpm * 1000.0).round() / 1000.0;
    let mut phase = grid_phase(env, 60.0 * fps / bpm, fps);

    // 4. Octave check: if there are equally strong kicks halfway between the beats,
    //    the real tempo is double (e.g. 174 BPM drum & bass read as 87).
    if bpm < 95.0 {
        let period = 60.0 * fps / bpm;
        let kick_at = |offset: f64| {
            let (mut s, mut c, mut x) = (0.0f64, 0.0f64, phase + offset);
            while x < onset.low.len() as f64 - 1.0 {
                s += interp(&onset.low, x) as f64;
                c += 1.0;
                x += period;
            }
            s / c.max(1.0)
        };
        if kick_at(period / 2.0) > 0.75 * kick_at(0.0) {
            bpm *= 2.0;
            phase = phase.rem_euclid(period / 2.0);
        }
    }

    // 5. Downbeat. First: kicks without snares (kick-heavy, snare-light beats are
    //    1 and 3). Then decide between 1 and 3 by where sections change (phrases,
    //    drops and breakdowns start on downbeats).
    let period = 60.0 * fps / bpm;
    let bar_sum = |env: &[f32], j: usize| -> f64 {
        let mut s = 0.0f64;
        let mut c = 0.0f64;
        let mut x = phase + j as f64 * period;
        while x < env.len() as f64 - 1.0 {
            s += interp(env, x) as f64;
            c += 1.0;
            x += period * 4.0;
        }
        s / c.max(1.0)
    };
    let kick_score: Vec<f64> = (0..4).map(|j| bar_sum(&onset.low, j) - 0.6 * bar_sum(&onset.high, j)).collect();
    let mut best_j = (0..4).max_by(|a, b| kick_score[*a].total_cmp(&kick_score[*b])).unwrap_or(0);
    let alt = (best_j + 2) % 4;
    let nov_best = section_novelty(&onset.energy, phase + best_j as f64 * period, period * 4.0);
    let nov_alt = section_novelty(&onset.energy, phase + alt as f64 * period, period * 4.0);
    if nov_alt > 0.2 && nov_alt > nov_best * 1.15 && kick_score[alt] > kick_score[best_j] * 0.75 {
        best_j = alt;
    }
    let first = (phase + best_j as f64 * period) / fps;
    let bar = 4.0 * 60.0 / bpm;
    let offset = first.rem_euclid(bar);
    (bpm, offset)
}

// ----------------------------------------------------------------------------
// Key detection (chroma + Krumhansl-Kessler profiles)
// ----------------------------------------------------------------------------

const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
const NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
// Camelot numbers indexed by tonic pitch class.
const CAMELOT_MAJOR: [u8; 12] = [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1];
const CAMELOT_MINOR: [u8; 12] = [5, 12, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10];

fn detect_key(mono: &[f32], sr: u32) -> Option<(String, String)> {
    const N: usize = 8192;
    let hop = N;
    if mono.len() < N * 4 {
        return None;
    }
    let window = hann(N);
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(N);
    let mut buf = vec![Complex32::new(0.0, 0.0); N];

    // Precompute bin → pitch class.
    let bin_pc: Vec<Option<usize>> = (0..N / 2)
        .map(|k| {
            let f = k as f64 * sr as f64 / N as f64;
            if !(60.0..=2000.0).contains(&f) {
                return None;
            }
            let midi = 69.0 + 12.0 * (f / 440.0).log2();
            Some((midi.round() as i64).rem_euclid(12) as usize)
        })
        .collect();

    let mut chroma = [0.0f64; 12];
    let mut start = 0;
    while start + N <= mono.len() {
        for i in 0..N {
            buf[i] = Complex32::new(mono[start + i] * window[i], 0.0);
        }
        fft.process(&mut buf);
        let mut frame = [0.0f64; 12];
        for (k, pc) in bin_pc.iter().enumerate() {
            if let Some(pc) = pc {
                frame[*pc] += buf[k].norm() as f64;
            }
        }
        let sum: f64 = frame.iter().sum();
        if sum > 1e-6 {
            for i in 0..12 {
                chroma[i] += frame[i] / sum;
            }
        }
        start += hop;
    }

    let corr = |profile: &[f64; 12], tonic: usize| -> f64 {
        let pm: f64 = profile.iter().sum::<f64>() / 12.0;
        let cm: f64 = chroma.iter().sum::<f64>() / 12.0;
        let (mut num, mut dp, mut dc) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let p = profile[(i + 12 - tonic) % 12] - pm;
            let c = chroma[i] - cm;
            num += p * c;
            dp += p * p;
            dc += c * c;
        }
        num / (dp.sqrt() * dc.sqrt() + 1e-12)
    };

    let mut best = (f64::MIN, 0, false);
    for tonic in 0..12 {
        let maj = corr(&MAJOR, tonic);
        if maj > best.0 {
            best = (maj, tonic, false);
        }
        let min = corr(&MINOR, tonic);
        if min > best.0 {
            best = (min, tonic, true);
        }
    }
    let (_, tonic, minor) = best;
    let key = format!("{} {}", NAMES[tonic], if minor { "minor" } else { "major" });
    let camelot = if minor {
        format!("{}A", CAMELOT_MINOR[tonic])
    } else {
        format!("{}B", CAMELOT_MAJOR[tonic])
    };
    Some((key, camelot))
}

// ----------------------------------------------------------------------------
// Waveform + energy
// ----------------------------------------------------------------------------

fn waveform(mono: &[f32], sr: u32) -> Waveform {
    let srf = sr as f32;
    let win = (srf / WAVEFORM_PPS) as usize;
    let q = std::f32::consts::FRAC_1_SQRT_2;
    let mut lp = [Biquad::new(Coeffs::lowpass(srf, 200.0, q)), Biquad::new(Coeffs::lowpass(srf, 200.0, q))];
    let mut hp = [Biquad::new(Coeffs::highpass(srf, 2500.0, q)), Biquad::new(Coeffs::highpass(srf, 2500.0, q))];

    let points = mono.len() / win.max(1);
    let mut peak = Vec::with_capacity(points);
    let mut bands = [Vec::with_capacity(points), Vec::with_capacity(points), Vec::with_capacity(points)];
    for p in 0..points {
        let mut pk = 0.0f32;
        let mut e = [0.0f32; 3];
        for &x in &mono[p * win..(p + 1) * win] {
            let l0 = lp[0].process(0, x);
            let l = lp[1].process(0, l0);
            let h0 = hp[0].process(0, x);
            let h = hp[1].process(0, h0);
            let m = x - l - h;
            pk = pk.max(x.abs());
            e[0] += l * l;
            e[1] += m * m;
            e[2] += h * h;
        }
        peak.push(pk);
        for b in 0..3 {
            bands[b].push((e[b] / win as f32).sqrt());
        }
    }

    let to_u8 = |v: &[f32], gamma: f32| -> Vec<u8> {
        let mut sorted: Vec<f32> = v.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let ref_v = sorted.get((sorted.len() as f32 * 0.995) as usize).copied().unwrap_or(1.0).max(1e-6);
        v.iter().map(|x| ((x / ref_v).min(1.0).powf(gamma) * 255.0).round() as u8).collect()
    };

    let [low, mid, high] = bands;
    Waveform {
        points_per_second: WAVEFORM_PPS,
        peak: to_u8(&peak, 1.0),
        low: to_u8(&low, 0.8),
        mid: to_u8(&mid, 0.8),
        high: to_u8(&high, 0.8),
    }
}

fn energy(mono: &[f32], onset: &Onset) -> f32 {
    let rms = (mono.iter().map(|x| (x * x) as f64).sum::<f64>() / mono.len().max(1) as f64).sqrt();
    let db = 20.0 * rms.max(1e-9).log10();
    let loud = ((db + 24.0) / 18.0).clamp(0.0, 1.0);
    let density = onset.flux.iter().map(|v| *v as f64).sum::<f64>() / onset.flux.len().max(1) as f64;
    let dens = (density / 0.12).clamp(0.0, 1.0);
    (0.6 * loud + 0.4 * dens) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drum loop at a known tempo: kick on every beat (accent on the downbeat),
    /// off-beat hats, a snare on 2 and 4 and some noise.
    fn synth(bpm: f64, first_beat: f64, seconds: f64, sr: u32) -> Vec<f32> {
        let n = (seconds * sr as f64) as usize;
        let mut out = vec![0.0f32; n];
        let spb = 60.0 / bpm;
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let mut add = |t: f64, len: f64, f: &mut dyn FnMut(f64) -> f32| {
            let s = (t * sr as f64) as isize;
            for i in 0..(len * sr as f64) as isize {
                let idx = s + i;
                if idx >= 0 && (idx as usize) < n {
                    out[idx as usize] += f(i as f64 / sr as f64);
                }
            }
        };
        let mut beat = 0i64;
        loop {
            let t = first_beat + beat as f64 * spb;
            if t > seconds {
                break;
            }
            if t >= 0.0 {
                let accent = if beat % 4 == 0 { 1.0 } else { 0.7 };
                add(t, 0.25, &mut |x| {
                    let f = 50.0 + 90.0 * (-x * 30.0).exp();
                    (accent * (2.0 * std::f64::consts::PI * f * x).sin() * (-x * 12.0).exp()) as f32
                });
                if beat % 2 == 1 {
                    add(t, 0.12, &mut |x| (0.0 + (-x * 25.0).exp() * 0.4) as f32 * rnd_static(x));
                }
            }
            let hat = t + spb / 2.0;
            add(hat, 0.04, &mut |x| ((-x * 120.0).exp() * 0.15) as f32 * rnd_static(x * 7.3));
            beat += 1;
        }
        for s in out.iter_mut() {
            *s = *s * 0.5 + rnd() * 0.01;
        }
        out
    }

    fn rnd_static(x: f64) -> f32 {
        ((x * 12_345.678).sin() * 43_758.545).fract() as f32 * 2.0 - 1.0
    }

    fn check(bpm: f64, first: f64) {
        let sr = 44_100;
        let audio = synth(bpm, first, 180.0, sr);
        let onset = onset_envelope(&audio, sr);
        let (est, offset) = estimate_beatgrid(&onset);
        assert!((est - bpm).abs() < 0.02, "bpm {bpm}: estimated {est}");
        // The grid must line up with the true beats (mod one bar, downbeat detected).
        let bar = 4.0 * 60.0 / bpm;
        let mut err = (offset - first).rem_euclid(bar);
        if err > bar / 2.0 {
            err -= bar;
        }
        assert!(err.abs() < 0.015, "bpm {bpm}: offset {offset} vs {first} (err {err})");
    }

    #[test]
    fn integer_tempos() {
        check(128.0, 0.31);
        check(90.0, 1.07);
        check(140.0, 0.05);
        check(174.0, 0.62);
    }

    #[test]
    fn fractional_tempos() {
        check(123.37, 0.44);
        check(97.85, 0.9);
        check(132.5, 0.2);
    }
}
