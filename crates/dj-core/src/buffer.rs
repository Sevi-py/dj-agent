//! In-memory audio for a loaded track. Stored as 16-bit stereo to keep four
//! buffers per deck (mix + 3 stems) affordable in RAM.

use crate::decode::DecodedAudio;

pub type Frame = [f32; 2];

const I16_SCALE: f32 = 1.0 / 32768.0;

#[derive(Debug)]
pub struct PcmBuffer {
    data: Vec<[i16; 2]>,
}

impl PcmBuffer {
    pub fn from_decoded(audio: &DecodedAudio) -> Self {
        let data = audio
            .samples
            .chunks_exact(2)
            .map(|f| [to_i16(f[0]), to_i16(f[1])])
            .collect();
        Self { data }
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
