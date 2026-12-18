//! Behavioural tests for the engine, rendered offline.

use std::f64::consts::TAU;
use std::sync::Arc;
use std::time::Instant;

use dj_core::buffer::{PcmBuffer, StemBuffers, TrackBuffers};
use dj_core::decode::DecodedAudio;
use dj_core::protocol::*;
use dj_core::Engine;

const SR: u32 = 48_000;
use DeckId::{A, B};

fn pcm(seconds: f64, f: impl Fn(f64) -> f32) -> PcmBuffer {
    let n = (seconds * SR as f64) as usize;
    let samples = (0..n).flat_map(|i| [f(i as f64 / SR as f64); 2]).collect();
    PcmBuffer::from_decoded(&DecodedAudio { sample_rate: SR, samples, title: None, artist: None })
}

fn load(e: &mut Engine, deck: DeckId, bpm: f64, offset: f64, f: impl Fn(f64) -> f32) {
    let main = pcm(120.0, f);
    let track = DeckTrack {
        id: format!("{deck:?}"),
        title: "t".into(),
        artist: None,
        duration: 120.0,
        bpm,
        beat_offset: offset,
        key: None,
        camelot: None,
    };
    e.install_track(deck, track, Arc::new(TrackBuffers { sample_rate: SR, main }), None);
}

fn run(e: &mut Engine, seconds: f64) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![[0.0f32; 2]; 480];
    for _ in 0..(seconds * 100.0).round() as usize {
        e.render(&mut buf);
        out.extend(buf.iter().map(|f| f[0]));
    }
    out
}

fn ok(e: &mut Engine, c: Command) {
    let r = e.apply(c.clone());
    assert!(r.ok, "{c:?}: {:?}", r.error);
}

fn sine(freq: f64) -> impl Fn(f64) -> f32 {
    move |t| (0.5 * (TAU * freq * t).sin()) as f32
}

/// Frequency from rising zero crossings.
fn freq(x: &[f32]) -> f64 {
    let mut first = None;
    let mut last = 0;
    let mut n = 0;
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            if first.is_none() {
                first = Some(i);
            } else {
                n += 1;
            }
            last = i;
        }
    }
    n as f64 * SR as f64 / (last - first.unwrap()) as f64
}

fn beat_phase_gap(e: &Engine) -> f64 {
    let d = (e.deck(A).beat() - e.deck(B).beat()).rem_euclid(1.0);
    d.min(1.0 - d)
}

#[test]
fn keylock_keeps_pitch_and_vinyl_mode_shifts_it() {
    for (keylock, expected) in [(true, 440.0), (false, 475.2)] {
        let mut e = Engine::new(SR);
        load(&mut e, A, 120.0, 0.0, sine(440.0));
        ok(&mut e, Command::SetKeylock { deck: A, enabled: keylock });
        ok(&mut e, Command::SetParam { param: Param::Tempo { deck: A }, value: 8.0 });
        ok(&mut e, Command::Play { deck: A });
        run(&mut e, 0.5);
        let start = e.deck(A).pos;
        let f = freq(&run(&mut e, 2.0));
        assert!((f - expected).abs() < 3.0, "keylock={keylock}: {f} Hz");
        let advanced = (e.deck(A).pos - start) / SR as f64;
        assert!((advanced - 2.16).abs() < 0.001, "advanced {advanced}s");
    }
}

