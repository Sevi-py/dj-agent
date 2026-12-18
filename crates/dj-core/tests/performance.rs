//! Planned transitions and mashups, rendered offline from synthetic tracks.

use std::f64::consts::TAU;
use std::sync::Arc;

use dj_core::buffer::{PcmBuffer, StemBuffers, TrackBuffers};
use dj_core::decode::DecodedAudio;
use dj_core::performance::{match_tempo, snap_cue, Move, Plan};
use dj_core::protocol::*;
use dj_core::Engine;
use DeckId::{A, B};

const SR: u32 = 48_000;

fn pcm(seconds: f64, f: impl Fn(f64) -> f32) -> PcmBuffer {
    pcm_at(SR, seconds, f)
}

fn pcm_at(sample_rate: u32, seconds: f64, f: impl Fn(f64) -> f32) -> PcmBuffer {
    let n = (seconds * sample_rate as f64) as usize;
    let samples = (0..n).flat_map(|i| [f(i as f64 / sample_rate as f64); 2]).collect();
    PcmBuffer::from_decoded(&DecodedAudio { sample_rate, samples, title: None, artist: None })
}

fn track(id: &str, bpm: f64, beat_offset: f64) -> DeckTrack {
    DeckTrack {
        id: id.into(),
        title: id.into(),
        artist: None,
        duration: 100.0,
        bpm,
        beat_offset,
        key: None,
        camelot: None,
    }
}

fn install(e: &mut Engine, deck: DeckId, t: DeckTrack, stems: bool, f: impl Fn(f64) -> f32) {
    let stem = |g: f32| pcm(t.duration, |t| f(t) * g);
    let stems = stems.then(|| Arc::new(StemBuffers { stems: [stem(0.2), stem(0.3), stem(0.5)], gain: 1.0 }));
    let main = pcm(t.duration, &f);
    e.install_track(deck, t, Arc::new(TrackBuffers { sample_rate: SR, main }), stems);
}

/// Deck A ("out", 120 BPM) playing, deck B ("in") loaded. Constant level, so any jump shows.
fn booth(in_bpm: f64, in_offset: f64) -> Engine {
    let mut e = Engine::new(SR);
    install(&mut e, A, track("out", 120.0, 0.0), false, |_| 0.2);
    install(&mut e, B, track("in", in_bpm, in_offset), false, |_| 0.2);
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 0.5);
    e
}

fn run(e: &mut Engine, seconds: f64) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![[0.0f32; 2]; e.sample_rate() as usize / 100];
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

fn set(at: f64, param: Param, value: f32) -> Move {
    Move { at, command: Command::SetParam { param, value } }
}

fn ramp(at: f64, param: Param, to: f32, beats: f64) -> Move {
    let duration = Duration::Beats { value: beats, deck: None };
    Move { at, command: Command::Ramp { param, to, duration, curve: Curve::Linear } }
}

fn mv(at: f64, command: Command) -> Move {
    Move { at, command }
}

/// A valid 16-beat bass swap starting at beat 4.
fn blend() -> Plan {
    Plan {
        start_beat: 4.0,
        cue_seconds: 10.0,
        length_beats: 16.0,
        moves: vec![
            set(0.0, Param::EqLow { deck: B }, -40.0),
            ramp(0.0, Param::Volume { deck: B }, 1.0, 8.0),
            set(8.0, Param::EqLow { deck: A }, -40.0),
            set(8.0, Param::EqLow { deck: B }, 0.0),
            ramp(12.0, Param::Volume { deck: A }, 0.0, 4.0),
        ],
    }
}

fn arm(e: &mut Engine, plan: Plan) {
    e.arm_performance(A, "out", "in", plan).unwrap();
}

/// Distance between the two decks' beats, 0..0.5.
fn gap(e: &Engine) -> f64 {
    let d = (e.deck(A).beat() - e.deck(B).beat()).rem_euclid(1.0);
    d.min(1.0 - d)
}

#[test]
fn starts_muted_on_the_beat_and_hands_over_clean() {
    let mut e = booth(125.0, 0.13);
    ok(&mut e, Command::SetParam { param: Param::Filter { deck: A }, value: 0.1 });
    ok(&mut e, Command::SetParam { param: Param::EqHigh { deck: B }, value: -20.0 });
    ok(&mut e, Command::SetParam { param: Param::Crossfader, value: -1.0 });
    arm(&mut e, blend());
    run(&mut e, 1.45); // beat 3.9
    let s = e.peek();
    assert!(e.performance_active() && !s.decks[1].playing);
    assert_eq!((s.crossfader, s.decks[1].volume, s.decks[1].eq.high), (-1.0, 1.0, -20.0));

    let out = run(&mut e, 0.1);
    let s = e.peek();
    assert!(s.decks[1].playing);
    assert!(s.decks[1].volume < 0.03 && s.decks[1].eq.low == -40.0 && s.decks[1].eq.high == 0.0);
    assert_eq!(s.crossfader, 0.0);
    assert!((s.decks[1].bpm - 120.0).abs() < 1e-3);
    // 10 s is beat 20.56 and snaps to 21.
    assert!((e.deck(B).beat() - 21.0 - (e.deck(A).beat() - 4.0)).abs() < 1e-3, "{}", gap(&e));
    let settled = out[out.len() - 1];
    assert!(out.iter().all(|x| (x - settled).abs() < 0.01), "taking over must not change the level");

    run(&mut e, 5.0); // beat 14
    let s = e.peek();
    assert!(gap(&e) < 1e-3);
    assert_eq!((s.decks[0].eq.low, s.decks[1].eq.low, s.decks[1].volume), (-40.0, 0.0, 1.0));
    run(&mut e, 3.1);
    let s = e.peek();
    assert!(!e.performance_active() && !s.decks[0].playing && s.decks[1].playing);
    assert_eq!(s.master_deck, Some(B));
    assert!(s.ramps.is_empty(), "the incoming channel was already neutral");
    assert_eq!((s.decks[0].volume, s.decks[0].eq.low, s.decks[0].filter), (1.0, 0.0, 0.1));
    assert!((s.decks[1].bpm - 120.0).abs() < 1e-3, "tempo stays");
}

