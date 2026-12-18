"""Split a track into three DJ stems: vocals, drums, inst.

Pass 1: vocals_mel_band_roformer.ckpt on the track      -> vocals + remainder
Pass 2: htdemucs_ft.yaml on the remainder               -> drums, bass, other, residual vocals
Mixdown: inst = bass + other + residual vocals

Command line:
    python separate.py --input X --out-dir Y [--format ogg|flac] [--model-dir Z]

Remote kernel: prepend `JOB = {"input": ..., "out_dir": ..., "format": ..., "model_dir": ...}`
to this file. When JOB is defined it is used instead of the command line.

Progress is printed as `STAGE <name> <fraction>` lines on stdout.
Keep this file ASCII and free of `from __future__` imports, so JOB can be prepended.
"""

import argparse
import gc
import importlib
import json
import os
import subprocess
import tempfile
import time
import types

PIPELINE_VERSION = 1
VOCAL_MODEL = "vocals_mel_band_roformer.ckpt"
DRUM_MODEL = "htdemucs_ft.yaml"
MODEL_RATE = 44100
DEFAULT_MODEL_DIR = "/content/djagent/models"

# audio-separator rescales each stem on its own when it peaks above full scale, which would break
# the balance between stems. Feeding it a quieter track (float WAVs all the way) avoids that; the
# gain is undone in the mixdown.
WORK_PEAK = 0.5
MAX_PEAK = 0.999

# The vocal model's own config uses non-overlapping windows; two windows per sample hide the seams.
VOCAL_OVERLAP = 2
DEMUCS_SHIFTS = 2
# Half precision where torch considers it safe: much faster on a GPU, no audible difference.
MIXED_PRECISION = True
# Compile the models: a few minutes of warm-up, then the same result up to twice as fast. Only worth
# it for many songs in a row, so batch.py turns it on.
COMPILE = False
DEMUCS_BAG = 4

# MP4/AAC files carry encoder delay in an edit list. The DJ engine's decoder does not trim it, so
# ffmpeg must not either, or the stems would be 20-50 ms ahead of the original and its beatgrid.
MP4_EXTENSIONS = (".m4a", ".m4b", ".mp4", ".mov", ".alac")


def stage(name, fraction):
    print("STAGE %s %.3f" % (name, fraction), flush=True)


# ---------------------------------------------------------------- audio helpers


def to_stereo(audio):
    """(frames,) or (frames, n) -> (frames, 2): mono is doubled, extra channels are dropped."""
    import numpy as np

    audio = np.asarray(audio, dtype=np.float32)
    if audio.ndim == 1:
        audio = audio[:, None]
    if audio.shape[1] == 1:
        return np.repeat(audio, 2, axis=1)
    return audio[:, :2]


def fit_length(audio, frames):
    """Trim or zero-pad (frames, channels) audio at the end to exactly `frames`."""
    import numpy as np

    if len(audio) >= frames:
        return audio[:frames]
    return np.pad(audio, ((0, frames - len(audio)), (0, 0)))


def sum_stems(parts, frames):
    """Sample-aligned sum of several (n, 2) arrays, each fitted to `frames` first."""
    import numpy as np

    out = np.zeros((frames, 2), dtype=np.float32)
    for part in parts:
        part = part[:frames]
        out[: len(part)] += part
    return out


def peak(audio):
    import numpy as np

    return float(np.abs(audio).max()) if audio.size else 0.0


def safe_gain(stems, limit=MAX_PEAK):
    """One gain for all stems that keeps the loudest below `limit` and their balance intact."""
    top = max(peak(s) for s in stems.values())
    return limit / top if top > limit else 1.0


def resample(audio, src_rate, dst_rate):
    if src_rate == dst_rate:
        return audio
    import soxr

    return soxr.resample(audio, src_rate, dst_rate, quality="VHQ")