/// Faders moved by a stream of commands must not produce zipper noise.
#[test]
fn fader_moves_are_click_free_at_high_message_rates() {
    for param in [Param::Volume { deck: A }, Param::EqLow { deck: A }, Param::Crossfader] {
        let mut e = Engine::new(SR);
        load(&mut e, A, 120.0, 0.0, |_| 0.5);
        ok(&mut e, Command::Play { deck: A });
        run(&mut e, 0.5);
        let (lo, hi) = param.range();
        let mut buf = vec![[0.0f32; 2]; 48]; // one message per millisecond
        let mut prev: Option<f32> = None;
        let mut worst = 0.0f32;
        for i in 0..1000 {
            // Full-range back and forth, 5 sweeps per second: faster than any hand.
            let t = (i as f32 / 100.0).sin() * 0.5 + 0.5;
            ok(&mut e, Command::SetParam { param, value: lo + (hi - lo) * t });
            e.render(&mut buf);
            for f in &buf {
                if let Some(p) = prev {
                    worst = worst.max((f[0] - p).abs());
                }
                prev = Some(f[0]);
            }
        }
        assert!(worst < 0.003, "{param:?}: largest sample step {worst}");
    }
}

#[test]
fn sync_aligns_tempo_and_phase_and_lock_follows_the_master() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 128.0, 0.10, sine(200.0));
    load(&mut e, B, 122.0, 0.37, sine(300.0));
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 1.234);
    ok(&mut e, Command::Play { deck: B });
    ok(&mut e, Command::SetSyncLock { deck: B, enabled: true });
    run(&mut e, 3.0);
    assert!(beat_phase_gap(&e) < 0.01, "gap {}", beat_phase_gap(&e));
    assert!((e.deck(B).effective_bpm() - 128.0).abs() < 0.01);

    // Master tempo changes: the follower stays locked.
    ok(&mut e, Command::SetParam { param: Param::Tempo { deck: A }, value: 3.0 });
    run(&mut e, 4.0);
    assert!((e.deck(B).effective_bpm() - 128.0 * 1.03).abs() < 0.01);
    assert!(beat_phase_gap(&e) < 0.01, "gap {}", beat_phase_gap(&e));
}

/// Locking and scheduling a paused deck must start it exactly on its downbeat.
#[test]
fn locked_deck_starts_on_the_phrase() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 128.0, 0.10, sine(200.0));
    load(&mut e, B, 122.0, 0.37, sine(300.0));
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 1.234);
    ok(&mut e, Command::SetSyncLock { deck: B, enabled: true });
    assert!(e.deck(B).beat().abs() < 1e-6, "paused deck moved to beat {}", e.deck(B).beat());
    let trigger = Trigger::NextBeatMultiple { deck: A, every: 16.0 };
    let command = Box::new(Command::Play { deck: B });
    ok(&mut e, Command::Schedule { trigger, command, label: None });
    run(&mut e, 7.0);
    assert!(e.deck(B).playing);
    let offset = e.deck(A).beat() - e.deck(B).beat();
    assert!((offset - 16.0).abs() < 0.01, "offset {offset}");

    // Knock it off the beat: it recovers at once.
    ok(&mut e, Command::Jog { deck: B, seconds: 0.15 });
    run(&mut e, 0.5);
    assert!(beat_phase_gap(&e) < 0.02, "gap {}", beat_phase_gap(&e));
}

#[test]
fn half_and_double_time_tracks_lock() {
    for (master, follower) in [(87.0, 174.0), (174.0, 87.0)] {
        let mut e = Engine::new(SR);
        load(&mut e, A, master, 0.1, sine(200.0));
        load(&mut e, B, follower + 2.0, 0.3, sine(300.0));
        ok(&mut e, Command::Play { deck: A });
        run(&mut e, 1.0);
        ok(&mut e, Command::SetSyncLock { deck: B, enabled: true });
        ok(&mut e, Command::Play { deck: B });
        run(&mut e, 2.0);
        let (slow, fast) = if master < follower { (A, B) } else { (B, A) };
        let gap = || (e.deck(slow).beat() * 2.0 - e.deck(fast).beat()).rem_euclid(1.0);
        let gap = gap().min(1.0 - gap());
        assert!(gap < 0.02, "{master}/{follower}: gap {gap}");
        let start = e.deck(B).pos;
        run(&mut e, 4.0);
        let rate = (e.deck(B).pos - start) / SR as f64 / 4.0;
        assert!((rate - follower / (follower + 2.0)).abs() < 0.001, "unsteady playback, rate {rate}");
    }
}

