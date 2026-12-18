# AI DJ tools

The [resident DJ](../prompts/main.md) and each fresh [transition designer](../prompts/transition.md) use Astra at medium reasoning effort. Their Markdown prompts are embedded at build time. The server appends the resident DJ’s brief as a quoted JSON string at the bottom of the designer prompt for each assignment. An assignment for a sequence also includes the [sequence instructions](../prompts/sequence.md).

## What the agents receive

Both roles see the decks and mixer, including the loaded songs, playheads in beats and seconds, remaining time at the current tempo, cue points, loop and sync settings, faders, trim, EQ, filter, echo, each stem level and stem availability. The state includes up to eight ramps and four scheduled action summaries, plus totals. A song includes its ID, title, artist, genre when tagged, duration, BPM, first downbeat, key, Camelot code, energy and stem status.

The resident DJ receives up to 12 recent chat messages, eight recent transition ideas, up to eight open [guest requests](CALLS.md) and six candidate songs. It gets an updated booth snapshot after each batch of tool calls. The resident DJ has no audio input.

Only the designer gets audio. The server converts the entire outgoing and incoming recordings and any other currently playing song into separate 24 kHz mono MP3 inputs. A sequence gets exactly three: the outgoing song and the pair. Each distinct recording is sent once per designer request. A follow-up preview or correction can send the recordings again. The designer gets no library search, unrelated tracks or chat history. There are no waveform arrays or lists of every beat.

## Resident DJ tools

| Tool | Arguments | Behavior |
| --- | --- | --- |
| `search_library` | Optional `query`, `genre`, BPM and energy min/max, `match_bpm`, `stems`, `camelot`, `offset`, `limit` | Ranked metadata page, six by default, ten at most |
| `get_songs` | `track_ids` | Metadata for one to ten IDs |
| `start_set` | `track_id`, optional `volume` | Load and play an opener when the user asks for a set |
| `load_song` | `track_id`, optional `deck` and `volume` | Cue a song without starting playback |
| `set_channel_volume` | `deck`, `volume` | Adjust a channel fader during setup |
| `check_timing` | None | Live song positions, remaining time, current cue and planning budget |
| `seek_song` | Optional `deck`, either `to_seconds` or `by_seconds` | Move the playhead to an absolute file position or by an offset |
| `skip_to_transition` | Optional `seconds_before`, `repeat`, `off` | Preview an approved mix once or every time |
| `plan_transition` | `track_id`, optional `request`, `mode` and `opener_track_id` | Ask a fresh designer for a complete proposal for the next open slot |
| `plan_sequence` | `first_track_id`, `second_track_id`, optional `request` and `mode` | Ask one designer for the entrance of a fresh song and the mashup or performance of it with a second one |
| `approve_transition` | `id`, optional `hold_preview` | Decode, revalidate and arm the first proposal, or approve both parts of a sequence. A hold delays a requested preview skip until the next plan is ready or the turn ends. It doesn't delay the mix itself |
| `discard_transition` | `id` | Remove an unstarted transition and its dependents |
| `sleep` | `seconds` | End the turn for 5–300 seconds, shortened to leave time for the next plan and a replacement. Chat and deck changes interrupt it |

The three setup tools are available to the resident DJ only during a user request while the decks are idle. Manual input cancels a pending start. The DJ can start playback once per message. A cued song starts from its current position and keeps its nonzero channel level. Otherwise the opening level defaults to 1. An explicit opening level can range from 0.1 to 1. Cueing and fader adjustments also accept 0. The master level stays unchanged.

Once playback starts, every handoff goes through the proposal and approval workflow. A specialist submitting against a live playhead must leave at least 12 seconds for review and loading.

## Timing and recovery

The server expects a handoff to take 40 seconds to plan, a mashup or performance 90 and a sequence 120, then adjusts each to what it observes. A plan leaving the playing song reserves that time plus review. For a song that hasn't come in yet, the music before it counts toward that time, so a mashup prepared ahead can start about 20 seconds after its first song lands.

Both planning tools are synchronous. The resident DJ cannot sleep, chat or plan anything else while a specialist works. A chat message or manual control cancels the call. The server stops a specialist at the earliest of four points: its score would no longer fit, a proposal in front of it needs its approval, the time left is needed for a replacement handoff, or it has taken three times as long as expected. A rejected plan gets a correction only if that can still arrive in time. The rejection includes the new earliest start and the room left from there. The error reports the time spent and what still fits, and the DJ reviews it immediately. A sleep requested in the same batch has no effect.

The server refuses some assignments before anyone listens. A mashup out of a playing song needs two thirds of the shorter song to be left after planning and one correction, unless the DJ sets `allow_short` because the user insists on that song. A sequence needs enough music in front of it for planning, one correction and a replacement handoff. The refusal gives the numbers and the route that works. It doesn't count toward the three assignments of a turn. The booth state has the same forecast in `next_plan`.

The booth update lists up to four recent failures. After two failures of the same pair and mode within ten minutes, the server refuses another attempt until the user writes.

