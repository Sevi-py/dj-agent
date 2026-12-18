# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "livekit-agents>=1.9,<2",
#   "livekit-plugins-mazed @ https://percept.mazed.ai/downloads/livekit_plugins_mazed-0.1.0-py3-none-any.whl",
#   "python-dotenv",
# ]
# ///
"""The DJ's phone line: guests scan a QR code, call from their browser and ask for a song.

    uv run calls/line.py

Serves one small page for guests, separate from the engine, which has no login. A Cloudflare or
ngrok tunnel makes it reachable from any phone, because browsers only allow the microphone over
HTTPS. Each call is its own LiveKit room with Mazed's Percept-1 as the voice. See docs/CALLS.md.
"""

import asyncio
import contextlib
import difflib
import logging
import os
import random
import re
import shutil
import signal
import sys
import time
import unicodedata
import uuid
from collections import deque
from datetime import timedelta
from pathlib import Path

import aiohttp
from aiohttp import web
from dotenv import load_dotenv
from livekit import api
from livekit.agents import Agent, AgentServer, AgentSession, JobContext, JobExecutorType, ToolError, function_tool
from livekit.agents.voice.room_io import RoomOptions
from livekit.plugins import mazed

ROOT = Path(__file__).resolve().parent.parent
load_dotenv(ROOT / ".env")

log = logging.getLogger("dj-line")

ENGINE = os.environ.get("DJ_ENGINE_URL", f"http://127.0.0.1:{os.environ.get('DJ_PORT', '7878')}").rstrip("/")
HOSTED = os.environ.get("DJ_CALL_HOSTED") == "1"
PORT = 7879 if HOSTED else int(os.environ.get("DJ_CALL_PORT", "7879"))
PUBLIC_URL = os.environ.get("DJ_CALL_URL", "").rstrip("/")
TUNNEL = os.environ.get("DJ_CALL_TUNNEL", "")
VOICE = os.environ.get("DJ_CALL_VOICE", "derek")
# Calls cost Mazed credits and anyone with the code can call.
MAX_CALLS = int(os.environ.get("DJ_CALL_MAX_ACTIVE", "4"))
CALLS_PER_HOUR = int(os.environ.get("DJ_CALLS_PER_HOUR", "60"))
CALL_SECONDS = int(os.environ.get("DJ_CALL_SECONDS", "180"))
SILENCE_SECONDS = int(os.environ.get("DJ_CALL_SILENCE_SECONDS", "25"))
ANSWER_SECONDS = 10
REQUESTS_PER_CALL = 3

AGENT_NAME = "relay-hosted" if HOSTED else "dj-line"
ROOM_PREFIX = "relay-hosted-" if HOSTED else "dj-call-"
REPORT_SECONDS = 5

INSTRUCTIONS = """You are the request host at a live party, picking up calls from guests who want to hear a song. \
You are warm, quick and a little cheeky. The music is loud, so keep every reply to one or two short sentences.

How a call goes:
- For a genre, artist, vague idea or mood, use search_songs. Offer two or three real options and ask which they like.
- If the caller names a song, use search_songs to check it first. If you are unsure, ask which one they mean.
- Confirm the complete selection before submitting. If the caller chooses an option you just offered, that counts.
- Only after confirmation, call request_song with the exact title and artist or request_mix for a transition, effect or mashup. Send only the new musical request, no names, history, previous requests or personal details. Never submit the same pick twice.
- Never say you have a song, don't have it or submitted a request before a tool told you so. The moderator chooses when it fits. Never promise a time.
- If they ask what's playing, use whats_playing for fresh information.
- After a request, acknowledge it and ask what else they want to hear. Stay on the line. Say goodbye and call end_call only when the caller says they're finished.

This is an old-fashioned telephone line: sound only. Screen sharing and video don't exist here and can never be turned \
on, so never suggest, offer or ask for them. "This", "that", "play" and "show" are always about the music. \
If a guest asks whether you can see something, your whole answer is: "Nope, I can only hear you. What do you want to hear?"
Speak in plain words. No humming, moaning, sighing, "mmm", "ooh" or "aah".

You can look up songs and request music. You can't skip, stop or change the volume. Say so if they ask.
Song titles may be in German or other languages. Say them as well as you can."""


