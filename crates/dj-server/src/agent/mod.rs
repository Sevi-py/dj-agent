//! The AI DJ. One conductor task owns the conversation and the planned transitions. It keeps
//! two ahead on its own and up to three for a longer idea.
//!
//! Lock order: engine first, then `Agent::inner`. Never take the engine while holding `inner`.

mod activity;
mod booth;
// Tests script the model instead.
#[cfg_attr(test, allow(dead_code, unused_imports))]
pub mod provider;
mod requests;
pub use requests::radio;
mod songs;
#[cfg(test)]
mod tests;
mod turn;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use dj_core::performance::Plan;
use dj_core::protocol::{Command, DeckId, Param};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::app::App;
use booth::Facts;
pub use requests::{NewRequest, SongRequest};

const MAX_MESSAGES: usize = 40;
const MAX_MESSAGE_CHARS: usize = 4000;
const MAX_INPUT_CHARS: usize = 2000;
const MAX_IDEAS: usize = 8;
const MAX_PLAYED: usize = 30;
/// Give up on answering one message after this many failed turns in a row.
const MAX_REPLY_FAILURES: u32 = 5;
const MAX_FAILED: usize = 4;
const FAILURE_MEMORY: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 500 });
/// How long the user has to leave the decks alone before the DJ thinks again.
const QUIET: Duration = Duration::from_millis(if cfg!(test) { 60 } else { 3000 });
/// Minimum time between two frames of streamed text.
const STREAM_INTERVAL: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 40 });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: u64,
    pub role: Role,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueItem {
    mode: turn::Mode,
    pub source_title: String,
    pub length_beats: f64,
    pub armed: bool,
    pub title: String,
    pub idea: String,
    pub start_beat: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentState {
    pub activity_version: u64,
    pub activity_count: usize,
    pub enabled: bool,
    pub configured: bool,
    pub status: String,
    pub messages: Vec<Message>,
    pub queue: Vec<QueueItem>,
    /// Songs guests asked for that haven't played yet, oldest first.
    pub requests: Vec<SongRequest>,
    /// Where guests can call in, while the phone line is up.
    pub call_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone)]
struct Planned {
    /// Both songs are prepared together from idle decks.
    opening: bool,
    /// Effective tempo before the first move, even during a later tempo ramp.
    start_bpm: f64,
    mode: turn::Mode,
    id: u64,
    from: DeckId,
    source_id: String,
    source_title: String,
    track_id: String,
    title: String,
    idea: String,
    plan: Plan,
    /// The engine holds this plan. False while it is only a proposal.
    armed: bool,
    /// Reviewed along with the plan before it. The server arms it as soon as that one has landed.
    approved: bool,
    /// Shared by the two plans a specialist wrote as one piece: the id of the first.
    sequence: Option<u64>,
}

#[derive(Clone, Serialize)]
struct Idea {
    mode: turn::Mode,
    title: String,
    idea: String,
}

/// An assignment that cost a listen and led nowhere.
#[derive(Clone, Serialize)]
struct Failed {
    mode: turn::Mode,
    /// Commissioned along with the entrance of its first song.
    sequence: bool,
    #[serde(skip)]
    from_id: String,
    from: String,
    #[serde(rename = "track_id")]
    to_id: String,
    to: String,
    why: String,
    tries: u32,
    #[serde(skip)]
    at: Instant,
}

impl Failed {
    /// Worth holding against the same idea.
    fn fresh(&self) -> bool {
        self.at.elapsed() < FAILURE_MEMORY
    }
}

