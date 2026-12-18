# Planned transitions

A plan is a timed choreography for one transition, from a quick cut to a [mashup](#mashups)
of several minutes. The planner decides what happens on which beat. The engine does the timing, the beatmatching and the handoff.
This page lists every rule a plan has to meet. Types are in `dj_core::performance`.

```text
Plan { start_beat, cue_seconds, length_beats, moves: [Move { at, command }] }
```

| Field | Meaning | Must be |
| --- | --- | --- |
| `start_beat` | Absolute beat of the **outgoing** deck where the plan starts | A whole beat, at least 0.25 beats ahead of the playhead when checked and again when armed. Fractions are rejected. Use a multiple of 4 to start on a bar, and leave time for the song to load |
| `cue_seconds` | Where the **incoming** song starts | Inside the song. Snapped to the nearest beat of its beatgrid that lies in the file |
| `length_beats` | Beats until the handoff | A whole number, 4 to 1024. 16 or 32 suits most blends, a mashup takes 64 or more |
| `moves` | What happens in between | 1 to 64 moves |
| `at` | Beats since the start of the plan | 0 to `length_beats`. Fractions are fine |

`at` counts outgoing beats played. It keeps counting while the outgoing deck loops,
so a move at 12 comes 12 beats in, however often a loop has repeated.

## What the engine does

The designer chooses musical moments by listening. Its [alignment tools](AGENT_TOOLS.md)
convert approximate file times to the nearest measured beats. The engine uses each
track’s BPM and beat offset to align the decks.

- At `start_beat` the incoming deck starts exactly on its snapped cue beat. Its channel is
  **muted** (volume 0) and everything else on it is neutral. The crossfader goes to the centre.
- If the incoming song needs at most 8 % tempo change (half and double time count as a
  match), it is beatmatched and follows the outgoing tempo until the handoff. Its tempo,
  position and sync are out of reach for a plan, so matched decks can't drift apart.
- If it needs more, the incoming deck keeps its own tempo and **waits at the cue until its
  volume is first raised**. The first thing heard is the cue beat, exactly at that move.
- At `length_beats` the outgoing deck stops and the incoming deck is the new master. Whatever
  is still up on the outgoing channel fades over the last half beat. Echo tails ring out.
  The outgoing channel gets back the settings it had before the plan.
- Incoming volume, trim, EQ, filter, stems and echo that are not neutral at the end glide
  there over 4 beats. The incoming tempo stays as it is.

The server can load the incoming deck after approval. Playback and automation wait for `start_beat`.

**The plan has to** raise the incoming volume, and shape the outgoing deck so the two don't
fight. Swap the bass: cut `eq_low` on the incoming deck at beat 0 and trade it later.

## Moves

`deck` is the outgoing or the incoming deck. Outgoing parameters start where the mixer has them.

| Command | Rules |
| --- | --- |
| `set_param` | Immediately sets `volume` 0..1, `eq_low`/`eq_mid`/`eq_high` -40..6, `filter` -1..1, `stem_vocals`/`stem_drums`/`stem_inst` 0..1, `echo_wet` 0..1 or `echo_feedback` 0..0.95 |
| `ramp` | Same parameters over `{"unit":"beats","value":N}`. It must end by `length_beats`. No seconds. Leave out the duration's `deck` (or name the outgoing one). A newer move on a parameter replaces its running ramp |
| `ramp` of `tempo` | Outgoing deck only, to -20..20 %, over at least 4 beats. A matched incoming deck follows and may be bent by at most 12 %. `set_param` of `tempo` is rejected |
| `set_echo` | Delay time `beats`, 0.0625 to 4. Send to it with `echo_wet` |
| `reset_channel` | See below |
| `set_loop` | Outgoing deck only. `beats` is one of 0.125, 0.25, 0.5, 1, 2, 4, 8, 16, 32. The loop starts exactly at `at` |
| `resize_loop` | Outgoing deck only, with a loop running. `factor` must lead to one of the same lengths |
| `exit_loop` | Outgoing deck only, with a loop running. At the exact end of a loop of 1 beat or more it plays on instead of repeating. The handoff ends a loop by itself |

Anything else is rejected: crossfader, master volume, trim, play, pause, seek, jumps, cues,
sync, load, toggles, and nested `schedule`.

More rules:

- Stem moves need separated stems on that deck. Otherwise use the EQ.
- Loops shorter than a beat must be left, resized to a beat or more, or replaced by a longer
  loop after a whole number of beats, so the outgoing deck comes back in time.
- **No bare crossfades.** At least one loop, or an EQ, filter, stem or `echo_wet` move that
  changes its value by 5 % of the range or more.
- The incoming deck must be up at the end: volume times its loudest stem at least 0.7.
- Both decks may be silent for at most 4 beats in a row.
- If the songs are too far apart to beatmatch, both may be audible together for at most 2 beats,
  unless a tempo ramp has brought the outgoing deck within 2 % of the incoming BPM.
- The outgoing song must last until the end of the plan. Loops save song time. The
  incoming song needs at least 16 beats after the handoff.
- The outgoing deck must be playing, audible and not looping. The incoming deck must be
  stopped. No automatic mix, other plan or scheduled command may be pending, and no fade may
  still run at `start_beat`.

A plan is checked in full before anything happens. A rejected plan changes nothing, and
the error names the move and the rule.

### `reset_channel`

`{"type":"reset_channel","deck":"a"}` puts every slider of a channel back to neutral at once:
volume 1, trim, EQ and filter 0, all stems 1, `echo_wet` 0, `echo_feedback` 0.55, echo time 3/4
beat. It cancels running ramps on these. Playback, position, tempo (and tempo ramps),
beatmatching, loops, cues, keylock, the crossfader and the other channel stay as they are.

It works as a timed move and as an ordinary command. Mind the volume: on the incoming deck it
opens the channel fully, on the outgoing deck it brings a faded channel back.

## Mashups

A mashup is a long plan in which both songs play together, trading stems or EQ bands before the
final handoff. The format, moves and rules are the same. `validate_mashup` checks these on top:

- `length_beats` is at least 64.
- The songs can be beatmatched, so within 8 % (half and double time count).
- Both decks contribute at the same time for at least 60 % of the score.
- The overlap covers at least half of one of the songs, counted over its whole length. Without
  loops that means half of the shorter one, so start early in both songs. Repeats of an outgoing
  loop add nothing to the outgoing song, but the incoming one keeps moving.

A deck contributes while volume times its loudest stem, lowered by its trim and its least cut EQ
band, is at least 0.2 and its filter is within -0.9 to 0.9. Echo tails don't count. The check can't
hear whether a stem is silent at that point in the song.

The 64 moves have to last for the whole score. Both songs need music left for it: the outgoing one
until the handoff, the incoming one 16 beats longer.

## Examples

Outgoing deck `a` at 124 BPM before beat 64, incoming deck `b`.

Bass swap with a filter exit, 32 beats, incoming song at 126 BPM:

```json
{
  "start_beat": 64, "cue_seconds": 15.4, "length_beats": 32,
  "moves": [
    { "at": 0, "command": { "type": "set_param", "param": { "kind": "eq_low", "deck": "b" }, "value": -40 } },
    { "at": 0, "command": { "type": "ramp", "param": { "kind": "volume", "deck": "b" }, "to": 1,
      "duration": { "unit": "beats", "value": 16 }, "curve": "smooth" } },
    { "at": 16, "command": { "type": "set_param", "param": { "kind": "eq_low", "deck": "a" }, "value": -40 } },
    { "at": 16, "command": { "type": "set_param", "param": { "kind": "eq_low", "deck": "b" }, "value": 0 } },
    { "at": 16, "command": { "type": "ramp", "param": { "kind": "filter", "deck": "a" }, "to": 0.7,
      "duration": { "unit": "beats", "value": 16 } } },
    { "at": 24, "command": { "type": "ramp", "param": { "kind": "volume", "deck": "a" }, "to": 0,
      "duration": { "unit": "beats", "value": 8 }, "curve": "ease_out" } }
  ]
}
```

Loop roll into a drop on beat 16, 126 BPM. The loop halves until the incoming song cuts in. The
extra beat lets the echo of the outgoing song ring:

```json
{
  "start_beat": 64, "cue_seconds": 30.5, "length_beats": 17,
  "moves": [
    { "at": 0, "command": { "type": "set_loop", "deck": "a", "beats": 4 } },
    { "at": 8, "command": { "type": "resize_loop", "deck": "a", "factor": 0.5 } },
    { "at": 8, "command": { "type": "ramp", "param": { "kind": "filter", "deck": "a" }, "to": 0.6,
      "duration": { "unit": "beats", "value": 8 }, "curve": "ease_in" } },
    { "at": 12, "command": { "type": "resize_loop", "deck": "a", "factor": 0.5 } },
    { "at": 14, "command": { "type": "resize_loop", "deck": "a", "factor": 0.5 } },
    { "at": 15, "command": { "type": "set_param", "param": { "kind": "echo_wet", "deck": "a" }, "value": 0.5 } },
    { "at": 16, "command": { "type": "set_param", "param": { "kind": "volume", "deck": "a" }, "value": 0 } },
    { "at": 16, "command": { "type": "reset_channel", "deck": "b" } }
  ]
}
```

Vocal relay, 16 beats, 126 BPM, both songs with stems:

```json
{
  "start_beat": 64, "cue_seconds": 15.4, "length_beats": 16,
  "moves": [
    { "at": 0, "command": { "type": "set_param", "param": { "kind": "stem_vocals", "deck": "b" }, "value": 0 } },
    { "at": 0, "command": { "type": "set_param", "param": { "kind": "stem_drums", "deck": "b" }, "value": 0 } },
    { "at": 0, "command": { "type": "ramp", "param": { "kind": "volume", "deck": "b" }, "to": 1,
      "duration": { "unit": "beats", "value": 4 } } },
    { "at": 8, "command": { "type": "set_param", "param": { "kind": "stem_drums", "deck": "a" }, "value": 0 } },
    { "at": 8, "command": { "type": "set_param", "param": { "kind": "stem_inst", "deck": "a" }, "value": 0 } },
    { "at": 8, "command": { "type": "set_param", "param": { "kind": "stem_drums", "deck": "b" }, "value": 1 } },
    { "at": 12, "command": { "type": "ramp", "param": { "kind": "echo_wet", "deck": "a" }, "to": 0.6,
      "duration": { "unit": "beats", "value": 3 } } },
    { "at": 15, "command": { "type": "set_param", "param": { "kind": "volume", "deck": "a" }, "value": 0 } },
    { "at": 15, "command": { "type": "ramp", "param": { "kind": "stem_vocals", "deck": "b" }, "to": 1,
      "duration": { "unit": "beats", "value": 1 } } }
  ]
}
```

Echo out between distant tempos, 8 beats, incoming song at 100 BPM. It starts on its cue at
beat 8, when its volume is raised:

```json
{
  "start_beat": 64, "cue_seconds": 19.2, "length_beats": 8,
  "moves": [
    { "at": 0, "command": { "type": "set_echo", "deck": "a", "beats": 0.5 } },
    { "at": 0, "command": { "type": "ramp", "param": { "kind": "echo_wet", "deck": "a" }, "to": 0.7,
      "duration": { "unit": "beats", "value": 6 } } },
    { "at": 4, "command": { "type": "ramp", "param": { "kind": "eq_low", "deck": "a" }, "to": -40,
      "duration": { "unit": "beats", "value": 3 } } },
    { "at": 7, "command": { "type": "set_param", "param": { "kind": "volume", "deck": "a" }, "value": 0 } },
    { "at": 8, "command": { "type": "set_param", "param": { "kind": "volume", "deck": "b" }, "value": 1 } }
  ]
}
```

## Engine API

1. `validate_performance(from, source_id, incoming, has_stems, plan)` before loading. `source_id`
   must be the track playing on `from`, and `has_stems` says whether the incoming song has stems.
   For a mashup call `validate_mashup` instead. It takes the same arguments and includes every check of
   `validate_performance`. The steps below treat the plan like any other and don't repeat the mashup rules.
2. Decode the song, and its stems if the plan uses them.
3. `install_performance(from, source_id, track, audio, stems, plan)` repeats every check against the
   decoded audio and the current decks, then loads the other deck and arms the plan in one step. If it
   fails, for example because decoding took until after `start_beat`, nothing has changed. It returns the
   replaced buffers. Hold on to clones of the new ones and drop all of them outside the audio lock.

`arm_performance(from, source_id, incoming_id, plan)` does the same for a song that is already installed.

`performance_active()` is true from arming to the handoff. `cancel_performance()` drops the plan.
If it was already playing, the outgoing deck gets its channel, tempo and loop settings back, and the
incoming deck returns to its earlier position and settings, stopped.

`Engine::apply` cancels a plan for every command except master volume, quantize, `schedule` and
`unschedule`. `auto_mix` is refused while a plan is active, and `cancel_mix` cancels plans too. Loading
or installing a track on either deck also cancels. If the outgoing deck stops early, the engine
hands over at once.
