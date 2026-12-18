//! Audio output. Opens the default output device with cpal and drives the engine
//! from its callback. If no device is available (headless server, CI), a timer
//! thread renders into the void so the engine clock and UI keep working.

use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use parking_lot::Mutex;

use crate::buffer::Frame;
use crate::engine::Engine;

pub type SharedEngine = Arc<Mutex<Engine>>;

pub struct AudioInfo {
    pub sample_rate: u32,
    pub device: Option<String>,
}

/// Probe the default device's sample rate so the engine can be created at that rate.
pub fn probe_output() -> Option<AudioInfo> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let config = device.default_output_config().ok()?;
    let name = device.description().ok().map(|d| d.name().to_string());
    Some(AudioInfo { sample_rate: config.sample_rate(), device: name })
}

/// Start the audio thread. Returns once the stream is running (or the fallback started).
pub fn start(engine: SharedEngine) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<String>>();
    let eng = engine.clone();
    thread::Builder::new().name("audio-output".into()).spawn(move || {
        match open_stream(eng.clone()) {
            Ok((stream, name)) => {
                let _ = tx.send(Ok(name));
                // Keep the stream alive for the life of the process.
                let _stream = stream;
                loop {
                    thread::park();
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        }
    })?;

    match rx.recv().unwrap_or_else(|_| Err(anyhow!("audio thread died"))) {
        Ok(name) => {
            let mut e = engine.lock();
            e.audio_ok = true;
            e.audio_device = Some(name);
            Ok(())
        }
        Err(err) => {
            tracing::warn!("no audio output ({err:#}); running silent clock");
            {
                let mut e = engine.lock();
                e.audio_ok = false;
                e.audio_device = None;
            }
            start_silent(&engine);
            Ok(())
        }
    }
}

fn open_stream(engine: SharedEngine) -> Result<(cpal::Stream, String)> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or_else(|| anyhow!("no default output device"))?;
    let supported = device.default_output_config()?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "default".into());
    let format = supported.sample_format();
    let mut config: cpal::StreamConfig = supported.into();
    let engine_sr = engine.lock().sample_rate();
    config.sample_rate = engine_sr;
    // Small, fixed buffer for low latency where the backend allows it.
    config.buffer_size = cpal::BufferSize::Default;

    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, engine)?,
        SampleFormat::I16 => build::<i16>(&device, &config, engine)?,
        SampleFormat::I32 => build::<i32>(&device, &config, engine)?,
        SampleFormat::U16 => build::<u16>(&device, &config, engine)?,
        SampleFormat::F64 => build::<f64>(&device, &config, engine)?,
        other => return Err(anyhow!("unsupported sample format {other:?}")),
    };
    stream.play()?;
    Ok((stream, name))
}

fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, engine: SharedEngine) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let mut scratch: Vec<Frame> = vec![[0.0; 2]; 8192];
    let stream = device.build_output_stream(
        config.clone(),
        move |data: &mut [T], _| {
            let frames = data.len() / channels.max(1);
            if scratch.len() < frames {
                scratch.resize(frames, [0.0; 2]);
            }
            let buf = &mut scratch[..frames];
            engine.lock().render(buf);
            for (out, f) in data.chunks_mut(channels).zip(buf.iter()) {
                match channels {
                    1 => out[0] = T::from_sample(0.5 * (f[0] + f[1])),
                    _ => {
                        out[0] = T::from_sample(f[0]);
                        out[1] = T::from_sample(f[1]);
                        for o in out.iter_mut().skip(2) {
                            *o = T::from_sample(0.0);
                        }
                    }
                }
            }
        },
        |err| tracing::warn!("audio stream error: {err}"),
        None,
    )?;
    Ok(stream)
}

/// Run an engine without an output device until its last owner drops it.
pub fn start_silent(engine: &SharedEngine) {
    let engine: Weak<Mutex<Engine>> = Arc::downgrade(engine);
    thread::Builder::new()
        .name("audio-silent".into())
        .spawn(move || {
            let Some(sr) = engine.upgrade().map(|e| e.lock().sample_rate() as f64) else { return };
            const N: usize = 512;
            let mut buf = vec![[0.0f32; 2]; N];
            let period = Duration::from_secs_f64(N as f64 / sr);
            let mut next = Instant::now();
            while let Some(engine) = engine.upgrade() {
                engine.lock().render(&mut buf);
                drop(engine);
                next += period;
                let now = Instant::now();
                if next > now {
                    thread::sleep(next - now);
                } else {
                    next = now;
                }
            }
        })
        .expect("spawn silent audio thread");
}