struct Inner {
    activity: activity::Log,
    skip: Option<turn::Skip>,
    /// The armed transition whose preview skip waits until the plan after it is ready.
    held: Option<u64>,
    /// How long planning takes.
    pace: turn::Pace,
    failed: VecDeque<Failed>,
    /// The song the set was on at the last look.
    live: Option<(DeckId, String)>,
    /// A continuous set reached the end of its last song with nothing planned.
    ran_out: bool,
    /// A handoff landed and the plan behind it waits for approval.
    follow_up: bool,
    enabled: bool,
    status: String,
    messages: VecDeque<Message>,
    next_message: u64,
    /// The assistant message being streamed.
    streaming: Option<u64>,
    last_frame: Instant,
    error: Option<String>,
    queue: Vec<Planned>,
    next_transition: u64,
    recent: VecDeque<Idea>,
    requests: requests::Requests,
    played: VecDeque<String>,
    user_load: Option<(DeckId, String)>,
    reply_due: bool,
    /// The user touched the decks since the last turn or chat request.
    touched: bool,
    /// Why the next turn runs.
    reason: String,
    /// Backoff, or the model's own sleep.
    not_before: Instant,
    /// Manual control: wait until the user is done.
    quiet_until: Instant,
    failures: u32,
    stalls: u32,
}

pub struct Agent {
    inner: Mutex<Inner>,
    /// Bumped, with `inner` held, whenever running work became stale.
    epoch: watch::Sender<u64>,
    tx: broadcast::Sender<Arc<str>>,
    /// Abandoned decodes can't be aborted, so at most one runs at a time.
    decoding: Arc<tokio::sync::Mutex<()>>,
    #[cfg(test)]
    script: Mutex<Option<tests::Script>>,
}

/// How a turn ended.
#[derive(Debug, PartialEq)]
enum End {
    Done,
    Sleep(Duration),
}

enum Step {
    Wait(Duration),
    Turn,
}

