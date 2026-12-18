# Engine API

The Rust server (`crates/dj-server`) listens on `http://127.0.0.1:7878` by default.
Types live in `crates/dj-core/src/protocol.rs` + `library.rs` and are mirrored in
`apps/web/src/lib/protocol.ts`.

With `DJ_PASSWORD` set, everything except `/api/health` needs the cookie from `POST /login` (form field
`password`) and answers 401 without it. Commands, state, audio and the AI DJ then belong to that cookie's
session. The library, stems and jobs are shared.

## HTTP

| Method | Path | Body / Result |
| --- | --- | --- |
| GET | `/api/health` | `{ ok: true }` |
| GET | `/api/agent` | Chat, queue, guest requests, call URL, status, enabled, configured and error |
| GET | `/api/agent/activity` | Recent public summaries and tool calls in chronological order. Child calls link to their specialist with `parent_id`. Agent snapshots expose `activity_version` and `activity_count` |
| POST | `/api/agent` | `{"message":"…"}` or `{"enabled":true}` → updated agent snapshot |
| POST | `/api/requests` | `{"track_id":"…","from"?:"…","note"?:"…"}` → `SongRequest` on the guest list |
| DELETE | `/api/requests/{id}` | Remove a guest request → updated agent snapshot |
| POST | `/api/line` | `{"url":"…"}` from the [phone line](CALLS.md), every few seconds while it is up |
| GET | `/api/state` | `EngineState` |
| POST | `/api/command` | `Command` → `CommandResult` |
| POST | `/api/commands` | `Command[]` → `CommandResult[]` (applied in order) |
| GET | `/api/schema` | JSON Schema of `Command` (ready to turn into LLM tool definitions) |
| GET | `/api/tracks` | `Track[]` |
| GET | `/api/tracks/{id}/waveform` | `Waveform` (100 points/s) |
| POST | `/api/tracks/upload` | multipart (`file` fields) → `Track[]` |
| POST | `/api/library/rescan` | → `Track[]` |
| POST | `/api/tracks/{id}/stems` | start stem separation on Colab → `Job` |
| GET | `/api/jobs` | `Job[]` |
| GET | `/api/stems/backend` | `StemBackendInfo` |
| POST | `/api/stems/stop` | stop the Colab GPU session; cancels running stem jobs |

## WebSocket `/api/ws`

Server → client (`ServerMessage`):

- `{ "type": "agent", "agent": AgentState }` on connect and changes, including streamed replies
- `{ "type": "state", "state": EngineState }` about 30× per second
- `{ "type": "library", "tracks": Track[] }` on connect and on change
- `{ "type": "jobs", "jobs": Job[] }` on connect and on change
- `{ "type": "log", "level", "message", "ts" }`
- `{ "type": "ack", "id", "result" }` for commands sent with an `id`

Client → server (`ClientMessage`):

- `{ "type": "command", "id"?: "abc", "command": Command }`

## Command examples

```jsonc
{ "type": "load", "deck": "a", "track_id": "..." }
{ "type": "toggle_play", "deck": "a" }
{ "type": "sync", "deck": "b" }
{ "type": "set_param", "param": { "kind": "eq_low", "deck": "a" }, "value": -40 }
{ "type": "ramp", "param": { "kind": "crossfader" }, "to": 1, "duration": { "unit": "beats", "value": 32 }, "curve": "smooth" }
{ "type": "schedule", "trigger": { "at": "next_beat_multiple", "deck": "a", "every": 16 },
  "command": { "type": "play", "deck": "b" }, "label": "drop B on the phrase" }
```

Requests from unknown web origins are rejected with 403. Localhost and Tauri are allowed; add others with
`DJ_ALLOWED_ORIGINS`.
