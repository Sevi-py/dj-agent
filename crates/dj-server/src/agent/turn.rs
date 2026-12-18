//! One turn of the main DJ: its tool loop, the transition child and arming.

mod opener;
mod opening_mix;
mod score;
mod sequence;
mod timing;
mod transport_controls;
pub(super) use sequence::follow_through;
pub(super) use timing::{next_plan, rest, Pace, Work};
pub(super) use transport_controls::Skip;
mod window;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use dj_core::buffer::{PcmBuffer, StemBuffers, TrackBuffers};
use dj_core::decode::DecodedAudio;
use dj_core::library::{StemStatus, Track};
use dj_core::performance::{self, Move, Plan};
use dj_core::protocol::{Command, DeckId, DeckTrack, Param};
use dj_core::Engine;
use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::booth::{self, Facts};
use super::{backoff, clip, songs, End, Failed, Idea, Inner, Planned, Role};
use crate::app::{deck_track, App, Prepared};
use window::{mashup_blocker, Window};

const MAIN: &str = include_str!("../../../../prompts/main.md");
const TRANSITION: &str = include_str!("../../../../prompts/transition.md");

const MAX_REQUESTS: usize = 16;
const MAX_CALLS: usize = 8;
/// Enough for a bridge, what it leads to and one replacement. Only those that heard music count.
const MAX_CHILDREN: usize = 3;
/// The playing song into a bridge, the bridge into a pair and the pair itself.
const MAX_QUEUE: usize = 3;
/// Failures of the same assignment before it has to change or the user has to ask again.
const MAX_TRIES: u32 = 2;
/// Each one carries both full songs, so previews and failed requests count too.
const CHILD_REQUESTS: usize = 3;
const MAIN_ATTEMPTS: u32 = 2;
/// Longest wait for one answer of the main DJ, and the shortest even when time is short.
const MAIN_SECONDS: f64 = 120.0;
const MIN_MAIN_SECONDS: f64 = 20.0;
const CHAT: usize = 12;
const MAX_CHAT_CHARS: usize = 1000;
const MAX_IDEA_CHARS: usize = 300;
const MAX_BRIEF_CHARS: usize = 1000;
/// A plan that comes back with less time than this can't be armed any more.
pub(super) const MIN_LEAD_SECONDS: f64 = 12.0;
/// Added after a landing, when the DJ first has to notice that the next plan is up for approval.
const LANDING_SECONDS: f64 = 8.0;
const MAX_TRANSITION_BEATS: f64 = 128.0;

/// What kind of score the specialist writes. Plain comments on the variants keep the schema a
/// simple `enum`. The models read about them in `PlanTransition`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    // A handoff.
    #[default]
    Transition,
    // Both songs at once for most of the score. `Engine::validate_mashup` measures it.
    Mashup,
    // Free-form work with both songs.
    Performance,
}

impl Mode {
    /// Shortest and longest score.
    fn beats(self) -> (f64, f64) {
        match self {
            Mode::Transition => (performance::MIN_LENGTH_BEATS, MAX_TRANSITION_BEATS),
            Mode::Mashup => (performance::MIN_MASHUP_BEATS, performance::MAX_LENGTH_BEATS),
            Mode::Performance => (performance::MIN_LENGTH_BEATS, performance::MAX_LENGTH_BEATS),
        }
    }
}