/// 2, 4, 8 ... 60 seconds.
fn backoff(failures: u32) -> Duration {
    let secs = 2u64.saturating_pow(failures.clamp(1, 6)).min(60);
    if cfg!(test) { Duration::from_millis(secs) } else { Duration::from_secs(secs) }
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl Inner {
    fn push(&mut self, role: Role, text: String) -> u64 {
        let id = self.next_message;
        self.next_message += 1;
        self.messages.push_back(Message { id, role, text });
        if self.messages.len() > MAX_MESSAGES {
            self.messages.pop_front();
        }
        id
    }

    /// Catch up with what the decks did: finish, cancel or drop planned transitions.
    fn reconcile(&mut self, f: &Facts) {
        let Some(p) = self.queue.first() else { return };
        let (out, inc) = (f.deck(p.from), f.deck(p.from.other()));
        let reason = if p.armed {
            // A deck that is still fading out hasn't settled into its final state yet.
            if f.performing || out.jumping || inc.jumping {
                return;
            }
            if inc.playing && !out.playing && inc.track.as_ref() == Some(&p.track_id) {
                let done = self.queue.remove(0);
                self.live = Some((done.from.other(), done.track_id));
                self.follow_up = !self.queue.is_empty();
                self.recent.push_back(Idea {
                    mode: done.mode,
                    title: format!("{} → {}", done.source_title, done.title),
                    idea: done.idea,
                });
                if self.recent.len() > MAX_IDEAS {
                    self.recent.pop_front();
                }
                "The transition finished."
            } else {
                self.queue.clear();
                "The armed transition was cancelled."
            }
        } else if p.opening && self.may_start() && !self.touched && !out.playing && !inc.playing {
            return;
        } else if !p.opening && out.playing && !inc.playing && out.track.as_ref() == Some(&p.source_id) {
            return;
        } else {
            self.queue.clear();
            "The song changed, so earlier proposals are gone."
        };
        self.reason = reason.into();
        self.stalls = 0;
        // Wake up from a sleep, but never cut an error backoff short.
        if self.failures == 0 {
            self.not_before = Instant::now();
        }
    }

    /// The deck the set is on, or why the DJ has to wait.
    fn current(&self, f: &Facts) -> Result<DeckId, &'static str> {
        if let Some(p) = self.queue.first().filter(|p| p.armed) {
            return if f.performing { Ok(p.from) } else { Err("Waiting for the mix to settle") };
        }
        if f.performing || f.mixing {
            return Err("Waiting for the current mix to finish");
        }
        let mut playing = DeckId::ALL.into_iter().filter(|d| f.deck(*d).playing);
        match (playing.next(), playing.next()) {
            (None, _) => Err("Ready for a request"),
            (_, Some(_)) => Err("Waiting while you mix"),
            (Some(_), None) if f.decks.iter().any(|d| d.loading) => Err("Waiting for a song to load"),
            (Some(d), None) => Ok(d),
        }
    }

    /// Where the next unplanned transition leaves from.
    fn tail(&self, f: &Facts) -> Result<(DeckId, String), String> {
        let current = self.current(f)?;
        match self.queue.last() {
            Some(p) => Ok((p.from.other(), p.track_id.clone())),
            None => Ok((current, f.deck(current).track.clone().ok_or("no song is playing")?)),
        }
    }

    /// Nothing left to decide about the next mix.
    fn settled(&self) -> bool {
        self.queue.first().is_some_and(|p| p.armed || p.approved)
    }

    /// The next mix is a proposal the DJ still has to approve or discard.
    fn needs_review(&self) -> bool {
        !self.queue.is_empty() && !self.settled()
    }

    /// Whether the DJ may start music on idle decks.
    fn may_start(&self) -> bool {
        self.reply_due || self.ran_out
    }

    /// A plan the user asked for still needs its approval, even with Continuous off.
    fn owes_approval(&self) -> bool {
        self.follow_up && self.needs_review()
    }

    fn needs_turn(&self) -> bool {
        // With both slots full, a new request may still be worth more than the second proposal.
        let asked = self.requests.unseen(|id| self.queue.iter().any(|p| p.track_id == id));
        self.may_start()
            || self.owes_approval()
            || self.enabled && (self.touched || asked || self.queue.len() < 2 || !self.settled())
    }

    /// Remember a failed assignment until it is old news or the user speaks up.
    fn fail(&mut self, mode: turn::Mode, sequence: bool, from: (String, String), to: (String, String), why: &str) {
        let same = |f: &Failed| (f.mode, f.sequence) == (mode, sequence) && f.from_id == from.0 && f.to_id == to.0;
        let old = self.failed.iter().position(same);
        let old = old.and_then(|n| self.failed.remove(n)).filter(Failed::fresh);
        self.failed.push_back(Failed {
            mode,
            sequence,
            from_id: from.0,
            from: from.1,
            to_id: to.0,
            to: to.1,
            why: clip(why, 200),
            tries: old.map_or(0, |f| f.tries) + 1,
            at: Instant::now(),
        });
        if self.failed.len() > MAX_FAILED {
            self.failed.pop_front();
        }
    }

    /// Grows while the set gets better prepared.
    fn progress(&self) -> usize {
        self.queue.len() + self.queue.iter().filter(|p| p.armed || p.approved).count()
    }
}

impl Agent {
    pub fn new(tx: broadcast::Sender<Arc<str>>) -> Self {
        let now = Instant::now();
        Self {
            inner: Mutex::new(Inner {
                activity: activity::Log::default(),
                skip: None,
                held: None,
                pace: turn::Pace::default(),
                failed: VecDeque::new(),
                live: None,
                ran_out: false,
                follow_up: false,
                enabled: true,
                status: "Ready for a request".into(),
                messages: VecDeque::new(),
                next_message: 1,
                streaming: None,
                last_frame: now,
                error: None,
                queue: Vec::new(),
                next_transition: 1,
                recent: VecDeque::new(),
                requests: Default::default(),
                played: VecDeque::new(),
                user_load: None,
                reply_due: false,
                touched: false,
                reason: "The set started.".into(),
                not_before: now,
                quiet_until: now,
                failures: 0,
                stalls: 0,
            }),
            epoch: watch::channel(0).0,
            tx,
            decoding: Arc::default(),
            #[cfg(test)]
            script: Mutex::new(None),
        }
    }

