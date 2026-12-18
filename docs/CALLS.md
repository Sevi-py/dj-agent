# Relay Radio

Open `/radio` on the engine. With a password, guests arriving at `/` land here too.
The private mixer stays at `/login` and signed-in sessions never broadcast to the station.
Hosted radio has its own decks and starts with its first listener. Without a password it
shares the local DJ decks. Start that set at the mixer.

Public routes serve the station, playable catalog and moderated board (`GET /radio/state`),
request intake (`POST /radio/request` with `text` and optional `track` ID) and listen-only
stereo audio (`/radio/audio` WebSocket). Dictation uses browser speech recognition where
available. No call credentials are needed for the hosted station.

Set `OPENROUTER_API_KEY` for moderation and mixing. DeepSeek Flash uses throughput routing
and accepts FP16, BF16, FP32 or unknown precision. It groups votes and suggests musical
order and bridges. The mixer supplies actual cue times. Requests and history live in
memory and reset on deployment. Intake is capped at 30 requests per minute and 48 open
votes per station. The moderator shares the DJ's hourly model budget.

## Optional two-way voice calls for local sets

Needs [uv](https://docs.astral.sh/uv/), `cloudflared` or `ngrok`, a [Percept-1](https://percept.mazed.ai) key and a
[LiveKit Cloud](https://cloud.livekit.io) project. Put the keys in `.env` in the repository root (git-ignored):

```bash
MAZED_API_KEY=mzd_...
LIVEKIT_URL=wss://your-project.livekit.cloud
LIVEKIT_API_KEY=API...
LIVEKIT_API_SECRET=...
```

With the engine running, start the line in a second terminal:

```bash
uv run calls/line.py
```

Click **Requests** in the top bar for the QR code. Open requests appear above the chat, where you can remove them.
The line can be stopped and restarted without touching the music, but a new tunnel means a new QR code.

## How it works

```
phone ── LiveKit room ── Percept-1 (hears and speaks)
              │
        calls/line.py ── /api/tracks, /api/requests ── engine ── AI DJ
```

`calls/line.py` serves a single guest page on its own port and opens a public tunnel to it, because
browsers only allow the microphone over HTTPS. **The engine itself is never exposed.**

The line only works with an engine without `DJ_PASSWORD`. A [hosted server](DEPLOY.md) has separate decks for every
browser, so a request wouldn't know whose set it belongs to.

It tries a Cloudflare quick tunnel first. Those come without any guarantee and some never go live, so after 45
seconds it falls back to ngrok. ngrok's free plan shows each guest a "Visit Site" page once. For an event, use an
address of your own with `DJ_CALL_URL`. That also keeps the QR code valid when the line restarts, for example with
`ngrok http 7879` in its own terminal and its address in `DJ_CALL_URL`.

Each call gets a separate room and temporary token. The voice host searches the library
and submits songs and creative ideas through the same station moderator as typed requests.
It has no deck controls. The QR page also offers the shared stream and text requests.

## Settings

| Variable | Default | |
| --- | --- | --- |
| `DJ_ENGINE_URL` | `http://127.0.0.1:$DJ_PORT` | Where the engine runs |
| `DJ_CALL_PORT` | 7879 | Local port of the guest page |
| `DJ_CALL_URL` | a quick tunnel | Your own HTTPS address for that port, for a QR code you can print |
| `DJ_CALL_TUNNEL` | both, in turn | `cloudflared` or `ngrok` to use only that one |
| `DJ_CALL_VOICE` | `derek` | Or `sophie` |
| `DJ_CALL_SECONDS` | 180 | Longest call |
| `DJ_CALL_SILENCE_SECONDS` | 25 | Hang up when the guest says nothing for this long |
| `DJ_CALL_MAX_ACTIVE` | 4 | Calls at the same time |
| `DJ_CALLS_PER_HOUR` | 60 | Anyone with the code can call, so this bounds the cost |

Percept-1 is in beta and only understands and speaks English.