#[test]
fn handoff_is_smooth_when_the_plan_leaves_both_decks_up() {
    let mut e = booth(120.0, 0.0);
    let mut plan = blend();
    plan.moves.pop();
    plan.moves.push(set(8.0, Param::EqMid { deck: B }, -20.0));
    plan.moves.push(set(8.0, Param::EqLow { deck: B }, -20.0));
    plan.moves.push(set(16.0, Param::Volume { deck: B }, 0.8));
    arm(&mut e, plan);
    run(&mut e, 9.0); // beat 19, one before the handoff
    let out = run(&mut e, 4.0);
    let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(worst < 0.002, "largest sample step {worst}");
    let s = e.peek();
    assert!(!s.decks[0].playing && s.ramps.is_empty());
    assert_eq!((s.decks[1].volume, s.decks[1].eq.low, s.decks[1].eq.mid), (1.0, 0.0, 0.0));
}

#[test]
fn grid_helpers() {
    let t = track("in", 120.0, 0.7);
    assert!((snap_cue(&t, 10.0) - 10.2).abs() < 1e-9);
    assert!((snap_cue(&t, 0.0) - 0.2).abs() < 1e-9, "never before the file");
    assert_eq!(snap_cue(&track("in", 120.0, 0.5), 0.1), 0.0);
    assert_eq!(snap_cue(&track("in", 0.0, 0.5), 3.0), 3.0);
    assert!((match_tempo(120.0, 126.0) - 5.0).abs() < 1e-9);
    assert!((match_tempo(60.0, 126.0) - 5.0).abs() < 1e-9 && match_tempo(140.0, 70.0).abs() < 1e-9);
    assert_eq!((match_tempo(0.0, 120.0), match_tempo(120.0, 0.0)), (0.0, 0.0));
}

#[test]
fn moves_keep_firing_while_the_outgoing_deck_loops() {
    let mut e = booth(126.0, 0.0);
    let mut plan = blend();
    plan.moves = vec![
        ramp(0.0, Param::Volume { deck: B }, 1.0, 8.0),
        mv(0.0, Command::SetLoop { deck: A, beats: 4.0 }),
        mv(8.0, Command::ResizeLoop { deck: A, factor: 0.25 }),
        mv(9.0, Command::ResizeLoop { deck: A, factor: 0.5 }),
        mv(12.0, Command::ExitLoop { deck: A }),
        set(13.0, Param::Filter { deck: A }, 0.5),
    ];
    arm(&mut e, plan);
    run(&mut e, 1.5 + 3.0); // 6 beats in
    assert!((e.deck(A).beat() - 6.0).abs() < 1e-3, "{}", e.deck(A).beat());
    run(&mut e, 1.6); // 9.2 beats in, half-beat roll
    let l = e.peek().decks[0].loop_state.clone().unwrap();
    assert!(l.active && l.beats == Some(0.5) && (l.start - 2.0).abs() < 1e-4);
    run(&mut e, 1.5); // 12.2
    let s = e.peek();
    assert!(!s.decks[0].loop_state.as_ref().unwrap().active);
    assert_eq!(s.decks[0].filter, 0.0);
    assert!(gap(&e) < 5e-3, "back in phase after the roll: {}", gap(&e));
    run(&mut e, 0.5);
    assert_eq!(e.peek().decks[0].filter, 0.5);
    run(&mut e, 1.5);
    assert!(!e.performance_active() && !e.deck(A).playing && e.peek().decks[0].loop_state.is_none());
}

#[test]
fn a_loop_left_at_its_end_plays_on() {
    let mut e = booth(120.0, 0.0);
    let mut plan = blend();
    plan.moves.push(mv(0.0, Command::SetLoop { deck: A, beats: 4.0 }));
    plan.moves.push(mv(8.0, Command::ExitLoop { deck: A }));
    arm(&mut e, plan);
    run(&mut e, 1.5 + 4.5); // 9 beats in: one repeat of beats 4 to 8, then on from 8
    assert!((e.deck(A).beat() - 9.0).abs() < 1e-3, "{}", e.deck(A).beat());
    assert!(gap(&e) < 1e-3);
}

#[test]
fn matched_decks_stay_together_through_a_tempo_ramp() {
    for bpm in [126.0, 63.0] {
        let mut e = booth(bpm, 0.2);
        let mut plan = blend();
        plan.moves.push(ramp(4.0, Param::Tempo { deck: A }, 5.0, 8.0));
        arm(&mut e, plan);
        run(&mut e, 8.0);
        assert!(e.performance_active());
        assert_eq!(e.deck(A).tempo, 5.0);
        assert!(e.deck(B).tempo.abs() < 1e-3, "{}", e.deck(B).tempo);
        let since = e.deck(A).beat() - 4.0;
        let cue = ((10.0 - 0.2) * bpm / 60.0).round();
        assert!((e.deck(B).beat() - cue - since * bpm / 126.0).abs() < 2e-3);
    }
}