    fn configured(&self) -> bool {
        #[cfg(test)]
        return self.script.lock().is_some();
        #[cfg(not(test))]
        provider::configured()
    }

    // ------------------------------------------------------------ state

    fn view(&self, i: &Inner) -> AgentState {
        AgentState {
            activity_version: i.activity.version,
            activity_count: i.activity.total,
            enabled: i.enabled,
            configured: self.configured(),
            status: i.status.clone(),
            messages: i.messages.iter().cloned().collect(),
            queue: i
                .queue
                .iter()
                .map(|p| QueueItem {
                    mode: p.mode,
                    source_title: p.source_title.clone(),
                    title: p.title.clone(),
                    idea: p.idea.clone(),
                    start_beat: p.plan.start_beat,
                    length_beats: p.plan.length_beats,
                    armed: p.armed,
                })
                .collect(),
            requests: i.requests_view(),
            call_url: i.requests.call_url(),
            error: i.error.clone(),
        }
    }

    pub fn state(&self) -> AgentState {
        self.view(&self.inner.lock())
    }

    /// The WebSocket frame for a client that just connected.
    pub fn frame(&self) -> String {
        Self::encode(&self.state())
    }

    fn encode(state: &AgentState) -> String {
        serde_json::json!({ "type": "agent", "agent": state }).to_string()
    }

    /// Takes the guarded state so frames go out in the order they were made.
    fn publish(&self, i: &mut Inner) {
        i.last_frame = Instant::now();
        if self.tx.receiver_count() > 0 {
            let _ = self.tx.send(Self::encode(&self.view(i)).into());
        }
    }

    fn set_status(&self, status: impl Into<String>) {
        let status = status.into();
        let mut i = self.inner.lock();
        if i.status != status {
            i.status = status;
            self.publish(&mut i);
        }
    }

    fn interrupt(&self, held: &mut Inner) {
        if held.queue.first().is_some_and(|p| p.opening && !p.armed) {
            held.queue.clear();
        }
        self.epoch.send_modify(|e| *e += 1);
    }

    // ------------------------------------------------------------ user input