#[test]
fn loops_wrap_and_resize() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, sine(100.0));
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 2.1); // beat 4.2
    ok(&mut e, Command::SetLoop { deck: A, beats: 4.0 });
    run(&mut e, 10.0);
    let b = e.deck(A).beat();
    assert!((4.0..8.0).contains(&b), "beat {b}");
    ok(&mut e, Command::ResizeLoop { deck: A, factor: 0.25 });
    run(&mut e, 3.0);
    let b = e.deck(A).beat();
    assert!((4.0..5.0).contains(&b), "beat {b}");
    ok(&mut e, Command::ExitLoop { deck: A });
    run(&mut e, 2.0);
    assert!(e.deck(A).beat() > 7.9);
}

#[test]
fn scheduled_commands_and_ramps_fire_on_the_beat() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, sine(100.0));
    load(&mut e, B, 120.0, 0.0, sine(100.0));
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 0.6);
    let r = e.apply(Command::Schedule {
        trigger: Trigger::NextBeatMultiple { deck: A, every: 4.0 },
        command: Box::new(Command::Play { deck: B }),
        label: None,
    });
    assert!(r.ok && r.scheduled_id.is_some());
    run(&mut e, 1.38); // just before beat 4
    assert!(!e.deck(B).playing);
    run(&mut e, 0.04);
    assert!(e.deck(B).playing);
    assert!((e.deck(A).beat() - e.deck(B).beat() - 4.0).abs() < 0.01);

    ok(
        &mut e,
        Command::Ramp {
            param: Param::Crossfader,
            to: 1.0,
            duration: Duration::Beats { value: 8.0, deck: None },
            curve: Curve::Linear,
        },
    );
    run(&mut e, 2.0); // 4 of 8 beats
    assert!((e.param_value(Param::Crossfader) - 0.5).abs() < 0.01);
    run(&mut e, 2.1);
    assert_eq!(e.param_value(Param::Crossfader), 1.0);
    assert!(e.peek().ramps.is_empty());
}

#[test]
fn cue_returns_and_stops() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.25, sine(100.0));
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 3.0);
    ok(&mut e, Command::Cue { deck: A });
    run(&mut e, 0.1);
    let d = e.deck(A);
    assert!(!d.playing);
    assert!((d.pos / SR as f64 - 0.25).abs() < 0.01, "pos {}", d.pos / SR as f64);
}

#[test]
fn reaching_eof_during_a_fade_preserves_cue_and_jump() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.25, sine(100.0));
    for action in [Command::Cue { deck: A }, Command::Seek { deck: A, position: 5.0 }] {
        ok(&mut e, Command::Seek { deck: A, position: 119.989 });
        ok(&mut e, Command::Play { deck: A });
        run(&mut e, 0.01); // One millisecond left, shorter than the fade.
        let cue = matches!(action, Command::Cue { .. });
        ok(&mut e, action);
        run(&mut e, 0.01);
        let d = e.deck(A);
        if cue {
            assert!(!d.playing);
            assert_eq!(d.pos, d.cue);
        } else {
            assert!(d.playing);
            assert!((5.0..5.01).contains(&(d.pos / SR as f64)));
        }
    }
}

#[test]
fn killing_all_stems_silences_the_deck() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, sine(220.0));
    let stem = || pcm(120.0, |t| sine(220.0)(t) / 3.0);
    assert!(e.install_stems(A, "A", Arc::new(StemBuffers { stems: [stem(), stem(), stem()], gain: 1.0 })));
    ok(&mut e, Command::Play { deck: A });
    let peak = |x: &[f32]| x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    run(&mut e, 0.5);
    assert!(peak(&run(&mut e, 0.2)) > 0.3);
    for stem in [Stem::Vocals, Stem::Drums, Stem::Inst] {
        ok(&mut e, Command::ToggleStem { deck: A, stem });
    }
    run(&mut e, 0.3);
    assert!(peak(&run(&mut e, 0.2)) < 0.001);
}

