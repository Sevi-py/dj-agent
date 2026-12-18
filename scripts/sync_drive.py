"""Copy separated songs from Google Drive into the library, then repeat every few minutes.

Takes every song whose stems are complete (`<stems folder>/<track_id>/stems.json` is written last)
and whose original is in the songs folder. Never deletes anything and only reads from Drive.

Needs rclone with a remote, by default `gdrive:`. Usage: sync_drive.py [pid to notify] [--once]
"""

import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time

SONGS = os.environ.get("DJ_DRIVE_SONGS", "gdrive:DJ-Library")
STEMS = os.environ.get("DJ_DRIVE_STEMS", "gdrive:DJ-Stems")
LIBRARY = Path(os.environ.get("DJ_LIBRARY_DIR", "library"))
DATA = Path(os.environ.get("DJ_DATA_DIR", "data"))
MINUTES = float(os.environ.get("DJ_DRIVE_SYNC_MINUTES", "10"))
NAMES = {"vocals", "drums", "inst"}


def track_id(name, size):
    """The same id as `track_id` in crates/dj-server/src/library.rs."""
    slug = re.sub("[^a-z0-9]+", "-", re.sub("[A-Z]", lambda m: m[0].lower(), Path(name).stem)).strip("-")
    h = 0xCBF29CE484222325
    for b in name.encode() + size.to_bytes(8, "little"):
        h = (h ^ b) * 0x100000001B3 % 2**64
    return f"{slug[:48]}-{h % 2**32:08x}"


def listing(remote):
    out = subprocess.run(["rclone", "lsjson", "-R", "--files-only", "--no-mimetype", "--no-modtime", remote],
                         check=True, capture_output=True, text=True).stdout
    return {f["Path"]: f["Size"] for f in json.loads(out)}


def copy(remote, target, paths):
    with tempfile.NamedTemporaryFile("w", suffix=".txt") as names:
        names.write("".join(f"{p}\n" for p in paths))
        names.flush()
        subprocess.run(["rclone", "copy", remote, str(target), "--files-from-raw", names.name, "--size-only",
                        "--transfers", "8", "--stats", "30s", "--stats-one-line", "-v"], check=True)


def sync():
    """Returns the number of new songs."""
    songs, stems = listing(SONGS), listing(STEMS)
    complete = {}
    for path in stems:
        folder, _, name = path.rpartition("/")
        complete.setdefault(folder, set()).add(name)
    complete = {d for d, names in complete.items()
                if "stems.json" in names and any({f"{n}.{ext}" for n in NAMES} <= names for ext in ("ogg", "flac"))}
    # The library is one flat folder, so songs in Drive subfolders can't be copied as they are.
    wanted = {p: i for p, s in songs.items() if "/" not in p and (i := track_id(p, s)) in complete}
    print(f"drive: {len(wanted)} songs with stems, {len(complete - set(wanted.values()))} stem sets without a song", flush=True)

    def missing(root, path, size):
        target = root / path
        return not target.exists() or target.stat().st_size != size

    ids = set(wanted.values())
    new_stems = [p for p, s in stems.items() if p.rpartition("/")[0] in ids and missing(DATA / "stems", p, s)]
    new_songs = [p for p in wanted if missing(LIBRARY, p, songs[p])]
    # Stems first, so a song never shows up without them.
    if new_stems:
        copy(STEMS, DATA / "stems", new_stems)
    if new_songs:
        copy(SONGS, LIBRARY, new_songs)
    return len(new_stems) + len(new_songs)


def main():
    args = sys.argv[1:]
    server = next((int(a) for a in args if a.isdigit()), None)
    while True:
        try:
            changed = sync()
            print(f"drive: {changed} new files", flush=True)
            if changed and server:
                os.kill(server, signal.SIGHUP)
        except subprocess.CalledProcessError as err:
            print(f"drive: sync failed, trying again later: {(err.stderr or str(err)).strip()[-500:]}", flush=True)
            if "--once" in args:
                sys.exit(1)
        if "--once" in args:
            return
        time.sleep(MINUTES * 60)


if __name__ == "__main__":
    main()
