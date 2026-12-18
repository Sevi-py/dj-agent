<img src="assets/icon.svg" width="64" height="64" alt="">

# DJ Agent

A two-deck virtual DJ setup with a real-time audio engine in Rust and a TanStack web UI.
Every control goes through one typed command API, so an AI agent can play the same decks
a human does. Auto DJ plans and performs transitions locally in the audio engine.

- **Engine** (`crates/dj-core`): key lock, 3-band kill EQ, filter, beat-synced echo, loops, hot cues,
  beat jump, tempo + phase sync, stems, parameter ramps and beat-accurate scheduled commands.
- **Analysis** (`crates/dj-core/src/analysis.rs`): BPM, beatgrid, downbeat, key/Camelot, energy, 3-band waveform.
- **Server** (`crates/dj-server`): library, analysis cache, HTTP + WebSocket API, stem jobs.
- **Stem separation** (`stems/`): vocals, drums and instrumental separation on this machine or a Google Colab GPU.
- **Web UI** (`apps/web`): React, TanStack Router + Query, Tailwind.

## Run

Needs Rust, CMake (for the bundled audio encoder), [Bun](https://bun.sh) and, on Linux, the ALSA headers
(`alsa-lib-devel` on Fedora, `libasound2-dev` on Debian/Ubuntu).

```bash
cd apps/web && bun install && bun run build && cd ../..
cargo run --release -p dj-server
```

Open <http://localhost:7878>. Put music in `library/` (git-ignored) or drop files onto the library panel.

If audio crackles while the machine is busy, add `--features realtime` (on Linux this needs `dbus-devel` /
`libdbus-1-dev`).

For frontend work, keep the server running and use `bun run dev` in `apps/web` (port 5173).

### Auto DJ

Load a song on each deck, raise both channel faders and play one song. Open **Auto DJ**
and choose **Mix now** for the next bar or **At outro** to wait until near the end.
Leave the incoming deck at its initial position for automatic intro selection, or
move it to a preferred cue. Auto DJ snaps that position to the nearest beat.

The local planner uses tempo, Camelot key, audio energy and available stems to choose
a bass swap, filter sweep, vocal relay, echo drop, tempo blend, tempo bridge or beat trade.
For moderate tempo gaps, Tempo Blend starts both songs together on the same beat,
brings in the next instrumental and moves both decks to the incoming song’s native
tempo over up to 16 beats.
Beat Trade trades two-beat and one-beat phrases when keys fit, tempos match
within 3% and both tracks have comparable energy. On load it measures
the first sustained attack and the end of audible music relative to the song’s own
level. A tempo bridge shifts the outgoing tempo over eight beats, filters the lows
and carries an echo across the incoming attack. The new song runs at its native tempo. The panel shows the plan and
countdown. **Cancel mix** returns the incoming song to its previous position.
After a handoff, the new master keeps its matched tempo. Load another song on the
paused deck to set up the next transition.

### Stem separation

Press **Separate** on a track. When the Colab CLI is absent, the default setup runs
locally with `uv` and `ffmpeg`. The first run downloads the Python dependencies and
model. Songs remain on this machine.

For the optional cloud GPU setup, install and sign in before starting the server.

```bash
uv tool install google-colab-cli
colab sessions        # once, to sign in with your Google account
```

The first job of a cloud session takes longer because it starts a GPU and
downloads the models. The GPU is released after 15 idle minutes and when the server stops.
See [docs/STEMS.md](docs/STEMS.md).

### Configuration

| Variable | Default | |
| --- | --- | --- |
| `DJ_HOST` / `DJ_PORT` | `127.0.0.1` / `7878` | Address to listen on. There is no login, so don't expose it publicly as is. |
| `DJ_LIBRARY_DIR` / `DJ_DATA_DIR` | `library` / `data` | Music folder; cache for analysis and stems |
| `DJ_ALLOWED_ORIGINS` | | Extra web origins that may control the engine, comma-separated |
| `DJ_COLAB_GPU` | `T4` | More stem options in [docs/STEMS.md](docs/STEMS.md) |

Click **Listen here** to hear the live master mix in your browser. **Mute here** stops only that browser’s stream. The server also plays through its own output device, which you can mute independently. The UI can be hosted elsewhere and pointed at it with
`VITE_API_URL`; a Tauri app would bundle both.

## Test

```bash
cargo test --release
cd apps/web && bun run build && bun run lint
```

`GRID=1 cargo run --release -p dj-core --example analyze -- library/*` prints the BPM of each track and how
many milliseconds each section is off the beatgrid.

## Docs

[API](docs/API.md) · [Auto DJ and agent controls](docs/AGENT.md) · [Stems](docs/STEMS.md)
