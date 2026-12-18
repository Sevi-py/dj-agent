"""Offline smoke test for the full server, including audio uploads to a local test double.

Run after cargo build -p dj-server. Uses only synthetic music and a temporary library.
Requires Python 3 and ffmpeg. Never reads an API key from the environment.
"""

import base64
import contextlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]


def synthesize(root, seconds=105):
    library = root / "library"
    library.mkdir(exist_ok=True)
    for i, (title, freq, bpm) in enumerate([("Orbit", 220, 120), ("Neon", 330, 122), ("Tides", 440, 118)]):
        # Four on the floor, offbeat plucks and an eight-bar change in bass.
        beat = f"(t*{bpm}/60)"
        kick = f"0.6*sin(2*PI*60*t)*exp(-14*mod({beat},1))"
        pluck = f"0.22*sin(2*PI*{freq}*t)*exp(-6*mod({beat}+0.5,1))"
        bass = f"0.18*sin(2*PI*{freq/4}*t)*lt(mod({beat},32),24)"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i",
                        f"aevalsrc='{kick}+{pluck}+{bass}':s=24000:d={seconds}",
                        "-metadata", f"artist=Artist {i}", "-metadata", "genre=House",
                        "-metadata", f"title={title}", str(library / (title + ".flac"))], check=True)


