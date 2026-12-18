"""Single-pass local separation for machines without a configured remote session."""

import argparse
import json
import os
from pathlib import Path

import torch
from demucs.apply import apply_model
from demucs.pretrained import get_model

from separate import decode, encode, fit_length, resample, safe_gain, stage


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--input", required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--format", choices=["ogg", "flac"], default="flac")
    args = parser.parse_args()
    torch.set_num_threads(min(4, os.cpu_count() or 1))
    stage("decode", 0.02)
    source, rate = decode(args.input, args.out_dir)
    model = get_model("htdemucs").eval()
    samples = resample(source, rate, model.samplerate)
    mix = torch.from_numpy(samples.T.copy())
    reference = mix.mean(0)
    mean, scale = reference.mean(), reference.std().clamp_min(1e-6)
    stage("vocal_pass", 0.1)
    # Demucs processes overlapping chunks. Report each completed forward pass.
    network = model.models[0] if hasattr(model, "models") else model
    stride = max(1, int(0.75 * int(network.segment * model.samplerate)))
    chunks = (len(samples) + stride - 1) // stride
    completed = 0

    def report(*_):
        nonlocal completed
        completed += 1
        stage("vocal_pass", 0.1 + 0.78 * min(1, completed / chunks))

    network.register_forward_hook(report)
    with torch.inference_mode():
        result = apply_model(model, ((mix - mean) / scale)[None], shifts=0, overlap=0.25)[0]
    stage("mixdown", 0.9)
    parts = {}
    for name in ("vocals", "drums"):
        signal = (result[model.sources.index(name)] * scale + mean).numpy().T
        parts[name] = fit_length(resample(signal, model.samplerate, rate), len(source))
    # Preserve the full mix, including any residual the model didn't assign.
    parts["inst"] = source - parts["vocals"] - parts["drums"]
    gain = safe_gain(parts)
    for name, audio in parts.items():
        encode(audio * gain, rate, str(args.out_dir / f"{name}.{args.format}"), args.format)
    (args.out_dir / "stems.json").write_text(json.dumps({
        "model": "htdemucs", "gain": gain, "sample_rate": rate, "frames": len(source),
        "format": args.format,
    }))
    stage("done", 1.0)


if __name__ == "__main__":
    main()