/// With every stem at 100% the original file plays. Lowering any stem blends over to the
/// stems and raising it back blends to the original, without a jump either way.
#[test]
fn original_plays_at_full_stems_and_blends_without_clicks() {
    // Different levels make it obvious which source is audible.
    const ORIGINAL: f32 = 0.5;
    const STEMS: f32 = 0.3;
    let stems = || {
        let stem = || pcm(120.0, |_| STEMS / 3.0);
        Arc::new(StemBuffers { stems: [stem(), stem(), stem()], gain: 1.0 })
    };
    let vocals = Param::StemVocals { deck: A };
    let set = |value| Command::SetParam { param: vocals, value };
    let ramp = |to| Command::Ramp {
        param: vocals,
        to,
        duration: Duration::Seconds { value: 0.2 },
        curve: Curve::Linear,
    };
    let toggle = || Command::ToggleStem { deck: A, stem: Stem::Vocals };
    // `from` is the sample just before the change, where a hard cut would show.
    let step = |from: f32, x: &[f32]| {
        x.iter().fold((from, 0.0f32), |(prev, worst), v| (*v, worst.max((v - prev).abs()))).1
    };
    let settled = |x: &[f32], expected: f32| x[x.len() - 4800..].iter().all(|v| (v - expected).abs() < 5e-4);

    for tempo in [0.0, 4.0] {
        // The same paths a fader, a button and the agent use.
        for (down, up, level) in [(set(0.97), set(1.0), 0.97), (toggle(), toggle(), 0.0), (ramp(0.4), ramp(1.0), 0.4)] {
            let mut e = Engine::new(SR);
            load(&mut e, A, 120.0, 0.0, |_| ORIGINAL);
            assert!(e.install_stems(A, "A", stems()));
            ok(&mut e, Command::SetParam { param: Param::MasterVolume, value: 1.0 });
            ok(&mut e, Command::SetParam { param: Param::Tempo { deck: A }, value: tempo });
            ok(&mut e, Command::Play { deck: A });
            let case = format!("tempo {tempo}, {down:?}");
            assert!(settled(&run(&mut e, 0.5), ORIGINAL), "{case}: not the original at 100%");

            ok(&mut e, down);
            let out = run(&mut e, 0.5);
            assert!(step(ORIGINAL, &out) < 0.002, "{case}: jump of {} on the way to the stems", step(ORIGINAL, &out));
            assert!(settled(&out, STEMS * (2.0 + level) / 3.0), "{case}: stems not playing, {:?}", out.last());

            let before = *out.last().unwrap();
            ok(&mut e, up);
            let out = run(&mut e, 0.5);
            assert!(step(before, &out) < 0.002, "{case}: jump of {} on the way back", step(before, &out));
            assert!(settled(&out, ORIGINAL), "{case}: original not restored, {:?}", out.last());
        }
    }

    // Stems that arrive mid-track while a stem is already turned down blend in too.
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, |_| ORIGINAL);
    ok(&mut e, Command::SetParam { param: Param::MasterVolume, value: 1.0 });
    ok(&mut e, set(0.0));
    ok(&mut e, Command::Play { deck: A });
    assert!(settled(&run(&mut e, 0.5), ORIGINAL));
    assert!(e.install_stems(A, "A", stems()));
    let out = run(&mut e, 0.5);
    assert!(step(ORIGINAL, &out) < 0.002, "jump of {} when stems arrive", step(ORIGINAL, &out));
    assert!(settled(&out, STEMS * 2.0 / 3.0));
}