#[test]
fn distant_tempos_wait_for_the_first_raise() {
    let mut e = booth(100.0, 0.0);
    let mut plan = blend();
    plan.length_beats = 8.0;
    plan.moves = vec![
        ramp(0.0, Param::EchoWet { deck: A }, 0.6, 4.0),
        set(6.0, Param::Volume { deck: A }, 0.0),
        set(7.0, Param::Volume { deck: B }, 1.0),
    ];
    arm(&mut e, plan);
    run(&mut e, 1.5 + 3.4);
    assert!(!e.deck(B).playing && e.deck(A).playing);
    assert!((e.peek().decks[1].position - 0.0).abs() < 1e-6);
    run(&mut e, 0.2); // 0.1 s after the raise
    let s = e.peek();
    assert!(s.decks[1].playing && s.decks[1].tempo == 0.0);
    // Cue beat 16.67 snaps to 17, 10.2 s.
    assert!((s.decks[1].position - 10.3).abs() < 1e-3, "{}", s.decks[1].position);
    run(&mut e, 0.6);
    let s = e.peek();
    assert!(!e.performance_active() && s.decks[1].playing && !s.decks[0].playing);
}

#[test]
fn validation_rejects_bad_plans() {
    let e = booth(120.0, 0.0);
    let check = |change: &dyn Fn(&mut Plan), expected: &str| {
        let mut plan = blend();
        change(&mut plan);
        let r = e.validate_performance(A, "out", &track("in", 120.0, 0.0), false, &plan);
        match r {
            Err(m) if !expected.is_empty() => assert!(m.contains(expected), "expected '{expected}', got '{m}'"),
            r => assert!(expected.is_empty() && r.is_ok(), "expected '{expected}', got {r:?}"),
        }
    };
    let add = |m: Move| move |p: &mut Plan| p.moves.push(m.clone());
    check(&|_| {}, "");
    check(&|p| p.start_beat = 1.0, "not in the future");
    check(&|p| p.start_beat = 1.2, "whole beat");
    check(&|p| p.start_beat = f64::NAN, "finite");
    check(&|p| p.start_beat = 190.0, "outgoing track ends");
    // Ending exactly with the file is just over the line. The message has to give the numbers to fix it.
    check(&|p| p.start_beat = 184.0, "up to beat 199, but this one reaches beat 200, 1 too many");
    check(&|p| p.start_beat = 183.0, "");
    check(&|p| p.length_beats = 2.0, "length_beats");
    check(&|p| p.length_beats = 16.5, "length_beats");
    check(&|p| p.length_beats = 1025.0, "4 to 1024");
    check(&|p| p.cue_seconds = -1.0, "cue_seconds");
    check(&|p| p.cue_seconds = 99.0, "after the handoff");
    check(&|p| p.cue_seconds = 101.0, "inside the incoming track");
    check(&|p| p.moves.clear(), "moves");
    check(&|p| p.moves = vec![p.moves[0].clone(); 65], "moves");
    check(&add(set(17.0, Param::EqLow { deck: A }, 0.0)), "`at`");
    check(&add(set(f64::NAN, Param::EqLow { deck: A }, 0.0)), "`at`");
    check(&add(set(1.0, Param::EqLow { deck: A }, 12.0)), "-40 to 6");
    check(&add(set(1.0, Param::EqLow { deck: A }, f32::NAN)), "-40 to 6");
    check(&add(set(1.0, Param::Crossfader, 1.0)), "off limits");
    check(&add(set(1.0, Param::StemVocals { deck: A }, 0.0)), "no separated stems");
    check(&add(ramp(12.0, Param::EqMid { deck: A }, -9.0, 8.0)), "finish by");
    let seconds = Duration::Seconds { value: 2.0 };
    let param = Param::Filter { deck: A };
    check(&add(mv(1.0, Command::Ramp { param, to: 0.5, duration: seconds, curve: Curve::Linear })), "in beats");
    check(&add(set(1.0, Param::Tempo { deck: A }, 3.0)), "can't jump");
    check(&add(ramp(1.0, Param::Tempo { deck: B }, 3.0, 8.0)), "engine sets the incoming tempo");
    check(&add(ramp(1.0, Param::Tempo { deck: A }, 15.0, 8.0)), "limit is 12");
    check(&add(mv(1.0, Command::SetEcho { deck: A, beats: 9.0 })), "echo beats");
    check(&add(mv(1.0, Command::Pause { deck: A })), "pause is not allowed");
    check(&add(mv(1.0, Command::Seek { deck: B, position: 1.0 })), "seek is not allowed");
    check(&add(mv(1.0, Command::SetSyncLock { deck: B, enabled: false })), "set_sync_lock is not allowed");
    let nested = Command::Schedule {
        trigger: Trigger::DeckBeat { deck: A, beat: 0.0 },
        command: Box::new(Command::Pause { deck: A }),
        label: None,
    };
    check(&add(mv(1.0, nested)), "schedule is not allowed");
    // Loops.
    check(&add(mv(1.0, Command::SetLoop { deck: B, beats: 4.0 })), "only the outgoing deck");
    check(&add(mv(1.0, Command::SetLoop { deck: A, beats: 3.0 })), "loop beats");
    check(&add(mv(1.0, Command::ExitLoop { deck: A })), "no loop is running");
    check(&add(mv(1.0, Command::ResizeLoop { deck: A, factor: 0.5 })), "no loop is running");
    let looped = |len: f64, then: Move| {
        move |p: &mut Plan| p.moves.extend([mv(0.0, Command::SetLoop { deck: A, beats: len }), then.clone()])
    };
    check(&looped(4.0, mv(2.0, Command::ResizeLoop { deck: A, factor: 0.3 })), "beats long");
    check(&looped(0.5, mv(3.5, Command::ExitLoop { deck: A })), "off the beat");
    check(&looped(0.5, mv(3.0, Command::ExitLoop { deck: A })), "");
    // Looping saves song time.
    let late = |p: &mut Plan| p.start_beat = 190.0;
    check(&|p| { late(p); looped(4.0, set(1.0, param, 0.3))(p) }, "");
    // Musical sense.
    check(&|p| p.moves.retain(|m| matches!(m.command, Command::Ramp { .. })), "bare crossfade");
    check(&|p| p.moves[0] = set(0.0, Param::EqLow { deck: A }, -1.0), "");
    check(
        &|p| {
            p.moves.retain(|m| matches!(m.command, Command::Ramp { .. }));
            p.moves.push(set(0.0, Param::EqLow { deck: A }, -1.0));
        },
        "bare crossfade",
    );
    check(&|p| { p.moves.remove(1); }, "raise its volume");
    check(&|p| p.moves[1] = ramp(8.0, Param::Volume { deck: B }, 1.0, 8.0), "");
    check(&|p| p.moves = vec![set(1.0, Param::EqLow { deck: A }, -40.0), set(2.0, Param::Volume { deck: A }, 0.0), set(16.0, Param::Volume { deck: B }, 1.0)], "silent");

    let distant = |plan: &Plan| e.validate_performance(A, "out", &track("in", 100.0, 0.0), false, plan);
    assert!(distant(&blend()).unwrap_err().contains("too far apart"));
    assert!(e.validate_performance(A, "out", &track("in", 0.0, 0.0), false, &blend()).unwrap_err().contains("beatgrid"));
    assert!(!e.performance_active());
}