If a continuous set plays its last song to the end with nothing planned, the DJ is woken once to start a new opener. Expect a short gap while it answers and loads the song. Pausing a deck never triggers this.

On a user turn, the DJ can skip through a song directly. A seek cannot cross a planned cue, interfere with scheduled actions or move a running mix. Asking to preview every mix sets `skip_to_transition` with `repeat: true`. The engine jumps ahead only after approval and accounts for tempo. The default lead is five seconds. A manual deck change, turning Continuous off or asking to stop skipping clears the setting.

The queue holds up to three plans. Slot one starts from the playing song. Each later slot starts from the song before it and stays a proposal until the handoff in front of it finishes. The resident DJ then gets a fresh snapshot to review it, even with Continuous off. Continuous mode keeps two slots filled and leaves the third for longer ideas, such as a bridge into a mashup pair. A sequence is the exception and can be approved as soon as it returns. The server checks identities, the playhead and the complete plan again under the engine lock after decoding. A stale plan never starts partway through.

Manual controls interrupt planning, with three seconds of quiet time for slider gestures. Chat interrupts immediately. Turning continuous mode off drops future work and lets an audible handoff finish. Chat remains available. With a full queue or stopped playback there is no background polling of the model.

## Sequences

A song-length mashup needs all of its first song, so that song must not start before the mashup is written. While music plays, the DJ secures the next song and then commissions `plan_sequence` behind it. With A playing, X armed next, and B and C as the pair, one designer hears X, B and C and returns two plans: X → B and B × C. The server checks the second plan against the state the first one leaves behind, including B’s position and tempo at that point. If either plan is invalid, neither is queued.

One approval covers both parts. The entrance is armed once X plays alone. C needs the deck that X occupies, so the server loads and arms the mashup after the entrance has landed, within the 12 seconds reserved for it. No model request is involved, and it works while the DJ plans something else. Each part is checked again against the live decks. If a part no longer fits, the server drops it and wakes the DJ in continuous mode.

Chat doesn't affect an approved sequence, though the DJ can still discard it. Manual input other than master volume and quantize turns parts that aren't armed back into proposals. Turning Continuous off drops them.

## Choosing a performance

For a duet or vocal edit, search with `stems: true` to find songs with separated parts. Set `match_bpm` to the playing song's effective tempo to find partners within the engine's matching range, including half and double time. A request can combine these filters with other metadata.

| Mode | Length in beats | Use |
| --- | --- | --- |
| `transition` (default) | 4–128 | Hand off between songs |
| `performance` | 4–1,024 | Build a live edit, breakdown, call and response or other two-song arrangement |
| `mashup` | 64–1,024 | Sustain a beatmatched combination across most of a song |

For a requested mashup or live edit on idle decks the DJ can send both track IDs in one assignment. `opener_track_id` selects the opener. The specialist has time to listen before either playhead starts. The server validates both decoded tracks off the live decks and installs them together after approval.

A mashup must layer both decks for at least 60% of the score and cover half of one song together. The engine estimates overlap from the controls, so the designer still needs to listen for rests, vocal clashes and musical fit. Every mode ends with the incoming track playing alone. A running score occupies both decks and one planning slot. The next proposal can be prepared during playback.

## Performance designer tools

- `check_timing()` provides the same live clock the resident DJ uses.
- `preview_alignment({start_seconds, cue_seconds})` returns the nearest outgoing and incoming grid positions, the speed adjustment and whether automatic matching is possible. It previews one pair at a time. A compact `window` reports how many beats fit without a loop and the overlap needed for a mashup. The assignment includes an initial window at the earliest suggested start with a cue near zero.
- `submit_sequence({entrance_idea, entrance, idea, arrangement})` replaces both `submit_transition` and `preview_alignment` for a sequence. Each part is a complete plan on the beat grid of its own outgoing song.
- `submit_transition({idea, plan})` performs the same alignment automatically. Use a short description and a [complete plan](PERFORMANCE.md). The designer can supply `start_seconds` in the outgoing file or an absolute `start_beat`. Each move uses beats relative to that start. The model writes compact rows such as `[0,"b","volume",0.8,8]` for an eight-beat ramp. The engine validates the expanded commands. The specialist cannot change a deck.

The engine owns beat matching and live timing. It adjusts the incoming speed by up to 8% including half/double time. For larger gaps it holds the cue until the first positive volume move and checks for excessive overlap. During a loop, the move clock continues independently of the repeating playhead.

## Work log

Open the work log from the chat header to inspect recent calls, public summaries, results, errors and durations. Select a specialist to read its assignment from the DJ and inspect its calls. The log holds up to 160 recent entries in memory, evicting whole specialist groups. The server omits individual payloads larger than 20,000 bytes. It stores no audio requests, private reasoning or encrypted reasoning details. The chat stream carries just the count and revision. Details load on demand and stay out of subsequent model prompts.

## Limits

A turn allows three designer assignments with audio, up to three requests per assignment including corrections, and at most 16 resident DJ rounds. The server also enforces a rolling hourly request limit across both roles, including failed and cancelled calls. Restarting the process resets that limit. A request cap is not a spending guarantee. Set a provider key budget for a hard currency limit.