/// Worst case: both decks time-stretched, stem-mixed, filtered and echoing.
#[test]
fn renders_much_faster_than_real_time() {
    let mut e = Engine::new(SR);
    for deck in DeckId::ALL {
        load(&mut e, deck, 120.0, 0.0, sine(220.0));
        let stem = || pcm(120.0, sine(220.0));
        let id = format!("{deck:?}");
        e.install_stems(deck, &id, Arc::new(StemBuffers { stems: [stem(), stem(), stem()], gain: 1.0 }));
        for (param, value) in [
            (Param::Tempo { deck }, 6.0),
            (Param::StemVocals { deck }, 0.5),
            (Param::Filter { deck }, 0.4),
            (Param::EchoWet { deck }, 0.5),
        ] {
            ok(&mut e, Command::SetParam { param, value });
        }
        ok(&mut e, Command::Play { deck });
    }
    let mut buf = vec![[0.0f32; 2]; 256];
    let mut worst = std::time::Duration::ZERO;
    let start = Instant::now();
    let blocks = 10 * SR as usize / 256;
    for _ in 0..blocks {
        let t = Instant::now();
        e.render(&mut buf);
        worst = worst.max(t.elapsed());
    }
    let load = start.elapsed().as_secs_f64() / 10.0;
    println!("CPU load {:.1}% of real time, worst 256-frame block {:?} (budget 5.3ms)", load * 100.0, worst);
    if !cfg!(debug_assertions) {
        assert!(load < 0.25, "load {load}");
    }
}

#[test]
fn auto_mix_waits_for_bar_swaps_bass_and_hands_over() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, |_| 0.05);
    load(&mut e, B, 124.0, 0.1, |_| 0.2);
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 0.5);
    ok(&mut e, Command::AutoMix { outro: false });
    let plan = e.peek().mix.unwrap();
    assert!(matches!(plan.style, MixStyle::BassSwap));
    assert_eq!(plan.starts_in, 3.0);
    run(&mut e, 1.4);
    assert!(!e.deck(B).playing);
    run(&mut e, 1.0);
    assert!(e.deck(B).playing);
    assert!((e.deck(B).effective_bpm()-120.0).abs()<0.001);
    assert!(e.peek().decks[1].eq.low < -25.0);
    run(&mut e, 4.0);
    assert!(e.peek().decks[0].eq.low < -25.0);
    assert_eq!(e.peek().decks[1].eq.low, 0.0);
    run(&mut e, 3.3);
    let s = e.peek();
    assert!(s.mix.is_none() && !s.decks[0].playing && s.decks[1].playing);
    assert_eq!(s.master_deck, Some(B));
    assert_eq!(s.crossfader, 1.0);
    assert_eq!(s.decks[0].eq.low, 0.0);
}

#[test]
fn auto_mix_outro_and_cancel_restore_cue_and_channel_settings() {
    let mut e = Engine::new(SR);
    assert!(!e.apply(Command::AutoMix { outro: true }).ok);
    load(&mut e, A, 120.0, 0.0, |_| 0.1);
    load(&mut e, B, 120.0, 0.0, |_| 0.1);
    ok(&mut e, Command::Seek { deck: A, position: 5.0 });
    ok(&mut e, Command::SetParam { param: Param::Filter { deck: A }, value: 0.1 });
    ok(&mut e, Command::Play { deck: B });
    ok(&mut e, Command::AutoMix { outro: true });
    assert!(e.peek().mix.unwrap().starts_in > 200.0);
    ok(&mut e, Command::CancelMix);
    ok(&mut e, Command::AutoMix { outro: false });
    run(&mut e, 1.0);
    assert!(e.peek().decks[0].filter < 0.0);
    ok(&mut e, Command::CancelMix);
    run(&mut e, 0.1);
    let s = e.peek();
    assert!(s.mix.is_none() && !s.decks[0].playing && s.decks[1].playing);
    assert_eq!(s.decks[0].position, 5.0);
    assert_eq!(s.decks[0].filter, 0.1);
    assert_eq!(s.crossfader, 0.0);
}