def run_ffmpeg(args, data=None):
    proc = subprocess.run(
        ["ffmpeg", "-hide_banner", "-v", "error", "-nostdin", "-y"] + args, input=data,
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    if proc.returncode != 0:
        lines = proc.stderr.decode("utf-8", "replace").strip().splitlines()
        raise RuntimeError("ffmpeg failed: " + (lines[-1] if lines else "exit %d" % proc.returncode))


def decode(path, work_dir):
    """Decode any audio file to float stereo at its own sample rate."""
    import soundfile as sf

    wav = os.path.join(work_dir, "decoded.wav")
    flags = []
    if os.path.splitext(path)[1].lower() in MP4_EXTENSIONS:
        flags = ["-ignore_editlist", "1", "-flags2", "+skip_manual"]
    run_ffmpeg(flags + ["-i", path, "-map", "0:a:0", "-c:a", "pcm_f32le", wav])
    audio, rate = sf.read(wav, dtype="float32", always_2d=True)
    os.remove(wav)
    if len(audio) == 0:
        raise RuntimeError("decoded no audio from " + os.path.basename(path))
    return to_stereo(audio), rate


def encode(audio, rate, path, fmt):
    if fmt == "flac":
        import soundfile as sf

        sf.write(path, audio, rate, format="FLAC", subtype="PCM_16")
    else:
        # ffmpeg rather than libsndfile, which can crash on long Vorbis writes.
        raw = ["-f", "f32le", "-ar", str(rate), "-ac", "2", "-i", "pipe:0"]
        run_ffmpeg(raw + ["-c:a", "libvorbis", "-q:a", "8", "-f", "ogg", path], audio.astype("<f4").tobytes())


# ---------------------------------------------------------------- separation


class Progress:
    """Turns tqdm loops inside audio-separator into STAGE lines between two fractions."""

    def __init__(self, name, start, end, loops=1):
        self.name, self.start, self.end, self.loops = name, start, end, loops
        self.loop = 0
        self.last = start

    def __call__(self, items, *args, **kwargs):
        total = max(len(items), 1)
        base = min(self.loop, self.loops - 1)
        self.loop += 1
        for i, item in enumerate(items):
            yield item
            done = (base + (i + 1) / total) / self.loops
            fraction = self.start + (self.end - self.start) * min(done, 1.0)
            if fraction >= self.last + 0.01:
                self.last = fraction
                stage(self.name, fraction)


def hook_progress(module_name, replacement):
    try:
        importlib.import_module(module_name).tqdm = replacement
    except Exception as exc:  # cosmetic only
        print("note: no detailed progress (%s)" % exc, flush=True)


def free_gpu():
    gc.collect()
    try:
        import torch

        if torch.cuda.is_available():
            torch.cuda.empty_cache()
    except ImportError:
        pass


# Loaded models by name. Looked up in globals() so they survive this file being run again in the
# same Colab kernel, which is how every further track of a session is processed.
LOADED = globals().get("LOADED", {})


def compile_demucs(model_instance):
    """audio-separator compiles its roformers itself, but not Demucs."""
    model_instance._ensure_model_loaded()
    for model in model_instance.demucs_model_instance.models:
        blocks = [model.encoder, model.tencoder, model.decoder, model.tdecoder]
        blocks += [model.crosstransformer.layers, model.crosstransformer.layers_t]
        for block in blocks:
            for layer in block:
                layer.compile()


def load_separator(model, model_dir, params):
    import logging

    from audio_separator.separator import Separator

    key = json.dumps([model, model_dir, MIXED_PRECISION, COMPILE, params], sort_keys=True)
    if key not in LOADED:
        if COMPILE and model == VOCAL_MODEL:
            params = dict(params, use_torch_compile=True)
        separator = Separator(
            log_level=logging.WARNING, model_file_dir=model_dir, output_dir=model_dir, output_format="WAV",
            normalization_threshold=1.0, amplification_threshold=0.0, sample_rate=MODEL_RATE,
            use_soundfile=True, use_autocast=MIXED_PRECISION, **params
        )
        separator.load_model(model_filename=model)
        if COMPILE and model == DRUM_MODEL:
            compile_demucs(separator.model_instance)
        LOADED[key] = separator
    return LOADED[key]


def run_model(model, wav, work_dir, model_dir, names, on_loaded, **params):
    """Run one audio-separator model and return {output name: path}."""
    try:
        separator = load_separator(model, model_dir, params)
        separator.output_dir = separator.model_instance.output_dir = work_dir
        on_loaded()
        separator.separate(wav, custom_output_names=names)
    except SystemExit as exc:  # audio-separator exits the process on a broken checkpoint
        raise RuntimeError("%s could not be loaded (see the log above)" % model) from exc
    except Exception:
        LOADED.clear()  # do not reuse a model that just failed, e.g. out of memory
        raise
    finally:
        free_gpu()
    paths = {name: os.path.join(work_dir, name + ".wav") for name in set(names.values())}
    missing = sorted(name for name, path in paths.items() if not os.path.isfile(path))
    if missing:
        raise RuntimeError("%s did not produce: %s" % (model, ", ".join(missing)))
    return paths


def separate(input_path, out_dir, fmt="ogg", model_dir=DEFAULT_MODEL_DIR, require_gpu=False):
    if fmt not in ("ogg", "flac"):
        raise ValueError("format must be ogg or flac, not %r" % (fmt,))
    if not os.path.isfile(input_path):
        raise FileNotFoundError("input not found: " + input_path)
    started = time.time()
    importlib.invalidate_caches()  # the package may have been installed after this kernel started
    os.makedirs(out_dir, exist_ok=True)
    os.makedirs(model_dir, exist_ok=True)
    free_gpu()

    import soundfile as sf
    import torch

    if not torch.cuda.is_available():
        if require_gpu:
            raise RuntimeError("this Colab VM has no usable GPU")
        device = "cpu"
    else:
        device = torch.cuda.get_device_name(0)
        torch.backends.cuda.matmul.allow_tf32 = True
        torch.backends.cudnn.allow_tf32 = True
    print("device: " + device, flush=True)

    with tempfile.TemporaryDirectory(prefix=".work-", dir=out_dir) as work:
        stage("decode", 0.02)
        source, rate = decode(input_path, work)
        frames = len(source)
        top = peak(source)
        work_gain = WORK_PEAK / top if top > WORK_PEAK else 1.0
        mix = os.path.join(work, "mix.wav")
        sf.write(mix, resample(source * work_gain, rate, MODEL_RATE), MODEL_RATE, subtype="FLOAT")
        del source

        def load(name):
            path = os.path.join(work, name + ".wav")
            audio, got = sf.read(path, dtype="float32", always_2d=True)
            return fit_length(resample(to_stereo(audio), got, rate) / work_gain, frames)

        stage("load_vocal_model", 0.05)
        hook_progress(
            "audio_separator.separator.architectures.mdxc_separator", Progress("vocal_pass", 0.2, 0.55))
        pass1 = run_model(
            VOCAL_MODEL, mix, work, model_dir,
            {"Vocals": "roformer_vocals", "Instrumental": "roformer_remainder", "Other": "roformer_remainder"},
            lambda: stage("vocal_pass", 0.2),
            mdxc_params={
                "segment_size": 256, "override_model_segment_size": False, "batch_size": None,
                "overlap": VOCAL_OVERLAP, "pitch_shift": 0,
            },
        )

        stage("load_drum_model", 0.56)
        hook_progress(
            "audio_separator.separator.uvr_lib_v5.demucs.apply",
            types.SimpleNamespace(tqdm=Progress("drum_pass", 0.6, 0.9, DEMUCS_BAG * DEMUCS_SHIFTS)))
        run_model(
            DRUM_MODEL, pass1["roformer_remainder"], work, model_dir,
            {"Vocals": "demucs_vocals", "Drums": "demucs_drums", "Bass": "demucs_bass", "Other": "demucs_other"},
            lambda: stage("drum_pass", 0.6),
            demucs_params={
                "segment_size": "Default", "shifts": DEMUCS_SHIFTS, "overlap": 0.25, "segments_enabled": True,
            },
        )

        stage("mixdown", 0.92)
        stems = {
            "vocals": load("roformer_vocals"),
            "drums": load("demucs_drums"),
            "inst": sum_stems((load(n) for n in ("demucs_bass", "demucs_other", "demucs_vocals")), frames),
        }
        gain = safe_gain(stems)
        files = {}
        for name, audio in stems.items():
            audio = audio * gain
            path = os.path.join(out_dir, "%s.%s" % (name, fmt))
            encode(audio, rate, path, fmt)
            files[name] = {
                "file": os.path.basename(path),
                "bytes": os.path.getsize(path),
                "duration": len(audio) / rate,
                "peak": round(peak(audio), 4),
            }

    from importlib.metadata import version

    manifest = {
        "pipeline_version": PIPELINE_VERSION,
        "models": {"vocals": VOCAL_MODEL, "drums": DRUM_MODEL},
        "audio_separator": version("audio-separator"),
        "format": fmt,
        "sample_rate": rate,
        "frames": frames,
        "duration": frames / rate,
        "gain": gain,  # applied to all stems alike to avoid clipping; 1.0 = untouched
        "stems": files,
        "device": device,
        "mixed_precision": MIXED_PRECISION,
        "created_at": int(time.time()),
        "processing_seconds": round(time.time() - started, 1),
    }
    with open(os.path.join(out_dir, "stems.json"), "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
    stage("done", 1.0)
    return manifest


def main():
    job = globals().get("JOB")
    on_colab = job is not None
    if not on_colab:
        parser = argparse.ArgumentParser(description="Split a track into vocals, drums and inst stems.")
        parser.add_argument("--input", required=True)
        parser.add_argument("--out-dir", required=True)
        parser.add_argument("--format", choices=["ogg", "flac"], default="ogg")
        parser.add_argument("--model-dir", default=os.path.expanduser("~/.cache/djagent/models"))
        job = vars(parser.parse_args())
    separate(
        job["input"], job["out_dir"], job.get("format", "ogg"), job.get("model_dir", DEFAULT_MODEL_DIR),
        require_gpu=on_colab,
    )


if __name__ == "__main__":
    main()
