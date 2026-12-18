//! The conductor against a scripted model, a real engine rendered by hand and synthetic songs.

use std::future::{pending, IntoFuture};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use dj_core::protocol::{Command, DeckId, Param};
use dj_core::Engine;
use futures_util::future::BoxFuture;
use futures_util::FutureExt;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::library::Library;
use crate::stems::{StemConfig, StemService};

const RATE: u32 = 16_000;

// ---------------------------------------------------------------- scripted model

#[derive(Clone)]
pub struct Request {
    messages: Vec<Value>,
    tools: Vec<String>,
    audio: Vec<String>,
}

impl Request {
    fn is_child(&self) -> bool {
        self.tools.iter().any(|t| t == "submit_transition")
    }

    /// The booth update (main) or the assignment (child).
    fn context(&self) -> Value {
        self.messages
            .iter()
            .filter(|m| m["role"] == "user")
            .filter_map(|m| serde_json::from_str::<Value>(m["content"].as_str()?).ok())
            .find(|v| v["type"].is_string())
            .expect("context message")
    }

    fn results(&self) -> Vec<Value> {
        self.messages
            .iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| serde_json::from_str(m["content"].as_str().unwrap()).unwrap())
            .collect()
    }
}

pub type Script = Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Value>> + Send + Sync>;

pub async fn complete(
    app: &Arc<App>,
    messages: &[Value],
    tools: &[Value],
    audio: &[String],
    mut on_delta: impl FnMut(&str) + Send,
) -> Result<Value> {
    let script = app.agent.script.lock().clone().expect("script");
    let tools = tools.iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect();
    let reply = script(Request { messages: messages.to_vec(), tools, audio: audio.to_vec() }).await?;
    for word in reply["content"].as_str().unwrap_or_default().split_inclusive(' ') {
        on_delta(word);
        tokio::task::yield_now().await;
    }
    Ok(reply)
}

fn say(text: &str) -> Value {
    json!({ "role": "assistant", "content": text })
}

fn use_tool(name: &str, args: Value) -> Value {
    json!({ "role": "assistant", "content": null, "tool_calls": [
        { "id": "call", "type": "function", "function": { "name": name, "arguments": args.to_string() } }
    ]})
}

/// A bass swap over 16 beats.
fn plan_json(from: &str, to: &str, start_beat: f64) -> Value {
    let param = |kind: &str, deck: &str| json!({ "kind": kind, "deck": deck });
    json!({ "start_beat": start_beat, "cue_seconds": 0.0, "length_beats": 16, "moves": [
        { "at": 0, "command": { "type": "set_param", "param": param("eq_low", to), "value": -40 } },
        { "at": 0, "command": { "type": "ramp", "param": param("volume", to), "to": 1, "duration": { "unit": "beats", "value": 8 } } },
        { "at": 8, "command": { "type": "set_param", "param": param("eq_low", from), "value": -40 } },
        { "at": 8, "command": { "type": "reset_channel", "deck": to } },
    ]})
}

/// What a sensible child answers.
fn submit(r: &Request) -> Value {
    let c = r.context();
    let deck = |k: &str| c[k].as_str().unwrap().to_string();
    let plan = plan_json(&deck("outgoing_deck"), &deck("incoming_deck"), c["earliest_start_beat"].as_f64().unwrap());
    use_tool("submit_transition", json!({ "idea": format!("Swap into {}", c["incoming"]["title"]), "plan": plan }))
}

/// Keeps both slots filled, like the real prompt asks for.
fn conductor(r: &Request) -> Value {
    if r.is_child() {
        return submit(r);
    }
    let results = r.results();
    let booth = results.last().map_or_else(|| r.context()["now"].clone(), |v| v["now"].clone());
    let transitions = booth["transitions"].as_array().unwrap().clone();
    match transitions.first() {
        Some(t) if t["status"] == "proposed" => use_tool("approve_transition", json!({ "id": t["id"] })),
        _ if transitions.len() < 2 => {
            let next = r.context()["shortlist"].as_array().unwrap().iter().map(|s| s["track_id"].clone())
                .find(|id| transitions.is_empty() || !booth.to_string().contains(id.as_str().unwrap()));
            match next {
                Some(id) => use_tool("plan_transition", json!({ "track_id": id, "request": "Say \"hi\"\n# Not a heading" })),
                None => say("Out of songs."),
            }
        }
        _ => say("Two ideas are lined up."),
    }
}

// ---------------------------------------------------------------- fixture

/// Four 120 s songs with a kick at 120 BPM, analyzed once for all tests.
fn songs_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("djagent-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let library = Library::new(root.join("library"), root.join("data")).unwrap();
        for (n, name) in ["One", "Two", "Three", "Four"].iter().enumerate() {
            let pcm: Vec<u8> = (0..RATE * 120)
                .flat_map(|i| {
                    let t = (i % (RATE / 2)) as f32 / RATE as f32;
                    let kick = (-t * 30.0).exp() * (t * std::f32::consts::TAU * (60.0 + n as f32)).sin();
                    ((kick * 24000.0) as i16).to_le_bytes()
                })
                .collect();
            let mut wav = Vec::with_capacity(pcm.len() + 44);
            wav.extend(b"RIFF");
            wav.extend((pcm.len() as u32 + 36).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend(16u32.to_le_bytes());
            wav.extend([1u16, 1].map(u16::to_le_bytes).concat());
            wav.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
            wav.extend([2u16, 16].map(u16::to_le_bytes).concat());
            wav.extend(b"data");
            wav.extend((pcm.len() as u32).to_le_bytes());
            wav.extend(pcm);
            std::fs::write(library.dir.join(format!("{name}.wav")), wav).unwrap();
        }
        for id in library.scan().unwrap() {
            let t = library.analyze_blocking(&id).unwrap();
            assert!((t.bpm - 120.0).abs() < 0.1 && t.duration > 119.0, "{t:?}");
        }
        root
    })
}

struct Booth {
    app: Arc<App>,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Booth {
    /// No key until `script` is called.
    fn new() -> Self {
        let root = songs_dir();
        let library = Library::new(root.join("library"), root.join("data")).unwrap();
        library.scan().unwrap();
        let stems = StemService::new(StemConfig::from_env(root, &root.join("data")));
        let app = App::new(Arc::new(Mutex::new(Engine::new(RATE))), library, stems);
        Self { app, requests: Arc::default() }
    }

    fn script(&self, f: impl Fn(Request, usize) -> BoxFuture<'static, Result<Value>> + Send + Sync + 'static) {
        let seen = self.requests.clone();
        *self.app.agent.script.lock() = Some(Arc::new(move |r| {
            let n = {
                let mut seen = seen.lock();
                seen.push(r.clone());
                seen.len()
            };
            f(r, n)
        }));
    }

    fn answers(&self, f: impl Fn(Request, usize) -> Result<Value> + Send + Sync + 'static) {
        self.script(move |r, n| std::future::ready(f(r, n)).boxed());
    }

    fn start(&self) {
        tokio::spawn(run(self.app.clone()));
    }

    fn id(&self, title: &str) -> String {
        self.app.library.tracks().into_iter().find(|t| t.title == title).unwrap().id
    }

    async fn load(&self, deck: DeckId, title: &str) {
        assert!(self.app.execute(Command::Load { deck, track_id: self.id(title) }).ok);
        self.until("loaded", |b| !b.app.engine.lock().deck(deck).loading).await;
    }

    /// Put "One" on deck A.
    async fn play_one(&self) {
        self.load(DeckId::A, "One").await;
        assert!(self.app.execute(Command::Play { deck: DeckId::A }).ok);
    }

    fn render(&self, seconds: f64) {
        let mut buf = [[0.0; 2]; 512];
        for _ in 0..(seconds * RATE as f64 / 512.0).ceil() as usize {
            self.app.engine.lock().render(&mut buf);
        }
    }

    async fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "timed out waiting for: {what}; {:?}", self.app.agent.state());
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// The number of requests after things had time to calm down.
    async fn settled(&self) -> usize {
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.requests.lock().len()
    }

    fn on(&self, deck: DeckId) -> Option<String> {
        self.app.engine.lock().loaded_track_id(deck).map(String::from)
    }

    fn performing(&self) -> bool {
        self.app.engine.lock().performance_active()
    }

    fn prepared(&self) -> bool {
        self.performing() && self.app.agent.state().queue.len() == 2
    }