// ---------------------------------------------------------------- tools

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetSongs {
    /// 1 to 10 ids.
    track_ids: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PlanTransition {
    /// On idle decks for a requested mashup or performance, choose BOTH songs now. This is the first
    /// song on A. The second song is track_id. Approval starts playback. Do not start_set first.
    #[serde(default)]
    opener_track_id: Option<String>,
    /// The song to play next.
    track_id: String,
    /// What the user asked of this transition, such as timing or texture. Leave it out otherwise.
    #[serde(default)]
    request: Option<String>,
    /// transition: a handoff over 4 to 128 beats. performance: free-form work with both songs over
    /// 4 to 1024 beats. mashup: 64 to 1024 beats with both songs audible together for at least 60 %
    /// of it and half the shorter song, only for tempos within 8 % (half and double time count).
    #[serde(default)]
    mode: Mode,
    /// Only for a mashup out of the song that is playing: settle for what is left of it after
    /// planning. Use it when the user insists on this song right now.
    #[serde(default)]
    allow_short: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct TransitionId {
    id: u64,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Approval {
    id: u64,
    /// Only matters with a preview skip set. true: don't skip until the plan after this one is
    /// ready, or until this turn ends without one. It holds back the skip only. The mix still starts
    /// at its normal time, so this gains no more than the seconds until then. Defaults to false,
    /// which skips right away.
    #[serde(default)]
    hold_preview: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Sleep {
    /// 5 to 300.
    seconds: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    idea: String,
    plan: Draft,
}

/// A `Plan` as the child writes it: positions found by ear, not yet on the beatgrids.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    #[serde(default)]
    start_seconds: Option<f64>,
    /// Wins over `start_seconds`.
    #[serde(default)]
    start_beat: Option<f64>,
    cue_seconds: f64,
    length_beats: f64,
    #[serde(deserialize_with = "score::deserialize_moves")]
    moves: Vec<Move>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Preview {
    /// Where the transition starts, in seconds of the outgoing file.
    start_seconds: f64,
    /// Where the incoming song starts, in seconds of its file.
    cue_seconds: f64,
}

fn tool<T: JsonSchema>(name: &str, description: &str) -> Value {
    // Inline, because not every provider follows `$ref`.
    let settings = SchemaSettings::default().with(|s| s.inline_subschemas = true);
    let mut parameters = settings.into_generator().into_root_schema_for::<T>().to_value();
    if let Some(p) = parameters.as_object_mut() {
        p.remove("$schema");
        p.remove("title");
    }
    function(name, description, parameters)
}

fn function(name: &str, description: &str, mut parameters: Value) -> Value {
    parameters["properties"]["summary"] = json!({
        "type":"string", "maxLength":240,
        "description":"One short public note explaining the musical purpose of this action."
    });
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
}

/// `idle` adds the tools that get a set started.
fn main_tools(idle: bool, user_controls: bool) -> Vec<Value> {
    let mut tools = vec![
        clock_tool(),
        tool::<songs::Search>("search_library", "Search song metadata. Best fit first."),
        tool::<GetSongs>("get_songs", "Get the metadata of specific songs."),
        tool::<PlanTransition>(
            "plan_transition",
            "Have a fresh specialist listen to both songs and propose the next unplanned transition, performance or mashup. Can take a minute. Changes nothing on the decks.",
        ),
        sequence::tool(),
        tool::<Approval>(
            "approve_transition",
            "Load the song of the first proposal and arm its plan. Check the time left first. For a sequence, either id approves both parts at once, even while another mix is still ahead of it. The server then loads and arms each part as soon as the one before it has landed.",
        ),
        tool::<TransitionId>(
            "discard_transition",
            "Drop a transition that hasn't started, along with the one after it.",
        ),
        tool::<Sleep>("sleep", "End this turn and wake up later. Shortened if needed to leave time for the next plan and a replacement. The user and deck changes wake you earlier."),
    ];
    if user_controls {
        tools.extend(transport_controls::tools());
    }
    if idle {
        tools.extend(opener::tools());
    }
    tools
}

fn clock_tool() -> Value {
    function("check_timing", "Read both live playheads, seconds left, next cue and planning budget. No deck changes.",
        json!({"type":"object","properties":{},"additionalProperties":false}))
}

fn child_tools(mode: Mode) -> Vec<Value> {
    vec![
        submit_tool(mode),
        clock_tool(),
        tool::<Preview>(
            "preview_alignment",
            "Optional. Snap one pair of positions to the beats and see the tempo change, exactly as submit_transition will, with the lengths that fit from there.",
        ),
    ]
}

/// `Draft`, narrowed to the commands and parameters the engine accepts in one. The schema derived
/// from `Command` is many times larger and recursive.
pub(super) fn submit_tool(mode: Mode) -> Value {
    let description = match mode {
        Mode::Transition => "Submit the complete transition.",
        Mode::Performance => "Submit the complete performance with both songs, ending in the handoff.",
        Mode::Mashup => "Submit the complete mashup. Both channels must be audible together for at least 60 % of length_beats and for min_overlap_beats.",
    };
    function(
        "submit_transition",
        description,
        json!({
            "type": "object",
            "properties": {
                "idea": { "type": "string", "description": "The idea in one short sentence for the user." },
                "plan": plan_schema(mode),
            },
            "required": ["idea", "plan"],
        }),
    )
}

fn plan_schema(mode: Mode) -> Value {
    let (min_beats, max_beats) = mode.beats();
    json!({
        "type": "object",
        "properties": {
            "start_seconds": { "type": "number", "description": "Where the transition starts, in seconds of the outgoing file. Snapped to the nearest beat." },
            "start_beat": { "type": "number", "description": "The same as a beat of the outgoing grid. Give one of the two." },
            "cue_seconds": { "type": "number", "description": "Where the incoming song starts, in seconds of its file. Snapped to the nearest beat." },
            "length_beats": { "type": "integer", "minimum": min_beats, "maximum": max_beats },
            "moves": {
                "type": "array",
                "minItems": 1,
                "maxItems": performance::MAX_MOVES,
                "items": score::row_schema(),
            },
        },
        "required": ["cue_seconds", "length_beats", "moves"],
    })
}

/// Tools that commission a specialist.
pub(super) fn commissions(name: &str) -> bool {
    matches!(name, "plan_transition" | "plan_sequence")
}

/// The proposals a tool result shows in full.
fn presented(content: &Value) -> Vec<u64> {
    let result = &content["result"];
    let parts = result["parts"].as_array().map_or(std::slice::from_ref(result), Vec::as_slice);
    parts.iter().filter(|p| p["plan"].is_object()).filter_map(|p| p["id"].as_u64()).collect()
}

fn parse<T: DeserializeOwned>(args: &str) -> Result<T, String> {
    serde_json::from_str(if args.trim().is_empty() { "{}" } else { args })
        .map_err(|e| format!("invalid arguments: {e}"))
}

struct Call {
    id: String,
    name: String,
    args: String,
    summary: Option<String>,
}

fn calls(app: &App, parent: Option<u64>, reply: &mut Value) -> Vec<Call> {
    if let Some(Value::String(summary)) = reply.as_object_mut().and_then(|v| v.remove("_public_summary")) {
        app.agent.note(parent, &summary);
    }
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    reply["tool_calls"].as_array().into_iter().flatten().map(|c| {
        let name = text(&c["function"]["name"]);
        let mut args = text(&c["function"]["arguments"]);
        let mut summary = None;
        if let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&args) {
            if let Some(note) = obj.remove("summary") {
                summary = note.as_str().map(|s| clip(s.trim(), 240));
                args = Value::Object(obj).to_string();
            } else if name.starts_with("submit_") {
                summary = obj.get("idea").and_then(Value::as_str).map(|s| clip(s, MAX_IDEA_CHARS));
            }
        }
        Call { id: text(&c["id"]), name, args, summary }
    }).collect()
}

fn tool_result(id: &str, content: &Value) -> Value {
    json!({ "role": "tool", "tool_call_id": id, "content": content.to_string() })
}

// ---------------------------------------------------------------- the main DJ

async fn complete(
    app: &Arc<App>,
    messages: &[Value],
    tools: &[Value],
    audio: &[String],
    on_delta: impl FnMut(&str) + Send,
) -> Result<Value> {
    #[cfg(test)]
    return super::tests::complete(app, messages, tools, audio, on_delta).await;
    #[cfg(not(test))]
    super::provider::complete(app, messages, tools, audio, on_delta).await
}

/// Both slots are filled and nobody is waiting for an answer, so the model may finish without a word.
fn may_stay_silent(app: &App, messages: &[Value], replying: bool) -> bool {
    let i = app.agent.inner.lock();
    i.queue.len() >= 2 && i.settled() && (!replying || messages.iter().any(|m| m["role"] == "tool"))
}

async fn ask_main(app: &Arc<App>, messages: &[Value], tools: &[Value], replying: bool) -> Result<Value> {
    let mut attempt = 1;
    loop {
        app.agent.open_reply();
        // A stalled answer uses up the same music as a nap.
        let patience = Duration::from_secs_f64(rest(app, MAIN_SECONDS).max(MIN_MAIN_SECONDS));
        let reply = tokio::time::timeout(patience, complete(app, messages, tools, &[], |d| app.agent.stream(d)))
            .await
            .unwrap_or_else(|_| Err(anyhow!("the DJ took longer than {} s to answer", patience.as_secs())));
        match reply {
            Ok(reply) => {
                app.agent.close_reply(reply["content"].as_str());
                return Ok(reply);
            }
            Err(e) => {
                app.agent.close_reply(None);
                if e.is::<super::provider::Empty>() && may_stay_silent(app, messages, replying) {
                    return Ok(json!({ "role": "assistant", "content": "" }));
                }
                if attempt == MAIN_ATTEMPTS {
                    return Err(e);
                }
                tokio::time::sleep(backoff(attempt)).await;
                attempt += 1;
            }
        }
    }
}

/// System prompt, recent chat and the booth update.
fn opening(app: &App, shown: &mut Vec<u64>) -> Option<Vec<Value>> {
    let now = booth::view(app, Some(shown));
    let facts = Facts::read(&app.engine.lock());
    let mut i = app.agent.inner.lock();
    let reason = std::mem::replace(&mut i.reason, "Keep the set going.".into());
    let from = i.tail(&facts).ok().and_then(|(_, id)| app.library.get(&id));
    let (_, shortlist) = songs::search(
        app.library.tracks(),
        from.as_ref(),
        &taken(&facts, &i.queue),
        &i.played,
        &songs::Search { limit: Some(songs::SHORTLIST), ..Default::default() },
    );
    // No target for a new plan. Review pending proposals and answer chat even
    // when there's nothing else available.
    if !i.may_start() && shortlist.is_empty() && (i.queue.is_empty() || i.settled()) {
        return None;
    }
    let mut messages = vec![json!({ "role": "system", "content": MAIN })];
    let skip = i.messages.len().saturating_sub(CHAT);
    messages.extend(i.messages.iter().skip(skip).map(|m| {
        let role = if m.role == Role::User { "user" } else { "assistant" };
        json!({ "role": role, "content": clip(&m.text, MAX_CHAT_CHARS) })
    }));
    let guest_requests = i.show_requests(app);
    let update = json!({
        "type": "booth_update",
        "new_plan_lead_seconds": i.pace.lead(Work::Handoff),
        "long_plan_lead_seconds": i.pace.lead(Work::Mashup),
        "reason": reason,
        "reply_to_user": i.reply_due,
        "continuous_mode": i.enabled,
        "now": now,
        "recent": i.recent,
        "failed_plans": i.failed.iter().filter(|f| f.fresh()).collect::<Vec<_>>(),
        "guest_requests": guest_requests,
        "shortlist": shortlist,
    });
    messages.push(json!({ "role": "user", "content": update.to_string() }));
    Some(messages)
}

/// Songs that are playing or already planned.
fn taken(facts: &Facts, queue: &[Planned]) -> Vec<String> {
    let playing = facts.decks.iter().filter(|d| d.playing).filter_map(|d| d.track.clone());
    playing.chain(queue.iter().map(|p| p.track_id.clone())).collect()
}

pub async fn run(app: &Arc<App>, epoch: u64) -> Result<End> {
    let end = converse(app, epoch).await?;
    // Whatever a preview was held for, it isn't coming in this turn.
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    if *app.agent.epoch.borrow() == epoch {
        transport_controls::release(&mut engine, &mut i);
    }
    Ok(end)
}

async fn converse(app: &Arc<App>, epoch: u64) -> Result<End> {
    let (replying, may_start, user_controls) = {
        let mut i = app.agent.inner.lock();
        i.activity.message_id = if i.reply_due {
            i.messages.iter().rev().find(|m| m.role == Role::User).map(|m| m.id)
        } else {
            None
        };
        (i.reply_due, i.may_start(), i.reply_due && !i.touched)
    };
    let mut shown = Vec::new();
    let Some(mut messages) = opening(app, &mut shown) else {
        return Ok(End::Sleep(Duration::from_secs(30)));
    };
    let mut children = 0;
    for _ in 0..MAX_REQUESTS {
        // The music may have run out since the last request. The next turn deals with that.
        if !may_start && !app.engine.lock().peek().decks.iter().any(|d| d.playing) {
            break;
        }
        app.agent.set_status("Thinking");
        let tools = main_tools(opener::available(app, epoch), user_controls);
        let mut reply = ask_main(app, &messages, &tools, replying).await?;
        let calls = calls(app, None, &mut reply);
        messages.push(reply);
        if calls.is_empty() {
            break;
        }
        let mut nap = None;
        // Approval must be a decision made after the model saw the entire proposal.
        // Never allow a batched plan + guessed ID to bypass that round trip.
        let reviewed = shown.len();
        let last = calls.len() - 1;
        let planning = calls.iter().any(|c| commissions(&c.name));
        for (n, Call { id, name, args, summary }) in calls.iter().enumerate() {
            let action = app.agent.begin(None, name, args, summary.clone());
            let unseen = name == "approve_transition"
                && parse::<Approval>(args).is_ok_and(|t| !shown[..reviewed].contains(&t.id));
            let result = if unseen {
                Err("Review the returned proposal before approving it in a separate request.".into())
            } else if name == "sleep" && (planning || app.agent.inner.lock().needs_review()) {
                Ok(json!({"sleeping_seconds":0, "reason":"Planning is already over. Act on its result now."}))
            } else if commissions(name) && app.agent.inner.lock().needs_review() {
                Err("Review and approve or discard the first proposal before planning another.".into())
            } else if matches!(name.as_str(), "seek_song" | "skip_to_transition") && n < MAX_CALLS {
                if user_controls {
                    transport_controls::call(app, epoch, name, args)
                } else {
                    Err("Skipping requires a current user request.".into())
                }
            } else if n < MAX_CALLS {
                call(app, epoch, name, args, &mut children, &mut nap, action.id).await
            } else {
                Err(format!("at most {MAX_CALLS} tool calls per response"))
            };
            let mut content = match result {
                Ok(v) => json!({ "result": v }),
                Err(e) => json!({ "error": e }),
            };
            action.finish(&content);
            shown.extend(presented(&content));
            if n == last {
                content["now"] = booth::view(app, Some(&mut shown));
            }
            messages.push(tool_result(id, &content));
        }
        if let Some(nap) = nap {
            return Ok(End::Sleep(nap));
        }
    }
    Ok(End::Done)
}

async fn call(
    app: &Arc<App>,
    epoch: u64,
    name: &str,
    args: &str,
    children: &mut usize,
    nap: &mut Option<Duration>,
    activity_id: u64,
) -> Result<Value, String> {
    match name {
        "check_timing" => Ok(booth::timing(app)),
        "search_library" => {
            let s: songs::Search = parse(args)?;
            let facts = Facts::read(&app.engine.lock());
            let tracks = app.library.tracks();
            let i = app.agent.inner.lock();
            let from = i.tail(&facts).ok().and_then(|(_, id)| app.library.get(&id));
            let (total, songs) = songs::search(tracks, from.as_ref(), &taken(&facts, &i.queue), &i.played, &s);
            Ok(json!({ "total": total, "songs": songs }))
        }
        "get_songs" => {
            let a: GetSongs = parse(args)?;
            if a.track_ids.is_empty() || a.track_ids.len() > songs::MAX_LIMIT {
                return Err(format!("ask for 1 to {} songs", songs::MAX_LIMIT));
            }
            let i = app.agent.inner.lock();
            let song = |id: &String| {
                let t = app.library.get(id).ok_or_else(|| format!("unknown track_id '{}'", clip(id, 80)))?;
                Ok(songs::json(&t, i.played.contains(id)))
            };
            a.track_ids.iter().map(song).collect::<Result<Vec<_>, String>>().map(Value::from)
        }
        "plan_transition" | "plan_sequence" => {
            if *children == MAX_CHILDREN {
                return Err(format!("at most {MAX_CHILDREN} specialists per turn; end the turn or sleep"));
            }
            let job = if name == "plan_sequence" {
                parse::<sequence::PlanSequence>(args)?.into()
            } else {
                parse::<PlanTransition>(args)?.into()
            };
            commission(app, epoch, job, Some(activity_id), children).await
        }
        "approve_transition" => {
            let a: Approval = parse(args)?;
            app.agent.inner.lock().held = a.hold_preview.then_some(a.id);
            approve(app, epoch, a.id).await
        }
        "discard_transition" => discard(app, parse::<TransitionId>(args)?.id),
        "start_set" | "load_song" | "set_channel_volume" => opener::call(app, epoch, name, args).await,
        "sleep" => {
            let seconds = rest(app, parse::<Sleep>(args)?.seconds.clamp(5.0, 300.0));
            *nap = Some(Duration::from_secs_f64(if cfg!(test) { seconds / 1000.0 } else { seconds }));
            Ok(json!({ "sleeping_seconds": seconds }))
        }
        _ => Err(format!("unknown tool '{}'", clip(name, 80))),
    }
}

// ---------------------------------------------------------------- planning

/// What the resident DJ wants written.
struct Job {
    opener: Option<String>,
    first: String,
    /// The song that joins `first` in a second part, and how.
    then: Option<(String, Mode)>,
    request: Option<String>,
    mode: Mode,
    allow_short: bool,
}

impl Job {
    fn work(&self) -> Work {
        if self.then.is_some() { Work::Sequence } else { self.mode.into() }
    }
}

impl From<PlanTransition> for Job {
    fn from(a: PlanTransition) -> Self {
        Self {
            opener: a.opener_track_id,
            first: a.track_id,
            then: None,
            request: a.request,
            mode: a.mode,
            allow_short: a.allow_short,
        }
    }
}

/// The song a transition leaves, and the beats it may start at.
#[derive(Clone)]
struct Departure {
    opening: bool,
    deck: DeckId,
    source: Track,
    /// Its tempo fader by then, in percent.
    tempo: f64,
    playing_now: bool,
    /// Seconds until it plays alone. 0 if it does already.
    arrives: f64,
    /// Where it is by then.
    from_beat: f64,
    /// Beats per second, at the fastest it plays until the start.
    per_second: f64,
    /// Suggested to the child.
    earliest: f64,
    /// Enforced.
    min: f64,
    /// Seconds until a proposal in front of this one needs the DJ's attention.
    review_by: f64,
}

impl Departure {
    /// Its tempo at the start, in BPM.
    fn bpm(&self) -> f64 {
        self.source.bpm * (1.0 + self.tempo / 100.0)
    }

    /// The first beat a score can start on if it is submitted in this many seconds. Planning a song
    /// ahead costs nothing while the music before it still plays.
    fn beat_after(&self, seconds: f64) -> f64 {
        if self.opening {
            return self.from_beat;
        }
        self.from_beat + ((seconds - self.arrives).max(0.0) + MIN_LEAD_SECONDS) * self.per_second
    }

    /// Seconds until a score that starts on this beat comes in too late to be reviewed.
    fn answer_within(&self, beat: f64) -> f64 {
        (self.arrives + (beat - self.from_beat) / self.per_second - MIN_LEAD_SECONDS).max(0.0)
    }

    /// Music from now until the end of this song.
    fn seconds_left(&self) -> f64 {
        self.arrives + (booth::end_beat(&self.source) - self.from_beat).max(0.0) / self.per_second
    }
}

fn bar(beat: f64) -> f64 {
    (beat / 4.0).ceil() * 4.0
}

/// Beat of a plan where an incoming deck that isn't beatmatched starts: its first volume move.
fn launch_beat(plan: &Plan, incoming: DeckId) -> f64 {
    let volume = Param::Volume { deck: incoming };
    let raises = |m: &&Move| match m.command {
        Command::SetParam { param, value } => param == volume && value > 0.0,
        Command::Ramp { param, to, .. } => param == volume && to > 0.0,
        Command::ResetChannel { deck } => deck == incoming,
        _ => false,
    };
    plan.moves.iter().filter(raises).map(|m| m.at).fold(plan.length_beats, f64::min)
}

// A tempo fade has to finish before a score starts, so its target counts.
fn opening_tempo(engine: &Engine, deck: DeckId) -> f64 {
    let ramps = engine.peek().ramps;
    let fade = ramps.iter().find(|r| r.param == Param::Tempo { deck });
    fade.map_or(engine.deck(deck).tempo as f64, |r| r.to as f64)
}

fn departure(app: &App, work: Work) -> Result<Departure, String> {
    let engine = app.engine.lock();
    let facts = Facts::read(&engine);
    let mut i = app.agent.inner.lock();
    i.reconcile(&facts);
    if i.queue.len() >= MAX_QUEUE {
        return Err(format!("{MAX_QUEUE} transitions are planned already; discard one first"));
    }
    if work == Work::Sequence && i.queue.len() + 2 > MAX_QUEUE {
        return Err(format!(
            "a sequence takes two of the {MAX_QUEUE} places in the queue; commission it once the next mix has landed"
        ));
    }
    depart(app, &engine, &i, &facts, work)
}

/// The tempo fader of an incoming song in percent, and its beat, once the plan that brings it in is
/// over. `own` is the outgoing song's own tempo and `bpm` the one it starts the plan with.
/// Half and double time count beats differently.
fn landing(own: f64, bpm: f64, plan: &Plan, incoming: DeckId, song: &Track) -> (f64, f64) {
    let (change, matched) = beatmatch(song.bpm, bpm);
    let ramps = plan.moves.iter().filter_map(|m| match m.command {
        Command::Ramp { param: Param::Tempo { .. }, to, .. } => Some((m.at, own * (1.0 + to as f64 / 100.0))),
        _ => None,
    });
    let (tempo, beats) = if matched {
        // It follows the outgoing tempo, beat for beat, and keeps where that ends up.
        let last = ramps.max_by(|a, b| a.0.total_cmp(&b.0)).map_or(bpm, |r| r.1);
        let rate = 1.0 + change / 100.0;
        ((rate * last / bpm - 1.0) * 100.0, plan.length_beats * song.bpm * rate / bpm)
    } else {
        // At its own tempo from where it comes in. The slowest outgoing beat is the safe guess.
        let slowest = ramps.map(|r| r.1).fold(bpm, f64::min);
        let heard = plan.length_beats - launch_beat(plan, incoming);
        (0.0, heard * song.bpm / slowest)
    };
    (tempo, booth::beat_at(song, plan.cue_seconds) + beats)
}

/// Where the next unplanned transition leaves from, with the time this work takes to plan.
fn depart(app: &App, engine: &Engine, i: &Inner, facts: &Facts, work: Work) -> Result<Departure, String> {
    let (deck, id) = i.tail(facts)?;
    let source = app.library.get(&id).ok_or("the playing song is no longer in the library")?;
    let legs = timing::timeline(app, engine, &i.queue)?;
    let (tempo, arrives, from_beat) = match legs.last() {
        // It has to land before it can leave.
        Some(leg) => (leg.tempo, leg.lands_in, leg.from_beat),
        None => (opening_tempo(engine, deck), 0.0, engine.deck(deck).beat()),
    };
    let unreviewed = i.queue.iter().position(|p| !p.armed && !p.approved);
    let review_by = unreviewed.map_or(f64::INFINITY, |n| timing::review_by(legs[n].starts_in));
    let playing_now = i.queue.is_empty();
    let mut per_second = source.bpm * (1.0 + tempo / 100.0) / 60.0;
    if playing_now {
        per_second = per_second.max(engine.deck(deck).effective_bpm() / 60.0);
    }
    let mut d = Departure {
        opening: false,
        deck,
        source,
        tempo,
        playing_now,
        arrives,
        from_beat,
        per_second,
        earliest: 0.0,
        min: 0.0,
        review_by,
    };
    d.min = d.beat_after(0.0);
    let mut ready = i.pace.seconds(work);
    if playing_now && work != Work::Mashup {
        // Let the song play when there's plenty of it left.
        ready = ready.max((d.seconds_left() - 75.0).min(100.0) - MIN_LEAD_SECONDS);
    }
    let slack = if playing_now { 0.0 } else { LANDING_SECONDS * per_second };
    d.earliest = bar(d.beat_after(ready) + slack);
    Ok(d)
}

/// Tempo change in percent that puts a song on the beat, and whether the engine will apply it.
fn beatmatch(own_bpm: f64, bpm: f64) -> (f64, bool) {
    let change = performance::match_tempo(own_bpm, bpm);
    (change, change.abs() <= performance::MATCH_LIMIT)
}

/// Both positions on their beatgrids, the way the engine will play them.
#[derive(Debug, Serialize)]
struct Alignment {
    start_beat: f64,
    start_seconds: f64,
    cue_beat: f64,
    cue_seconds: f64,
    /// Speed change the incoming song needs. Applied only when `matched`.
    tempo_percent: f64,
    matched: bool,
}

fn align(d: &Departure, incoming: &DeckTrack, start_beat: f64, cue_seconds: f64) -> Result<Alignment, String> {
    let s = &d.source;
    let start_beat = start_beat.round();
    if !(0.0..s.duration).contains(&booth::seconds_at(s, start_beat)) {
        return Err(format!("the start must be inside the outgoing song (0 to {:.1} s)", s.duration));
    }
    if !(0.0..incoming.duration).contains(&cue_seconds) {
        return Err(format!("cue_seconds must be inside the incoming song (0 to {:.1})", incoming.duration));
    }
    let cue_seconds = performance::snap_cue(incoming, cue_seconds);
    let (tempo_percent, matched) = beatmatch(incoming.bpm, d.bpm());
    Ok(Alignment {
        start_beat,
        start_seconds: booth::seconds_at(s, start_beat),
        cue_beat: ((cue_seconds - incoming.beat_offset) * incoming.bpm / 60.0).round(),
        cue_seconds,
        tempo_percent,
        matched,
    })
}

/// Everything the engine demands of a score in this mode. Changes nothing.
fn validate(
    engine: &Engine,
    mode: Mode,
    from: DeckId,
    source_id: &str,
    incoming: &DeckTrack,
    stems: bool,
    plan: &Plan,
) -> Result<(), String> {
    let (min, max) = mode.beats();
    if !(min..=max).contains(&plan.length_beats) {
        return Err(format!("length_beats must be a whole number from {min} to {max} in this mode"));
    }
    match mode {
        Mode::Mashup => engine.validate_mashup(from, source_id, incoming, stems, plan),
        _ => engine.validate_performance(from, source_id, incoming, stems, plan),
    }
}

/// A silent stand-in for the decks as they will be once the outgoing song plays alone.
fn rehearse(mode: Mode, d: &Departure, incoming: &DeckTrack, stems: bool, plan: &Plan) -> Result<(), String> {
    const RATE: u32 = 1000;
    let silence = |seconds: f64| {
        let samples = vec![0.0; (seconds * RATE as f64) as usize * 2];
        PcmBuffer::from_decoded(&DecodedAudio { sample_rate: RATE, samples, title: None, artist: None })
    };
    let mut engine = Engine::new(RATE);
    let audio = Arc::new(TrackBuffers { sample_rate: RATE, main: silence(d.source.duration) });
    let source_stems = (d.source.stems == StemStatus::Ready)
        .then(|| Arc::new(StemBuffers { stems: [0.0; 3].map(silence), gain: 1.0 }));
    engine.install_track(d.deck, deck_track(&d.source), audio, source_stems);
    engine.apply(Command::SetParam { param: Param::Tempo { deck: d.deck }, value: d.tempo as f32 });
    engine.apply(Command::Play { deck: d.deck });
    validate(&engine, mode, d.deck, &d.source.id, incoming, stems, plan)
}

/// Put the draft on the beat and check what can be checked while the child can still fix it.
/// Arming checks everything again.
fn check(
    app: &App,
    mode: Mode,
    d: &Departure,
    incoming: &Track,
    idea: &str,
    draft: Draft,
) -> Result<(Planned, Alignment), String> {
    let idea = clip(idea.trim(), MAX_IDEA_CHARS);
    if idea.is_empty() {
        return Err("describe the idea".into());
    }
    let start = match (draft.start_beat, draft.start_seconds) {
        (Some(beat), _) => beat,
        (None, Some(seconds)) => booth::beat_at(&d.source, seconds),
        (None, None) => return Err("the plan needs start_seconds".into()),
    };
    let track = deck_track(incoming);
    let at = align(d, &track, start, draft.cue_seconds)?;
    if at.start_beat < d.min {
        return Err(format!(
            "start_beat {} is too early. The song gets to it before the plan can be loaded, beat {} is the first possible",
            at.start_beat,
            d.min.ceil()
        ));
    }
    let plan = Plan {
        start_beat: at.start_beat,
        cue_seconds: at.cue_seconds,
        length_beats: draft.length_beats,
        moves: draft.moves,
    };
    let stems = incoming.stems == StemStatus::Ready;
    if d.playing_now {
        validate(&app.engine.lock(), mode, d.deck, &d.source.id, &track, stems, &plan)?;
    } else {
        rehearse(mode, d, &track, stems, &plan)?;
    }
    let planned = Planned {
        opening: d.opening,
        start_bpm: d.bpm(),
        mode,
        id: 0,
        from: d.deck,
        source_id: d.source.id.clone(),
        source_title: clip(&d.source.title, 100),
        track_id: incoming.id.clone(),
        title: clip(&incoming.title, 100),
        idea,
        plan,
        armed: false,
        approved: false,
        sequence: None,
    };
    Ok((planned, at))
}

/// The room for a score from this start and cue, and how well the tempos go together.
fn window(mode: Mode, d: &Departure, incoming: &DeckTrack, start_beat: f64) -> Value {
    let cue = performance::snap_cue(incoming, 0.0);
    let (tempo_percent, matched) = beatmatch(incoming.bpm, d.bpm());
    let mut window = json!(Window::new(mode, d, incoming, start_beat, cue));
    window["start_beat"] = json!(start_beat);
    window["cue_seconds"] = json!(cue);
    window["tempo_percent"] = json!(tempo_percent);
    window["matched"] = json!(matched);
    window
}

pub(super) fn brief(request: Option<&str>) -> String {
    clip(request.map(str::trim).filter(|r| !r.is_empty()).unwrap_or("No special request."), MAX_BRIEF_CHARS)
}

/// The paid part of an assignment, to remember if it fails.
struct Commission {
    source: (String, String),
    incoming: (String, String),
    began: Instant,
}

/// Commission a score. A failure says what there is still time for, and is remembered so the DJ
/// doesn't spend the rest of the song on the same thing.
async fn commission(
    app: &Arc<App>,
    epoch: u64,
    job: Job,
    parent: Option<u64>,
    children: &mut usize,
) -> Result<Value, String> {
    let (mode, sequence) = job.then.as_ref().map_or((job.mode, false), |(_, mode)| (*mode, true));
    let mut paid = None;
    let outcome = design(app, epoch, job, parent, &mut paid).await;
    *children += paid.is_some() as usize;
    let why = match outcome {
        Ok(done) => return Ok(done),
        Err(why) => why,
    };
    if *app.agent.epoch.borrow() != epoch {
        return Err(why);
    }
    let Some(Commission { source, incoming, began }) = paid else {
        return Err(format!("{why}. {}", timing::outlook(app)));
    };
    let seconds = began.elapsed().as_secs();
    app.agent.inner.lock().fail(mode, sequence, source, incoming, &why);
    Err(format!("{why}. It took {seconds} s. {}", timing::outlook(app)))
}

#[cfg(test)]
pub(super) async fn plan(app: &Arc<App>, epoch: u64, args: PlanTransition, parent: Option<u64>) -> Result<Value, String> {
    commission(app, epoch, args.into(), parent, &mut 0).await
}

async fn design(
    app: &Arc<App>,
    epoch: u64,
    job: Job,
    parent: Option<u64>,
    paid: &mut Option<Commission>,
) -> Result<Value, String> {
    let (mode, work) = (job.mode, job.work());
    let source = || match &job.opener {
        None => departure(app, work),
        Some(id) => {
            if mode == Mode::Transition || !opener::available(app, epoch) {
                return Err("opener_track_id requires idle decks and a user request for a mashup or performance".into());
            }
            let source = app.library.get(id).filter(songs::playable).ok_or("choose a playable opener")?;
            Ok(Departure {
                opening: true, deck: DeckId::A, tempo: 0.0, playing_now: false,
                arrives: f64::INFINITY, from_beat: 4.0, per_second: source.bpm / 60.0,
                earliest: 4.0, min: 4.0, review_by: f64::INFINITY, source,
            })
        }
    };
    let mut d = source()?;
    if d.opening {
        app.engine.lock().ready_for_opening()?;
    }
    let assigned_start = d.earliest;
    let song = |id: &str| {
        let song = app.library.get(id).ok_or_else(|| format!("unknown track_id '{}'", clip(id, 80)))?;
        if songs::playable(&song) { Ok(song) } else { Err(format!("'{}' isn't analyzed yet or is too long", song.title)) }
    };
    let incoming = song(&job.first)?;
    let then = match &job.then {
        Some((id, mode)) => Some(sequence::Second { song: song(id)?, mode: *mode }),
        None => None,
    };
    let (recent, taken) = {
        let facts = Facts::read(&app.engine.lock());
        let i = app.agent.inner.lock();
        let planned = i.queue.iter().map(|p| p.idea.clone());
        let ideas: Vec<_> = i.recent.iter().map(|r: &Idea| r.idea.clone()).chain(planned).collect();
        (ideas, taken(&facts, &i.queue))
    };
    let used = |song: &Track| song.id == d.source.id || taken.contains(&song.id);
    if let Some(song) = std::iter::once(&incoming).chain(then.as_ref().map(|t| &t.song)).find(|s| used(s)) {
        return Err(format!("'{}' is already playing or planned", song.title));
    }
    if then.as_ref().is_some_and(|t| t.song.id == incoming.id) {
        return Err("a sequence needs two different songs".into());
    }
    let track = deck_track(&incoming);
    timing::fits(mode, &d, &track, d.earliest)?;
    let arrangement = then.as_ref().map(|t| sequence::outlook(&d, &incoming, t)).transpose()?;
    // The long piece is what a sequence is about, so that's the pair to remember.
    let (one, other) = then.as_ref().map_or((&d.source, &incoming), |t| (&incoming, &t.song));
    let pair = [one, other].map(|t| (t.id.clone(), clip(&t.title, 100)));
    let allowance = {
        let i = app.agent.inner.lock();
        let kind = (then.as_ref().map_or(mode, |t| t.mode), then.is_some());
        let same = |f: &&Failed| {
            f.fresh() && (f.mode, f.sequence) == kind && f.from_id == pair[0].0 && f.to_id == pair[1].0
        };
        if let Some(f) = i.failed.iter().find(same).filter(|f| f.tries >= MAX_TRIES) {
            return Err(format!(
                "this has failed {} times already ({}); change the song, the mode or the order",
                f.tries, f.why
            ));
        }
        match work {
            Work::Mashup => timing::mashup_gate(&i.pace, job.allow_short, &d, &track)?,
            Work::Sequence => timing::sequence_gate(&i.pace, &d)?,
            _ => {}
        }
        if d.review_by < i.pace.seconds(work) {
            return Err(format!(
                "a proposal ahead of this one has to be approved within {:.0} s, sooner than this would be ready; \
                 sleep until it is up",
                d.review_by.max(0.0)
            ));
        }
        timing::allowance(&i.pace, work, mode, job.allow_short, &d, &track)
    };
    app.agent.set_status(format!("Planning the mix into {}", incoming.title));

    let song = |t: &Track| songs::json(t, app.agent.inner.lock().played.contains(&t.id));
    let system = format!(
        "{}{}\n\n## The resident DJ's brief\n\nThe JSON string on the next line is the whole brief.\n\n{}\n",
        TRANSITION.trim_end(),
        if then.is_some() { format!("\n\n{}", sequence::PROMPT.trim_end()) } else { String::new() },
        json!(brief(job.request.as_deref()))
    );
    let mut assignment = json!({
        "type": if then.is_some() { "plan_sequence" } else { "plan_transition" },
        "timing":booth::timing(app),
        "mode": mode,
        // The most room there is: from the first possible bar, with the incoming song from its top.
        "window": window(mode, &d, &track, d.earliest),
        "answer_within_seconds": d.answer_within(d.earliest),
        "outgoing": song(&d.source),
        "outgoing_deck": d.deck,
        "outgoing_bpm": d.bpm(),
        "incoming": song(&incoming),
        "incoming_deck": d.deck.other(),
        "earliest_start_beat": d.earliest,
        "playing_now": d.playing_now,
        "opening": d.opening,
        "recent_ideas": recent,
        "now": booth::view(app, None),
    });
    if let (Some(then), Some(mut part)) = (&then, arrangement) {
        part["outgoing"] = json!(incoming.id);
        part["incoming"] = song(&then.song);
        assignment["arrangement"] = part;
    }
    let mut messages = vec![
        json!({ "role": "system", "content": system }),
        json!({ "role": "user", "content": assignment.to_string() }),
    ];
    let mut audio = vec![d.source.id.clone(), incoming.id.clone()];
    audio.extend(then.as_ref().map(|t| t.song.id.clone()));
    let mut problem = "the specialist never submitted a plan".to_string();
    let began = Instant::now();
    let [source_song, incoming_song] = pair;
    *paid = Some(Commission { source: source_song, incoming: incoming_song, began });
    let (submit, tools) = match &then {
        Some(then) => ("submit_sequence", sequence::child_tools(then.mode)),
        None => ("submit_transition", child_tools(mode)),
    };
    let mut submitted = false;
    for left in (0..CHILD_REQUESTS).rev() {
        let asked = Instant::now();
        let answer = complete(app, &messages, &tools, &audio, |_| {});
        let mut reply = match tokio::time::timeout(allowance.saturating_sub(began.elapsed()), answer).await {
            Ok(Ok(reply)) => reply,
            // Do not resend full audio on transport failures. The conductor decides.
            Ok(Err(e)) => return Err(format!("Transition provider failed: {e:#}")),
            Err(_) => {
                return Err(format!(
                    "the specialist was stopped after {} s because the music can't wait longer for this idea",
                    began.elapsed().as_secs()
                ));
            }
        };
        let answered_in = asked.elapsed().as_secs_f64();
        // Log even a late submission that cannot safely be used. Dropped calls show as interrupted.
        let calls = calls(app, parent, &mut reply);
        let actions: Vec<_> = calls.iter().map(|c| app.agent.begin(parent, &c.name, &c.args, c.summary.clone())).collect();
        // The song may have moved on, or ended, while the child was listening.
        let fresh = source()?;
        if (fresh.deck, &fresh.source.id) != (d.deck, &d.source.id) {
            return Err("the outgoing song changed while planning".into());
        }
        d = fresh;
        // A score may start as assigned for as long as there is time to review it.
        d.min = assigned_start.max(d.min);
        // The tempo may have changed as well.
        timing::fits(mode, &d, &track, d.min)?;
        messages.push(reply);
        let corrected = submitted;
        let mut rejected = false;
        for (Call { id, name, args, .. }, action) in calls.iter().zip(actions) {
            let mut result = match name.as_str() {
                name if name == submit => match {
                    if !std::mem::replace(&mut submitted, true) {
                        app.agent.inner.lock().pace.observe(work, began.elapsed().as_secs_f64());
                    }
                    match &then {
                        Some(then) => sequence::check(app, &d, &incoming, then, args),
                        None => parse::<Submission>(args)
                            .and_then(|s| check(app, mode, &d, &incoming, &s.idea, s.plan))
                            .map(|part| vec![part]),
                    }
                } {
                    Ok(parts) => {
                        let outcome = propose(app, epoch, parts);
                        action.finish(&match &outcome {
                            Ok(v) => json!({"result":{"proposal_id":v["id"], "status":"pending review"}}),
                            Err(e) => json!({"error":e}),
                        });
                        return outcome;
                    }
                    Err(e) => {
                        problem = e;
                        rejected = true;
                        json!({ "error": problem })
                    }
                },
                "check_timing" => json!({"result":booth::timing(app)}),
                "preview_alignment" if then.is_none() => parse::<Preview>(args)
                    .and_then(|p| {
                        let a = align(&d, &track, booth::beat_at(&d.source, p.start_seconds), p.cue_seconds)?;
                        let mut v = json!(a);
                        v["window"] = json!(Window::new(mode, &d, &track, a.start_beat, a.cue_seconds));
                        Ok(v)
                    })
                    .map_or_else(|e| json!({ "error": e }), |a| json!({ "result": a })),
                _ => json!({ "error": format!("unknown tool, finish with {submit}") }),
            };
            action.finish(&result);
            // A correction is quicker than the first answer, the next one isn't. Anything else is part
            // of the expected time.
            let expected = app.agent.inner.lock().pace.seconds(work) - began.elapsed().as_secs_f64();
            let ready = match (rejected, corrected) {
                (true, true) => answered_in,
                (true, false) => answered_in * timing::CORRECTION,
                _ => expected.max(10.0),
            };
            d.earliest = bar(d.min.max(d.beat_after(ready)));
            result["earliest_start_beat"] = json!(d.earliest);
            // The song played on, so the room has shrunk since the assignment.
            result["window"] = window(mode, &d, &track, d.earliest);
            result["answer_within_seconds"] = json!(d.answer_within(d.earliest));
            result["requests_left"] = json!(left);
            messages.push(tool_result(id, &result));
        }
        // Don't pay for another listen that can't be back in time.
        if rejected && left > 0 {
            if let Err(why) = timing::pays_off(mode, job.allow_short, &d, &track, d.earliest) {
                return Err(format!("no time left to correct the plan ({why}): {}", clip(&problem, 500)));
            }
        }
        if calls.is_empty() {
            messages.push(json!({ "role": "user", "content": format!("Call {submit} with the complete plan.") }));
        }
    }
    Err(format!("no usable transition: {}", clip(&problem, 500)))
}

/// Queue everything a specialist wrote, or nothing.
fn propose(app: &App, epoch: u64, parts: Vec<(Planned, Alignment)>) -> Result<Value, String> {
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    if *app.agent.epoch.borrow() != epoch {
        return Err("something changed while planning; check the decks".into());
    }
    let id = i.next_transition;
    let sequence = (parts.len() > 1).then_some(id);
    let mut views = Vec::with_capacity(parts.len());
    for (mut p, at) in parts {
        p.id = i.next_transition;
        p.sequence = sequence;
        i.next_transition += 1;
        let mut view = p.json(false);
        view["plan"] = json!(p.plan);
        view["tempo_percent"] = json!(at.tempo_percent);
        view["matched"] = json!(at.matched);
        views.push(view);
        i.queue.push(p);
    }
    let mut view = match sequence {
        Some(_) => sequence::proposal(id, views),
        None => views.remove(0),
    };
    if let Some(skip) = transport_controls::release(&mut engine, &mut i) {
        view["preview_skip"] = skip;
    }
    app.agent.publish(&mut i);
    Ok(view)
}

// ---------------------------------------------------------------- approval

/// Decode a song and its stems without touching a deck, one at a time.
async fn decode(app: &Arc<App>, track_id: &str) -> Result<Prepared> {
    let slot = app.agent.decoding.clone().lock_owned().await;
    let (worker, track_id) = (app.clone(), track_id.to_string());
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        worker.prepare_blocking(&track_id)
    })
    .await
    .context("decoder crashed")?
}

/// The DJ's decision. Arms the next plan, or leaves a sequence further back to `follow_through`.
pub(super) async fn approve(app: &Arc<App>, epoch: u64, id: u64) -> Result<Value, String> {
    match sequence::approve(app, epoch, id)? {
        sequence::Verdict::Arm(id) => arm(app, epoch, id).await,
        sequence::Verdict::Later(done) => Ok(done),
    }
}

/// Decode off the engine lock, then recheck everything and arm in one locked step.
async fn arm(app: &Arc<App>, epoch: u64, id: u64) -> Result<Value, String> {
    let (p, generation) = {
        let engine = app.engine.lock();
        let mut i = app.agent.inner.lock();
        // A superseded response must not even advertise a load or reserve
        // the decoder. Recheck under the same locks after decoding as well.
        if *app.agent.epoch.borrow() != epoch {
            return Err("this approval was interrupted".into());
        }
        i.reconcile(&Facts::read(&engine));
        let slot = i.queue.iter().position(|p| p.id == id).ok_or("no such transition; it may have been dropped")?;
        if slot > 0 {
            return Err("approve this once the transition before it has finished".into());
        }
        let p = i.queue[0].clone();
        if p.armed {
            return Err("already armed".into());
        }
        if !p.opening {
            i.current(&Facts::read(&engine))?;
        }
        (p.clone(), app.load_generation(p.from.other()))
    };
    if p.opening {
        return opening_mix::approve(app, epoch, p).await;
    }
    let to = p.from.other();
    let incoming =
        app.library.get(&p.track_id).ok_or_else(|| reject(app, id, "the song is no longer in the library".into()))?;
    let stems = incoming.stems == StemStatus::Ready;
    // Don't spend a decode on a plan that is already too late.
    let early =
        validate(&app.engine.lock(), p.mode, p.from, &p.source_id, &deck_track(&incoming), stems, &p.plan);
    if let Err(e) = early {
        return Err(reject(app, id, e));
    }
    app.agent.set_status(format!("Loading {}", p.title));
    let ready = decode(app, &p.track_id)
        .await
        .map_err(|e| reject(app, id, format!("could not load the song: {e:#}")))?;

    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    let facts = Facts::read(&engine);
    i.reconcile(&facts);
    if *app.agent.epoch.borrow() != epoch || i.queue.first().is_none_or(|q| q.id != id || q.armed) {
        return Err("something changed while loading; check the decks".into());
    }
    i.current(&facts)?;
    if facts.deck(to).playing || facts.deck(to).loading || app.load_generation(to) != generation {
        return Err("the free deck was used while loading; check the decks".into());
    }
    // All or nothing: a plan that no longer fits leaves the deck as it is. The clones keep the
    // big buffers alive until the locks are gone, whichever way this goes.
    // Installing vets the plan against the decoded audio, but doesn't know about mashups.
    let still_fits = match p.mode {
        Mode::Mashup => {
            validate(&engine, p.mode, p.from, &p.source_id, &ready.info, ready.stems.is_some(), &p.plan)
        }
        _ => Ok(()),
    };
    let installed = still_fits.and_then(|()| {
        engine.install_performance(
            p.from,
            &p.source_id,
            ready.info,
            ready.buffers.clone(),
            ready.stems.clone(),
            p.plan.clone(),
        )
    });
    let source = engine.deck(p.from);
    let mut starts_in = (p.plan.start_beat - source.beat()) * 60.0 / source.effective_bpm().max(1.0);
    let mut skip = None;
    if installed.is_ok() {
        app.claim_deck(to);
        i.queue[0].start_bpm = source.track_bpm() * (1.0 + opening_tempo(&engine, p.from) / 100.0);
        i.queue[0].armed = true;
        // Whatever was written as one piece is approved as one.
        i.queue.iter_mut().filter(|q| q.sequence.is_some() && q.sequence == p.sequence).for_each(|q| q.approved = true);
        skip = transport_controls::after_approval(&mut engine, &mut i);
        if let Some(seconds) = skip.as_ref().and_then(|v| v["transition_in_seconds"].as_f64()) {
            starts_in = seconds;
        }
    } else {
        i.queue.clear();
    }
    app.agent.publish(&mut i);
    drop(i);
    drop(engine);
    installed.map_err(|e| rejected(&e))?;
    Ok(json!({ "armed": true, "starts_in_seconds": starts_in.round(), "skip":skip }))
}

const REJECTED: &str = "rejected, so plan again: ";

fn rejected(why: &str) -> String {
    format!("{REJECTED}{why}")
}

/// Drop a proposal that can't work any more, and the one that builds on it.
fn reject(app: &App, id: u64, why: String) -> String {
    let mut i = app.agent.inner.lock();
    if i.queue.first().is_some_and(|p| p.id == id) {
        i.queue.clear();
        app.agent.publish(&mut i);
    }
    rejected(&why)
}

fn discard(app: &App, id: u64) -> Result<Value, String> {
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    i.reconcile(&Facts::read(&engine));
    let slot = i.queue.iter().position(|p| p.id == id).ok_or("no such transition; it may have been dropped")?;
    if i.queue[slot].armed {
        if i.queue[slot].started(&engine) {
            return Err("this transition is already running".into());
        }
        engine.cancel_performance();
    }
    let gone: Vec<u64> = i.queue.drain(slot..).map(|p| p.id).collect();
    app.agent.publish(&mut i);
    Ok(json!({ "discarded": gone }))
}
