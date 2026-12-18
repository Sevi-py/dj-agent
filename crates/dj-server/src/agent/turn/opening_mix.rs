//! Starting a set straight into a mashup or performance, from idle decks.
//!
//! Both songs are decoded and the plan armed on a private engine that never renders. The real one
//! then takes over its decks in one step, so a failure or an interruption leaves the booth as it is.

use std::sync::Arc;

use dj_core::protocol::{Command, DeckId};
use dj_core::Engine;
use serde_json::{json, Value};

use super::{decode, reject, transport_controls, validate, Mode};
use crate::agent::{Inner, Planned};
use crate::app::{App, Prepared};

/// The song that opens the set always plays here.
const OPENER: DeckId = DeckId::A;

/// Decode both songs, then recheck everything and start the music in one locked step. Like any
/// start it uses up the user's message, so a retry of this turn can't start it again.
pub(super) async fn approve(app: &Arc<App>, epoch: u64, p: Planned) -> Result<Value, String> {
    if p.from != OPENER || p.mode == Mode::Transition {
        return Err(reject(app, p.id, "an opening mix must be a mashup or performance that leaves deck A".into()));
    }
    let (sample_rate, generations) = {
        let engine = app.engine.lock();
        let i = app.agent.inner.lock();
        let generations = DeckId::ALL.map(|d| app.load_generation(d));
        ready(app, &engine, &i, epoch, p.id, generations)?;
        (engine.sample_rate(), generations)
    };
    app.agent.set_status(format!("Loading {} and {}", p.source_title, p.title));
    let failed = |e: anyhow::Error| reject(app, p.id, format!("could not load the songs: {e:#}"));
    let opener = decode(app, &p.source_id).await.map_err(failed)?;
    {
        // Don't spend the second decode on a request that is already stale.
        let engine = app.engine.lock();
        ready(app, &engine, &app.agent.inner.lock(), epoch, p.id, generations)?;
    }
    let incoming = decode(app, &p.track_id).await.map_err(failed)?;

    // Declared before the guards, so the buffers it ends up with are freed after the locks are gone.
    let mut staged = stage(sample_rate, &p, opener, incoming).map_err(|e| reject(app, p.id, e))?;
    let mut engine = app.engine.lock();
    let mut i = app.agent.inner.lock();
    ready(app, &engine, &i, epoch, p.id, generations)?;
    engine.install_opening(&mut staged)?;
    for deck in DeckId::ALL {
        app.claim_deck(deck);
    }
    let source = engine.deck(OPENER);
    let mut starts_in = (p.plan.start_beat - source.beat()) * 60.0 / source.effective_bpm().max(1.0);
    i.queue[0].start_bpm = source.effective_bpm();
    i.queue[0].armed = true;
    i.reply_due = false;
    i.ran_out = false;
    let skip = transport_controls::after_approval(&mut engine, &mut i);
    if let Some(seconds) = skip.as_ref().and_then(|v| v["transition_in_seconds"].as_f64()) {
        starts_in = seconds;
    }
    app.agent.publish(&mut i);
    Ok(json!({
        "armed": true,
        "starts_in_seconds": starts_in.round(),
        "skip": skip,
        "opening_title": p.source_title,
    }))
}

/// Whether this proposal may still start the music. Call with both locks held.
fn ready(
    app: &App,
    engine: &Engine,
    i: &Inner,
    epoch: u64,
    id: u64,
    generations: [u64; 2],
) -> Result<(), String> {
    let why = if *app.agent.epoch.borrow() != epoch {
        "this approval was interrupted"
    } else if i.touched {
        "the user took over the decks after the request"
    } else if !i.may_start() {
        "this only works once, in reply to a user message or after the music ran out"
    } else if i.queue.first().is_none_or(|p| p.id != id || !p.opening || p.armed) {
        "no such opening mix; it may have been dropped"
    } else if DeckId::ALL.map(|d| app.load_generation(d)) != generations {
        "a deck was used while loading; check the decks"
    } else {
        return engine.ready_for_opening();
    };
    Err(why.into())
}

/// The decks as they should be when the music starts: the opener playing from its top on a neutral
/// channel, the other song loaded and the plan armed.
fn stage(sample_rate: u32, p: &Planned, opener: Prepared, incoming: Prepared) -> Result<Engine, String> {
    if opener.buffers.main.active.is_none() {
        return Err("the opening song is silent".into());
    }
    let mut engine = Engine::new(sample_rate);
    engine.install_track(OPENER, opener.info, opener.buffers, opener.stems);
    // Loading cues the first beat.
    for command in [Command::Seek { deck: OPENER, position: 0.0 }, Command::Play { deck: OPENER }] {
        let done = engine.apply(command);
        if !done.ok {
            return Err(done.error.unwrap_or_else(|| "the opening song did not start".into()));
        }
    }
    // Installing vets the plan against the decoded audio, but doesn't know about modes.
    validate(&engine, p.mode, OPENER, &p.source_id, &incoming.info, incoming.stems.is_some(), &p.plan)?;
    engine.install_performance(
        OPENER,
        &p.source_id,
        incoming.info,
        incoming.buffers,
        incoming.stems,
        p.plan.clone(),
    )?;
    Ok(engine)
}
