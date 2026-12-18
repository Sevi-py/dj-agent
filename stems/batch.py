#!/usr/bin/env python3
"""Separate a whole library at once on one Colab GPU.

    python3 stems/batch.py --gpu L4 --workers 3

Takes every track of the running server that has no stems yet. Several songs share the GPU, models
stay loaded, and uploads and downloads run while it works. Finished stems go straight into
<data>/stems/, so it can be stopped and started again. The VM is released at the end unless --keep.
Standard library only; needs the `colab` CLI to be signed in.
"""

import argparse
import concurrent.futures as cf
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = "/content/djagent"
STEMS = ("vocals", "drums", "inst")

# Runs on the VM, once per --workers. Claims songs whose upload is complete.
WORKER = r'''
import json, os, shutil, sys, time, traceback
R = "/content/djagent/batch"
sys.path.insert(0, R)
import separate
def mark(kind, name, text=""):
    with open(f"{R}/{kind}/{name}", "x") as f: f.write(text)
while True:
    jobs = json.load(open(R + "/jobs.json"))
    left = [j for j in jobs if not os.path.exists(f"{R}/claim/{j['id']}")]
    if not left: break
    for j in left:
        src = f"{R}/in/{j['id']}.{j['ext']}"
        if not os.path.exists(src) or os.path.getsize(src) != j["size"]: continue
        try: mark("claim", j["id"])
        except FileExistsError: continue
        for attempt in (1, 2):
            tmp = f"{R}/tmp/{j['id']}"
            shutil.rmtree(tmp, ignore_errors=True)
            try:
                separate.separate(src, tmp, j["format"], "/content/djagent/models", require_gpu=True)
                os.rename(tmp, f"{R}/out/{j['id']}")
                mark("done", j["id"])
                break
            except Exception as e:
                traceback.print_exc()
                if attempt == 2: mark("failed", j["id"], f"{type(e).__name__}: {e}"[:300])
                else: time.sleep(5)
        os.remove(src)
        break
    else:
        time.sleep(0.5)
'''

PREPARE = r'''
import glob, os, shutil, subprocess, sys
R = "/content/djagent/batch"
subprocess.run(["pkill", "-f", R + "/worker.py"])
shutil.rmtree(R, ignore_errors=True)
for d in ("in", "out", "tmp", "claim", "done", "failed", "log", "../models"): os.makedirs(f"{R}/{d}", exist_ok=True)
r = subprocess.run([sys.executable, "-c", "import audio_separator, onnxruntime, soundfile, soxr, torch; assert torch.cuda.is_available(), 'no GPU'"], capture_output=True, text=True)
print("READY" if r.returncode == 0 else "MISSING " + r.stderr.strip()[-300:])
print("cpus", os.cpu_count()); print(subprocess.run(["nvidia-smi", "-L"], capture_output=True, text=True).stdout)
'''

START = r'''
import os, subprocess, sys, time
R = "/content/djagent/batch"
for i in range(%d):
    log = open(f"{R}/log/{i}.txt", "a")
    subprocess.Popen([sys.executable, R + "/worker.py"], stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
    time.sleep(1)
'''

STATUS = r'''
import glob, json, os, shutil, subprocess
R = "/content/djagent/batch"
for i in %s: shutil.rmtree(f"{R}/out/{i}", ignore_errors=True)
smi = subprocess.run(["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout.strip()
print("STATUS " + json.dumps({
    "done": os.listdir(R + "/done"), "failed": {n: open(f"{R}/failed/{n}").read() for n in os.listdir(R + "/failed")},
    "claimed": len(os.listdir(R + "/claim")), "gpu": smi, "load": os.getloadavg()[0],
    "workers": int(subprocess.run(["pgrep", "-fc", R + "/worker.py"], capture_output=True, text=True).stdout or 0)}))
'''