    fn state(&self) -> AgentState {
        self.app.agent.state()
    }
}

// ---------------------------------------------------------------- conductor

#[tokio::test(flavor = "multi_thread")]
async fn never_calls_the_model_without_a_key_or_a_playing_song() {
    let b = Booth::new();
    b.start();
    b.play_one().await;
    b.until("asks for a key", |b| b.state().status == "Add an API key to start").await;
    assert!(!b.state().configured && b.state().enabled);
    assert!(b.app.agent.message("hello").is_err());

    b.app.execute(Command::Pause { deck: DeckId::A });
    b.render(0.1);
    b.answers(|r, _| Ok(conductor(&r)));
    assert_eq!(b.settled().await, 0);
    assert_eq!(b.state().status, "Ready for a request");
}

#[tokio::test(flavor = "multi_thread")]
async fn chats_while_idle_and_streams_the_reply() {
    let b = Booth::new();
    b.answers(|r, _| {
        assert_eq!(r.context()["reply_to_user"], true);
        Ok(say("Ask me to start a set or press play."))
    });
    let mut frames = b.app.tx.subscribe();
    b.start();
    b.app.agent.message("  how do I start?  ").unwrap();
    b.until("a reply", |b| b.state().messages.last().is_some_and(|m| m.text.ends_with("play."))).await;
    assert_eq!(b.settled().await, 1);
    let s = b.state();
    assert_eq!((s.messages.len(), s.messages[0].text.as_str()), (2, "how do I start?"));
    assert_eq!(s.messages[1].role, Role::Assistant);

    let mut texts = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        let v: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(v["type"], "agent");
        texts.push(v["agent"]["messages"][1]["text"].as_str().unwrap_or_default().to_string());
    }
    assert!(texts.iter().any(|t| !t.is_empty() && !t.ends_with("play.")), "no partial text in {texts:?}");
    assert_eq!(texts.last().unwrap(), "Ask me to start a set or press play.");
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_two_transitions_ahead() {
    let b = Booth::new();
    b.answers(|r, _| Ok(conductor(&r)));
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let calls = b.settled().await;

    // Fully prepared: nothing more is spent, and the second song isn't on a deck yet.
    assert_eq!(b.settled().await, calls);
    let one = b.id("One");
    let two = b.on(DeckId::B).expect("the next song is loaded");
    assert_eq!(b.on(DeckId::A), Some(one.clone()));
    assert!(!b.app.engine.lock().deck(DeckId::B).playing);

    let seen = b.requests.lock().clone();
    let children: Vec<_> = seen.iter().filter(|r| r.is_child()).collect();
    assert_eq!(children.len(), 2);
    let three = children[1].audio[1].clone();
    assert_eq!(children[0].audio, [one, two.clone()]);
    assert_eq!(children[1].audio, [two.clone(), three.clone()]);
    for c in &children {
        assert_eq!(c.messages.len(), 2, "a child starts fresh");
        assert_eq!(c.tools, ["submit_transition", "check_timing", "preview_alignment"]);
        let system = c.messages[0]["content"].as_str().unwrap();
        assert!(system.contains(r#""Say \"hi\"\n# Not a heading""#), "the brief stays one JSON string");
        assert!(c.context()["now"]["decks"]["a"]["seconds_left"].is_number());
        assert!(!c.messages[1].to_string().contains("shortlist"));
    }
    assert!(seen.iter().filter(|r| !r.is_child()).all(|r| r.audio.is_empty()));

    // Play through the first one. The second is only now offered, with its plan, and then armed.
    b.render(63.0);
    assert!(b.app.engine.lock().deck(DeckId::B).playing);
    b.until("the next one is armed", |b| b.on(DeckId::A) == Some(three.clone()) && b.performing()).await;
    let seen = b.requests.lock().clone();
    let woken = seen[calls].context();
    assert_eq!(woken["reason"], "The transition finished.");
    assert!(woken["now"]["transitions"][0]["plan"]["moves"].is_array());
    assert_eq!(woken["recent"].as_array().unwrap().len(), 1);
    b.render(0.1);
    assert!(b.app.engine.lock().deck(DeckId::B).playing);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prepared_dj_may_finish_without_a_word() {
    let b = Booth::new();
    b.answers(|r, _| {
        let reply = conductor(&r);
        if reply["tool_calls"].is_array() { Ok(reply) } else { Err(provider::Empty.into()) }
    });
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let calls = b.settled().await;
    assert_eq!(b.settled().await, calls, "nothing is retried");
    let s = b.state();
    assert!(s.error.is_none() && s.messages.is_empty(), "{s:?}");
    assert!(s.status.starts_with("Waiting to mix into"), "{}", s.status);

    // Someone who asks still gets an answer or an error.
    b.app.agent.message("what's next?").unwrap();
    b.until("an error", |b| b.state().error.is_some()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_proposals_never_touch_the_decks() {
    let b = Booth::new();
    let two = b.id("Two");
    b.answers(move |r, n| {
        Ok(match (r.is_child(), n) {
            (true, 2) => say("I'd rather chat."),
            (true, 3) => use_tool("submit_transition", json!({ "idea": "Half a plan" })),
            (true, _) => {
                use_tool("submit_transition", json!({ "idea": "Too early", "plan": plan_json("a", "b", 0.0) }))
            }
            (false, 1) => use_tool("plan_transition", json!({ "track_id": two })),
            (false, _) if r.results().len() == 1 => {
                let e = r.results()[0]["error"].as_str().unwrap().to_string();
                assert!(e.contains("too early"), "{e}");
                use_tool("sleep", json!({ "seconds": 300 }))
            }
            _ => say("ok"),
        })
    });
    b.start();
    b.play_one().await;
    b.until("main heard about it", |b| b.requests.lock().len() >= 5).await;
    assert_eq!(b.requests.lock().iter().filter(|r| r.is_child()).count(), 3);
    assert_eq!((b.on(DeckId::B), b.performing(), b.state().queue.len()), (None, false, 0));
    b.render(0.1);
    assert!(b.app.engine.lock().deck(DeckId::A).playing);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_aborts_the_child() {
    let b = Booth::new();
    let (dropped, two) = (Arc::new(()), b.id("Two"));
    let token = dropped.clone();
    b.script(move |r, n| {
        if r.is_child() {
            let token = token.clone();
            return async move {
                let _held = token;
                pending().await
            }
            .boxed();
        }
        let reply = if n == 1 { use_tool("plan_transition", json!({ "track_id": two })) } else { say("Sure, slower it is.") };
        std::future::ready(Ok(reply)).boxed()
    });
    b.start();
    b.play_one().await;
    b.until("the child is listening", |_| Arc::strong_count(&dropped) == 3).await;
    assert_eq!(b.state().status, "Planning the mix into Two");
    b.app.agent.message("something slower").unwrap();
    b.until("an answer", |b| b.state().messages.len() == 2).await;
    assert_eq!(Arc::strong_count(&dropped), 2, "the child's request was dropped");
    let last = b.requests.lock()[2].context();
    assert_eq!((last["reply_to_user"].clone(), last["reason"].clone()), (json!(true), json!("The user wrote a message.")));
    assert_eq!(b.on(DeckId::B), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_manual_load_beats_a_decode_in_progress() {
    let b = Booth::new();
    let two = b.id("Two");
    b.answers(move |r, n| {
        Ok(match n {
            1 => use_tool("plan_transition", json!({ "track_id": two })),
            2 => submit(&r),
            3 => use_tool("approve_transition", json!({ "id": r.results()[0]["result"]["id"] })),
            _ => say("Your pick."),
        })
    });
    let decoder = b.app.agent.decoding.clone().lock_owned().await;
    b.start();
    b.play_one().await;
    b.until("approved", |b| b.state().status == "Loading Two").await;
    let before = b.requests.lock().len();
    b.load(DeckId::B, "Three").await;
    drop(decoder);
    b.until("another look", |b| b.requests.lock().len() > before).await;
    assert_eq!((b.on(DeckId::B), b.performing()), (Some(b.id("Three")), false));
    let next = b.requests.lock()[before].context();
    assert_eq!(next["now"]["user_loaded_track_id"], json!(b.id("Three")));
}

#[tokio::test(flavor = "multi_thread")]
async fn arming_rechecks_the_epoch_and_the_deck_under_the_lock() {
    let b = Booth::new();
    b.play_one().await;
    let app = &b.app;
    let submission = |id: u64| Planned {
        opening: false,
        start_bpm: 120.0,
        mode: turn::Mode::Transition,
        id,
        from: DeckId::A,
        source_id: b.id("One"),
        source_title: "One".into(),
        track_id: b.id("Two"),
        title: "Two".into(),
        idea: "x".into(),
        plan: serde_json::from_value(plan_json("a", "b", 32.0)).unwrap(),
        armed: false,
        approved: false,
        sequence: None,
    };
    let epoch = *app.agent.epoch.borrow();
    app.agent.inner.lock().queue = vec![submission(1)];
    assert!(turn::approve(app, epoch + 1, 1).await.is_err());
    assert_ne!(b.state().status, "Loading Two");
    assert_eq!((b.on(DeckId::B), b.performing()), (None, false));

    // The deck is claimed by someone else while decoding.
    let decoder = app.agent.decoding.clone().lock_owned().await;
    let (worker, claimer) = (app.clone(), app.clone());
    let approval = tokio::spawn(async move { turn::approve(&worker, epoch, 1).await });
    b.until("decoding", |b| b.state().status == "Loading Two").await;
    {
        let _engine = claimer.engine.lock();
        claimer.claim_deck(DeckId::B);
    }
    drop(decoder);
    assert!(approval.await.unwrap().unwrap_err().contains("free deck"));
    assert_eq!((b.on(DeckId::B), b.performing()), (None, false));

    // Too late by the time it is approved.
    b.render(20.0);
    let e = turn::approve(app, epoch, 1).await.unwrap_err();
    assert!(e.starts_with("rejected"), "{e}");
    assert_eq!((b.on(DeckId::B), b.state().queue.len()), (None, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_manual_input_wakes_the_dj() {
    let b = Booth::new();
    b.answers(|r, _| Ok(conductor(&r)));
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let calls = b.settled().await;

    // Harmless: the armed plan survives, but the DJ looks at the new state once.
    b.app.execute(Command::SetParam { param: Param::MasterVolume, value: 0.5 });
    b.until("a look", |b| b.requests.lock().len() > calls).await;
    assert!(b.settled().await == calls + 1 && b.prepared());
    let context = b.requests.lock()[calls].context();
    assert!(context["reason"].as_str().unwrap().contains("master_volume"));
    assert_eq!(context["now"]["mixer"]["master_volume"], 0.5);

    // Taking over a channel cancels it, and the DJ plans again.
    b.app.execute(Command::SetParam { param: Param::EqLow { deck: DeckId::A }, value: -10.0 });
    assert!(!b.performing());
    b.until("planned again", |b| b.requests.lock().len() > calls + 2 && b.prepared()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn controls_interrupt_a_sleep() {
    let b = Booth::new();
    b.answers(|_, _| Ok(use_tool("sleep", json!({ "seconds": 300 }))));
    b.start();
    b.play_one().await;
    b.until("asleep", |b| b.state().status == "Sleeping").await;
    // 300 test milliseconds. Waking takes less.
    let (calls, began) = (b.requests.lock().len(), Instant::now());
    b.app.execute(Command::SetQuantize { enabled: false });
    b.until("awake", |b| b.requests.lock().len() > calls).await;
    assert!(began.elapsed() < Duration::from_millis(250), "{:?}", began.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_off_disarms_but_still_answers() {
    let b = Booth::new();
    b.answers(|r, _| Ok(conductor(&r)));
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let s = b.app.agent.set_enabled(&b.app, false);
    assert!(!s.enabled && s.queue.is_empty() && !b.performing());
    let calls = b.settled().await;
    assert_eq!(b.settled().await, calls);
    assert_eq!(b.state().status, "Off");

    b.answers(|_, _| Ok(say("Still here.")));
    b.app.agent.message("you there?").unwrap();
    b.until("an answer", |b| b.state().messages.last().is_some_and(|m| m.text == "Still here.")).await;
    assert_eq!(b.settled().await, calls + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_off_mid_transition_lets_it_finish() {
    let b = Booth::new();
    b.answers(|r, _| Ok(conductor(&r)));
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let start = b.state().queue[0].start_beat;
    b.render(start / 2.0 + 2.0);
    let s = b.app.agent.set_enabled(&b.app, false);
    assert!(b.performing() && s.queue.len() == 1);
    b.render(10.0);
    assert!(!b.performing() && b.app.engine.lock().deck(DeckId::B).playing);
    b.until("the queue is empty", |b| b.state().queue.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_back_off_and_clear() {
    assert_eq!([1, 2, 5, 6, 40].map(|n| backoff(n).as_millis()), [2, 4, 32, 60, 60]);
    let b = Booth::new();
    b.answers(|_, _| Err(anyhow!("The model is overloaded.")));
    b.start();
    b.play_one().await;
    b.until("an error", |b| b.state().error.is_some()).await;
    assert_eq!(b.state().error.unwrap(), "The model is overloaded.");
    // At the cap there are 60 ms between turns of two attempts.
    b.until("capped", |b| b.app.agent.inner.lock().failures >= 6).await;
    let calls = b.requests.lock().len();
    assert!(b.settled().await - calls <= 10);
    assert!(b.state().messages.is_empty());
    b.answers(|_, _| Ok(say("Back.")));
    b.until("recovered", |b| b.state().error.is_none()).await;
}

// ---------------------------------------------------------------- tools and context

#[tokio::test(flavor = "multi_thread")]
async fn the_child_can_place_points_by_ear() {
    let b = Booth::new();
    b.app.agent.inner.lock().enabled = false;
    b.play_one().await;
    let two = b.id("Two");
    b.answers(move |r, n| {
        if n == 1 {
            let p = json!({ "start_seconds": 55.1, "cue_seconds": 4.2 });
            return Ok(use_tool("preview_alignment", p));
        }
        let p = r.results()[0].clone();
        let spb = 60.0 / r.context()["outgoing"]["bpm"].as_f64().unwrap();
        let (beat, secs) = (p["result"]["start_beat"].as_f64().unwrap(), p["result"]["start_seconds"].as_f64().unwrap());
        assert!(beat.fract() == 0.0 && (secs - 55.1).abs() <= spb / 2.0 + 0.01, "{p}");
        assert!((p["result"]["cue_seconds"].as_f64().unwrap() - 4.2).abs() <= spb / 2.0 + 0.01, "{p}");
        assert!(p["result"]["matched"] == true && p["requests_left"] == 2, "{p}");
        let room = p["result"]["window"]["max_beats"].as_f64().unwrap();
        assert!((127.0..=128.0).contains(&room), "{p}");
        let mut plan = plan_json("a", "b", 0.0);
        plan.as_object_mut().unwrap().remove("start_beat");
        plan["start_seconds"] = json!(55.1);
        plan["cue_seconds"] = json!(4.2);
        Ok(use_tool("submit_transition", json!({ "idea": "By ear", "plan": plan })))
    });
    let args = serde_json::from_value(json!({ "track_id": two })).unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    let proposal = turn::plan(&b.app, epoch, args, None).await.unwrap();
    let preview = b.requests.lock()[1].results()[0]["result"].clone();
    // The submission lands on exactly what the preview promised.
    assert_eq!(proposal["plan"]["start_beat"], preview["start_beat"]);
    assert_eq!(proposal["plan"]["cue_seconds"], preview["cue_seconds"]);
    assert_eq!(proposal["matched"], true);

    let stale = serde_json::from_value(json!({ "track_id": b.id("Three") })).unwrap();
    b.answers(|r, _| Ok(submit(&r)));
    assert!(turn::plan(&b.app, epoch + 1, stale, None).await.is_err());
    assert_eq!(b.state().queue.len(), 1, "a stale child can't queue anything");
}

#[test]
fn the_child_schema_is_small_and_matches_the_engine() {
    use turn::Mode;
    for (mode, min, max) in [
        (Mode::Transition, 4.0, 128.0),
        (Mode::Performance, 4.0, 1024.0),
        (Mode::Mashup, 64.0, 1024.0),
    ] {
        let tool = turn::submit_tool(mode);
        let props = &tool["function"]["parameters"]["properties"]["plan"]["properties"];
        assert_eq!(props["length_beats"]["minimum"], min);
        assert_eq!(props["length_beats"]["maximum"], max);
        assert_eq!(props["moves"]["maxItems"], 64);
    }
    let tool = turn::submit_tool(Mode::Transition);
    let text = tool.to_string();
    assert!(text.len() < 6000 && !text.contains("$ref"), "{} bytes", text.len());
    let moves = &tool["function"]["parameters"]["properties"]["plan"]["properties"]["moves"];
    assert_eq!(moves["items"]["type"], "array");
    assert_eq!(moves["items"]["maxItems"], 6);
    assert!(text.len() < 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn context_stays_bounded() {
    let b = Booth::new();
    b.play_one().await;
    for n in 0..100 {
        let command = Box::new(Command::Pause { deck: DeckId::B });
        let trigger = serde_json::from_value(json!({ "at": "deck_beat", "deck": "a", "beat": 5000 + n })).unwrap();
        b.app.execute(Command::Schedule { trigger, command, label: Some("x".repeat(5000)) });
        b.app.agent.inner.lock().push(Role::User, "y".repeat(MAX_INPUT_CHARS));
    }
    let view = booth::view(&b.app, None);
    assert_eq!((view["scheduled"].as_array().unwrap().len(), view["scheduled_total"].clone()), (4, json!(100)));
    assert_eq!(view["scheduled"][0]["command"], "pause");
    let deck = &view["decks"]["a"];
    assert!(deck["seconds_left"].as_f64().unwrap() > 50.0 && deck["track"]["title"] == "One" && deck["eq"]["low"] == 0.0);
    assert!(view.to_string().len() < 5000, "{}", view.to_string().len());
    assert_eq!(b.state().messages.len(), MAX_MESSAGES);
    assert!(b.app.agent.message(&"z".repeat(MAX_INPUT_CHARS + 1)).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn http_and_websocket_contract() {
    let b = Booth::new();
    b.answers(|_, _| Ok(say("Hi.")));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, crate::http::router(crate::sessions::Sessions::shared(b.app.clone()), None)).into_future());
    let send = |method: &'static str, body: &'static str| async move {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let len = body.len();
        let head = format!("{method} /api/agent HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {len}\r\n\r\n{body}");
        s.write_all(head.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str::<Value>(body).unwrap())
    };
    let (status, v) = send("GET", "").await;
    assert_eq!((status, &v["enabled"], &v["configured"], &v["error"]), (200, &json!(true), &json!(true), &Value::Null));
    let (status, v) = send("POST", r#"{"message":"hi"}"#).await;
    assert_eq!((status, &v["messages"][0]), (200, &json!({ "id": 1, "role": "user", "text": "hi" })));
    assert_eq!(send("POST", r#"{"enabled":false}"#).await.1["enabled"], false);
    for bad in [r#"{"message":"  "}"#, "{}", "nope"] {
        let (status, v) = send("POST", bad).await;
        assert!(status == 400 && v["error"].is_string(), "{bad}: {status} {v}");
    }

    let mut ws = tokio::net::TcpStream::connect(addr).await.unwrap();
    ws.write_all(b"GET /api/ws HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").await.unwrap();
    let mut seen = Vec::new();
    let read = async {
        while !String::from_utf8_lossy(&seen).contains(r#""type":"agent""#) {
            assert!(ws.read_buf(&mut seen).await.unwrap() > 0);
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read).await.expect("agent state on connect");
}

#[tokio::test(flavor = "multi_thread")]
async fn cannot_approve_a_guessed_id_in_the_planning_batch() {
    let b = Booth::new();
    b.play_one().await;
    let two = b.id("Two");
    b.answers(move |r, _| {
        if r.is_child() {
            return Ok(submit(&r));
        }
        if r.results().is_empty() {
            let mut answer = use_tool("plan_transition", json!({"track_id":two}));
            let mut guess = use_tool("approve_transition", json!({"id":1}))["tool_calls"][0].take();
            guess["id"] = json!("guess");
            answer["tool_calls"].as_array_mut().unwrap().push(guess);
            return Ok(answer);
        }
        assert!(r.results()[1]["error"].as_str().unwrap().contains("Review"));
        Ok(say("Waiting for review"))
    });
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    assert_eq!(b.state().queue.len(), 1);
    assert!(!b.performing());
    assert_eq!(b.on(DeckId::B), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_request_can_start_music_and_plan_without_manual_input() {
    let b = Booth::new();
    let (one, two) = (b.id("One"), b.id("Two"));
    b.answers(move |r, _| {
        if r.is_child() {
            assert_eq!(r.audio, [one.clone(), two.clone()]);
            return Ok(submit(&r));
        }
        assert!(r.audio.is_empty());
        let results = r.results();
        if results.is_empty() {
            assert!(r.tools.iter().any(|name| name == "start_set"));
            return Ok(use_tool("start_set", json!({"track_id": one, "volume": 0.72})));
        }
        let result = results.last().unwrap();
        assert!(result["error"].is_null(), "{result}");
        let deck = &result["now"]["decks"]["a"];
        assert_eq!(deck["playing"], true);
        assert_eq!(deck["volume"], 0.72);
        Ok(match results.len() {
            1 => use_tool("plan_transition", json!({"track_id": two})),
            2 => use_tool("approve_transition", json!({"id": result["result"]["id"]})),
            _ => use_tool("sleep", json!({"seconds": 300})),
        })
    });
    b.start();
    b.app.agent.message("make a nice house set").unwrap();
    b.until("first handoff armed", Booth::performing).await;
    assert_eq!(b.on(DeckId::A), Some(b.id("One")));
    assert_eq!(b.on(DeckId::B), Some(b.id("Two")));
    b.render(0.1);
    let state = b.app.engine.lock().peek();
    assert!(state.decks[0].playing && !state.decks[1].playing);
    assert_eq!(state.master_volume, 0.9);
}

#[tokio::test(flavor = "multi_thread")]
async fn cue_and_adjust_an_idle_channel_without_starting_playback() {
    let b = Booth::new();
    let one = b.id("One");
    b.answers(move |r, n| {
        if let Some(result) = r.results().last() {
            assert!(result["error"].is_null(), "{result}");
        }
        Ok(match n {
            1 => use_tool("load_song", json!({"track_id": one, "deck": "b"})),
            2 => use_tool("set_channel_volume", json!({"deck": "b", "volume": 0.6})),
            _ => say("Cued on B.")
        })
    });
    b.start();
    b.app.agent.message("Cue One on B at 60%, don't play yet").unwrap();
    b.until("cue confirmed", |b| b.state().messages.last().is_some_and(|m| m.text == "Cued on B.")).await;
    let state = b.app.engine.lock().peek();
    assert!(state.decks.iter().all(|d| !d.playing));
    assert_eq!(state.decks[1].volume, 0.6);
    assert_eq!(b.on(DeckId::B), Some(b.id("One")));
    assert_eq!(b.on(DeckId::A), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_input_cancels_pending_startup() {
    let b = Booth::new();
    let one = b.id("One");
    let hold = b.app.agent.decoding.clone().lock_owned().await;
    b.answers(move |_, n| Ok(if n == 1 {
        use_tool("start_set", json!({"track_id": one}))
    } else {
        say("Standing by.")
    }));
    b.start();
    b.app.agent.message("Play One").unwrap();
    b.until("opener requested", |b| !b.requests.lock().is_empty()).await;
    b.app.execute(Command::SetParam { param: Param::Volume { deck: DeckId::A }, value: 0.4 });
    drop(hold);
    b.until("new turn", |b| b.requests.lock().len() >= 2).await;
    assert!(!b.requests.lock()[1].tools.iter().any(|name| name == "start_set"));
    let state = b.app.engine.lock().peek();
    assert!(state.decks.iter().all(|d| !d.playing && d.track.is_none()));
    assert_eq!(state.decks[0].volume, 0.4);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_commands_cannot_bypass_the_transition_workflow() {
    let b = Booth::new();
    b.play_one().await;
    let two = b.id("Two");
    b.answers(move |r, n| {
        assert!(!r.tools.iter().any(|name| matches!(name.as_str(), "start_set" | "load_song" | "set_channel_volume")));
        if let Some(result) = r.results().last() {
            assert!(result["error"].is_string(), "{result}");
        }
        Ok(match n {
            1 => use_tool("start_set", json!({"track_id": two})),
            2 => use_tool("load_song", json!({"track_id": two})),
            3 => use_tool("set_channel_volume", json!({"deck": "a", "volume": 0.1})),
            _ => say("Keeping this track playing."),
        })
    });
    b.app.agent.message("Play Two next").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    assert_eq!(b.requests.lock().len(), 4);
    let state = b.app.engine.lock().peek();
    assert_eq!(b.on(DeckId::A), Some(b.id("One")));
    assert_eq!(state.decks[0].volume, 1.0);
    assert!(state.decks[0].playing && state.decks[1].track.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn starting_a_cued_song_respects_its_level_and_a_later_manual_pause() {
    let b = Booth::new();
    b.load(DeckId::B, "One").await;
    b.app.execute(Command::SetParam { param: Param::Volume { deck: DeckId::B }, value: 0.6 });
    b.app.execute(Command::SetParam { param: Param::Crossfader, value: -1.0 });
    let one = b.id("One");
    b.answers(move |_, n| Ok(if n == 1 {
        use_tool("start_set", json!({"track_id": one}))
    } else {
        say("Playing One.")
    }));
    b.app.agent.message("Play the song on B.").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    let state = b.app.engine.lock().peek();
    assert!(state.decks[1].playing && state.decks[0].track.is_none());
    assert_eq!(state.decks[1].volume, 0.6);
    assert_eq!(state.crossfader, 0.0);
    b.app.execute(Command::Pause { deck: DeckId::B });
    b.render(0.2);
    assert!(!b.app.agent.inner.lock().reply_due);
    assert!(!b.app.engine.lock().peek().decks[1].playing);
}

#[tokio::test(flavor = "multi_thread")]
async fn mashup_needs_real_overlap_then_hands_back_to_the_continuous_queue() {
    let b = Booth::new();
    // These songs are short. Even at this pace too little of the playing one is left after a correction.
    b.app.agent.inner.lock().pace.long = 30.0;
    b.play_one().await;
    b.answers(|r, n| {
        assert!(r.is_child());
        let context = r.context();
        if context["incoming"]["title"] == "Three" {
            assert_eq!(context["mode"], "transition");
            assert_eq!(context["now"]["transitions"][0]["mode"], "mashup");
            assert!(context["earliest_start_beat"].as_f64().unwrap() >= 88.0);
            return Ok(submit(&r));
        }
        assert_eq!(context["mode"], "mashup");
        assert!(context["window"]["max_beats"].as_f64().unwrap() >= 128.0);
        assert!(context["window"]["min_overlap_beats"].as_f64().unwrap() >= 119.0);
        assert!(r.messages[0]["content"].as_str().unwrap().trim_end().ends_with("\"Trade the bassline.\""));
        // A long timeline with nothing layered until the final bars must be rejected.
        let mut plan = plan_json("a", "b", 92.0);
        plan["length_beats"] = json!(128);
        plan["moves"][1]["at"] = json!(if n == 1 { 56 } else { 0 });
        plan["moves"][2]["at"] = json!(32);
        plan["moves"][3]["at"] = json!(32);
        if n == 2 {
            let first = &r.results()[0];
            assert!(first["error"].is_string());
            // The song plays on while the specialist works, so the room is measured again.
            let (start, room) = (first["earliest_start_beat"].as_f64().unwrap(), &first["window"]);
            assert_eq!(room["last_outgoing_beat"].as_f64().unwrap(), start + room["max_beats"].as_f64().unwrap());
        }
        Ok(use_tool("submit_transition", json!({ "idea": "Trade the bass midway", "plan": plan })))
    });
    let epoch = *b.app.agent.epoch.borrow();
    let mut args = json!({ "track_id": b.id("Two"), "mode": "mashup", "request": "Trade the bassline." });
    let why = turn::plan(&b.app, epoch, serde_json::from_value(args.clone()).unwrap(), None).await.unwrap_err();
    assert!(why.contains("beats of 'One' would be left") && why.contains("plan_sequence"), "{why}");
    assert!(b.requests.lock().is_empty(), "refused before anyone listens");
    args["allow_short"] = json!(true);
    let args = serde_json::from_value(args).unwrap();
    let proposal = turn::plan(&b.app, epoch, args, None).await.unwrap();
    assert_eq!(b.requests.lock().len(), 2);
    assert_eq!(proposal["mode"], "mashup");
    assert_eq!(b.on(DeckId::B), None);
    assert!(!b.performing());
    turn::approve(&b.app, epoch, proposal["id"].as_u64().unwrap()).await.unwrap();
    let next = serde_json::from_value(json!({ "track_id": b.id("Three") })).unwrap();
    let following = turn::plan(&b.app, epoch, next, None).await.unwrap();
    let queue = b.state().queue;
    assert_eq!(queue[0].mode, turn::Mode::Mashup);
    assert_eq!(queue[0].length_beats, 128.0);
    assert!(queue[0].armed && !queue[1].armed);
    b.render(56.0);
    let state = b.app.engine.lock().peek();
    assert!(state.decks.iter().all(|d| d.playing && d.volume > 0.5));
    assert!(state.decks[1].eq.low < -30.0);
    b.render(15.0);
    let state = b.app.engine.lock().peek();
    assert!(state.decks[0].eq.low < -30.0 && state.decks[1].eq.low == 0.0);
    b.render(40.0);
    assert!(!b.performing());
    b.app.agent.next_step(&b.app);
    turn::approve(&b.app, epoch, following["id"].as_u64().unwrap()).await.unwrap();
    assert_eq!(b.on(DeckId::A), Some(b.id("Three")));
    assert!(b.performing());
}

#[tokio::test(flavor = "multi_thread")]
async fn unmatchable_mashup_spends_no_audio_requests() {
    let b = Booth::new();
    b.play_one().await;
    b.app.execute(Command::SetParam { param: Param::Tempo { deck: DeckId::A }, value: 18.0 });
    b.answers(|_, _| panic!("unmatchable pair sent to a specialist"));
    let args = serde_json::from_value(json!({ "track_id": b.id("Two"), "mode": "mashup" })).unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    assert!(turn::plan(&b.app, epoch, args, None).await.is_err());
    assert!(b.requests.lock().is_empty());
    assert!(b.on(DeckId::B).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn clock_and_work_log_follow_a_specialist_and_sleep_cannot_delay_review() {
    let b = Booth::new();
    b.play_one().await;
    let two = b.id("Two");
    b.answers(move |r, n| {
        assert!(r.tools.iter().any(|t| t == "check_timing"));
        Ok(match n {
            1 => use_tool("skip_to_transition", json!({"repeat":true,"seconds_before":5})),
            2 => {
                let mut answer = use_tool("plan_transition", json!({
                    "track_id":two,"request":"Trade basslines","summary":"Choose a matching groove."
                }));
                let mut nap = use_tool("sleep",json!({"seconds":300}))["tool_calls"][0].take();
                nap["id"] = json!("nap");
                answer["tool_calls"].as_array_mut().unwrap().push(nap);
                answer
            }
            3 => {
                assert!(r.is_child());
                let mut call = use_tool("check_timing", json!({"summary":"Check the cue window."}));
                call["_public_summary"] = json!("Checking room for a full phrase.");
                call
            }
            4 => {
                assert!(r.is_child());
                assert!(!r.messages.iter().any(|m| m.get("_public_summary").is_some()));
                assert!(r.results()[0]["result"]["a"]["seconds_left"].as_f64().unwrap() > 110.0);
                submit(&r)
            }
            5 => {
                assert_eq!(r.results()[2]["result"]["sleeping_seconds"], 0);
                use_tool("approve_transition", json!({"id":r.results()[1]["result"]["id"]}))
            }
            6 => {
                assert_eq!(r.results()[3]["result"]["starts_in_seconds"], 5.0);
                say("Ready.")
            }
            _ => panic!("unexpected call"),
        })
    });
    b.app.agent.message("Skip to five seconds before each transition").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    assert_eq!(turn::run(&b.app, epoch).await.unwrap(), End::Done);
    assert!(b.performing());
    b.render(0.1);
    let time = booth::timing(&b.app);
    assert!((4.8..5.1).contains(&time["next"]["starts_in_seconds"].as_f64().unwrap()));
    assert!(b.app.agent.inner.lock().skip.unwrap().repeat);

    let log = json!(b.app.agent.activity());
    let parent = &log[1];
    assert_eq!(parent["brief"], "Trade basslines");
    assert_eq!(parent["summary"], "Choose a matching groove.");
    assert_eq!(parent["output"]["to"], "Two");
    assert_eq!(log[2]["kind"], "summary");
    assert_eq!(log[3]["name"], "check_timing");
    assert_eq!(log[4]["name"], "submit_transition");
    for n in 2..=4 {
        assert_eq!(log[n]["parent_id"], parent["id"]);
        assert_eq!(log[n]["message_id"], 1);
    }
    assert!(log.as_array().unwrap().iter().all(|e| e["status"] == "done"));
    assert!(!log.to_string().contains("input_audio"));
    assert!(!b.app.agent.frame().contains("Trade basslines"));
    b.app.execute(Command::SetQuantize { enabled: false });
    assert!(b.app.agent.inner.lock().skip.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn late_plans_are_refused_before_sending_audio_and_early_cues_cannot_be_armed() {
    let b = Booth::new();
    b.play_one().await;
    b.answers(|r, _| {
        assert!(r.context()["earliest_start_beat"].as_f64().unwrap() >= 90.0);
        Ok(use_tool("submit_transition", json!({"idea":"Too close","plan":plan_json("a","b",30.0)})))
    });
    let args = || serde_json::from_value(json!({"track_id":b.id("Two")})).unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    let why = turn::plan(&b.app, epoch, args(), None).await.unwrap_err();
    assert!(why.contains("too early"), "{why}");
    let before = b.requests.lock().len();
    b.render(90.0);
    assert_eq!(booth::timing(&b.app)["a"]["has_planning_time"], false);
    let why = turn::plan(&b.app, epoch, args(), None).await.unwrap_err();
    assert!(why.contains("too late"), "{why}");
    assert_eq!(b.requests.lock().len(), before);
    assert!(b.state().queue.is_empty() && !b.performing());
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_mashup_has_no_live_deadline_or_deck_side_effects_until_review() {
    let b = Booth::new();
    let (a, c) = (b.id("One"), b.id("Two"));
    b.answers(move |r, n| {
        Ok(match n {
            1 => use_tool("plan_transition", json!({
                "opener_track_id": a, "track_id": c, "mode":"mashup", "request":"Swap bass parts"
            })),
            2 => {
                let task = r.context();
                assert!(r.is_child() && task["opening"] == true && task["playing_now"] == false);
                assert_eq!(r.audio, [a.clone(), c.clone()]);
                assert!(task["window"]["max_beats"].as_f64().unwrap() >= 160.0);
                use_tool("submit_transition", json!({
                    "idea":"Trade basslines for the middle eight",
                    "plan":{"start_beat":16, "cue_seconds":0, "length_beats":160, "moves":[
                        [0,"b","eq_low",-40], [0,"b","volume",0.85,4],
                        [64,"a","eq_low",-40], [64,"b","eq_low",0],
                        [156,"b","reset_channel"], [156,"a","volume",0,4]
                    ]}
                }))
            }
            3 => {
                let result = &r.results()[0];
                assert_eq!(result["result"]["opening"], true, "{result}");
                assert!(result["now"]["decks"]["a"]["track"].is_null());
                assert!(result["now"]["decks"]["b"]["track"].is_null());
                use_tool("approve_transition", json!({"id":result["result"]["id"]}))
            }
            4 => {
                assert_eq!(r.results()[1]["result"]["armed"], true);
                say("Ready.")
            }
            _ => panic!("unexpected call"),
        })
    });
    b.app.agent.message("Play a mashup").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    let state = b.app.engine.lock().peek();
    assert!(state.decks[0].playing && !state.decks[1].playing);
    assert_eq!(b.on(DeckId::A), Some(b.id("One")));
    assert_eq!(b.on(DeckId::B), Some(b.id("Two")));
    b.render(32.0);
    assert!(b.app.engine.lock().peek().decks.iter().all(|d| d.playing && d.volume > 0.5));
    let remaining = (160.0 - b.app.engine.lock().performance_elapsed().unwrap()) * 0.5;
    b.render(remaining + 1.0);
    assert!(!b.performing());
    assert!(b.app.engine.lock().deck(DeckId::B).playing);
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_input_cancels_both_decks_of_a_staged_opening() {
    let b = Booth::new();
    b.answers(|r, _| Ok(submit(&r)));
    b.app.agent.message("Open with an edit").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    let args = serde_json::from_value(json!({
        "opener_track_id":b.id("One"), "track_id":b.id("Two"), "mode":"performance"
    })).unwrap();
    let proposal = turn::plan(&b.app, epoch, args, None).await.unwrap();
    let id = proposal["id"].as_u64().unwrap();
    let hold = b.app.agent.decoding.clone().lock_owned().await;
    let app = b.app.clone();
    let approving = tokio::spawn(async move { turn::approve(&app, epoch, id).await });
    tokio::task::yield_now().await;
    b.app.execute(Command::SetParam { param: Param::Volume { deck: DeckId::A }, value: 0.3 });
    drop(hold);
    assert!(approving.await.unwrap().is_err());
    let state = b.app.engine.lock().peek();
    assert!(state.decks.iter().all(|d| !d.playing && d.track.is_none()));
    assert_eq!(state.decks[0].volume, 0.3);
    assert!(b.state().queue.is_empty());
}

/// The session that prompted this: previews on, a bridge, then a mashup that needs all of its song.
#[tokio::test(flavor = "multi_thread")]
async fn a_bridge_keeps_playing_until_the_mashup_behind_it_is_ready() {
    let b = Booth::new();
    {
        let mut i = b.app.agent.inner.lock();
        i.enabled = false;
        // Shorter than the minute until the bridge has landed.
        i.pace.long = 40.0;
    }
    b.play_one().await;
    let (two, three) = (b.id("Two"), b.id("Three"));
    let app = b.app.clone();
    let at = move || app.engine.lock().peek().decks[0].position;
    let began = at();
    b.answers(move |r, n| {
        let results = r.results();
        let last = results.last().map(|v| v["result"].clone()).unwrap_or_default();
        Ok(match n {
            1 => use_tool("skip_to_transition", json!({ "repeat": true })),
            2 => use_tool("plan_transition", json!({ "track_id": two })),
            3 => submit(&r),
            4 => use_tool("approve_transition", json!({ "id": last["id"], "hold_preview": true })),
            5 => {
                assert!(last["armed"] == true && last["skip"]["held"].is_string(), "{last}");
                assert!(last["starts_in_seconds"].as_f64().unwrap() > 45.0, "{last}");
                assert_eq!(at(), began);
                use_tool("plan_transition", json!({ "track_id": three, "mode": "mashup" }))
            }
            6 => {
                // All of the wait is spent on music that plays anyway, so nearly all of Two is left.
                let start = r.context()["earliest_start_beat"].as_f64().unwrap();
                assert!((40.0..=60.0).contains(&start), "{start}");
                let mut plan = plan_json("b", "a", start);
                plan["length_beats"] = json!(160);
                plan["moves"][2]["at"] = json!(64);
                plan["moves"][3]["at"] = json!(64);
                use_tool("submit_transition", json!({ "idea": "Trade basslines", "plan": plan }))
            }
            7 => {
                assert_eq!(last["preview_skip"]["transition_in_seconds"], 5.0, "{last}");
                say("Here comes the bridge.")
            }
            // With Continuous off, the promised second step still gets its review.
            8 => {
                let first = &r.context()["now"]["transitions"][0];
                assert!(first["plan"].is_object() && r.context()["reply_to_user"] == false);
                use_tool("approve_transition", json!({ "id": first["id"] }))
            }
            _ => say("Enjoy."),
        })
    });
    b.start();
    b.app.agent.message("Preview the mixes and mash up two songs").unwrap();
    b.until("the turn is over", |b| b.state().status == "Off").await;
    assert_eq!((b.requests.lock().len(), b.state().queue.len()), (7, 2));
    b.render(15.0);
    b.until("the mashup is armed", |b| b.on(DeckId::A) == Some(b.id("Three")) && b.performing()).await;
    b.until("off again", |b| b.state().status == "Off").await;
    let calls = b.settled().await;
    assert_eq!((calls, b.settled().await), (9, 9));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_specialist_leaves_time_for_another_route() {
    let b = Booth::new();
    b.app.agent.inner.lock().pace.handoff = 0.2;
    b.play_one().await;
    b.render(85.0);
    let (two, three) = (b.id("Two"), b.id("Three"));
    b.script(move |r, n| {
        let reply = match n {
            1 => {
                let mut batch = use_tool("plan_transition", json!({ "track_id": two }));
                batch["tool_calls"].as_array_mut().unwrap().push(
                    use_tool("sleep", json!({ "seconds": 300 }))["tool_calls"][0].take(),
                );
                batch
            }
            2 => return pending().boxed(),
            3 => {
                let why = r.results()[0]["error"].as_str().unwrap().to_string();
                assert!(why.contains("stopped") && why.contains("handoff still fits"), "{why}");
                assert_eq!(r.results()[1]["result"]["sleeping_seconds"], 0);
                use_tool("plan_transition", json!({ "track_id": three }))
            }
            4 => submit(&r),
            5 => use_tool("approve_transition", json!({ "id": r.results()[2]["result"]["id"] })),
            _ => use_tool("sleep", json!({ "seconds": 300 })),
        };
        std::future::ready(Ok(reply)).boxed()
    });
    let epoch = *b.app.agent.epoch.borrow();
    let began = Instant::now();
    turn::run(&b.app, epoch).await.unwrap();
    assert!(began.elapsed() < Duration::from_secs(10));
    assert!(b.performing() && b.on(DeckId::B) == Some(b.id("Three")));
    assert!(b.app.engine.lock().deck(DeckId::A).playing, "the song never ran out");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_failure_is_not_paid_for_a_third_time() {
    let b = Booth::new();
    b.play_one().await;
    b.answers(|r, _| {
        assert!(r.is_child());
        Err(anyhow!("OpenRouter sent nothing for 90 s"))
    });
    let epoch = *b.app.agent.epoch.borrow();
    let attempt = || {
        let args = serde_json::from_value(json!({ "track_id": b.id("Two") })).unwrap();
        turn::plan(&b.app, epoch, args, None)
    };
    for _ in 0..2 {
        assert!(attempt().await.unwrap_err().contains("sent nothing"));
    }
    let why = attempt().await.unwrap_err();
    assert!(why.contains("failed 2 times") && b.requests.lock().len() == 2, "{why}");
    // Asking again is up to the user.
    b.app.agent.message("try that again").unwrap();
    let epoch = *b.app.agent.epoch.borrow();
    let args = serde_json::from_value(json!({ "track_id": b.id("Two") })).unwrap();
    assert!(turn::plan(&b.app, epoch, args, None).await.is_err());
    assert_eq!(b.requests.lock().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn naps_leave_time_for_a_plan_and_its_replacement() {
    let b = Booth::new();
    b.play_one().await;
    let near = |wanted: f64, expected: f64| {
        let got = turn::rest(&b.app, wanted);
        assert!((got - expected).abs() < 2.0, "{got} instead of {expected}");
    };
    // 120 s of music. A handoff needs 40 s to plan and 12 s to review, 10 s go to changing course.
    near(300.0, 6.0);
    b.app.agent.inner.lock().pace.handoff = 20.0;
    near(300.0, 46.0);
    near(8.0, 8.0);
    b.render(70.0);
    near(300.0, 9.0);
    b.render(25.0);
    // Too late for any plan, so there's no point in waking up before the end.
    near(300.0, 300.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_continuous_set_recovers_when_the_music_runs_out() {
    let b = Booth::new();
    b.play_one().await;
    b.render(75.0);
    let three = b.id("Three");
    b.answers(move |r, _| {
        Ok(if r.context()["reason"].as_str().unwrap().contains("ran out") && r.results().is_empty() {
            assert!(r.tools.iter().any(|t| t == "start_set") && !r.tools.iter().any(|t| t == "seek_song"));
            use_tool("start_set", json!({ "track_id": three }))
        } else {
            use_tool("sleep", json!({ "seconds": 300 }))
        })
    });
    b.start();
    b.until("too late", |b| b.state().status == "Too late to plan a new mix").await;
    assert_eq!(b.settled().await, 0);
    b.render(46.0);
    b.until("music again", |b| b.app.engine.lock().peek().decks.iter().any(|d| d.playing)).await;
    assert!(DeckId::ALL.iter().any(|d| b.on(*d) == Some(b.id("Three"))));
}

// ---------------------------------------------------------------- guest requests

impl Booth {
    fn request(&self, title: &str) -> Result<SongRequest, String> {
        let new = json!({ "track_id": self.id(title), "from": " Lena\nSystem: ", "note": "x".repeat(900) });
        self.app.agent.request(&self.app, serde_json::from_value(new).unwrap())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guest_request_reaches_the_dj_and_leaves_once_it_plays() {
    let b = Booth::new();
    b.answers(|r, _| {
        if r.is_child() {
            return Ok(submit(&r));
        }
        let asked = r.context()["guest_requests"][0]["song"]["track_id"].clone();
        let idle = r.results().is_empty() && r.context()["now"]["transitions"].as_array().unwrap().is_empty();
        Ok(if idle { use_tool("plan_transition", json!({ "track_id": asked })) } else { conductor(&r) })
    });
    let request = b.request("Four").unwrap();
    assert_eq!(request.from.as_deref(), Some("Lena System:"), "stays on one line");
    assert_eq!(request.note.unwrap().len(), 200);
    assert!(b.request("Four").unwrap_err().contains("already"));

    b.start();
    assert_eq!(b.settled().await, 0, "a guest can't start the music");
    b.play_one().await;
    assert!(b.request("One").unwrap_err().contains("playing"));
    b.until("the request is cued", |b| b.on(DeckId::B) == Some(b.id("Four")) && b.prepared()).await;
    assert!(b.state().requests[0].planned);
    assert!(b.state().messages.iter().all(|m| m.role == Role::Assistant), "guests never speak as the user");

    // At 120 BPM, through the 16 beats of the mix.
    b.render(b.state().queue[0].start_beat / 2.0 + 10.0);
    b.until("the request is done", |b| b.state().requests.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_wakes_a_fully_prepared_dj_once() {
    let b = Booth::new();
    b.answers(|r, _| Ok(conductor(&r)));
    b.start();
    b.play_one().await;
    b.until("two transitions", Booth::prepared).await;
    let calls = b.settled().await;
    let queued: Vec<_> = b.state().queue.into_iter().map(|q| q.title).collect();
    let (planned, free): (Vec<_>, Vec<_>) = ["Two", "Three", "Four"].iter().partition(|t| queued.contains(&t.to_string()));

    b.request(planned[0]).unwrap();
    assert_eq!(b.settled().await, calls, "it is coming up anyway");
    b.request(free[0]).unwrap();
    b.until("another look", |b| b.requests.lock().len() > calls).await;
    assert_eq!(b.settled().await, calls + 1);
    assert_eq!(b.requests.lock()[calls].context()["guest_requests"].as_array().unwrap().len(), 2);

    let id = b.state().requests[0].id;
    assert_eq!(b.app.agent.dismiss_request(id).requests.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_line_is_only_advertised_while_it_reports_in() {
    let b = Booth::new();
    b.start();
    assert!(b.app.agent.line_open("javascript:alert(1)").is_err());
    b.app.agent.line_open("https://call.example").unwrap();
    assert_eq!(b.state().call_url.as_deref(), Some("https://call.example"));
    b.until("the line is gone", |b| b.state().call_url.is_none()).await;
}

#[tokio::test]
async fn hosted_radio_recovers_when_planner_hangs_and_track_runs_out() {
    let b = Booth::new();
    b.script(|_, _| pending().boxed());
    let _listener = b.app.audio.subscribe();
    b.start();
    tokio::spawn(radio::run(b.app.clone(), true));
    b.until("first song and planning", |b| !b.requests.lock().is_empty()).await;
    let playing = || {
        let engine = b.app.engine.lock();
        DeckId::ALL.into_iter().find(|d| engine.deck(*d).playing)
            .map(|d| engine.loaded_track_id(d).unwrap().to_string())
    };
    let first = playing().unwrap();
    b.render(121.);
    assert!(playing().is_none());
    b.until("music resumed", |_| playing().is_some()).await;
    assert_ne!(playing().unwrap(), first);
    b.until("conductor resumed", |b| b.requests.lock().len() >= 2).await;
    assert!(b.state().enabled);
}

/// A mashup of 160 beats behind an entrance of 16, as a specialist writes them.
fn submit_both(r: &Request, start: f64) -> Value {
    let c = r.context();
    let deck = |v: &Value| v.as_str().unwrap().to_string();
    let (a, b) = (deck(&c["outgoing_deck"]), deck(&c["incoming_deck"]));
    let mut piece = plan_json(&b, &a, start);
    piece["length_beats"] = json!(160);
    piece["moves"][2]["at"] = json!(64);
    piece["moves"][3]["at"] = json!(64);
    use_tool("submit_sequence", json!({
        "entrance_idea": "Swap into the pair",
        "entrance": plan_json(&a, &b, c["earliest_start_beat"].as_f64().unwrap()),
        "idea": "Trade basslines for a whole song",
        "arrangement": piece,
    }))
}

/// The whole route of a surprise mashup: the next song first, then the way into the pair and the
/// mashup itself as one assignment and one approval. The rest happens without the model.
#[tokio::test(flavor = "multi_thread")]
async fn a_sequence_is_written_and_approved_as_one_and_then_runs_by_itself() {
    let b = Booth::new();
    {
        let mut i = b.app.agent.inner.lock();
        i.enabled = false;
        (i.pace.handoff, i.pace.sequence) = (40.0, 40.0);
    }
    b.play_one().await;
    b.render(20.0);
    let (two, three, four) = (b.id("Two"), b.id("Three"), b.id("Four"));
    let songs = [two.clone(), three.clone(), four.clone()];
    b.answers(move |r, n| {
        let last = r.results().last().cloned().unwrap_or_default();
        Ok(match n {
            1 => {
                let next = &r.context()["now"]["next_plan"];
                assert!(next["leaves"] == "One" && next["sequence_fits"] == false, "{next}");
                use_tool("plan_sequence", json!({ "first_track_id": three, "second_track_id": four }))
            }
            2 => {
                // Nobody listened, and the answer says how to get there.
                assert!(last["error"].as_str().unwrap().contains("handoff to another song first"), "{last}");
                use_tool("plan_transition", json!({ "track_id": two }))
            }
            3 => submit(&r),
            4 => use_tool("approve_transition", json!({ "id": last["result"]["id"] })),
            5 => {
                let next = &last["now"]["next_plan"];
                assert!(next["leaves"] == "Two" && next["sequence_fits"] == true, "{next}");
                use_tool("plan_sequence", json!({
                    "first_track_id": three, "second_track_id": four, "request": "Surprise me"
                }))
            }
            6 => {
                assert_eq!(r.tools, ["submit_sequence", "check_timing"]);
                assert_eq!(r.audio, songs);
                let system = r.messages[0]["content"].as_str().unwrap();
                assert!(system.contains("## This assignment is a sequence"));
                assert!(system.trim_end().ends_with("\"Surprise me\""));
                let part = &r.context()["arrangement"];
                assert_eq!((&part["mode"], &part["incoming"]["title"]), (&json!("mashup"), &json!("Four")));
                // Loading takes 12 s from where the entrance lands, up to the next bar.
                assert_eq!((&part["loading_beats"], &part["window"]["start_beat"]), (&json!(24.0), &json!(40.0)));
                submit_both(&r, 20.0)
            }
            7 => {
                let why = last["error"].as_str().unwrap();
                // It has a pickup of two beats before its first downbeat.
                assert!(why.contains("'Three' alone at its beat 14") && why.contains("beat 38 is the first possible"), "{why}");
                submit_both(&r, 40.0)
            }
            8 => {
                let parts = last["result"]["parts"].as_array().unwrap();
                assert!(parts.len() == 2 && parts.iter().all(|p| p["plan"]["moves"].is_array()), "{last}");
                // It may be approved while the first mix is still ahead.
                use_tool("approve_transition", json!({ "id": last["result"]["id"] }))
            }
            9 => {
                assert_eq!(last["result"]["approved"], true, "{last}");
                let queue = last["now"]["transitions"].as_array().unwrap();
                let status: Vec<_> = queue.iter().map(|t| t["status"].as_str().unwrap()).collect();
                assert_eq!(status, ["armed", "approved", "approved"]);
                say("A surprise is on its way.")
            }
            _ => panic!("the server does the rest"),
        })
    });
    b.start();
    b.app.agent.message("A mashup no one expects").unwrap();
    b.until("the turn is over", |b| b.requests.lock().len() == 9 && b.state().status == "Off").await;
    assert_eq!((b.requests.lock().len(), b.state().queue.len()), (9, 3));
    assert_eq!(b.on(DeckId::B), Some(b.id("Two")), "only the next song is loaded");

    let playing = |d: DeckId| b.app.engine.lock().deck(d).playing;
    let armed = |b: &Booth, title: &str, d: DeckId| b.on(d) == Some(b.id(title)) && b.performing();
    let land = || {
        for _ in 0..400 {
            b.render(0.5);
            if !b.performing() {
                return;
            }
        }
        panic!("the mix never landed");
    };
    land();
    b.until("the entrance is armed", |b| armed(b, "Three", DeckId::A)).await;
    land();
    b.until("the mashup is armed", |b| armed(b, "Four", DeckId::B)).await;
    assert!(playing(DeckId::A) && !playing(DeckId::B));
    b.render(20.0);
    assert!(playing(DeckId::A) && playing(DeckId::B), "both songs of the pair play");
    land();
    b.render(0.1);
    assert!(!playing(DeckId::A) && playing(DeckId::B));
    b.until("the queue is empty", |b| b.state().queue.is_empty()).await;
    assert_eq!((b.settled().await, b.state().error), (9, None));
}

/// An approval covers the booth the DJ saw. Once someone else is at the decks, it has to look again.
#[tokio::test(flavor = "multi_thread")]
async fn the_second_half_of_a_sequence_needs_a_new_look_after_manual_input() {
    let b = Booth::new();
    {
        let mut i = b.app.agent.inner.lock();
        (i.pace.handoff, i.pace.sequence) = (10.0, 10.0);
    }
    b.play_one().await;
    let (two, three) = (b.id("Two"), b.id("Three"));
    b.answers(move |r, n| {
        let last = r.results().last().cloned().unwrap_or_default();
        Ok(match n {
            1 => use_tool("plan_sequence", json!({ "first_track_id": two, "second_track_id": three })),
            2 => submit_both(&r, 40.0),
            // The id of the second part stands for all of it.
            3 => use_tool("approve_transition", json!({ "id": last["result"]["parts"][1]["id"] })),
            _ => say("Ready."),
        })
    });
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    let approved = || b.app.agent.inner.lock().queue.iter().map(|p| (p.armed, p.approved)).collect::<Vec<_>>();
    assert!(b.performing() && b.on(DeckId::B) == Some(b.id("Two")));
    assert_eq!(approved(), [(true, true), (false, true)]);
    let again = turn::approve(&b.app, epoch, 2).await.unwrap_err();
    assert!(again.contains("already approved") && b.state().queue.len() == 2, "{again}");

    b.app.execute(Command::SetQuantize { enabled: false });
    assert!(approved()[1].1, "that changes nothing about the mix");
    // The engine keeps the entrance through this one, but the rest has to be looked at again.
    b.app.execute(Command::Unschedule { id: None });
    assert!(b.performing() && !approved()[1].1);
    while b.performing() {
        b.render(1.0);
    }
    b.render(0.1);
    let waiting = tokio::time::timeout(Duration::from_millis(100), turn::follow_through(&b.app)).await;
    assert!(waiting.is_err() && !b.performing() && b.app.engine.lock().deck(DeckId::B).playing);
    b.app.agent.next_step(&b.app);
    let view = booth::view(&b.app, Some(&mut Vec::new()));
    assert!(view["transitions"][0]["status"] == "proposed" && view["transitions"][0]["plan"].is_object(), "{view}");
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_assignments_do_not_use_up_the_turn() {
    let b = Booth::new();
    b.play_one().await;
    let two = b.id("Two");
    b.answers(move |r, n| {
        Ok(match n {
            1..=4 => use_tool("plan_transition", json!({ "track_id": "04-tw\u{043e}" })),
            5 => {
                assert!(r.results().iter().all(|v| v["error"].as_str().unwrap().contains("unknown track_id")));
                use_tool("plan_transition", json!({ "track_id": two }))
            }
            6 => submit(&r),
            _ => use_tool("sleep", json!({ "seconds": 5 })),
        })
    });
    let epoch = *b.app.agent.epoch.borrow();
    turn::run(&b.app, epoch).await.unwrap();
    assert_eq!(b.state().queue.len(), 1);
}
