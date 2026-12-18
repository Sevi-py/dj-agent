//! Hosted decks only. Keep an independent decoded reserve so a late planner,
//! exhausted model budget or slow moderator cannot leave the station stopped.
use crate::agent::songs;
use crate::app::{App, Prepared};
use dj_core::performance::match_tempo;
use dj_core::protocol::{Command, DeckId, Param};
use std::sync::Arc;
use std::time::{Duration, Instant};

async fn reserve(app: Arc<App>) -> Option<Prepared> {
    tokio::task::spawn_blocking(move || {
        let bpm = {
            let engine = app.engine.lock();
            engine
                .effective_master()
                .map_or(120., |d| engine.deck(d).effective_bpm())
        };
        let recent = app.agent.inner.lock().played.clone();
        let mut tracks = app.library.tracks();
        tracks.retain(songs::playable);
        tracks.sort_by_key(|t| {
            let age = recent
                .iter()
                .rposition(|id| id == &t.id)
                .map_or(0, |n| n + 1);
            (age, (match_tempo(t.bpm, bpm).abs() * 100.) as u32)
        });
        for track in tracks {
            match app.prepare_blocking(&track.id) {
                Ok(song) if song.buffers.main.active.is_some() => return Some(song),
                Ok(_) => continue,
                Err(err) => tracing::warn!("radio reserve skipped {}: {err}", track.id),
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

fn rescue(app: &App, reserve: &mut Option<Prepared>) {
    // Drop the replaced song and any obsolete plans after releasing both locks.
    let (_old, _plans);
    let mut engine = app.engine.lock();
    if engine.performance_active() || engine.peek().mix.is_some() {
        return;
    }
    for deck in DeckId::ALL {
        let d = engine.deck(deck);
        if d.loading || d.is_jumping() {
            return;
        }
        if d.playing {
            let end = d
                .audio
                .as_ref()
                .and_then(|a| a.main.active)
                .map_or(d.frames(), |(_, end)| end as f64);
            // Give the conductor until the last audible fraction of a second.
            if d.secs(end - d.pos) / d.base_rate() > 0.12 {
                return;
            }
        }
    }
    let Some(song) = reserve.take() else { return };
    let mut i = app.agent.inner.lock();
    let deck = engine.effective_master().map_or(DeckId::A, DeckId::other);
    let id = song.info.id.clone();
    let attack = song.buffers.main.active.unwrap().0 as f64 / engine.sample_rate() as f64;
    app.agent.interrupt(&mut i);
    _plans = std::mem::take(&mut i.queue);
    app.claim_deck(deck);
    _old = engine.install_track(deck, song.info, song.buffers, song.stems);
    for command in [
        Command::Pause { deck: deck.other() },
        Command::ResetChannel { deck },
        Command::SetParam {
            param: Param::Tempo { deck },
            value: 0.,
        },
        Command::SetParam {
            param: Param::Volume { deck },
            value: 1.,
        },
        Command::SetParam {
            param: Param::Crossfader,
            value: 0.,
        },
        Command::Seek {
            deck,
            position: attack,
        },
        Command::SetMaster { deck },
        Command::Play { deck },
    ] {
        engine.apply(command);
    }
    i.live = Some((deck, id));
    i.ran_out = false;
    i.follow_up = false;
    i.reply_due = false;
    i.held = None;
    i.reason = "The radio reserve is playing. Plan the next transitions from it.".into();
    i.not_before = Instant::now();
    i.stalls = 0;
    app.agent.publish(&mut i);
}

pub(super) async fn run(app: Arc<App>) {
    let mut heard = None;
    let mut backup = None;
    loop {
        if app.audio.receiver_count() > 0 {
            if heard.is_none() {
                app.agent.set_enabled(&app, true);
            }
            heard = Some(Instant::now());
        } else if heard.is_some_and(|t: Instant| t.elapsed() > Duration::from_secs(90)) {
            app.agent.set_enabled(&app, false);
            heard = None;
            backup = None;
        }
        if heard.is_none() {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        if backup.is_none() {
            backup = reserve(app.clone()).await;
            if backup.is_none() {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        }
        rescue(&app, &mut backup);
        tokio::time::sleep(Duration::from_millis(if backup.is_none() {
            750
        } else {
            40
        }))
        .await;
    }
}
