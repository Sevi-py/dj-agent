<img src="assets/icon.svg" width="64" height="64" alt="">

# DJ Agent

A two-deck virtual DJ setup with a real-time audio engine in Rust and a TanStack web UI.
Every control goes through one typed command API, so an AI agent can play the same decks
a human does. The agent itself is not built yet.

- **Engine** (`crates/dj-core`): key lock, 3-band kill EQ, filter, beat-synced echo, loops, hot cues,
  beat jump, tempo + phase sync, stems, parameter ramps and beat-accurate scheduled commands.
- **Analysis** (`crates/dj-core/src/analysis.rs`): BPM, beatgrid, downbeat, key/Camelot, energy, 3-band waveform.
- **Server** (`crates/dj-server`): library, analysis cache, HTTP + WebSocket API, stem jobs.
- **Stem separation** (`stems/`): vocals / drums / instrumental on a Google Colab GPU through the Colab CLI.
- **Web UI** (`apps/web`): React, TanStack Router + Query, Tailwind.

## Run

Needs Rust, [Bun](https://bun.sh) and, on Linux, the ALSA headers
(`alsa-lib-devel` on Fedora, `libasound2-dev` on Debian/Ubuntu).

```bash
cd apps/web && bun install && bun run build && cd ../..
cargo run --release -p dj-server
```

Open <http://localhost:7878>. Put music in `library/` (git-ignored) or drop files onto the library panel.

If audio crackles while the machine is busy, add `--features realtime` (on Linux this needs `dbus-devel` /
`libdbus-1-dev`).

For frontend work, keep the server running and use `bun run dev` in `apps/web` (port 5173).

### Stem separation

```bash
uv tool install google-colab-cli
colab sessions        # once, to sign in with your Google account
```

Then press **Separate** on a track. The first job of a session takes longer because it starts a GPU and
downloads the models. The GPU is released after 15 idle minutes and when the server stops.
See [docs/STEMS.md](docs/STEMS.md).

### Configuration

| Variable | Default | |
| --- | --- | --- |
| `DJ_HOST` / `DJ_PORT` | `127.0.0.1` / `7878` | Address to listen on. There is no login, so don't expose it publicly as is. |
| `DJ_LIBRARY_DIR` / `DJ_DATA_DIR` | `library` / `data` | Music folder; cache for analysis and stems |
| `DJ_ALLOWED_ORIGINS` | | Extra web origins that may control the engine, comma-separated |
| `DJ_COLAB_GPU` | `T4` | More stem options in [docs/STEMS.md](docs/STEMS.md) |

Sound comes out of the machine running the server. The UI can be hosted elsewhere and pointed at it with
`VITE_API_URL`; a Tauri app would bundle both.

## Test

```bash
cargo test --release
cd apps/web && bun run build && bun run lint
```

`GRID=1 cargo run --release -p dj-core --example analyze -- library/*` prints the BPM of each track and how
many milliseconds each section is off the beatgrid.

## Docs

[API](docs/API.md) · [Adding the AI agent](docs/AGENT.md) · [Stems](docs/STEMS.md)
