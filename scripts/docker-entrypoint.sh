#!/bin/sh
set -e
# On a server, running without a login would hand the decks and the API key to everyone.
: "${DJ_PASSWORD:?set DJ_PASSWORD}"
mkdir -p "$DJ_LIBRARY_DIR" "$DJ_DATA_DIR"
# The server takes over this process id, so the sync can tell it about new songs.
[ -z "$RCLONE_CONFIG_GDRIVE_TOKEN" ] || python3 scripts/sync_drive.py $$ &
exec dj-server
