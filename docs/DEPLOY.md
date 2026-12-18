# Server deployment

The `Dockerfile` builds the web UI and server into one container. <https://dj.sevi.sh> runs it on Coolify,
which rebuilds it on every push to `main`.

- **Port** 7878, health check `/api/health`.
- **Volume** `/data`: songs, stems, analysis, uploads and the separation model. Keep it across deployments.
- **Resources** no CPU or memory limits are set, so the container can use the whole server.

| Variable | |
| --- | --- |
| `DJ_PASSWORD` | Required. Changing it signs everyone out |
| `OPENROUTER_API_KEY` | Enables the AI DJ. Its hourly limit (`DJ_AGENT_REQUESTS_PER_HOUR`) is shared by all users |
| `RCLONE_CONFIG_GDRIVE_TYPE` | `drive`. Without it nothing is synced |
| `RCLONE_CONFIG_GDRIVE_SCOPE` | `drive.readonly` |
| `RCLONE_CONFIG_GDRIVE_SERVICE_ACCOUNT_CREDENTIALS` | JSON key of the service account, on one line |
| `DJ_DRIVE_SONGS` / `DJ_DRIVE_STEMS` | With a service account: `gdrive,root_folder_id=<folder id>:`. Default `gdrive:DJ-Library` / `gdrive:DJ-Stems` |
| `DJ_DRIVE_SYNC_MINUTES` | Default 10 |

## Users

Each signed-in browser has its own decks, mixer, chat and audio stream. Songs, uploads and stem jobs are shared.
Decks close 15 minutes after their last browser disconnects. A deployment restarts the server, which stops
running sets and empties the decks.

## Songs from Google Drive

`scripts/sync_drive.py` copies every song with complete stems (`stems.json` present) directly from Drive to the
volume. It only reads from Drive and never deletes songs on the server. Share `DJ-Library` and `DJ-Stems` as Viewer
with the service account's address.