#[test]
fn distant_tempos_echo_out_in_reverse_direction() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 100.0, 0.0, |_| 0.1);
    load(&mut e, B, 120.0, 0.0, |_| 0.1);
    ok(&mut e, Command::Seek { deck: B, position: 117.0 });
    ok(&mut e, Command::Play { deck: B });
    ok(&mut e, Command::AutoMix { outro: true });
    assert!(matches!(e.peek().mix.unwrap().style, MixStyle::EchoDrop));
    run(&mut e, 2.2);
    assert!(e.peek().decks[1].echo.wet > 0.2);
    assert!(!e.deck(A).playing);
    run(&mut e, 0.9);
    assert_eq!(e.peek().crossfader, -1.0);
    assert_eq!(e.peek().decks[1].echo.wet, 0.0);
    assert_eq!(e.deck(A).tempo, 0.0);
    assert!(e.deck(A).playing && !e.deck(B).playing);
}

#[test]
fn auto_mix_avoids_silent_bars_and_preserves_manual_takeover() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 120.0, 0.0, |t| if t < 112.0 { 0.1 } else { 0.0 });
    load(&mut e, B, 120.0, 0.125, |t| if t < 4.125 { 0.0 } else { 0.1 });
    ok(&mut e, Command::Play { deck: A });
    ok(&mut e, Command::AutoMix { outro: true });
    // The blend finishes exactly at the start of the silent tail.
    assert_eq!(e.peek().mix.unwrap().starts_in, 208.0);
    ok(&mut e, Command::CancelMix);
    ok(&mut e, Command::AutoMix { outro: false });
    run(&mut e, 0.5);
    assert!((e.peek().decks[1].position - 4.625).abs() < 0.01);
    ok(&mut e, Command::SetParam { param: Param::Crossfader, value: -0.5 });
    run(&mut e, 0.1);
    let s = e.peek();
    assert!(s.mix.is_none() && !s.decks[1].playing);
    assert_eq!(s.decks[1].position, 0.125);
    assert_eq!(s.crossfader, -0.5);
}

#[test]
fn auto_mix_relays_vocals_and_restores_levels() {
    let mut e = Engine::new(SR);
    for deck in [A, B] {
        load(&mut e, deck, 120.0, 0.0, |_| 0.12);
        let stem = || pcm(12.0, |_| 0.04);
        let buffers = StemBuffers { stems: [stem(), stem(), stem()], gain: 1.0 };
        assert!(e.install_stems(deck, &format!("{deck:?}"), Arc::new(buffers)));
    }
    ok(&mut e, Command::Play { deck: A });
    ok(&mut e, Command::AutoMix { outro: false });
    assert!(matches!(e.peek().mix.unwrap().style, MixStyle::VocalRelay));
    run(&mut e, 1.0);
    assert_eq!(e.peek().decks[1].stems.vocals, 0.0);
    run(&mut e, 5.0);
    assert_eq!(e.peek().decks[0].stems.vocals, 0.0);
    assert_eq!(e.peek().decks[1].stems.vocals, 1.0);
    run(&mut e, 2.1);
    assert_eq!(e.peek().decks[0].stems.vocals, 1.0);
}

#[test]
fn tempo_bridge_finds_a_late_kick_after_a_quiet_pickup() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 145.0, 0.0, |_| 0.2);
    load(&mut e, B, 120.0, 1.71, |t| {
        if t < 0.05 || t >= 21.20 { 0.2 } else { 0.02 }
    });
    ok(&mut e, Command::Play { deck: A });
    ok(&mut e, Command::AutoMix { outro: false });
    let plan = e.peek().mix.unwrap();
    assert!(matches!(plan.style, MixStyle::TempoBridge));
    assert!((plan.cue_seconds - 21.2).abs() < 0.01);
    run(&mut e, 2.0);
    assert!((120.0..140.0).contains(&e.deck(A).effective_bpm()));
    assert!(!e.deck(B).playing);
    let output = run(&mut e, 2.3);
    assert!(e.deck(B).playing && !e.deck(A).playing);
    assert_eq!(e.deck(A).tempo, 0.0);
    assert_eq!(e.deck(B).tempo, 0.0);
    assert!(output.last().unwrap().abs() > 0.1);
}