# ---------------------------------------------------------------- the engine


async def engine(method: str, path: str, body: dict | None = None):
    timeout = aiohttp.ClientTimeout(total=8)
    async with aiohttp.ClientSession(timeout=timeout) as http, http.request(method, ENGINE + path, json=body) as r:
        if r.status >= 400:
            raise ToolError("The booth couldn’t take that request right now.")
        return await r.json(content_type=None) if r.status != 204 else None


def words(text: str) -> list[str]:
    """Plain lowercase words: "Für Élise!" -> ["fur", "elise"]."""
    plain = unicodedata.normalize("NFKD", text.lower().replace("ß", "ss"))
    return re.findall(r"[a-z0-9]+", "".join(c for c in plain if not unicodedata.combining(c)))


FILLER = {"a", "by", "from", "of", "please", "song", "the", "track", "und", "and", "von", "feat", "something"}


def score(query: list[str], track: dict) -> float:
    """0..1: how well the song matches what was heard, forgiving misheard words."""
    title = words(track["title"])
    artist = words(track.get("artist") or "")
    # Joined up too, so "ACDC" finds "AC/DC".
    known = title + artist + words(track.get("genre") or "") + ["".join(title), "".join(artist)]
    if not known:
        return 0.0
    ratio = difflib.SequenceMatcher(None, " ".join(query), " ".join(title)).ratio()
    hits = [max(difflib.SequenceMatcher(None, q, k).ratio() for k in known) for q in query]
    # A word that is only vaguely similar isn't a match.
    return max(ratio, sum(h if h > 0.7 else 0.0 for h in hits) / len(hits))


async def catalog() -> list[dict]:
    state = await engine("GET", "/radio/state")
    playing = {d["track"] for d in state["live"]}
    return [t for t in state["tracks"] if t["track_id"] not in playing]


def brief(track: dict) -> dict:
    return {"title": track["title"], "artist": track.get("artist")}


def keyterms(tracks: list[dict]) -> list[str]:
    """Names to listen for. Percept-1 goes deaf without an error if it gets too many (80 work, 198 don't)."""
    artists = [re.split(r"[,;&]", t.get("artist") or "")[0].strip() for t in tracks]
    titles = [re.sub(r"\s*[(\[].*", "", t["title"]).strip() for t in tracks]
    terms, size = [], 0
    for term in dict.fromkeys(v for v in artists + titles if 2 < len(v) <= 40):
        size += len(term)
        if len(terms) == 80 or size > 1200:
            break
        terms.append(term)
    return terms


def ranked(tracks: list[dict], query: str) -> list[tuple[float, dict]]:
    """Songs that could be meant, best first."""
    heard = words(query)
    heard = [w for w in heard if w not in FILLER] or heard
    if not heard:
        return [(0.0, t) for t in tracks]
    found = [(score(heard, t), t) for t in tracks]
    return sorted((f for f in found if f[0] >= 0.45), key=lambda f: -f[0])


def pick(found: list[tuple[float, dict]]) -> dict | None:
    """The song that is clearly meant, if there is one."""
    if found and found[0][0] >= 0.75 and (len(found) == 1 or found[0][0] - found[1][0] >= 0.1):
        return found[0][1]
    return None


