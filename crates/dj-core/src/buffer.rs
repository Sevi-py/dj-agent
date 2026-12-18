//! In-memory audio for a loaded track. Stored as 16-bit stereo to keep four
//! buffers per deck (mix + 3 stems) affordable in RAM.

use crate::decode::DecodedAudio;

pub type Frame = [f32; 2];

const I16_SCALE: f32 = 1.0 / 32768.0;

#[derive(Debug)]
pub struct PcmBuffer {
    data: Vec<[i16; 2]>,
    /// First sustained attack and end of useful audio, in frames.
    pub active: Option<(usize, usize)>,
}

impl PcmBuffer {
    pub fn from_decoded(audio: &DecodedAudio) -> Self {
        let data = audio
            .samples
            .chunks_exact(2)
            .map(|f| [to_i16(f[0]), to_i16(f[1])])
            .collect();
        let active = active_region(audio);
        Self { data, active }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    #[inline]
    pub fn frame(&self, i: i64) -> Frame {
        if i < 0 || i as usize >= self.data.len() {
            return [0.0; 2];
        }
        let f = self.data[i as usize];
        [f[0] as f32 * I16_SCALE, f[1] as f32 * I16_SCALE]
    }
}

#[inline]
fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// Stem buffers in the order vocals, drums, inst.
#[derive(Debug)]
pub struct StemBuffers {
    pub stems: [PcmBuffer; 3],
    /// Playback gain that brings the stems back to the level of the original mix.
    pub gain: f32,
}

#[derive(Debug)]
pub struct TrackBuffers {
    pub sample_rate: u32,
    pub main: PcmBuffer,
}

impl TrackBuffers {
    pub fn frames(&self) -> usize {
        self.main.len()
    }
}

// Run during decode, outside the audio lock. Estimate the song's own loudness
// from 200 ms blocks, then look for a sustained entrance at 10 ms resolution.
fn active_region(audio: &DecodedAudio) -> Option<(usize, usize)> {
    let hop = (audio.sample_rate as usize / 100).max(1);
    let power: Vec<f32> = audio.samples.chunks(2 * hop).map(|w| {
        w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32
    }).collect();
    if power.is_empty() { return None; }
    let mean = |w: &[f32]| w.iter().sum::<f32>() / w.len() as f32;
    let mut levels: Vec<_> = power.chunks(20).map(mean).collect();
    let rank = levels.len() * 9 / 10;
    let reference = *levels.select_nth_unstable_by(rank, f32::total_cmp).1;
    let gate = (reference * 0.10).max(1e-6);
    let attack = power.iter().enumerate().position(|(i, &v)| {
        if v < gate { return false; }
        let ahead = &power[i..(i + 100).min(power.len())];
        let strong = ahead.chunks(20).filter(|w| mean(w) >= gate).count();
        strong >= 3.min(ahead.len().div_ceil(20))
    }).or_else(|| power.iter().position(|&v| v >= gate))?;
    let last = power.iter().rposition(|&v| v >= gate * 0.45)?;
    Some((attack * hop, ((last + 1) * hop).min(audio.frames())))
}