class Colab:
    def __init__(self, binary, session):
        self.binary, self.session = binary, session

    def run(self, verb, *args, timeout=600, attempts=1):
        for attempt in range(attempts):
            try:
                proc = subprocess.run([self.binary, verb, "-s", self.session, *args], stdin=subprocess.DEVNULL,
                                      capture_output=True, text=True, timeout=timeout)
                if proc.returncode == 0:
                    return proc.stdout
                error = ((proc.stderr.strip() or proc.stdout.strip()).splitlines() or ["no output"])[-1]
            except subprocess.TimeoutExpired:
                error = "timed out"
            time.sleep(2 * attempt)
        raise RuntimeError(f"colab {verb}: {error.split('token=')[0][:300]}")

    def python(self, code, timeout=180, attempts=1):
        with tempfile.NamedTemporaryFile("w", suffix=".py") as f:
            f.write(code)
            f.flush()
            return self.run("exec", "--timeout", str(timeout), "-f", f.name, timeout=timeout + 60, attempts=attempts)

    def put(self, code, remote):
        with tempfile.NamedTemporaryFile("w") as f:
            f.write(code)
            f.flush()
            self.run("upload", f.name, remote, attempts=3)


def has_stems(stems_dir, track_id):
    return any(all(os.path.exists(f"{stems_dir}/{track_id}/{s}.{ext}") for s in STEMS) for ext in ("ogg", "flac"))


