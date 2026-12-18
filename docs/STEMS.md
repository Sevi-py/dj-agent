# Stem separation

Each track can be split into three stems: `vocals`, `drums` and `inst` (everything else). When
`DJ_STEM_BACKEND` is unset and the Colab CLI is missing, the server runs `stems/local.py`
using `uv`, FFmpeg and the CPU. The first job downloads the dependencies and HTDemucs
model. This single-pass mode estimates drums and vocals, subtracts them from the
original to preserve the rest of the mix, and saves three aligned FLAC files.
Existing stems load directly from the data directory.

With the Colab CLI installed, the default runs on a Google Colab GPU.

## Optional cloud setup

```sh
uv tool install google-colab-cli
colab sessions        # prints a Google sign-in link, paste the code back
```

When `colab sessions` prints "No active sessions found", you are signed in. The login is stored in
the system keyring, so run the server as the same user in the same desktop session. On a new Google
account, open https://colab.research.google.com once and accept the terms.

## How it works

`crates/dj-server/src/stems.rs` runs one job at a time:

1. Reuse the Colab session `djagent-stems`, or start one with a T4 GPU.
2. Install `stems/requirements.txt` once per session.
3. Upload the track to `/content/djagent/in/`.
4. Run `stems/separate.py` in the session and follow its `STAGE <name> <fraction>` lines.
5. Download the stems and `stems.json`, check their sizes, then move them into place together.
6. Delete the track and stems on the VM. Models stay cached in `/content/djagent/models`.

If the session disappears during a job, the job is retried once on a new session.

`separate.py` makes two passes:

| Pass | Model | Input | Result |
| --- | --- | --- | --- |
| Vocals | `vocals_mel_band_roformer.ckpt` | track | vocals + remainder |
| Drums | `htdemucs_ft.yaml` | remainder | drums, bass, other, residual vocals |

`inst` is bass + other + residual vocals. The stems have the same sample rate, length and alignment
as the track when the DJ engine decodes it, so its beatgrid fits them. If a stem would clip, all
three are turned down by the same amount (`gain` in `stems.json`), which keeps their balance.

Separation always costs a little quality, so the deck plays the original file while all three stems
are at 100%. Turning any stem down blends over to the stems in 20 ms (up to about 60 ms while key lock
is stretching the track), and returning all of them to 100% blends back to the original. This happens in the engine, so it works the same for the UI, the API,
ramps and scheduled commands.

Results are in `<data>/stems/<track_id>/`: `vocals`, `drums` and `inst` as `.ogg` or `.flac`, plus
`stems.json` with the models, sample rate, durations and format.

## Cost: when the VM stops

A running VM uses Colab quota or compute units. The server stops it after 15 idle minutes. If the
server is killed first, the VM keeps running until the server starts again and its idle timer runs
out, or until you stop it:

```sh
colab sessions                    # what is running
colab stop -s djagent-stems       # stop it
```

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `DJ_STEM_BACKEND` | automatic | `colab` forces the remote backend.  `local` runs `separate.py` on this machine |
| `DJ_STEM_FORMAT` | `ogg` | `ogg` (Vorbis quality 8, small downloads) or `flac` (16-bit) |
| `DJ_COLAB_BIN` | `colab` | CLI path; `~/.local/bin/colab` is also tried |
| `DJ_COLAB_SESSION` | `djagent-stems` | Colab session name |
| `DJ_COLAB_GPU` | `T4` | `T4`, `L4`, `G4`, `A100` or `H100`, depending on your plan |
| `DJ_COLAB_IDLE_MINUTES` | `15` | Idle time before the VM is stopped |
| `DJ_STEM_PYTHON` | unset | Local backend: a Python that has the requirements installed. Unset uses `uv run` |

## Running it by hand

Needs `ffmpeg` and the requirements. Without an NVIDIA GPU it works but is very slow.

```sh
uv run --no-project --python 3.12 --with-requirements stems/requirements.txt \
  python stems/separate.py --input track.mp3 --out-dir out --format flac
```

## Troubleshooting

| Message | What to do |
| --- | --- |
| Google Colab is not signed in | Run `colab sessions` in a terminal. If it asks every time, the system keyring is locked or missing |
| Colab CLI not found | Install it as above or set `DJ_COLAB_BIN` |
| Allocation refused | Too many sessions or no quota left: `colab sessions`, stop one, or wait |
| Backend rejected accelerator | Your plan does not include that GPU: use `DJ_COLAB_GPU=T4` |
| Backend returned HTTP 502/503/504 | Accept the Colab terms in a browser, or try later when a GPU is free |
| Could not install audio-separator | The server log has the full output. `colab stop -s djagent-stems` gives you a fresh VM |
| CUDA out of memory | Stop the session and retry; for very long tracks use a larger GPU |
| Colab upload failed | Uploads go through one request; convert very large WAV/AIFF files to FLAC first |

The server log contains the CLI's full output for every failure. The CLI's own log is
`~/.config/colab-cli/colab.log`, and `colab log -s djagent-stems` shows what ran on the VM.
