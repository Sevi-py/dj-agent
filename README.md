<p align="center">
  <img src="assets/icon.svg" width="88" height="88" alt="">
</p>
<h1 align="center">DJ Agent</h1>
<p align="center">
  A live radio station where the crowd helps a two-deck AI DJ decide what to play next.
</p>
<p align="center">
  <strong><a href="https://dj.sevi.sh/radio">Tune in to Relay Radio</a></strong> ·
  <a href="#run-the-decks-locally">Run the decks locally</a> ·
  <a href="#how-it-works">How it works</a>
</p>

## Try it with friends

Open [Relay Radio](https://dj.sevi.sh/radio) and press **Tune in**. Everyone hears the same live set. Pick a song from the library, type an idea, or use the mic in a supported browser.

> “Keep the drums going, but give us something we can sing along to.”

Watch the request board. Similar requests count together, and the DJ can work its way toward a change in tempo over several tracks. A song’s position is an estimate. The countdown appears once the decks have scheduled a transition.

**The station is public, including requests.** The hosted mixer is private. Here’s what you can run on your own machine.

![DJ Agent playing Levels on deck A with The Nights cued on deck B and a 16-beat vocal relay scheduled](assets/deck.png)

*In this mix, the DJ keeps the first vocal over the incoming groove for 16 beats before handing over the lead.*

## Run the decks locally

You’ll need [Rust](https://rustup.rs/), [CMake](https://cmake.org/download/), [Bun](https://bun.sh/) and two audio files of your own. Manual mixing and Auto DJ work without an API key.

<details>
<summary>Linux build dependencies</summary>

Install ALSA headers and the Opus development package. On Debian or Ubuntu, run `sudo apt install libasound2-dev libopus-dev`. On Fedora, run `sudo dnf install alsa-lib-devel opus-devel`.

</details>

```bash
git clone https://github.com/Sevi-py/dj-agent.git
cd dj-agent
(cd apps/web && bun install && bun run build)
cargo run --release -p dj-server
```

1. Open <http://localhost:7878> and drop two songs into the library. You can also put files in `library/` before starting the server.
2. Choose **Load A** for one song and **Load B** for the other. Raise both channel faders, leave the crossfader centered and press play on A.
3. Open **AI DJ → Mix & activity**. Choose **Mix now** for the next bar or **At outro** to wait. Leave B at the start to let Auto DJ choose its cue.
4. After the handoff, load a new track on A. You can keep mixing this way for a whole set.

By default, sound comes from the machine running the server. **Listen here** also streams the mix to your browser. If audio crackles under load, try `cargo run --release -p dj-server --features realtime`. On Linux this requires `dbus-devel` or `libdbus-1-dev`.

## How it works

- **The radio moderator** groups listener ideas and weighs votes, wait time and musical fit. It can suggest an intermediate track when a request would mean a big tempo jump.
- **The [resident DJ](prompts/main.md)** chooses what to play. A [transition designer](prompts/transition.md) listens to the recordings and proposes where to bring in the next song.
- **The [Rust engine](crates/dj-core)** checks the plan and performs it on its own beat clock. It controls tempo, loops, EQ, filters, echo and individual stems. The [web mixer](apps/web) shows the same decks and lets you take over.

## Let the AI DJ take over

Install FFmpeg with libmp3lame. Set `OPENROUTER_API_KEY` in the server environment and restart the server. This enables paid requests, including moderation on [/radio](http://localhost:7878/radio).

In **Chat**, ask for a set such as “Make a nice house set.” The DJ picks and plays
the opener. You can also start a track manually. **Continuous** starts on,
chooses songs and plans two transitions ahead, or three for a bigger idea such as a mashup. Send a message at any time to
steer the set. Moving a control interrupts planning. Disable Continuous for manual mixing.

Try “Mash up two tracks for most of a song, swapping the drums under the vocal”
or “Turn the next breakdown into a call and response between these tracks.”
The DJ can plan up to 1,024 beats of two-deck music, then carry on with the
incoming song. Chat shows both titles and the length of a planned mashup.

Ask “Skip to five seconds before each transition” to audition the set faster.
The DJ still plans each performance in full before jumping ahead. Open the work log
from the chat header to see the tools used, the DJ's brief and the specialist's proposal.

The [resident DJ](prompts/main.md) uses metadata and live deck state. A separate
[transition designer](prompts/transition.md) listens to the full recordings to choose
the idea and points. Only the designer sends music to OpenRouter, limited to the assigned
pair and any other playing track. AI planning currently supports songs up to ten minutes.
Review [tools and limits](docs/AGENT_TOOLS.md)
before enabling paid requests. Without a key, local mixing remains available.

### Run your own station

Without a password, [local radio](http://localhost:7878/radio) broadcasts your local decks. Start playback in the mixer. With `DJ_PASSWORD` set, the station has separate decks and starts when the first listener arrives. Sign in at [/login](http://localhost:7878/login) for a private mix.

Before deploying, review the [hosting guide](docs/DEPLOY.md) and [radio setup](docs/CALLS.md). Public listeners can submit requests that use your paid API quota.

### Call the DJ

Guests can scan a QR code and ask for a song by voice from their phone. Start the phone line with
`uv run calls/line.py` and click **Requests**. See [docs/CALLS.md](docs/CALLS.md) for the keys it needs.

### How Auto DJ picks a transition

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

## Configuration

| Variable | Default | |
| --- | --- | --- |
| `DJ_HOST` / `DJ_PORT` | `127.0.0.1` / `7878` | Address to listen on. Set `DJ_PASSWORD` before exposing it publicly. |
| `DJ_PASSWORD` | unset | Protects the mixer at `/login`. Each signed-in browser gets private decks and browser audio. The shared station at `/radio` stays public. |
| `DJ_LIBRARY_DIR` / `DJ_DATA_DIR` | `library` / `data` | Music folder; cache for analysis and stems |
| `DJ_ALLOWED_ORIGINS` | | Extra web origins that may control the engine, comma-separated |
| `OPENROUTER_API_KEY` | unset | Server only. Enables paid chat and continuous DJ requests |
| `DJ_AGENT_REQUESTS_PER_HOUR` | 80 | Process-wide rolling limit. Set 0 to block calls |
| `DJ_AGENT_MAX_OUTPUT_TOKENS` | 6000 | Per request, including reasoning |
| `DJ_AGENT_TIMEOUT_SECS` | 300 | Per request |
| `DJ_COLAB_GPU` | `T4` | More stem options in [docs/STEMS.md](docs/STEMS.md) |

Click **Listen here** to hear the live master mix in your browser. **Mute here** stops only that browser’s stream. The server also plays through its own output device, which you can mute independently. The UI can be hosted elsewhere and pointed at it with
`VITE_API_URL`; a Tauri app would bundle both.

## Development

For live UI updates, leave the server running and run `bun run dev` in `apps/web`. Open <http://localhost:5173>.

### Tests

```bash
cargo test --workspace -j 1
cargo build -j 1 -p dj-server
python3 scripts/test_dj_loop.py  # offline, synthetic songs, needs FFmpeg
cd apps/web && bun test && bun run build && bun run lint
```

`GRID=1 cargo run --release -p dj-core --example analyze -- library/*` prints the BPM of each track and how
many milliseconds each section is off the beatgrid.

## Docs

[Server deployment](docs/DEPLOY.md) · [API](docs/API.md) · [Auto DJ and agent controls](docs/AGENT.md) · [Call the DJ](docs/CALLS.md) · [Stems](docs/STEMS.md)