def fetch(colab, stems_dir, job):
    """Download to a hidden directory, check sizes, then move into place."""
    tmp, dest = f"{stems_dir}/.tmp-{job['id']}", f"{stems_dir}/{job['id']}"
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    try:
        remote = f"{ROOT}/batch/out/{job['id']}"
        colab.run("download", f"{remote}/stems.json", f"{tmp}/stems.json", attempts=3)
        with open(f"{tmp}/stems.json") as f:
            manifest = json.load(f)
        names = [f"{s}.{job['format']}" for s in STEMS]
        for stem, name in zip(STEMS, names):
            colab.run("download", f"{remote}/{name}", f"{tmp}/{name}", attempts=3)
            if os.path.getsize(f"{tmp}/{name}") != manifest["stems"][stem]["bytes"]:
                raise RuntimeError(f"incomplete download of {name}")
        os.makedirs(dest, exist_ok=True)
        for name in [*names, "stems.json"]:
            os.replace(f"{tmp}/{name}", f"{dest}/{name}")
        return manifest
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--server", default="http://localhost:7878")
    p.add_argument("--library", default=os.path.join(HERE, "../library"))
    p.add_argument("--stems-dir", default=os.path.join(HERE, "../data/stems"))
    p.add_argument("--session", default="djagent-batch")
    p.add_argument("--gpu", default="L4")
    p.add_argument("--workers", type=int, default=3, help="songs on the GPU at the same time")
    p.add_argument("--transfers", type=int, default=4, help="parallel uploads, and parallel downloads")
    p.add_argument("--limit", type=int, default=0)
    p.add_argument("--only", help="track ids containing this text")
    p.add_argument("--format", choices=["ogg", "flac"], default="ogg")
    p.add_argument("--colab", default=shutil.which("colab") or os.path.expanduser("~/.local/bin/colab"))
    p.add_argument("--keep", action="store_true", help="leave the VM running")
    args = p.parse_args()

    with urllib.request.urlopen(args.server + "/api/tracks", timeout=20) as r:
        tracks = json.load(r)
    jobs = []
    for t in tracks:
        path = os.path.join(args.library, t["file_name"])
        if has_stems(args.stems_dir, t["id"]) or (args.only and args.only not in t["id"]):
            continue
        jobs.append({"id": t["id"], "path": path, "ext": path.rsplit(".", 1)[-1].lower(),
                     "size": os.path.getsize(path), "format": args.format, "seconds": t["duration"]})
    jobs = jobs[: args.limit or None]
    if not jobs:
        return print("Every track has stems.")
    colab = Colab(args.colab, args.session)
    started = time.time()
    say = lambda text: print(f"[{time.time() - started:6.0f}s] {text}", flush=True)
    say(f"{len(jobs)} tracks to separate")

    try:
        colab.run("status", timeout=60)
    except RuntimeError:
        say(f"starting a {args.gpu}")
        colab.run("new", "--gpu", args.gpu, timeout=400)
    failed = {}
    try:
        info = colab.python(PREPARE)
        if "READY" not in info:
            say("installing audio-separator")
            colab.run("install", "-r", os.path.join(HERE, "requirements.txt"), timeout=900)
            info = colab.python(PREPARE)
            if "READY" not in info:
                raise RuntimeError("setup failed: " + info[-400:])
        say(" ".join(info.split()))
        with open(os.path.join(HERE, "separate.py")) as f:
            colab.put(f.read(), f"{ROOT}/batch/separate.py")
        colab.put(WORKER, f"{ROOT}/batch/worker.py")
        colab.put(json.dumps([{k: j[k] for k in ("id", "ext", "size", "format")} for j in jobs]), f"{ROOT}/batch/jobs.json")

        by_id = {j["id"]: j for j in jobs}
        sent, lock = [0, 0.0], threading.Lock()

        def upload(job):
            colab.run("upload", job["path"], f"{ROOT}/batch/in/{job['id']}.{job['ext']}", timeout=1800, attempts=3)
            with lock:
                sent[0] += 1
                sent[1] += job["size"]

        with cf.ThreadPoolExecutor(args.transfers) as up, cf.ThreadPoolExecutor(args.transfers) as down:
            uploads = {up.submit(upload, j): j["id"] for j in jobs}
            # One worker first: it downloads the models, the others then find them cached.
            colab.python(START % 1)
            running, downloads, stored, cleaned = 1, {}, set(), set()
            while len(stored) + len(failed) < len(jobs):
                time.sleep(5)
                for f in [f for f in uploads if f.done()]:
                    track_id = uploads.pop(f)
                    if f.exception():
                        failed[track_id] = f"upload: {f.exception()}"
                for f in [f for f in downloads if f.done()]:
                    track_id = downloads.pop(f)
                    if f.exception():
                        failed[track_id] = f"download: {f.exception()}"
                    else:
                        stored.add(track_id)
                try:
                    out = colab.python(STATUS % json.dumps(sorted(stored - cleaned)), attempts=4)
                except RuntimeError as err:
                    if not any(f.running() for f in (*uploads, *downloads)):
                        raise
                    say(f"status check failed, trying again: {err}")
                    continue
                cleaned |= stored
                s = json.loads(next(l for l in out.splitlines() if l.startswith("STATUS "))[7:])
                for track_id in s["done"]:
                    if track_id in by_id and track_id not in stored | set(downloads.values()) | set(failed):
                        downloads[down.submit(fetch, colab, args.stems_dir, by_id[track_id])] = track_id
                for track_id, why in s["failed"].items():
                    failed.setdefault(track_id, why)
                if running < args.workers and (s["done"] or s["failed"]):
                    colab.python(START % (args.workers - running))
                    running = args.workers
                say(f"sent {sent[0]} ({sent[1] / 1e6 / (time.time() - started):.1f} MB/s) | separated {len(s['done'])} | "
                    f"stored {len(stored)}/{len(jobs)} | failed {len(failed)} | workers {s['workers']} | "
                    f"GPU %/MB {s['gpu']} | load {s['load']:.1f}")
                if not s["workers"] and not uploads and not downloads and len(s["done"]) + len(failed) < len(jobs):
                    raise RuntimeError("the workers on the VM stopped early, see batch/log on the VM")
    finally:
        if not args.keep:
            say("releasing the GPU")
            colab.run("stop", timeout=120, attempts=3)
    for track_id, why in failed.items():
        print(f"FAILED {track_id}: {why}")
    say(f"done: {len(jobs) - len(failed)} of {len(jobs)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