#[test]
fn auto_mix_rejects_a_silent_destination() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 125.0, 0.0, |_| 0.15);
    load(&mut e, B, 120.0, 0.0, |_| 0.0);
    ok(&mut e, Command::Play { deck: A });
    assert!(!e.apply(Command::AutoMix { outro: true }).ok);
    assert!(e.peek().mix.is_none() && e.deck(A).playing);
}

#[test]
fn compatible_grooves_trade_phrases_then_beats() {
    let mut e = Engine::new(SR);
    for (deck, key) in [(A, "6B"), (B, "7B")] {
        load(&mut e, deck, 120.0, 0.0, |_| 0.15);
        let mut track = e.deck(deck).track.clone().unwrap();
        track.camelot = Some(key.into());
        let audio = e.deck(deck).audio.clone().unwrap();
        e.install_track(deck, track, audio, None);
    }
    ok(&mut e, Command::Play { deck: A });
    ok(&mut e, Command::AutoMix { outro: false });
    let plan = e.peek().mix.unwrap();
    assert!(matches!(plan.style, MixStyle::BeatTrade));
    run(&mut e, (plan.beats - 8.0) / 2.0 + 0.1);
    for (seconds, side) in [(1.0, 1.), (1.0, -1.), (0.5, 1.), (0.5, -1.), (0.5, 1.), (0.5, -1.)] {
        assert_eq!(e.peek().crossfader, side);
        run(&mut e, seconds);
    }
    assert!(e.peek().mix.is_none() && e.deck(B).playing && !e.deck(A).playing);
    assert_eq!(e.peek().crossfader, 1.0);
    assert_eq!(e.peek().decks[0].echo.wet, 0.0);
}

#[test]
fn moderate_tempo_gap_layers_both_songs_before_handoff() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 125.995, 0.0, sine(220.0));
    load(&mut e, B, 138.0, 0.0, sine(440.0));
    ok(&mut e, Command::Play { deck: A });
    ok(&mut e, Command::AutoMix { outro: false });
    let plan = e.peek().mix.unwrap();
    assert!(matches!(plan.style, MixStyle::TempoBlend));
    assert_eq!(plan.beats, 16.0);
    run(&mut e, 3.6);
    let s = e.peek();
    assert!(s.decks.iter().all(|d| d.playing && d.level[0] > 0.1));
    assert!(s.crossfader.abs() < 0.1);
    assert!((e.deck(A).effective_bpm() - e.deck(B).effective_bpm()).abs() < 0.001);
    assert!((e.deck(A).beat() - e.deck(B).beat()).abs() < 0.01);
    assert!((126.0..138.0).contains(&e.deck(B).effective_bpm()));
    run(&mut e, 4.3);
    assert!(e.peek().mix.is_none() && !e.deck(A).playing && e.deck(B).playing);
    assert_eq!(e.deck(B).tempo, 0.0);
    assert_eq!(e.deck(A).tempo, 0.0);
    assert_eq!(e.peek().decks[0].stems.inst, 1.0);
}

#[test]
fn cancelled_tempo_blend_restores_both_speeds_and_cue() {
    let mut e = Engine::new(SR);
    load(&mut e, A, 126.0, 0.0, |_| 0.1);
    load(&mut e, B, 138.0, 0.0, |_| 0.1);
    ok(&mut e, Command::Play { deck: B });
    ok(&mut e, Command::AutoMix { outro: false });
    run(&mut e, 3.0);
    assert!(e.deck(A).tempo > 0.0 && e.deck(B).tempo < 0.0);
    ok(&mut e, Command::CancelMix);
    run(&mut e, 0.1);
    assert_eq!(e.deck(B).tempo, 0.0);
    assert_eq!(e.deck(A).tempo, 0.0);
    assert_eq!(e.deck(A).pos, 0.0);
    assert!(e.deck(B).playing && !e.deck(A).playing);
}