class Booth(Agent):
    def __init__(self) -> None:
        super().__init__(instructions=INSTRUCTIONS)
        self.requested = 0

    @function_tool
    async def search_songs(self, query: str) -> dict:
        """Look up songs in tonight's library. Best match first.

        Args:
            query: genre, title, artist or both, as the guest said it. Leave it empty for a few suggestions.
        """
        tracks = await catalog()
        found = [t for _, t in ranked(tracks, query)][:6]
        log.info("search %r: %s", query, [t["title"] for t in found])
        if found:
            return {"songs": [brief(t) for t in found]}
        return {"songs": [], "not_in_library": True, "suggestions": [brief(t) for t in self.suggest(tracks)]}

    @staticmethod
    def suggest(tracks: list[dict]) -> list[dict]:
        return random.sample(tracks, min(4, len(tracks)))

    @function_tool
    async def request_song(self, song: str) -> dict:
        """Submit only the caller's confirmed song, using its exact title and artist."""
        # Takes the song by name because the model would sometimes make up an id.
        tracks = await catalog()
        found = ranked(tracks, song) if words(song) else []
        track = pick(found)
        log.info("request %r: %s", song, track and track["title"])
        if not track:
            if found:
                return {"requested": False, "ask_which_one": [brief(t) for _, t in found[:4]]}
            return {"requested": False, "not_in_library": True, "suggestions": [brief(t) for t in self.suggest(tracks)]}
        if self.requested >= REQUESTS_PER_CALL:
            raise ToolError(f"This guest already has {REQUESTS_PER_CALL} songs on the list. That's the limit per call.")
        await engine("POST", "/radio/request", {"track": track["track_id"], "text": track["title"]})
        self.requested += 1
        return {"requested": True, **brief(track)}

    @function_tool
    async def request_mix(self, idea: str) -> dict:
        """Submit only the confirmed musical idea including any songs, transitions or mashup roles."""
        if self.requested >= REQUESTS_PER_CALL:
            raise ToolError("That's the limit for this call.")
        await engine("POST", "/radio/request", {"text": idea[:240]})
        self.requested += 1
        return {"received": True}

    @function_tool
    async def whats_playing(self) -> dict:
        """What is playing right now."""
        state = await engine("GET", "/radio/state")
        return {"playing": [brief(t) for t in state["live"]]}

    @function_tool
    async def end_call(self) -> str:
        """Hang up. Only after you have said goodbye."""

        async def later(session: AgentSession) -> None:
            # Let the goodbye play out.
            await asyncio.sleep(5)
            await session.aclose()

        self.ending = asyncio.create_task(later(self.session))
        return "The call is ending. Don't say anything more."


# ---------------------------------------------------------------- calls

# Threads start faster than processes and a call is nearly all waiting. The laptop is busy
# with audio, so never turn a call away because of CPU load.
server = AgentServer(
    job_executor_type=JobExecutorType.THREAD, load_threshold=float("inf"), num_idle_processes=1, host="127.0.0.1", port=0
)


@server.rtc_session(agent_name=AGENT_NAME)
async def answer(ctx: JobContext) -> None:
    await ctx.connect()
    try:
        caller = await ctx.wait_for_participant()
    except RuntimeError:
        return  # gave up before the call connected
    terms: list[str] = []
    with contextlib.suppress(Exception):
        terms = keyterms(await catalog())
    session = AgentSession(
        llm=mazed.realtime.RealtimeModel(voice=VOICE, keyterms=terms, participant_identity=caller.identity)
    )
    await session.start(
        agent=Booth(), room=ctx.room, room_options=RoomOptions(participant_identity=caller.identity, delete_room_on_close=True)
    )

    heard = spoke = time.monotonic()

    @session.on("user_input_transcribed")
    def listen(_ev) -> None:
        nonlocal heard
        heard = time.monotonic()

    async def hang_up() -> None:
        nonlocal spoke
        end = time.monotonic() + CALL_SECONDS
        # Percept-1 checks in when a guest goes quiet, but it never gives up on them.
        # Its own words only buy the guest a moment to answer.
        while (now := time.monotonic()) < end and (now - heard < SILENCE_SECONDS or now - spoke < ANSWER_SECONDS):
            if session.agent_state in ("speaking", "thinking"):
                spoke = now
            await asyncio.sleep(1)
        log.info("hanging up: %s", "time is up" if now >= end else "nobody is talking")
        reason = "Time is up." if now >= end else "The guest has gone quiet."
        with contextlib.suppress(Exception):
            await session.generate_reply(instructions=f"{reason} Say a quick, friendly goodbye.")
            await asyncio.sleep(6)
        await session.aclose()

    timer = asyncio.create_task(hang_up())

    @session.on("close")
    def closed(_ev) -> None:
        timer.cancel()

    await session.generate_reply(instructions="Pick up as the DJ and ask what they want to hear. One short sentence.")


