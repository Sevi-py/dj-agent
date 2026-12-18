# Local Auto DJ and manual controls

For the streaming chat and two-song queue see [AI DJ tools](AGENT_TOOLS.md).

Send `{"type":"auto_mix","outro":false}` with both decks loaded and exactly one playing.
Set `outro` to true to wait for the outgoing song’s ending. Exit active loops and
finish channel automation first. The engine executes one transition per request.

While armed or mixing, `state.mix` gives the outgoing deck (`from`), `style`, duration
in `beats`, countdown in beats (`starts_in`) and fractional `progress`. Otherwise it
is null. Send `{"type":"cancel_mix"}` to restore the previous cue and mixer settings.
Deck and mixer commands take over automatically. Master volume can be changed
without interrupting a transition.

## Building additional controls

**Act.** `App::execute(Command)` in `crates/dj-server/src/app.rs` handles manual controls. The AI DJ arms validated [performances](PERFORMANCE.md) separately. Over the network that is `POST /api/command`, `/api/commands` (a list, in order) or the
WebSocket. `GET /api/schema` returns the JSON Schema of every command, with descriptions and value ranges, to
build tool definitions from. Failed commands return `{ ok: false, error }` with a message a model can act on.

**Observe.** `GET /api/state` has everything on the decks: position in beats, BPM, key, loops, stems, levels,
running ramps and scheduled commands. `GET /api/tracks` has BPM, Camelot key, energy and stem status.

**Keep time without a fast model.** A model can't react within a beat, so it plans and the engine executes:

- `ramp` glides any parameter over beats or seconds.
- `schedule` runs any command at a beat, on the next phrase boundary, or after a delay.

A 32-beat blend with a bass swap, decided in one go:

```json
[
  { "type": "load", "deck": "b", "track_id": "..." },
  { "type": "set_param", "param": { "kind": "crossfader" }, "value": -1 },
  { "type": "set_param", "param": { "kind": "eq_low", "deck": "b" }, "value": -40 }
]
```

Loading runs in the background. Once `decks[1].loading` is false:

```json
[
  { "type": "schedule", "trigger": { "at": "next_beat_multiple", "deck": "a", "every": 32 },
    "command": { "type": "play", "deck": "b" } },
  { "type": "set_sync_lock", "deck": "b", "enabled": true },
  { "type": "schedule", "trigger": { "at": "next_beat_multiple", "deck": "a", "every": 32 },
    "command": { "type": "ramp", "param": { "kind": "crossfader" }, "to": 0,
                 "duration": { "unit": "beats", "value": 16 }, "curve": "smooth" } }
]
```

Open **Mix & activity** to see local Auto DJ controls and manual command history.
The **Chat** tab shows the continuous DJ’s queue and streamed replies.
