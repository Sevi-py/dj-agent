//! Render a live Auto DJ outro offline. Pass library metadata JSON (GET /api/tracks),
//! two track id prefixes and a destination for 48 kHz stereo s16le audio.
use anyhow::{ensure, Context, Result};
use dj_core::{
    buffer::{PcmBuffer, StemBuffers, TrackBuffers},
    decode::{decode_file, resample},
    library::Track,
    protocol::DeckTrack,
    Command,
    DeckId::{A, B},
    Engine,
};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    sync::Arc,
};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!(
        args.len() == 5,
        "usage: transition tracks.json from-prefix to-prefix mix.pcm"
    );
    let tracks: Vec<Track> = serde_json::from_slice(&fs::read(&args[1])?)?;
    let mut engine = Engine::new(48000);
    for (deck, id) in [(A, &args[2]), (B, &args[3])] {
        let t = tracks
            .iter()
            .find(|t| t.id.starts_with(id))
            .context("unknown track")?;
        let path = Path::new("library").join(&t.file_name);
        let main = PcmBuffer::from_decoded(&resample(decode_file(&path)?, 48000)?);
        println!(
            "{}: {:?} s",
            t.title,
            main.active
                .map(|(a, b)| (a as f64 / 48000., b as f64 / 48000.))
        );
        let track = DeckTrack {
            id: t.id.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            duration: t.duration,
            bpm: t.bpm,
            beat_offset: t.beat_offset,
            key: t.key.clone(),
            camelot: t.camelot.clone(),
        };
        let dir = Path::new("data/stems").join(&t.id);
        let stems = if dir.join("inst.flac").is_file() {
            let read = |name| -> Result<_> {
                Ok(PcmBuffer::from_decoded(&resample(
                    decode_file(&dir.join(name))?,
                    48000,
                )?))
            };
            let gain = fs::read(dir.join("stems.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .and_then(|v| v.get("gain")?.as_f64())
                .filter(|g| (0.05..=1.0).contains(g))
                .map_or(1.0, |g| 1.0 / g as f32);
            Some(Arc::new(StemBuffers {
                stems: [
                    read("vocals.flac")?,
                    read("drums.flac")?,
                    read("inst.flac")?,
                ],
                gain,
            }))
        } else {
            None
        };
        engine.install_track(
            deck,
            track,
            Arc::new(TrackBuffers {
                sample_rate: 48000,
                main,
            }),
            stems,
        );
    }
    let apply = |e: &mut Engine, c| -> Result<()> {
        let result = e.apply(c);
        ensure!(result.ok, "{:?}", result.error);
        Ok(())
    };
    apply(&mut engine, Command::Play { deck: A })?;
    apply(&mut engine, Command::AutoMix { outro: true })?;
    let plan = engine.peek().mix.unwrap();
    let start = engine.deck(A).beat() + plan.starts_in - 16.;
    println!(
        "{plan:?}, landing at {:.3}s",
        engine
            .deck(A)
            .secs(engine.deck(A).frames_at_beat(start + 16. + plan.beats))
    );
    apply(&mut engine, Command::CancelMix)?;
    apply(
        &mut engine,
        Command::SeekBeat {
            deck: A,
            beat: start.max(0.),
        },
    )?;
    engine.render(&mut [[0.; 2]; 1024]);
    apply(&mut engine, Command::AutoMix { outro: true })?;
    let mut out = BufWriter::new(fs::File::create(&args[4])?);
    let mut post = 0;
    for n in 0..12000 {
        let mut buf = [[0.; 2]; 480];
        engine.render(&mut buf);
        for x in buf.iter().flatten() {
            out.write_all(&((x * 32767.) as i16).to_le_bytes())?;
        }
        if engine.deck(B).playing && !engine.deck(A).playing {
            if post == 0 {
                println!("Handoff complete at {:.2}s", n as f64 / 100.);
            }
            post += 1;
            if post == 1200 {
                break;
            }
        }
    }
    ensure!(post == 1200, "handoff failed");
    Ok(())
}
