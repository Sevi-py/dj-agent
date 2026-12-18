//! Audio file decoding (symphonia) and sample-rate conversion (rubato).

use std::fs::File;
use std::path::Path;

use anyhow::{anyhow, Context, Result};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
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

/// Decode any supported file (mp3, flac, wav, ogg, m4a/aac, aiff...) to interleaved stereo f32.
pub fn decode_file(path: &Path) -> Result<DecodedAudio> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .with_context(|| format!("unsupported audio format: {}", path.display()))?;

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

/// Resample interleaved stereo audio to `target_rate` (high quality sinc).
pub fn resample(audio: DecodedAudio, target_rate: u32) -> Result<DecodedAudio> {
    if audio.sample_rate == target_rate {
        return Ok(audio);
    }
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let ratio = target_rate as f64 / audio.sample_rate as f64;
    let chunk = 8192;
    let mut resampler = SincFixedIn::<f32>::new(ratio, 1.0, params, chunk, 2)?;

    let frames = audio.frames();
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for f in audio.samples.chunks_exact(2) {
        left.push(f[0]);
        right.push(f[1]);
    }

    let mut out_l = Vec::with_capacity((frames as f64 * ratio) as usize + chunk);
    let mut out_r = Vec::with_capacity(out_l.capacity());
    let mut pos = 0;
    while pos + chunk <= frames {
        let res = resampler.process(&[&left[pos..pos + chunk], &right[pos..pos + chunk]], None)?;
        out_l.extend_from_slice(&res[0]);
        out_r.extend_from_slice(&res[1]);
        pos += chunk;
    }
    if pos < frames {
        let res = resampler
            .process_partial(Some(&[&left[pos..], &right[pos..]]), None)?;
        out_l.extend_from_slice(&res[0]);
        out_r.extend_from_slice(&res[1]);
    }
    // Flush the filter delay.
    let res = resampler.process_partial::<&[f32]>(None, None)?;
    out_l.extend_from_slice(&res[0]);
    out_r.extend_from_slice(&res[1]);

    // Compensate the resampler delay so beatgrids stay aligned.
    let delay = resampler.output_delay();
    let expected = (frames as f64 * ratio).round() as usize;
    let mut samples = Vec::with_capacity(expected * 2);
    for i in delay..(delay + expected).min(out_l.len()) {
        samples.push(out_l[i]);
        samples.push(out_r[i]);
    }
    Ok(DecodedAudio { sample_rate: target_rate, samples, title: audio.title, artist: audio.artist })
}