#[test]
fn validation_checks_the_decks() {
    let incoming = track("in", 120.0, 0.0);
    let check = |e: &Engine| e.validate_performance(A, "out", &incoming, false, &blend());
    let mut e = booth(120.0, 0.0);
    assert!(check(&e).is_ok());
    assert!(e.validate_performance(A, "other", &incoming, false, &blend()).is_err());
    assert!(e.validate_performance(B, "in", &incoming, false, &blend()).is_err(), "B isn't playing");
    let stems = { let mut p = blend(); p.moves.push(set(1.0, Param::StemVocals { deck: B }, 0.0)); p };
    assert!(e.validate_performance(A, "out", &incoming, true, &stems).is_ok());

    for (command, undo) in [
        (Command::SetLoop { deck: A, beats: 4.0 }, Command::ExitLoop { deck: A }),
        (Command::SetParam { param: Param::Volume { deck: A }, value: 0.0 }, Command::ResetChannel { deck: A }),
        (
            Command::SetParam { param: Param::Crossfader, value: 1.0 },
            Command::SetParam { param: Param::Crossfader, value: 0.0 },
        ),
        (
            Command::Schedule {
                trigger: Trigger::DeckBeat { deck: A, beat: 8.0 },
                command: Box::new(Command::Pause { deck: A }),
                label: None,
            },
            Command::Unschedule { id: None },
        ),
        (
            Command::Ramp {
                param: Param::Volume { deck: A },
                to: 0.5,
                duration: Duration::Beats { value: 8.0, deck: Some(A) },
                curve: Curve::Linear,
            },
            Command::CancelRamps { param: None },
        ),
    ] {
        ok(&mut e, command.clone());
        assert!(check(&e).is_err(), "{command:?}");
        ok(&mut e, undo);
        assert!(check(&e).is_ok(), "{command:?}");
    }
    ok(&mut e, Command::Play { deck: B });
    assert!(check(&e).is_err());
}

#[test]
fn arming_rechecks_everything() {
    let mut e = booth(120.0, 0.0);
    assert!(e.arm_performance(A, "out", "other", blend()).unwrap_err().contains("instead of 'other'"));
    assert!(e.arm_performance(A, "other", "in", blend()).is_err());
    let mut stems = blend();
    stems.moves.push(set(1.0, Param::StemVocals { deck: B }, 0.0));
    assert!(e.arm_performance(A, "out", "in", stems).unwrap_err().contains("stems"));
    let mut bare = blend();
    bare.moves.truncate(2);
    bare.moves.remove(0);
    assert!(e.arm_performance(A, "out", "in", bare).is_err());
    assert!(!e.performance_active());
    let before = serde_json::to_value(e.peek().decks).unwrap();
    arm(&mut e, blend());
    assert_eq!(before, serde_json::to_value(e.peek().decks).unwrap());
    assert!(e.arm_performance(A, "out", "in", blend()).unwrap_err().contains("already running"));
    assert!(!e.apply(Command::AutoMix { outro: false }).ok);
    e.cancel_performance();

    run(&mut e, 1.5); // beat 4
    assert!(e.arm_performance(A, "out", "in", blend()).unwrap_err().contains("not in the future"));
    run(&mut e, 1.0);
    assert!(!e.deck(B).playing, "nothing stale may fire");
    let mut silent = Engine::new(SR);
    install(&mut silent, A, track("out", 120.0, 0.0), false, |_| 0.2);
    install(&mut silent, B, track("in", 120.0, 0.0), false, |_| 0.0);
    ok(&mut silent, Command::Play { deck: A });
    assert!(silent.arm_performance(A, "out", "in", blend()).unwrap_err().contains("silent"));
}

