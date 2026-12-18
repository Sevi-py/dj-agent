# AI DJ tools

The [resident DJ](../prompts/main.md) and each fresh [transition designer](../prompts/transition.md) use Astra at medium reasoning effort. Their Markdown prompts are embedded at build time. The server appends the resident DJ’s brief as a quoted JSON string at the bottom of the designer prompt for each assignment.

## What the agents receive

Both roles see the decks and mixer, including the loaded songs, playheads in beats and seconds, remaining time at the current tempo, cue points, loop and sync settings, faders, trim, EQ, filter, echo, each stem level and stem availability. The state includes up to eight ramps and four scheduled action summaries, plus totals. A song includes its ID, title, artist, genre when tagged, duration, BPM, first downbeat, key, Camelot code, energy and stem status.

The resident DJ receives up to 12 recent chat messages, eight recent transition ideas and six candidate songs. It gets an updated booth snapshot after each batch of tool calls. The resident DJ has no audio input.

Only the designer gets audio. The server converts the entire outgoing and incoming recordings and any other currently playing song into separate 24 kHz mono MP3 inputs. Each distinct recording is sent once per designer request. A follow-up preview or correction can send the recordings again. The designer gets no library search, unrelated tracks or chat history. There are no waveform arrays or lists of every beat.

## Resident DJ tools

| Tool | Arguments | Behavior |
| --- | --- | --- |
| `search_library` | Optional `query`, `genre`, BPM and energy min/max, `camelot`, `offset`, `limit` | Ranked metadata page, six by default, ten at most |
| `get_songs` | `track_ids` | Metadata for one to ten IDs |
| `start_set` | `track_id`, optional `volume` | Load and play an opener when the user asks for a set |
| `load_song` | `track_id`, optional `deck` and `volume` | Cue a song without starting playback |
| `set_channel_volume` | `deck`, `volume` | Adjust a channel fader during setup |
| `plan_transition` | `track_id`, optional `request` | Ask a fresh designer for a complete proposal for the next open slot |
| `approve_transition` | `id` | Decode, revalidate and arm the first proposal |
| `discard_transition` | `id` | Remove an unstarted transition and its dependents |
| `sleep` | `seconds` | End the turn for 5–300 seconds, interruptible by chat or deck changes |

The three setup tools are available to the resident DJ only during a user request while the decks are idle. Manual input cancels a pending start. The DJ can start playback once per message. A cued song starts from its current position and keeps its nonzero channel level. Otherwise the opening level defaults to 1. An explicit opening level can range from 0.1 to 1. Cueing and fader adjustments also accept 0. The master level stays unchanged.

Once playback starts, every handoff goes through the proposal and approval workflow.

Slot one starts from the playing song. Slot two starts from the incoming song and stays a proposal until the first handoff finishes. The resident DJ then gets a fresh snapshot to review the second proposal. The server checks identities, the playhead and the complete plan again under the engine lock after decoding. A stale plan never starts partway through.

Manual controls interrupt planning, with three seconds of quiet time for slider gestures. Chat interrupts immediately. Turning continuous mode off drops future work and lets an audible handoff finish. Chat remains available. With a full queue or stopped playback there is no background polling of the model.

## Transition designer tools

- `preview_alignment({start_seconds, cue_seconds})` returns the nearest outgoing and incoming grid positions, the speed adjustment and whether automatic matching is possible. It previews one pair at a time.
- `submit_transition({idea, plan})` performs the same alignment automatically. Use a short description and a [complete plan](PERFORMANCE.md). The designer can supply `start_seconds` in the outgoing file or an absolute `start_beat`. Each move uses beats relative to that start. Neither tool can change a deck.

The engine owns beat matching and live timing. It adjusts the incoming speed by up to 8% including half/double time. For larger gaps it holds the cue until the first positive volume move and checks for excessive overlap. During a loop, the move clock continues independently of the repeating playhead.

## Limits

A turn allows two designer assignments, up to three requests per assignment including corrections, and at most 16 resident DJ rounds. The server also enforces a rolling hourly request limit across both roles, including failed and cancelled calls. Restarting the process resets that limit. A request cap is not a spending guarantee. Set a provider key budget for a hard currency limit.
