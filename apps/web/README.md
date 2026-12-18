# DJ Agent – web UI

React 19 + Vite + TanStack Router/Query + Tailwind v4. A static SPA that talks to the Rust engine
over HTTP and the `/api/ws` WebSocket (see `docs/API.md`).

## Run

```sh
bun install
bun run dev        # http://localhost:5173, proxies /api (+ WebSocket) to http://127.0.0.1:7878
bun run dev:mock   # no backend needed; or open http://localhost:5173/?mock=1
bun run build      # type-check + production build into dist/
bun run lint
```

| Variable | Used | Meaning |
| --- | --- | --- |
| `VITE_API_URL` | build / dev | Engine base URL when the UI is hosted elsewhere or runs in Tauri, e.g. `http://127.0.0.1:7878`. The engine must then allow the UI's origin (CORS). Empty = same origin. |
| `VITE_MOCK` | build / dev | `1` = always use the in-browser mock engine. |
| `DJ_API_TARGET` | dev only | Address the Vite dev proxy forwards `/api` to. |

## Structure

- `src/lib/protocol.ts` – engine types (mirror of `crates/dj-core`)
- `src/lib/commands.ts` – `sendCommand(cmd, { source })`, the only way the UI controls the engine; an agent should call it with `source: 'agent'`
- `src/lib/connection.ts` / `store.ts` – WebSocket with reconnect, live engine state (zustand)
- `src/lib/agent.ts` – AI DJ chat: snapshots from the WebSocket, outgoing messages over `POST /api/agent`
- `src/lib/agent-work.ts` – the AI DJ's work log (tool calls, thinking notes, specialists): fetched from `GET /api/agent/activity` only while the log is open, refreshed when a snapshot's `activity_version` changes
- `src/lib/live.ts` / `frame.ts` – playhead interpolation and the shared animation loop
- `src/lib/mock/` – mock engine
- `src/components/{waveform,deck,mixer,library,agent,layout,controls,ui}`

Press `?` in the app for keyboard shortcuts.