def api(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(url + "/api/" + path, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=4) as response:
        return json.load(response)


def wait(check, timeout=15):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        result = check()
        if result:
            return result
        time.sleep(0.08)
    raise AssertionError(f"Timed out. Agent state {api('agent')}")


@contextlib.contextmanager
def server(root, env):
    global url
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    # Headless engine, including on a workstation with a sound card.
    child_env = dict(env, DJ_PORT=str(port), DJ_HOST="127.0.0.1", DJ_ROOT=str(root),
                     DJ_DATA_DIR=str(root / "data"), DJ_LIBRARY_DIR=str(root / "library"),
                     ALSA_CONFIG_PATH="/dev/null", RUST_LOG="error")
    process = subprocess.Popen([ROOT / "target/debug/dj-server"], env=child_env)
    try:
        for _ in range(100):
            assert process.poll() is None
            try:
                if api("health")["ok"]:
                    break
            except OSError:
                time.sleep(0.05)
        wait(lambda: len([t for t in api("tracks") if t["analyzed"]]) == 3)
        yield
    finally:
        process.terminate()
        process.wait(timeout=10)


def design(context):
    source, target = context["outgoing_deck"], context["incoming_deck"]
    moves = []

    def move(at, kind, **args):
        moves.append({"at": at, "command": {"type": kind, **args}})

    if source == "a":
        move(0, "set_loop", deck=source, beats=1)
        move(2, "resize_loop", deck=source, factor=0.5)
        move(4, "exit_loop", deck=source)
    else:
        move(0, "set_echo", deck=source, beats=0.5)
        move(1, "set_param", param={"kind": "echo_wet", "deck": source}, value=0.4)
    move(0, "set_param", param={"kind": "eq_low", "deck": target}, value=-24)
    move(0, "ramp", param={"kind": "volume", "deck": target}, to=1,
         duration={"unit": "beats", "value": 4})
    move(4, "reset_channel", deck=target)
    move(4, "ramp", param={"kind": "volume", "deck": source}, to=0,
         duration={"unit": "beats", "value": 2})
    return {"idea": "Loop roll" if source == "a" else "Echo throw",
            "plan": {"start_beat": context["earliest_start_beat"] + 4, "cue_seconds": 0.1, "length_beats": 6,
                     "moves": sorted(moves, key=lambda x: x["at"])}}


class Router(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def choose(self, payload):
        assert payload["stream"] and payload["model"] == "openai/gpt-6.3-astra"
        assert payload["reasoning"]["effort"] == "medium"
        tools = {t["function"]["name"] for t in payload["tools"]}
        messages = payload["messages"]
        if "submit_transition" in tools:
            assert tools == {"submit_transition", "preview_alignment", "check_timing"}
            task = json.loads(messages[1]["content"])
            assert "shortlist" not in task and "seconds_left" in task["now"]["decks"]["a"]
            assert task["earliest_start_beat"] >= (88 if task["playing_now"] else 32)
            assert task["timing"]["new_plan_lead_seconds"] >= 45
            assert task["window"]["matched"] and task["mode"] == "transition"
            clips = [p["input_audio"] for p in messages[-1]["content"] if p["type"] == "input_audio"]
            assert len(clips) == (2 if task["playing_now"] else 3)
            for clip in clips:
                assert clip["format"] == "mp3" and len(base64.b64decode(clip["data"], validate=True)) > 300000
            self.server.plans.append(task["incoming"]["title"])
            return "submit_transition", design(task)

        assert all(isinstance(m["content"], (str, type(None))) for m in messages)
        current = json.loads(messages[-1]["content"])
        assert "error" not in current, current.get("error")
        now = current["now"]
        if not any(d["playing"] for d in now["decks"].values()):
            assert "start_set" in tools and current["reply_to_user"]
            assert any(m["content"] == "make a nice house set and skip to 5 seconds before each transition" for m in messages)
            return "start_set", {"track_id": self.server.tracks["Orbit"]["id"], "volume": 0.85}
        if not now["skip_to_transition"]:
            assert "skip_to_transition" in tools
            return "skip_to_transition", {"seconds_before": 5, "repeat": True, "summary": "Preview every mix."}
        queue = now["transitions"]
        if queue and queue[0]["status"] == "proposed":
            self.server.approved.append(queue[0]["to"])
            return "approve_transition", {"id": queue[0]["id"]}
        if len(self.server.plans) < 2:
            title = ["Neon", "Tides"][len(self.server.plans)]
            return "plan_transition", {"track_id": self.server.tracks[title]["id"], "request": "Use a loop"}
        return "sleep", {"seconds": 180}

    def do_POST(self):
        try:
            name, args = self.choose(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for index, chunk in enumerate([json.dumps(args)[:5], json.dumps(args)[5:]]):
                call = {"index": 0, "function": {"arguments": chunk}}
                if not index:
                    call.update(id="call_" + name, type="function")
                    call["function"]["name"] = name
                choice = {"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls" if index else None}
                self.wfile.write(("data: " + json.dumps({"choices": [choice]}) + "\n\n").encode())
            self.wfile.write(b"data: [DONE]\n\n")
        except Exception as exc:
            self.server.problem = exc
            self.send_error(500)


def smoke():
    with tempfile.TemporaryDirectory() as folder, ThreadingHTTPServer(("127.0.0.1", 0), Router) as router:
        root = Path(folder)
        synthesize(root)
        router.plans, router.approved, router.problem = [], [], None
        threading.Thread(target=router.serve_forever, daemon=True).start()
        env = dict(os.environ, OPENROUTER_API_KEY="offline-test",
                   DJ_OPENROUTER_BASE_URL=f"http://127.0.0.1:{router.server_port}/api/v1",
                   DJ_AGENT_REQUESTS_PER_HOUR="16")
        with server(root, env):
            router.tracks = {t["title"]: t for t in api("tracks")}
            assert router.tracks["Orbit"]["genre"] == "House"
            assert all(d["track"] is None for d in api("state")["decks"])
            api("agent", {"message": "make a nice house set and skip to 5 seconds before each transition"})
            wait(lambda: api("state")["decks"][0]["playing"])
            opener = api("state")["decks"][0]
            assert opener["track"]["title"] == "Orbit" and abs(opener["volume"] - 0.85) < 0.001
            saw_loop = saw_two = False
            start = time.monotonic()
            while time.monotonic() - start < 42:
                if router.problem:
                    raise router.problem
                state = api("agent")
                assert not state["error"], state["error"]
                a, b = api("state")["decks"]
                if len(state["queue"]) == 2:
                    saw_two = True
                    assert b["track"]["title"] == "Neon"
                if a["loop_state"] and a["loop_state"]["active"] and b["playing"]:
                    saw_loop = True
                    assert abs(a["bpm"] - b["bpm"]) < 0.1
                if a["track"]["title"] == "Tides" and a["playing"] and not b["playing"]:
                    assert saw_loop and saw_two and router.plans == router.approved == ["Neon", "Tides"]
                    log = api("agent/activity")
                    designers = [e for e in log if e["kind"] == "specialist"]
                    assert len(designers) == 2 and all(e["brief"] == "Use a loop" for e in designers)
                    assert all(any(e["parent_id"] == d["id"] and e["name"] == "submit_transition"
                                   for e in log) for d in designers)
                    approvals = [e for e in log if e["name"] == "approve_transition"]
                    assert len(approvals) == 2 and all(e["output"]["skip"]["skipped"] for e in approvals)
                    assert all(e["output"]["starts_in_seconds"] == 5 for e in approvals)
                    assert "input_audio" not in json.dumps(log)
                    print("Passed startup, work log, lookahead, repeated 5s previews, beatmatched loop and two handoffs.")
                    break
                time.sleep(0.1)
            else:
                raise AssertionError((router.plans, router.approved, api("agent")))
        router.shutdown()


if __name__ == "__main__":
    smoke()