    pub fn message(&self, text: &str) -> Result<AgentState, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Write a message first.".into());
        }
        if text.chars().count() > MAX_INPUT_CHARS {
            return Err(format!("Keep messages under {MAX_INPUT_CHARS} characters."));
        }
        if !self.configured() {
            return Err("Add an API key to talk to the DJ.".into());
        }
        let mut i = self.inner.lock();
        i.push(Role::User, text.into());
        i.reply_due = true;
        i.ran_out = false;
        i.touched = false;
        // They may well ask for another try.
        i.failed.clear();
        i.reason = "The user wrote a message.".into();
        (i.failures, i.stalls) = (0, 0);
        i.not_before = Instant::now();
        i.quiet_until = i.not_before;
        self.interrupt(&mut i);
        self.publish(&mut i);
        Ok(self.view(&i))
    }

    pub fn set_enabled(&self, app: &App, enabled: bool) -> AgentState {
        let mut engine = app.engine.lock();
        let mut i = self.inner.lock();
        if i.enabled != enabled {
            i.enabled = enabled;
            i.error = None;
            (i.failures, i.stalls) = (0, 0);
            i.not_before = Instant::now();
            i.reason = "The user turned continuous mode on.".into();
            self.interrupt(&mut i);
            if !enabled {
                i.skip = None;
                i.ran_out = false;
                // Finish what the crowd already hears. Drop everything else.
                let running = engine.performance_active() && i.queue.first().is_some_and(|p| p.started(&engine));
                if running {
                    i.queue.truncate(1);
                } else {
                    if i.queue.first().is_some_and(|p| p.armed) {
                        engine.cancel_performance();
                    }
                    i.queue.clear();
                }
                i.status = "Off".into();
            }
            self.publish(&mut i);
        }
        self.view(&i)
    }

    /// The user (or something they scheduled) is about to use the controls. An armed transition
    /// survives if the engine thinks it can, but the DJ always takes another look.
    pub fn manual(&self, cmd: &Command) {
        let mut i = self.inner.lock();
        if let Command::Load { deck, track_id } = cmd {
            i.user_load = Some((*deck, track_id.clone()));
        }
        let detail = match cmd {
            Command::Schedule { .. } => "schedule".into(),
            _ => serde_json::to_string(cmd).unwrap_or_default(),
        };
        i.reason = format!("The user used the controls: {}", clip(&detail, 200));
        i.touched = true;
        i.skip = None;
        // The booth isn't what the DJ approved the later plans for any more.
        let harmless = matches!(cmd, Command::SetParam { param: Param::MasterVolume, .. } | Command::SetQuantize { .. });
        if !harmless {
            i.queue.iter_mut().for_each(|p| p.approved = false);
        }
        let now = Instant::now();
        i.quiet_until = now + QUIET;
        if i.failures == 0 {
            i.not_before = now;
        }
        self.interrupt(&mut i);
    }

    // ------------------------------------------------------------ streamed replies

    fn open_reply(&self) {
        self.inner.lock().streaming = None;
    }

    fn stream(&self, delta: &str) {
        let mut i = self.inner.lock();
        let id = match i.streaming {
            Some(id) => id,
            None if delta.trim().is_empty() => return,
            None => i.push(Role::Assistant, String::new()),
        };
        i.streaming = Some(id);
        if let Some(m) = i.messages.iter_mut().find(|m| m.id == id) {
            let room = MAX_MESSAGE_CHARS.saturating_sub(m.text.chars().count());
            m.text.extend(delta.chars().take(room));
        }
        if i.last_frame.elapsed() >= STREAM_INTERVAL {
            self.publish(&mut i);
        }
    }

    /// Settle the streamed message on its final text, or remove it when there is none.
    fn close_reply(&self, text: Option<&str>) {
        let text = clip(text.unwrap_or_default().trim(), MAX_MESSAGE_CHARS);
        let mut i = self.inner.lock();
        match (i.streaming.take(), text.is_empty()) {
            (None, true) => return,
            (None, false) => {
                i.push(Role::Assistant, text);
            }
            (Some(id), true) => i.messages.retain(|m| m.id != id),
            (Some(id), false) => {
                if let Some(m) = i.messages.iter_mut().find(|m| m.id == id) {
                    m.text = text;
                }
            }
        }
        self.publish(&mut i);
    }

    // ------------------------------------------------------------ conductor

    fn next_step(&self, app: &App) -> Step {
        let facts = Facts::read(&app.engine.lock());
        let configured = self.configured();
        let mut guard = self.inner.lock();
        let i = &mut *guard;
        let queued = i.queue.len();
        i.reconcile(&facts);
        let now = Instant::now();
        let current = i.current(&facts);
        let silent = facts.decks.iter().all(|d| !d.playing && !d.loading) && !facts.performing;
        if let Ok(d) = current {
            i.live = facts.deck(d).track.clone().map(|id| (d, id));
            i.ran_out = false;
        } else if let Some((d, id)) = i.live.take_if(|_| silent) {
            let d = facts.deck(d);
            // Not when the user stopped it.
            if i.enabled && !i.reply_due && d.ended && d.track.as_ref() == Some(&id) {
                i.ran_out = true;
                i.touched = false;
                i.reason = "The music ran out with nothing planned. Start something now.".into();
                (i.failures, i.stalls, i.not_before) = (0, 0, now);
            }
        }
        let wake = i.not_before.max(i.quiet_until);
        let mut changed = i.requests.expire_line();
        if let Some(id) = current.ok().and_then(|d| facts.deck(d).track.as_ref()) {
            if i.played.back() != Some(id) {
                i.played.push_back(id.clone());
                if i.played.len() > MAX_PLAYED {
                    i.played.pop_front();
                }
            }
            changed |= i.requests.fulfil(id);
        }
        let mut step = Step::Wait(POLL);
        let status = if !configured {
            "Add an API key to start".into()
        } else if !i.enabled && !i.reply_due && !i.owes_approval() {
            "Off".into()
        } else if let (Err(why), false) = (current, i.may_start()) {
            why.into()
        } else if !i.reply_due
            && i.queue.is_empty()
            && current.is_ok_and(|d| facts.deck(d).seconds_left <= i.pace.lead(turn::Work::Handoff))
        {
            "Too late to plan a new mix".into()
        } else if !i.needs_turn() {
            match i.queue.first() {
                Some(p) if facts.deck(p.from).beat >= p.plan.start_beat => format!("Mixing into {}", p.title),
                Some(p) => format!("Waiting to mix into {}", p.title),
                None => "Waiting".into(),
            }
        } else if now < wake {
            step = Step::Wait(POLL.min(wake - now));
            if now < i.quiet_until {
                "Waiting while you mix".into()
            } else if i.failures > 0 {
                "Waiting to try again".into()
            } else {
                "Sleeping".into()
            }
        } else {
            step = Step::Turn;
            "Thinking".to_string()
        };
        if changed || i.status != status || i.queue.len() != queued {
            i.status = status;
            self.publish(i);
        }
        step
    }

    fn finish(&self, app: &App, epoch: u64, before: usize, result: Result<End>) {
        // Waiting after a failure must not use up the time to do something about it.
        let patience = Duration::from_secs_f64(turn::rest(app, 60.0));
        let mut guard = self.inner.lock();
        let i = &mut *guard;
        // Something newer came in right at the end: it already decided what happens next.
        if *self.epoch.borrow() != epoch {
            return;
        }
        let now = Instant::now();
        match result {
            Ok(end) => {
                let moved = i.reply_due || i.progress() > before;
                i.reply_due = false;
                i.ran_out = false;
                i.follow_up = false;
                i.touched = false;
                i.requests.considered();
                i.failures = 0;
                i.error = None;
                i.stalls = if moved { 0 } else { i.stalls + 1 };
                i.not_before = now
                    + match end {
                        End::Sleep(d) => d,
                        End::Done if moved => Duration::from_secs(1).min(backoff(1)),
                        End::Done => backoff(i.stalls + 2).min(patience),
                    };
            }
            Err(e) => {
                i.failures += 1;
                let text = clip(&format!("{e:#}"), 300);
                tracing::warn!("AI DJ: {text}");
                i.error = Some(text);
                i.not_before = now + backoff(i.failures).min(patience);
                if i.failures >= MAX_REPLY_FAILURES {
                    i.reply_due = false;
                    i.ran_out = false;
                    i.follow_up = false;
                }
            }
        }
        self.publish(i);
    }
}

/// Keep the set going for as long as the server runs.
pub async fn run(app: Arc<App>) {
    // Side by side: an approved plan must be armed on time even while the DJ works on something else.
    tokio::join!(conduct(&app), turn::follow_through(&app));
}

async fn conduct(app: &Arc<App>) {
    let mut stale = app.agent.epoch.subscribe();
    loop {
        let epoch = *stale.borrow_and_update();
        let wait = match app.agent.next_step(app) {
            Step::Wait(d) => d,
            Step::Turn => {
                let before = app.agent.inner.lock().progress();
                // Dropping the turn aborts its requests, its child and its wait for a decode.
                tokio::select! {
                    biased;
                    _ = stale.changed() => {
                        // Never carry an interrupted fragment into the next conversation.
                        app.agent.close_reply(None);
                    }
                    r = turn::run(app, epoch) => app.agent.finish(app, epoch, before, r),
                }
                continue;
            }
        };
        tokio::select! {
            _ = stale.changed() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
}
