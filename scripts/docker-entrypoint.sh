#!/bin/sh
set -e
# On a server, running without a login would hand the decks and the API key to everyone.
: "${DJ_PASSWORD:?set DJ_PASSWORD}"
mkdir -p "$DJ_LIBRARY_DIR" "$DJ_DATA_DIR"
# The server takes over this process id, so the sync can tell it about new songs.
[ -z "$RCLONE_CONFIG_GDRIVE_TYPE" ] || python3 scripts/sync_drive.py $$ &
# Keep the optional call worker private. A failed voice connection must not stop music.
if [ -n "$MAZED_API_KEY" ] && [ -n "$LIVEKIT_URL" ] && [ -n "$LIVEKIT_API_KEY" ] && [ -n "$LIVEKIT_API_SECRET" ]; then
    (
        unset UV_EXTRA_INDEX_URL DJ_PASSWORD OPENROUTER_API_KEY RCLONE_CONFIG_GDRIVE_SERVICE_ACCOUNT_CREDENTIALS
        export DJ_CALL_HOSTED=1
        while true; do
            uv run calls/line.py || echo "Voice worker stopped, retrying in 10 seconds" >&2
            sleep 10
        done
    ) &
fi
exec dj-server