#[test]
fn install_and_arm_is_all_or_nothing() {
    let mut e = booth(120.0, 0.0);
    ok(&mut e, Command::SetParam { param: Param::EqMid { deck: B }, value: -6.0 });
    ok(&mut e, Command::SetHotCue { deck: B, slot: 1, position: Some(3.0) });
    let audio = |seconds: f64, level: f32| {
        Arc::new(TrackBuffers { sample_rate: SR, main: pcm(seconds, |_| level) })
    };
    let mut needs_stems = blend();
    needs_stems.moves.push(set(1.0, Param::StemVocals { deck: B }, 0.0));
    let before = serde_json::to_value(e.peek()).unwrap();
    for (source, audio, plan, expected) in [
        ("out", audio(100.0, 0.0), blend(), "silent"),
        ("out", audio(15.0, 0.2), blend(), "after the handoff"),
        ("out", audio(100.0, 0.2), needs_stems.clone(), "stems"),
        ("other", audio(100.0, 0.2), blend(), "not 'other'"),
    ] {
        let r = e.install_performance(A, source, track("new", 120.0, 0.0), audio, None, plan);
        assert!(r.unwrap_err().contains(expected), "{expected}");
        assert!(!e.performance_active());
        assert_eq!(before, serde_json::to_value(e.peek()).unwrap(), "{expected}");
    }

    let stem = || pcm(100.0, |_| 0.07);
    let stems = Arc::new(StemBuffers { stems: [stem(), stem(), stem()], gain: 1.0 });
    let new = track("new", 120.0, 0.0);
    let (old, _) = e.install_performance(A, "out", new, audio(100.0, 0.2), Some(stems), needs_stems).unwrap();
    assert!(old.is_some() && e.performance_active());
    assert_eq!(e.loaded_track_id(B), Some("new"));
    run(&mut e, 2.2);
    let s = e.peek();
    assert!(s.decks[1].playing && s.decks[1].stems.vocals == 0.0 && s.decks[1].eq.mid == 0.0);
}

#[test]
fn cancelling_restores_the_mix() {
    let mut e = booth(126.0, 0.0);
    ok(&mut e, Command::SetParam { param: Param::Filter { deck: A }, value: 0.2 });
    ok(&mut e, Command::SetParam { param: Param::EqMid { deck: B }, value: -6.0 });
    ok(&mut e, Command::SetParam { param: Param::Crossfader, value: -0.5 });
    let before = e.peek();
    let mut plan = blend();
    plan.moves.push(mv(1.0, Command::SetEcho { deck: A, beats: 0.25 }));
    plan.moves.push(mv(0.0, Command::SetLoop { deck: A, beats: 4.0 }));
    arm(&mut e, plan.clone());
    e.cancel_performance();
    run(&mut e, 0.5);
    assert!(!e.performance_active() && !e.deck(B).playing);

    for manual in [false, true] {
        plan.start_beat += 8.0;
        arm(&mut e, plan.clone());
        while !e.deck(B).playing {
            run(&mut e, 0.1);
        }
        run(&mut e, 4.2);
        assert_eq!(e.peek().decks[0].eq.low, -40.0);
        ok(&mut e, Command::SetParam { param: Param::MasterVolume, value: 0.8 });
        assert!(e.performance_active(), "master volume is free");
        if manual {
            ok(&mut e, Command::SetKeylock { deck: A, enabled: true });
        } else {
            e.cancel_performance();
        }
        assert!(!e.performance_active());
        let out = run(&mut e, 0.1);
        assert!(out.iter().all(|x| x.abs() < 0.45));
        let s = e.peek();
        assert!(s.decks[0].playing && !s.decks[1].playing);
        assert_eq!(s.crossfader, -0.5);
        assert!(s.decks[0].loop_state.is_none());
        for (a, b) in before.decks.iter().zip(&s.decks) {
            assert_eq!((a.volume, a.filter, a.eq.low, a.eq.mid), (b.volume, b.filter, b.eq.low, b.eq.mid));
            assert_eq!((a.tempo, a.echo.beats), (b.tempo, b.echo.beats));
        }
        assert_eq!(s.decks[1].position, before.decks[1].position);
        plan.start_beat = (e.deck(A).beat()).ceil() - 4.0;
    }
    plan.start_beat += 8.0;
    arm(&mut e, plan);
    e.set_loading(B, true);
    assert!(!e.performance_active(), "loading cancels");
}

