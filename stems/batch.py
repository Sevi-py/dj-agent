#!/usr/bin/env python3
"""Separate a whole library at once on one Colab GPU.

    python3 stems/batch.py --gpu L4 --workers 3 [--drive MyDrive/Music]

Takes every track of the running server that has no stems yet. Several songs share the GPU, models
stay loaded, and transfers run while it works. With --drive, songs that are also in that Google
Drive folder (same name and size) are read from there instead of being uploaded; connect Drive
first with `colab drivemount -s <session> /content/drive` and keep that session (--session). Finished stems go straight into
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
import unicodedata
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = "/content/djagent"
STEMS = ("vocals", "drums", "inst")

# Runs on the VM, once per --workers. Claims songs that have arrived completely.
WORKER = r'''
import json, os, shutil, sys, time, traceback
R = "/content/djagent/batch"
sys.path.insert(0, R)
import separate
separate.COMPILE = True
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

# Keeps songs that arrived and stems that were finished in an earlier run; resets the rest.
PREPARE = r'''
import glob, os, shutil, subprocess, sys
R = "/content/djagent/batch"
subprocess.run(["pkill", "-f", R + "/(worker|feeder|copier).py"])
for d in ("tmp", "claim", "failed", "log", "drive_failed"): shutil.rmtree(f"{R}/{d}", ignore_errors=True)
for d in ("in", "out", "tmp", "claim", "done", "failed", "log", "keep", "drive", "drive_failed", "../models"): os.makedirs(f"{R}/{d}", exist_ok=True)
for n in os.listdir(R + "/in"):
    if n.count(".") != 1: os.remove(f"{R}/in/{n}")
for n in os.listdir(R + "/done"):
    if os.path.exists(f"{R}/out/{n}/vocals.%s"): open(f"{R}/claim/{n}", "w").close()
    else: os.remove(f"{R}/done/{n}")
for n in os.listdir(R + "/out"):
    if not os.path.exists(f"{R}/done/{n}"): shutil.rmtree(f"{R}/out/{n}")
r = subprocess.run([sys.executable, "-c", "import audio_separator, onnxruntime, soundfile, soxr, torch; assert torch.cuda.is_available(), 'no GPU'"], capture_output=True, text=True)
print("READY" if r.returncode == 0 else "MISSING " + r.stderr.strip()[-300:])
print("cpus", os.cpu_count()); print(subprocess.run(["nvidia-smi", "-L"], capture_output=True, text=True).stdout)
'''

# Runs on the VM: copies songs from the mounted Drive to the local disk, a few at a time.
FEEDER = r'''
import concurrent.futures as cf, json, os, shutil, time
R = "/content/djagent/batch"
def copy(j):
    dest = f"{R}/in/{j['id']}.{j['ext']}"
    if os.path.exists(f"{R}/claim/{j['id']}") or (os.path.exists(dest) and os.path.getsize(dest) == j["size"]): return
    for attempt in range(4):
        try:
            shutil.copyfile(j["drive"], dest + ".part")
            if os.path.getsize(dest + ".part") == j["size"]: return os.rename(dest + ".part", dest)
            error = "incomplete copy"
        except OSError as e: error = str(e)
        time.sleep(3)
    for kind, text in (("claim", ""), ("failed", "Drive: " + error)):
        with open(f"{R}/{kind}/{j['id']}", "w") as f: f.write(text)
with cf.ThreadPoolExecutor(6) as pool:
    list(pool.map(copy, [j for j in json.load(open(R + "/jobs.json")) if j["drive"]]))
'''

# Runs on the VM: copies finished stems to the mounted Drive, stems.json last. Takes hard links as
# soon as a song is done, so cleaning up after the download does not depend on it.
COPIER = r'''
import json, os, shutil, time
R, DEST = "/content/djagent/batch", "/content/drive/" + %s
tries = {}
def mark(kind, name, text=""):
    with open(f"{R}/{kind}/{name}", "w") as f: f.write(text)
def copy(i):
    src, dest = f"{R}/keep/{i}", f"{DEST}/{i}"
    os.makedirs(dest, exist_ok=True)
    for n in sorted(os.listdir(src), key=lambda n: n == "stems.json"):
        size = os.path.getsize(f"{src}/{n}")
        if not os.path.exists(f"{dest}/{n}") or os.path.getsize(f"{dest}/{n}") != size:
            shutil.copyfile(f"{src}/{n}", f"{dest}/{n}")
        if os.path.getsize(f"{dest}/{n}") != size: raise OSError("incomplete copy of " + n)
while True:
    for i in os.listdir(R + "/done"):
        if os.path.exists(f"{R}/out/{i}") and not any(os.path.exists(f"{R}/{d}/{i}") for d in ("keep", "drive")):
            shutil.rmtree(f"{R}/tmp/keep-{i}", ignore_errors=True)
            try:
                shutil.copytree(f"{R}/out/{i}", f"{R}/tmp/keep-{i}", copy_function=os.link)
                os.rename(f"{R}/tmp/keep-{i}", f"{R}/keep/{i}")
            except (OSError, shutil.Error) as e: print(i, e, flush=True)
    waiting = [i for i in os.listdir(R + "/keep") if tries.get(i, (0, 0))[1] <= time.time()]
    for i in waiting[:1]:
        try:
            if not os.path.isdir("/content/drive/MyDrive"): raise OSError("Drive is not mounted")
            copy(i)
            mark("drive", i)
            shutil.rmtree(f"{R}/keep/{i}")
            if os.path.exists(f"{R}/drive_failed/{i}"): os.remove(f"{R}/drive_failed/{i}")
        except OSError as e:
            n = tries.get(i, (0, 0))[0] + 1
            tries[i] = (n, time.time() + min(20 * n, 120))
            print(i, "attempt", n, e, flush=True)
            if n >= 3: mark("drive_failed", i, str(e)[:300])
    if not waiting: time.sleep(1)
'''

# Pending Drive writes only survive the VM once this has finished.
FLUSH_DRIVE = r'''
from google.colab import drive
drive.flush_and_unmount()
print("FLUSHED")
'''

SIZES = r'''
import json, os
R = "/content/djagent/batch/out"
print("SIZES " + json.dumps({i: {n: os.path.getsize(f"{R}/{i}/{n}") for n in os.listdir(f"{R}/{i}")} for i in os.listdir(R)}))
'''

LIST_DRIVE = r'''
import json, os
d = "/content/drive/" + %s
print("DRIVE " + json.dumps({e.name: e.stat().st_size for e in os.scandir(d) if e.is_file()} if os.path.isdir(d) else None))
'''

JOIN = r'''
import glob, os
dest, size = %s, %d
parts = sorted(glob.glob(glob.escape(dest) + ".p*"))
with open(dest + ".part", "wb") as out:
    for p in parts: out.write(open(p, "rb").read())
assert os.path.getsize(dest + ".part") == size, "incomplete upload"
os.rename(dest + ".part", dest)
for p in parts: os.remove(p)
'''

START = r'''
import os, subprocess, sys, time
R = "/content/djagent/batch"
for name in %s:
    log = open(f"{R}/log/{name}.txt", "a")
    subprocess.Popen([sys.executable, f"{R}/{name}.py"], stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
    time.sleep(1)
'''

STATUS = r'''
import glob, json, os, shutil, subprocess
R = "/content/djagent/batch"
for i in %s: shutil.rmtree(f"{R}/out/{i}", ignore_errors=True)
smi = subprocess.run(["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout.strip()
read = lambda d: {n: open(f"{R}/{d}/{n}").read() for n in os.listdir(f"{R}/{d}")}
print("STATUS " + json.dumps({
    "drive": os.listdir(R + "/drive"), "drive_failed": read("drive_failed"),
    "done": os.listdir(R + "/done"), "failed": read("failed"),
    "arrived": len({*os.listdir(R + "/claim"), *(n.split(".")[0] for n in os.listdir(R + "/in") if n.count(".") == 1)}), "gpu": smi, "load": os.getloadavg()[0],
    "workers": int(subprocess.run(["pgrep", "-fc", R + "/worker.py"], capture_output=True, text=True).stdout or 0)}))
'''


class Colab:
    def __init__(self, binary, session):
        self.binary, self.session = binary, session
        self.kernel = threading.Lock()  # two `exec` at once on one session cut each other off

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
            with self.kernel:
                return self.run("exec", "--timeout", str(timeout), "-f", f.name, timeout=timeout + 15, attempts=attempts)

    def put(self, code, remote):
        with tempfile.NamedTemporaryFile("w") as f:
            f.write(code)
            f.flush()
            self.run("upload", f.name, remote, attempts=3)

    def put_song(self, path, remote):
        """In small parts: one request with a whole song times out on a slow uplink."""
        size, step = os.path.getsize(path), 256 * 1024

        def part(i):
            with open(path, "rb") as song, tempfile.NamedTemporaryFile() as f:
                song.seek(i * step)
                f.write(song.read(step))
                f.flush()
                self.run("upload", f.name, f"{remote}.p{i:05}", timeout=120, attempts=4)

        with cf.ThreadPoolExecutor(6) as pool:
            list(pool.map(part, range(-(-size // step))))
        self.python(JOIN % (json.dumps(remote), size), timeout=60, attempts=3)


def parse(out, word):
    return json.loads(next(l for l in out.splitlines() if l.startswith(word + " "))[len(word) + 1:])


def finish_drive(colab, songs, flush, say, patience=1800):
    """Wait for the copies to Drive and return the songs that did not get there."""
    deadline = time.time() + patience
    while True:
        s = parse(colab.python(STATUS % "[]", timeout=40, attempts=4), "STATUS")
        left = songs - set(s["drive"])
        if not left or time.time() > deadline:
            break
        say(f"waiting for {len(left)} songs to reach Drive")
        time.sleep(10)
    if flush:
        say("finishing the Drive writes")
        if "FLUSHED" not in colab.python(FLUSH_DRIVE, timeout=1800):
            say("Drive did not confirm that all writes are finished")
    return {track_id: s["drive_failed"].get(track_id, "not copied in time") for track_id in left}


def not_in_remote(colab, remote):
    """Songs still on the VM whose files are not all in Drive with the right size."""
    sizes = parse(colab.python(SIZES, timeout=60, attempts=4), "SIZES")
    out = subprocess.run(["rclone", "lsjson", "-R", "--files-only", remote], capture_output=True, text=True, timeout=600)
    there = {f["Path"]: f["Size"] for f in json.loads(out.stdout)} if out.returncode == 0 else {}
    return {i for i, files in sizes.items() if any(there.get(f"{i}/{n}") != size for n, size in files.items())}


def has_stems(stems_dir, track_id):
    return any(all(os.path.exists(f"{stems_dir}/{track_id}/{s}.{ext}") for s in STEMS) for ext in ("ogg", "flac"))


def from_vm(colab, job, tmp):
    for name in ("stems.json", *(f"{s}.{job['format']}" for s in STEMS)):
        colab.run("download", f"{ROOT}/batch/out/{job['id']}/{name}", f"{tmp}/{name}", attempts=3)


def from_remote(remote, job, tmp):
    proc = subprocess.run(["rclone", "copy", f"{remote}/{job['id']}", tmp], capture_output=True, text=True)
    if proc.returncode:
        raise RuntimeError("rclone: " + (proc.stderr.strip().splitlines() or ["failed"])[-1][:300])


def fetch(get, source, stems_dir, job, tries=1):
    """Download to a hidden directory, check sizes, then move into place."""
    tmp, dest = f"{stems_dir}/.tmp-{get.__name__}-{job['id']}", f"{stems_dir}/{job['id']}"
    names = [f"{s}.{job['format']}" for s in STEMS]
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp)
    try:
        for attempt in range(tries):
            try:
                get(source, job, tmp)
                with open(f"{tmp}/stems.json") as f:
                    manifest = json.load(f)
                for stem, name in zip(STEMS, names):
                    if os.path.getsize(f"{tmp}/{name}") != manifest["stems"][stem]["bytes"]:
                        raise RuntimeError(f"incomplete download of {name}")
                break
            except (OSError, ValueError, RuntimeError):
                if attempt == tries - 1:
                    raise
                time.sleep(20)
        os.makedirs(dest, exist_ok=True)
        for name in [*names, "stems.json"]:
            os.replace(f"{tmp}/{name}", f"{dest}/{name}")
        return manifest
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def prepare(colab, args, jobs, say):
    """Set up the VM and return the songs that have to be uploaded."""
    info = colab.python(PREPARE % args.format)
    if "READY" not in info:
        say("installing audio-separator")
        colab.run("install", "-r", os.path.join(HERE, "requirements.txt"), timeout=900)
        info = colab.python(PREPARE % args.format)
        if "READY" not in info:
            raise RuntimeError("setup failed: " + info[-400:])
    say(" ".join(info.split()))
    with open(os.path.join(HERE, "separate.py")) as f:
        colab.put(f.read(), f"{ROOT}/batch/separate.py")
    colab.put(WORKER, f"{ROOT}/batch/worker.py")
    colab.put(FEEDER, f"{ROOT}/batch/feeder.py")
    if args.drive_stems:
        colab.put(COPIER % json.dumps(args.drive_stems.strip("/")), f"{ROOT}/batch/copier.py")
    on_drive = {}
    if args.drive:
        out = colab.python(LIST_DRIVE % json.dumps(args.drive))
        on_drive = parse(out, "DRIVE")
        if on_drive is None:
            raise RuntimeError(f"/content/drive/{args.drive} is not there, connect Drive first")
    # The same name can be stored with composed or decomposed accents.
    same = {(unicodedata.normalize("NFC", name), size): name for name, size in on_drive.items()}
    for j in jobs:
        name = same.get((unicodedata.normalize("NFC", os.path.basename(j["path"])), j["size"]))
        j["drive"] = f"/content/drive/{args.drive}/{name}" if name else None
    to_send = [j for j in jobs if not j["drive"]]
    say(f"{len(jobs) - len(to_send)} from Drive, {len(to_send)} to upload")
    keys = ("id", "ext", "size", "format", "drive")
    colab.put(json.dumps([{k: j[k] for k in keys} for j in jobs]), f"{ROOT}/batch/jobs.json")
    return to_send


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--server", default="http://localhost:7878")
    p.add_argument("--library", default=os.path.join(HERE, "../library"))
    p.add_argument("--stems-dir", default=os.path.join(HERE, "../data/stems"))
    p.add_argument("--session", default="djagent-batch")
    p.add_argument("--gpu", default="L4")
    p.add_argument("--workers", type=int, default=3, help="songs on the GPU at the same time")
    p.add_argument("--transfers", type=int, default=4, help="parallel downloads")
    p.add_argument("--drive", help="folder in the mounted Google Drive, e.g. MyDrive/Music")
    p.add_argument("--drive-stems", help="also copy finished stems to this folder in the mounted Google Drive, e.g. MyDrive/Stems")
    p.add_argument("--fetch-remote", help="rclone path of the --drive-stems folder, e.g. gdrive:Stems: fetch the stems from "
                   "there, so the GPU is released without waiting for this machine's downloads")
    p.add_argument("--attach", action="store_true", help="follow a batch that is still running on the VM")
    p.add_argument("--limit", type=int, default=0)
    p.add_argument("--only", help="track ids containing one of these texts, separated by commas")
    p.add_argument("--format", choices=["ogg", "flac"], default="ogg")
    p.add_argument("--colab", default=shutil.which("colab") or os.path.expanduser("~/.local/bin/colab"))
    p.add_argument("--keep", action="store_true", help="leave the VM running")
    args = p.parse_args()
    if args.fetch_remote and not args.drive_stems:
        p.error("--fetch-remote needs --drive-stems")

    with urllib.request.urlopen(args.server + "/api/tracks", timeout=20) as r:
        tracks = json.load(r)
    jobs = []
    for t in tracks:
        path = os.path.join(args.library, t["file_name"])
        if has_stems(args.stems_dir, t["id"]) or (args.only and not any(x in t["id"] for x in args.only.split(","))):
            continue
        if t.get("analysis_error"):
            print(f"skipping {t['file_name']}: not readable as audio")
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

    failed, released = {}, args.keep

    def release():
        nonlocal released
        if not released:
            say("releasing the GPU")
            colab.run("stop", timeout=120, attempts=3)
            released = True

    if not args.attach:
        try:
            colab.run("status", timeout=60)
        except RuntimeError:
            say(f"starting a {args.gpu}")
            colab.run("new", "--gpu", args.gpu, timeout=400)
    try:
        to_send = [] if args.attach else prepare(colab, args, jobs, say)
        by_id = {j["id"]: j for j in jobs}

        def upload(job):
            colab.put_song(job["path"], f"{ROOT}/batch/in/{job['id']}.{job['ext']}")

        with cf.ThreadPoolExecutor(1) as up, cf.ThreadPoolExecutor(args.transfers) as down:
            uploads = {up.submit(upload, j): j["id"] for j in to_send}
            running, downloads, stored, cleaned, saved = args.workers, {}, set(), set(), set()
            if not args.attach:
                # One worker first: it downloads the models, the others then find them cached.
                colab.python(START % (["feeder", "worker"] + ["copier"] * bool(args.drive_stems)))
                running = 1

            def collect():
                for f in [f for f in downloads if f.done()]:
                    track_id = downloads.pop(f)
                    if not f.exception():
                        stored.add(track_id)
                    elif track_id not in stored:
                        failed[track_id] = f"download: {f.exception()}"

            answered = time.time()
            while len(stored | saved | set(failed)) < len(jobs):
                time.sleep(5)
                for f in [f for f in uploads if f.done()]:
                    track_id = uploads.pop(f)
                    if f.exception():
                        failed[track_id] = f"upload: {f.exception()}"
                collect()
                clean = stored - cleaned
                try:
                    s = parse(colab.python(STATUS % json.dumps(sorted(clean)), timeout=40, attempts=2), "STATUS")
                except (RuntimeError, StopIteration) as err:
                    if time.time() - answered > 900:  # the VM works on without us, so be patient
                        raise
                    say(f"status check failed, trying again: {err}")
                    continue
                answered = time.time()
                cleaned |= clean
                if args.fetch_remote:
                    saved = set(s["drive"]) & set(by_id)
                for track_id in saved if args.fetch_remote else s["done"]:
                    if track_id in by_id and track_id not in stored | set(downloads.values()) | set(failed):
                        how = (from_remote, args.fetch_remote) if args.fetch_remote else (from_vm, colab)
                        # Drive needs a while until a copied song can be read elsewhere.
                        downloads[down.submit(fetch, *how, args.stems_dir, by_id[track_id], 90 if args.fetch_remote else 1)] = track_id
                for track_id, why in s["failed"].items():
                    if track_id in by_id:
                        failed.setdefault(track_id, why)
                if running < args.workers and (s["done"] or s["failed"]):
                    colab.python(START % (["worker"] * (args.workers - running)))
                    running = args.workers
                say(f"arrived {s['arrived']} | separated {len(set(s['done']) & set(by_id))} | "
                    + (f"on Drive {len(s['drive'])} (retrying {len(s['drive_failed'])}) | " if args.drive_stems else "")
                    + f"stored {len(stored)}/{len(jobs)} | failed {len(failed)} | workers {s['workers']} | "
                    f"GPU %/MB {s['gpu']} | load {s['load']:.1f}")
                if not s["workers"] and not uploads and not downloads and len(set(s["done"]) & set(by_id)) + len(failed) < len(jobs):
                    raise RuntimeError("the workers on the VM stopped early, see batch/log on the VM")
            if args.drive_stems:
                for track_id, why in finish_drive(colab, set(by_id) - set(failed), not args.keep, say).items():
                    print(f"NOT ON DRIVE {track_id}: {why}")
            if args.fetch_remote and not args.keep:
                for track_id in not_in_remote(colab, args.fetch_remote) & set(by_id) - stored:
                    say(f"{track_id} is not complete in Drive, downloading it from the VM")
                    fetch(from_vm, colab, args.stems_dir, by_id[track_id])
                    stored.add(track_id)
                release()
            while downloads:
                say(f"stored {len(stored)}/{len(jobs)} | fetching {len(downloads)}")
                cf.wait(downloads, timeout=30, return_when=cf.FIRST_COMPLETED)
                collect()
    finally:
        release()
    for track_id, why in failed.items():
        print(f"FAILED {track_id}: {why}")
    say(f"done: {len(jobs) - len(failed)} of {len(jobs)}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
