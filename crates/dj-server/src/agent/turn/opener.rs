//! Getting a set started on idle decks: load, set a channel fader and play the opener.
//!
//! Everything here needs silent, unplanned decks and an unanswered user message, or a continuous set
//! that ran out of music. Starting a song uses that up, so neither this turn nor a retry of it can start the music again.

use std::sync::Arc;

use dj_core::protocol::{Command, DeckId, Param};
use dj_core::Engine;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{decode, parse, tool};
use crate::agent::booth::Facts;
use crate::agent::{clip, songs, Inner};
use crate::app::App;

/// An opener below this isn't a start anyone would hear.
const MIN_START_VOLUME: f64 = 0.1;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StartSet {
    track_id: String,
    /// Channel fader, 0.1 to 1. Defaults to an audible cued level or 1.
    #[serde(default)]
    volume: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct LoadSong {
    track_id: String,
    /// Leave it out to use a free deck and spare the song the user cued.
    #[serde(default)]
    deck: Option<DeckId>,
    /// Channel fader, 0 to 1. Leave it out to keep the current setting.
    #[serde(default)]
    volume: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetChannelVolume {
    deck: DeckId,
    /// Channel fader, 0 to 1.
    volume: f64,
}

pub(super) fn tools() -> [Value; 3] {
    [
        tool::<StartSet>(
            "start_set",
            "Start the music: load this song if no deck has it, put its channel at neutral and play it. A song that is already loaded plays from where it is cued. Works once per user message.",
        ),
        tool::<LoadSong>("load_song", "Load a song onto a silent deck without playing it."),
        tool::<SetChannelVolume>(
            "set_channel_volume",
            "Set a channel fader before the music starts.",
        ),
    ]
}

/// Whether to offer the tools. Each call checks again under the locks it acts with.
pub(super) fn available(app: &App, epoch: u64) -> bool {
    let engine = app.engine.lock();
    let i = app.agent.inner.lock();
    ready(app, &engine, &i, epoch).is_ok()
}

fn ready(app: &App, engine: &Engine, i: &Inner, epoch: u64) -> Result<(), String> {
    let facts = Facts::read(engine);
    let why = if *app.agent.epoch.borrow() != epoch {
        "this request was interrupted"
    } else if facts.decks.iter().any(|d| d.playing || d.jumping) {
        "a song is playing; only planned transitions may change the decks now"
    } else if i.touched {
        "the user took over the decks after the request"
    } else if !i.may_start() {
        "this only works once, in reply to a user message or after the music ran out"
    } else if facts.decks.iter().any(|d| d.loading) {
        "a song is still loading"
    } else if facts.performing || facts.mixing || !i.queue.is_empty() {
        "a transition is still planned"
    } else if !engine.peek().scheduled.is_empty() {
        "the user has scheduled actions waiting"
    } else {
        return Ok(());
    };
    Err(why.into())
}

pub(super) async fn call(app: &Arc<App>, epoch: u64, name: &str, args: &str) -> Result<Value, String> {
    match name {
        "start_set" => {
            let a: StartSet = parse(args)?;
            let volume = a.volume.map(|v| fader(v, MIN_START_VOLUME)).transpose()?;
            cue(app, epoch, &a.track_id, None, volume, true).await
        }
        "load_song" => {
            let a: LoadSong = parse(args)?;
            let volume = a.volume.map(|v| fader(v, 0.0)).transpose()?;
            cue(app, epoch, &a.track_id, a.deck, volume, false).await
        }
        _ => {
            let a: SetChannelVolume = parse(args)?;
            let value = fader(a.volume, 0.0)?;
            let mut engine = app.engine.lock();
            let i = app.agent.inner.lock();
            ready(app, &engine, &i, epoch)?;
            engine.apply(Command::SetParam { param: Param::Volume { deck: a.deck }, value });
            Ok(json!({ "deck": a.deck, "volume": a.volume }))
        }
    }
}

fn fader(volume: f64, min: f64) -> Result<f32, String> {
    if (min..=1.0).contains(&volume) {
        Ok(volume as f32)
    } else {
        Err(format!("volume must be {min} to 1"))
    }
}

/// Get a song onto a deck and optionally play it. Decodes off the engine lock, then rechecks
/// everything and acts in one locked step.
async fn cue(
    app: &Arc<App>,
    epoch: u64,
    track_id: &str,
    wanted: Option<DeckId>,
    volume: Option<f32>,
    play: bool,
) -> Result<Value, String> {
    let song = app.library.get(track_id).ok_or_else(|| format!("unknown track_id '{}'", clip(track_id, 80)))?;
    if !songs::playable(&song) {
        return Err("this song isn't analyzed yet or is too long".into());
    }
    let done = |deck: DeckId| {
        json!({ "deck": deck, "track_id": song.id, "title": clip(&song.title, 100), "playing": play })
    };
    let (deck, generation) = {
        let mut engine = app.engine.lock();
        let mut i = app.agent.inner.lock();
        ready(app, &engine, &i, epoch)?;
        let mut decks = DeckId::ALL.into_iter().filter(|d| wanted.is_none_or(|w| w == *d));
        if let Some(deck) = decks.find(|d| engine.loaded_track_id(*d) == Some(track_id)) {
            // Preserve a level set while cueing, unless the opener would be silent.
            let volume = volume.or_else(|| {
                let current = engine.param_value(Param::Volume { deck });
                (play && current > 0.0).then_some(current)
            });
            settle(&mut engine, &mut i, deck, volume, play)?;
            return Ok(done(deck));
        }
        let deck = wanted.unwrap_or_else(|| free_deck(&engine, &i));
        (deck, app.load_generation(deck))
    };
    app.agent.set_status(format!("Loading {}", clip(&song.title, 100)));
    let ready_song = decode(app, track_id).await.map_err(|e| format!("could not load the song: {e:#}"))?;
    if ready_song.buffers.main.active.is_none() {
        return Err("this song is silent; pick another".into());
    }

    // Declared before the guards, so big buffers are always freed after the locks are gone.
    let _old;
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    ready(app, &engine, &i, epoch)?;
    if app.load_generation(deck) != generation {
        return Err("the deck was used while loading; check the decks".into());
    }
    app.claim_deck(deck);
    _old = engine.install_track(deck, ready_song.info, ready_song.buffers, ready_song.stems);
    // Left over from the song before.
    engine.apply(Command::SetParam { param: Param::Tempo { deck }, value: 0.0 });
    settle(&mut engine, &mut i, deck, volume, play)?;
    Ok(done(deck))
}

/// An empty deck if there is one. Otherwise spare the song the user cued.
fn free_deck(engine: &Engine, i: &Inner) -> DeckId {
    let cost = |deck: &DeckId| match engine.loaded_track_id(*deck) {
        None => 0,
        Some(id) if i.user_load.as_ref().is_some_and(|(d, cued)| d == deck && cued == id) => 2,
        Some(_) => 1,
    };
    DeckId::ALL.into_iter().min_by_key(cost).unwrap_or(DeckId::A)
}

/// Set up the channel of a loaded deck and optionally play it. The master volume and the other
/// channel stay as they are.
fn settle(engine: &mut Engine, i: &mut Inner, deck: DeckId, volume: Option<f32>, play: bool) -> Result<(), String> {
    if play {
        engine.apply(Command::ResetChannel { deck });
    }
    if let Some(value) = volume {
        engine.apply(Command::SetParam { param: Param::Volume { deck }, value });
    }
    if !play {
        return Ok(());
    }
    // Both channels are at full level in the centre, so only leave the far side. Setting it also
    // stops a ramp that would fade the opener out.
    let x = engine.param_value(Param::Crossfader);
    let value = if deck == DeckId::A { x.min(0.0) } else { x.max(0.0) };
    engine.apply(Command::SetParam { param: Param::Crossfader, value });
    // No transition can leave a looping deck. The loop stays stored for the user.
    engine.apply(Command::ExitLoop { deck });
    engine.apply(Command::SetMaster { deck });
    let started = engine.apply(Command::Play { deck });
    if !started.ok {
        return Err(started.error.unwrap_or_else(|| "the deck did not start".into()));
    }
    // An interrupted or failed turn runs again while a reply is due. It must not restart a song
    // that the user has stopped since.
    i.reply_due = false;
    i.ran_out = false;
    Ok(())
}