# ---------------------------------------------------------------- the guest page


class Line:
    def __init__(self, lk: api.LiveKitAPI) -> None:
        self.lk = lk
        self.started: deque[float] = deque()
        self.lock = asyncio.Lock()

    async def radio(self, req: web.Request) -> web.StreamResponse:
        if req.path in ("/", "/radio"):
            page = (ROOT / "crates/dj-server/src/radio.html").read_text()
            return web.Response(text=page, content_type="text/html")
        async with aiohttp.ClientSession() as http:
            if req.path in ("/radio/audio", "/radio/audio/opus"):
                ws = web.WebSocketResponse()
                await ws.prepare(req)
                async with http.ws_connect(ENGINE + req.path) as source:
                    async def feedback():
                        async for incoming in ws:
                            if incoming.type == aiohttp.WSMsgType.TEXT:
                                await source.send_str(incoming.data)
                        await source.close()
                    task = asyncio.create_task(feedback())
                    try:
                        async for msg in source:
                            if msg.type == aiohttp.WSMsgType.BINARY:
                                await ws.send_bytes(msg.data)
                    finally:
                        task.cancel()
                return ws
            async with http.request(req.method, ENGINE + req.path, data=await req.read(),
                                    headers={"Content-Type": "application/json"}, allow_redirects=False) as response:
                return web.Response(body=await response.read(), content_type=response.content_type, status=response.status)

    async def page(self, _req: web.Request) -> web.StreamResponse:
        return web.FileResponse(Path(__file__).with_name("call.html"), headers={"Cache-Control": "no-cache"})

    async def call(self, _req: web.Request) -> web.Response:
        """Open a room with the DJ in it and hand the guest a token for that room only."""
        async with self.lock:
            now = time.monotonic()
            while self.started and now - self.started[0] > 3600:
                self.started.popleft()
            rooms = (await self.lk.room.list_rooms(api.ListRoomsRequest())).rooms
            if sum(r.name.startswith(ROOM_PREFIX) for r in rooms) >= MAX_CALLS or len(self.started) >= CALLS_PER_HOUR:
                return web.json_response({"error": "The line is busy. Try again in a minute."}, status=429)
            name = ROOM_PREFIX + uuid.uuid4().hex[:12]
            await self.lk.room.create_room(
                api.CreateRoomRequest(
                    name=name,
                    empty_timeout=30,
                    departure_timeout=5,
                    max_participants=4,
                    agents=[api.RoomAgentDispatch(agent_name=AGENT_NAME)],
                )
            )
            self.started.append(now)
        token = (
            api.AccessToken()
            .with_identity(f"guest-{uuid.uuid4().hex[:8]}")
            .with_name("Guest")
            .with_ttl(timedelta(minutes=5))
            .with_grants(
                api.VideoGrants(
                    room_join=True, room=name, can_subscribe=True, can_publish_data=False,
                    can_publish_sources=["microphone"],
                )
            )
            .to_jwt()
        )
        return web.json_response({"url": os.environ["LIVEKIT_URL"], "token": token, "seconds": CALL_SECONDS})


TUNNELS = {
    "cloudflared": (
        ["cloudflared", "tunnel", "--no-autoupdate", "--url", f"http://127.0.0.1:{PORT}"],
        r"https://(?!api\.)[a-z0-9-]+\.trycloudflare\.com",
    ),
    "ngrok": (
        ["ngrok", "http", str(PORT), "--log", "stdout", "--log-format", "json"],
        r'(?<="url":")https://[^"]+',
    ),
}