#[test]
fn reset_channel_is_neutral_and_leaves_playback_alone() {
    let mut e = booth(120.0, 0.0);
    for deck in [A, B] {
        for (param, value) in [
            (Param::Volume { deck }, 0.3),
            (Param::Trim { deck }, -6.0),
            (Param::EqLow { deck }, -40.0),
            (Param::EqMid { deck }, 3.0),
            (Param::EqHigh { deck }, -5.0),
            (Param::Filter { deck }, 0.5),
            (Param::StemDrums { deck }, 0.0),
            (Param::EchoWet { deck }, 0.4),
            (Param::EchoFeedback { deck }, 0.9),
            (Param::Tempo { deck }, 4.0),
        ] {
            ok(&mut e, Command::SetParam { param, value });
        }
        ok(&mut e, Command::SetEcho { deck, beats: 2.0 });
    }
    ok(&mut e, Command::SetParam { param: Param::Crossfader, value: 0.2 });
    ok(&mut e, Command::SetLoop { deck: A, beats: 8.0 });
    for param in [Param::Filter { deck: A }, Param::Tempo { deck: A }, Param::Filter { deck: B }] {
        let duration = Duration::Seconds { value: 1.0 };
        ok(&mut e, Command::Ramp { param, to: 0.0, duration, curve: Curve::Linear });
    }
    let before = e.peek();
    ok(&mut e, serde_json::from_str(r#"{"type":"reset_channel","deck":"a"}"#).unwrap());
    let s = e.peek();
    let (a, b) = (&s.decks[0], &s.decks[1]);
    assert_eq!((a.volume, a.trim, a.filter), (1.0, 0.0, 0.0));
    assert_eq!((a.eq.low, a.eq.mid, a.eq.high), (0.0, 0.0, 0.0));
    assert_eq!((a.stems.vocals, a.stems.drums, a.stems.inst), (1.0, 1.0, 1.0));
    assert_eq!((a.echo.wet, a.echo.feedback, a.echo.beats), (0.0, 0.55, 0.75));
    assert!(a.playing && a.tempo == 4.0 && a.position == before.decks[0].position);
    assert!(a.loop_state.as_ref().unwrap().active);
    assert_eq!((s.crossfader, b.volume, b.filter), (0.2, 0.3, 0.5));
    let left: Vec<_> = s.ramps.iter().map(|r| r.param).collect();
    assert_eq!(left, [Param::Tempo { deck: A }, Param::Filter { deck: B }]);
}

#[test]
fn reset_channel_works_as_a_timed_move() {
    let mut e = booth(126.0, 0.0);
    let mut plan = blend();
    plan.moves = vec![
        ramp(0.0, Param::Filter { deck: A }, 0.6, 16.0),
        mv(0.0, Command::SetEcho { deck: A, beats: 2.0 }),
        ramp(0.0, Param::Tempo { deck: A }, 4.0, 8.0),
        mv(4.0, Command::ResetChannel { deck: A }),
        mv(4.0, Command::ResetChannel { deck: B }),
    ];
    arm(&mut e, plan);
    run(&mut e, 1.5 + 1.9);
    assert!(e.peek().decks[0].filter > 0.1 && e.peek().decks[1].volume == 0.0);
    run(&mut e, 3.0);
    let s = e.peek();
    assert_eq!((s.decks[0].filter, s.decks[0].echo.beats, s.decks[0].tempo), (0.0, 0.75, 4.0));
    assert_eq!(s.decks[1].volume, 1.0);
    assert!(gap(&e) < 1e-3);
}

/// Cutting the source must not touch the repeats, at the handoff included.
#[test]
fn echo_tail_rings_past_the_handoff() {
    let mut e = Engine::new(SR);
    install(&mut e, A, track("out", 120.0, 0.0), false, |t| (0.4 * (TAU * 200.0 * t).sin()) as f32);
    install(&mut e, B, track("in", 120.0, 0.0), false, |t| if t > 50.0 { 0.1 } else { 0.0001 });
    ok(&mut e, Command::Play { deck: A });
    let mut plan = blend();
    plan.length_beats = 4.0;
    plan.moves = vec![
        mv(0.0, Command::SetEcho { deck: A, beats: 0.5 }),
        set(0.0, Param::EchoFeedback { deck: A }, 0.8),
        set(0.0, Param::EchoWet { deck: A }, 0.8),
        set(3.0, Param::Volume { deck: B }, 1.0),
    ];
    arm(&mut e, plan);
    run(&mut e, 4.05);
    assert!(!e.deck(A).playing && !e.performance_active());
    let tail = run(&mut e, 0.5);
    let crossings = tail.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!(tail.iter().fold(0.0f32, |m, x| m.max(x.abs())) > 0.05);
    assert!((99..=101).contains(&crossings), "pitch of the tail: {} Hz", crossings * 2);
}

/// Multi-minute tests render at a low rate to stay small and quick.
const LOW_SR: u32 = 8_000;
const OUT_STEMS: [f32; 3] = [0.02, 0.04, 0.08];
const IN_STEMS: [f32; 3] = [0.03, 0.06, 0.10];

/// Four-minute songs whose stems are constant levels, so the output tells which ones play.
fn long_song(levels: [f32; 3]) -> (Arc<TrackBuffers>, Option<Arc<StemBuffers>>) {
    let flat = |level: f32| pcm_at(LOW_SR, 240.0, move |_| level);
    let main = flat(levels.iter().sum());
    let stems = StemBuffers { stems: levels.map(flat), gain: 1.0 };
    (Arc::new(TrackBuffers { sample_rate: LOW_SR, main }), Some(Arc::new(stems)))
}

fn long_track(id: &str, bpm: f64, beat_offset: f64) -> DeckTrack {
    DeckTrack { duration: 240.0, ..track(id, bpm, beat_offset) }
}

/// Deck A ("out", 120 BPM, 480 beats) playing at beat 1, deck B empty.
fn long_booth() -> Engine {
    let mut e = Engine::new(LOW_SR);
    let (audio, stems) = long_song(OUT_STEMS);
    e.install_track(A, long_track("out", 120.0, 0.0), audio, stems);
    ok(&mut e, Command::Play { deck: A });
    run(&mut e, 0.5);
    e
}

/// 320 beats from beat 16: incoming vocals over the outgoing beat, the other way round,
/// back again, then the handoff.
fn mashup() -> Plan {
    let stems = |at: f64, deck: DeckId, [vocals, drums, inst]: [f32; 3]| {
        [
            set(at, Param::StemVocals { deck }, vocals),
            set(at, Param::StemDrums { deck }, drums),
            set(at, Param::StemInst { deck }, inst),
        ]
    };
    let mut moves = vec![ramp(0.0, Param::Volume { deck: B }, 1.0, 16.0)];
    moves.extend(stems(0.0, B, [1.0, 0.0, 0.0]));
    moves.extend(stems(16.0, A, [0.0, 1.0, 1.0]));
    moves.extend(stems(128.0, A, [1.0, 0.0, 0.0]));
    moves.extend(stems(128.0, B, [0.0, 1.0, 1.0]));
    moves.extend(stems(256.0, A, [0.0, 1.0, 0.0]));
    moves.extend(stems(256.0, B, [1.0, 0.0, 1.0]));
    moves.push(set(304.0, Param::StemDrums { deck: B }, 1.0));
    moves.push(ramp(304.0, Param::Volume { deck: A }, 0.0, 16.0));
    Plan { start_beat: 16.0, cue_seconds: 0.2, length_beats: 320.0, moves }
}

#[test]
fn a_long_mashup_trades_stems_and_hands_over() {
    let mut e = long_booth();
    let incoming = long_track("in", 126.0, 0.2);
    e.validate_mashup(A, "out", &incoming, true, &mashup()).unwrap();
    let (audio, stems) = long_song(IN_STEMS);
    e.install_performance(A, "out", incoming, audio, stems, mashup()).unwrap();

    // Beat of the score, and what is heard there: outgoing plus incoming stems.
    let [av, ad, ai] = OUT_STEMS;
    let [bv, bd, bi] = IN_STEMS;
    for (beat, level) in [
        (-4.0, av + ad + ai),
        (64.0, ad + ai + bv),
        (124.0, ad + ai + bv),
        (132.0, av + bd + bi),
        (252.0, av + bd + bi),
        (296.0, ad + bv + bi),
    ] {
        let seconds = (16.0 + beat - e.deck(A).beat()) * 0.5;
        let out = run(&mut e, seconds);
        let heard = out[out.len() - 1];
        assert!((heard - 0.9 * level).abs() < 2e-3, "beat {beat}: {heard} instead of {}", 0.9 * level);
        assert!(e.performance_active() && e.deck(A).playing);
        if beat > 0.0 {
            // Beat 0 of the incoming song fell on beat 16, and nothing has drifted since.
            let drift = e.deck(B).beat() - (e.deck(A).beat() - 16.0);
            assert!(drift.abs() < 2e-3, "{drift} beats apart at beat {beat}");
        }
    }

    run(&mut e, 13.0); // two beats past the end
    let s = e.peek();
    assert!(!e.performance_active() && !s.decks[0].playing && s.decks[1].playing);
    assert_eq!(s.master_deck, Some(B));
    assert!(s.ramps.is_empty(), "the incoming channel was already neutral");
    assert_eq!((s.decks[0].volume, s.decks[0].stems.vocals, s.decks[0].stems.inst), (1.0, 1.0, 1.0));
    let out = run(&mut e, 1.0);
    let solo = 0.9 * (bv + bd + bi);
    assert!(out.iter().all(|x| (x - solo).abs() < 2e-3), "the incoming song plays on alone, in full");
}

#[test]
fn mashups_need_a_long_real_overlap() {
    let e = long_booth();
    let same = long_track("in", 126.0, 0.2);
    // Every plan here is a valid transition unless `incoming` can't be matched.
    let check = |incoming: &DeckTrack, plan: &Plan, expected: &str| {
        match e.validate_mashup(A, "out", incoming, true, plan) {
            Err(m) if !expected.is_empty() => assert!(m.contains(expected), "expected '{expected}', got '{m}'"),
            r => assert!(expected.is_empty() && r.is_ok(), "expected '{expected}', got {r:?}"),
        }
        e.validate_performance(A, "out", incoming, true, plan).unwrap();
    };
    let with = |extra: Vec<Move>| {
        let mut plan = mashup();
        plan.moves.extend(extra);
        plan
    };
    check(&same, &mashup(), "");
    check(&long_track("in", 63.0, 0.2), &mashup(), ""); // half time, 504 outgoing beats long

    // Token and brief overlaps.
    check(&same, &blend(), "at least 64");
    let mut late = mashup();
    late.moves[0] = ramp(290.0, Param::Volume { deck: B }, 1.0, 8.0);
    check(&same, &late, "60 %");
    // Up, but not to be heard: fader, stems, EQ or filter.
    let volume = Param::Volume { deck: B };
    check(&same, &with(vec![set(16.0, volume, 0.1), set(310.0, volume, 1.0)]), "60 %");
    let vocals = Param::StemVocals { deck: B };
    let hidden = with(vec![set(0.0, vocals, 0.0), set(128.0, Param::StemDrums { deck: B }, 0.1), set(128.0, Param::StemInst { deck: B }, 0.1)]);
    check(&same, &hidden, "60 %");
    let eq = [Param::EqLow { deck: B }, Param::EqMid { deck: B }, Param::EqHigh { deck: B }];
    let killed = eq.iter().flat_map(|p| [set(0.0, *p, -40.0), set(310.0, *p, 0.0)]).collect();
    check(&same, &with(killed), "60 %");
    let filter = Param::Filter { deck: A };
    check(&same, &with(vec![set(0.0, filter, 1.0)]), "60 %");
    // One band or a moderate filter still counts.
    check(&same, &with(vec![set(0.0, eq[0], -40.0), set(0.0, eq[2], -40.0), set(0.0, filter, 0.4)]), "");

    // Overlapping throughout, but only over a small part of both songs.
    let mut short = mashup();
    short.length_beats = 128.0;
    short.moves.retain(|m| m.at < 128.0);
    check(&same, &short, "half of the shorter song");
    check(&DeckTrack { duration: 100.0, ..same.clone() }, &short, ""); // 210 beats
    // A loop doesn't get through the outgoing song, and the incoming one is far longer.
    let endless = DeckTrack { duration: 600.0, ..same.clone() };
    check(&endless, &mashup(), "");
    let looped = with(vec![mv(0.0, Command::SetLoop { deck: A, beats: 4.0 })]);
    check(&endless, &looped, "half of the shorter song");
    check(&same, &looped, ""); // it does cover most of this one

    let distant = e.validate_mashup(A, "out", &long_track("in", 100.0, 0.2), true, &mashup());
    assert!(distant.unwrap_err().contains("beatmatched"));
    assert!(e.validate_mashup(A, "out", &same, false, &mashup()).unwrap_err().contains("stems"));
    assert!(e.validate_mashup(A, "other", &same, true, &mashup()).is_err(), "the usual checks apply");

    // The longest score there is. The loop keeps the outgoing song going.
    let mut longest = looped;
    longest.length_beats = 1024.0;
    assert!(e.validate_performance(A, "out", &endless, true, &longest).is_ok());
    longest.length_beats = 1025.0;
    assert!(e.validate_performance(A, "out", &endless, true, &longest).is_err());
}

#[test]
fn a_guarded_seek_keeps_the_armed_plan() {
    let mut e = booth(150.0, 0.0);
    ok(&mut e, Command::SetParam { param: Param::Tempo { deck: A }, value: 25.0 });
    let mut plan = blend();
    plan.start_beat = 80.0; // 40 s into the song
    arm(&mut e, plan);

    for (deck, id, seconds, expected) in [
        (A, "other", 10.0, "no longer has"),
        (B, "in", 10.0, "cued"),
        (A, "out", 39.9, "starts at 40.0 s"),
        (A, "out", 60.0, "starts at 40.0 s"),
        (A, "out", 99.9, "position"),
        (A, "out", -1.0, "position"),
        (A, "out", f64::NAN, "position"),
    ] {
        assert!(e.seek_guarded(deck, id, seconds).unwrap_err().contains(expected), "{id} {seconds}");
    }
    // Five real seconds are 6.25 s of a song at +25 %.
    e.seek_guarded(A, "out", 33.75).unwrap();
    assert!(e.seek_guarded(A, "out", 20.0).unwrap_err().contains("jumping"));
    run(&mut e, 4.9);
    assert!(e.performance_active() && !e.deck(B).playing);
    assert!(e.seek_guarded(A, "out", 20.0).unwrap_err().contains("about to start"));
    run(&mut e, 0.2);
    assert!(e.deck(B).playing, "the transition starts on time");
    assert!(e.seek_guarded(A, "out", 20.0).unwrap_err().contains("running"));
}

#[test]
fn a_guarded_seek_waits_for_fades_schedules_and_loops() {
    let mut e = booth(120.0, 0.0);
    e.seek_guarded(A, "out", 30.0).unwrap();
    run(&mut e, 0.1);
    e.seek_guarded(A, "out", 0.0).unwrap();
    run(&mut e, 0.1);
    assert!(e.deck(A).playing && e.deck(A).beat() < 1.0);

    let fade = |param, seconds| Command::Ramp {
        param,
        to: 0.5,
        duration: Duration::Seconds { value: seconds },
        curve: Curve::Linear,
    };
    let later = Command::Schedule {
        trigger: Trigger::DeckBeat { deck: A, beat: 60.0 },
        command: Box::new(Command::Pause { deck: A }),
        label: None,
    };
    for (command, undo, expected) in [
        (fade(Param::Tempo { deck: A }, 2.0), Command::CancelRamps { param: None }, "tempo fade"),
        (later, Command::Unschedule { id: None }, "scheduled"),
        (Command::SetLoop { deck: A, beats: 4.0 }, Command::ExitLoop { deck: A }, "loop"),
    ] {
        ok(&mut e, command);
        assert!(e.seek_guarded(A, "out", 30.0).unwrap_err().contains(expected), "{expected}");
        ok(&mut e, undo);
    }

    ok(&mut e, fade(Param::Volume { deck: A }, 10.0));
    let mut plan = blend();
    plan.start_beat = 80.0;
    arm(&mut e, plan);
    assert!(e.seek_guarded(A, "out", 35.0).unwrap_err().contains("fade would still"));
    e.seek_guarded(A, "out", 25.0).unwrap();
    assert!(e.performance_active());
}

#[test]
fn documented_examples_are_valid() {
    let docs = include_str!("../../../docs/PERFORMANCE.md");
    let plans: Vec<Plan> = docs
        .split("```json\n")
        .skip(1)
        .map(|s| serde_json::from_str(s.split("```").next().unwrap()).unwrap())
        .collect();
    assert_eq!(plans.len(), 4);
    let mut e = Engine::new(SR);
    install(&mut e, A, track("out", 124.0, 0.1), true, |_| 0.2);
    ok(&mut e, Command::Play { deck: A });
    for (plan, bpm) in plans.into_iter().zip([126.0, 126.0, 126.0, 100.0]) {
        ok(&mut e, Command::SeekBeat { deck: A, beat: 60.0 });
        run(&mut e, 0.1);
        let incoming = track("in", bpm, 0.1);
        e.validate_performance(A, "out", &incoming, true, &plan).unwrap();
        install(&mut e, B, incoming, true, |_| 0.2);
        let seconds = (plan.length_beats + 4.0) * 60.0 / 124.0;
        arm(&mut e, plan);
        run(&mut e, seconds);
        assert!(!e.performance_active() && e.deck(B).playing && !e.deck(A).playing);
        ok(&mut e, Command::Pause { deck: B });
        ok(&mut e, Command::Play { deck: A });
        run(&mut e, 2.5);
    }
    let schema = serde_json::to_string(&schemars::schema_for!(Plan)).unwrap();
    assert!(schema.contains("start_beat") && schema.contains("reset_channel"));
}
