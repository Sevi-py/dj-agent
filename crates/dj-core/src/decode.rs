//! Audio file decoding (symphonia) and sample-rate conversion (rubato).

use std::fs::File;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTag};

/// Decoded stereo audio, interleaved f32 (L, R, L, R, ...).
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

impl DecodedAudio {
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    pub fn duration(&self) -> f64 {
        self.frames() as f64 / self.sample_rate as f64
    }

    pub fn mono(&self) -> Vec<f32> {
        self.samples.chunks_exact(2).map(|f| 0.5 * (f[0] + f[1])).collect()
    }
}

fn probe(path: &Path) -> Result<Box<dyn FormatReader>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .with_context(|| format!("unsupported audio format: {}", path.display()))
}

/// Whether the file says what it's called, rather than leaving it to the file name.
pub fn has_title(path: &Path) -> Result<bool> {
    let mut format = probe(path)?;
    Ok(format.metadata().skip_to_latest().is_some_and(|rev| {
        rev.media.tags.iter().any(|tag| matches!(&tag.std, Some(StandardTag::TrackTitle(v)) if !v.trim().is_empty()))
    }))
}

/// Read only the tags so existing analysis caches can be upgraded without re-decoding.
pub fn genre(path: &Path) -> Result<Option<String>> {
    let mut format = probe(path)?;
    Ok(format.metadata().skip_to_latest().and_then(|rev| {
        rev.media.tags.iter().find_map(|tag| match &tag.std {
            Some(StandardTag::Genre(v)) if !v.trim().is_empty() => Some(v.trim().to_owned()),
            _ => None,
        })
    }))
}

/// Decode any supported file (mp3, flac, wav, ogg, m4a/aac, aiff...) to interleaved stereo f32.
pub fn decode_file(path: &Path) -> Result<DecodedAudio> {
    let mut format = probe(path)?;
    let (mut title, mut artist) = (None, None);
    if let Some(rev) = format.metadata().skip_to_latest() {
        for tag in &rev.media.tags {
            match &tag.std {
                Some(StandardTag::TrackTitle(v)) if title.is_none() => title = Some(v.to_string()),
                Some(StandardTag::Artist(v)) if artist.is_none() => artist = Some(v.to_string()),
                _ => {}
            }
        }
    }

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no audio track in {}", path.display()))?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("no audio codec params"))?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .context("no decoder for codec")?;

    let mut sample_rate = params.sample_rate.unwrap_or(44_100);
    let mut out: Vec<f32> = Vec::new();
    let mut scratch: Vec<f32> = Vec::new();

    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(_)) => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                sample_rate = spec.rate();
                let channels = spec.channels().count().max(1);
                scratch.resize(buf.samples_interleaved(), 0.0);
                buf.copy_to_slice_interleaved(&mut scratch);
                match channels {
                    1 => {
                        for &s in &scratch {
                            out.push(s);
                            out.push(s);
                        }
                    }
                    2 => out.extend_from_slice(&scratch),
                    n => {
                        for frame in scratch.chunks_exact(n) {
                            out.push(frame[0]);
                            out.push(frame[1]);
                        }
                    }
                }
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        }
    }

    if out.is_empty() {
        return Err(anyhow!("decoded no audio from {}", path.display()));
    }
    Ok(DecodedAudio { sample_rate, samples: out, title, artist })
}

/// Resample interleaved stereo audio to `target_rate` (FFT-based, high quality,
/// delay-compensated so beatgrids stay aligned).
pub fn resample(audio: DecodedAudio, target_rate: u32) -> Result<DecodedAudio> {
    if audio.sample_rate == target_rate {
        return Ok(audio);
    }
    use rubato::audioadapter_buffers::direct::InterleavedSlice;
    use rubato::{Fft, FixedSync, Resampler};

    let frames = audio.frames();
    let mut resampler =
        Fft::<f32>::new(audio.sample_rate as usize, target_rate as usize, 4096, 2, FixedSync::Both)?;
    let input = InterleavedSlice::new(&audio.samples[..], 2, frames)?;
    let output = resampler.process_all(&input, frames, None)?;
    Ok(DecodedAudio {
        sample_rate: target_rate,
        samples: output.take_data(),
        title: audio.title,
        artist: audio.artist,
    })
}