async def tunnel() -> tuple[str, asyncio.subprocess.Process]:
    """A temporary public HTTPS address for the guest page."""
    for name in [TUNNEL] if TUNNEL else TUNNELS:
        command, pattern = TUNNELS[name]
        if not shutil.which(name):
            continue
        log.info("opening a tunnel with %s", name)
        process = await asyncio.create_subprocess_exec(
            *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT
        )
        try:
            async with asyncio.timeout(45):
                while line := (await process.stdout.readline()).decode(errors="replace"):
                    if found := re.search(pattern, line):
                        # Keep reading, or the tunnel blocks on a full pipe.
                        asyncio.create_task(drain(process.stdout))
                        if name == "cloudflared":
                            await published(found[0].removeprefix("https://"))
                        return found[0], process
        except TimeoutError:
            pass
        except asyncio.CancelledError:
            process.terminate()
            raise
        log.warning("%s didn't get a working address", name)
        if process.returncode is None:
            process.terminate()
    sys.exit("No tunnel. Install cloudflared or ngrok, or set DJ_CALL_URL to your own HTTPS address.")


async def published(host: str) -> None:
    """Wait for a quick tunnel's name to exist. Some never do.

    Every resolver remembers for a minute that a name is missing, so a guest who scans too early
    stays locked out. Ask the zone's own nameserver, which remembers nothing."""
    while True:
        dig = await asyncio.create_subprocess_exec(
            "dig", "+short", "+time=2", "+tries=1", "@kevin.ns.cloudflare.com", host,
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL,
        )
        if re.match(rb"\d+\.", (await dig.communicate())[0]):
            return
        await asyncio.sleep(1)


async def drain(stream: asyncio.StreamReader) -> None:
    while await stream.readline():
        pass


async def report(url: str) -> None:
    """Tell the engine where the line is, so the DJ screen can show the QR code."""
    up = None
    while True:
        try:
            await engine("POST", "/api/line", {"url": url})
            ok = True
        except Exception as e:
            ok = False
            if up is not False:
                log.warning("can't reach the engine at %s: %s", ENGINE, e)
        if ok and not up:
            log.info("the QR code is on the DJ screen")
        up = ok
        await asyncio.sleep(REPORT_SECONDS)


async def main() -> None:
    # Stopped by a process manager: still take the tunnel down.
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, asyncio.current_task().cancel)
    missing = [k for k in ("MAZED_API_KEY", "LIVEKIT_URL", "LIVEKIT_API_KEY", "LIVEKIT_API_SECRET") if not os.environ.get(k)]
    if not HOSTED and TUNNEL and TUNNEL not in TUNNELS:
        sys.exit(f"DJ_CALL_TUNNEL must be one of: {', '.join(TUNNELS)}")
    if missing:
        sys.exit(f"Add {', '.join(missing)} to {ROOT / '.env'} (see docs/CALLS.md).")
    process = None
    async with api.LiveKitAPI() as lk:
        line = Line(lk)
        app = web.Application(client_max_size=16 * 1024)
        app.router.add_post("/call", line.call)
        if not HOSTED:
            app.add_routes([
                web.get("/", line.radio), web.get("/radio", line.radio),
                web.get("/radio/live", line.radio), web.get("/radio/worker.js", line.radio), web.get("/radio/output.js", line.radio),
                web.get("/radio/audio/opus", line.radio), web.get("/radio/audio", line.radio), web.get("/radio/state", line.radio),
                web.post("/radio/chat", line.radio), web.post("/radio/request", line.radio),
                web.get("/phone", line.page), web.get("/radio/phone", line.page),
                web.post("/radio/call", line.call),
            ])
        runner = web.AppRunner(app, access_log=None)
        await runner.setup()
        await web.TCPSite(runner, "127.0.0.1", PORT).start()
        reporting = None
        try:
            if not HOSTED:
                url = PUBLIC_URL
                if not url:
                    url, process = await tunnel()
                log.info("guests can call at %s", url)
                reporting = asyncio.create_task(report(url))
            await server.run()
        finally:
            if reporting:
                reporting.cancel()
            await server.aclose()
            if process and process.returncode is None:
                process.terminate()
            await runner.cleanup()


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s: %(message)s", datefmt="%H:%M:%S")
    with contextlib.suppress(KeyboardInterrupt, asyncio.CancelledError):
        asyncio.run(main())
