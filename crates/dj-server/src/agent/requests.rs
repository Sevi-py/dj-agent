//! Songs guests ask for on the phone line (`calls/line.py`).
//!
//! A guest is not the person at the mixer. A request never interrupts a turn, starts music or
//! speaks in the chat. It only shows up in the booth update, where the DJ decides.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{clip, songs, Agent, AgentState, Inner};
use crate::app::App;

pub mod radio;

const MAX_WAITING: usize = 20;
/// How many the model gets to see at once, oldest first.
const MAX_SHOWN: usize = 8;
const MAX_NAME_CHARS: usize = 40;
const MAX_NOTE_CHARS: usize = 200;
const MAX_URL_CHARS: usize = 300;
/// The line reports in every few seconds. Without it the QR code would lead nowhere.
const LINE_TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 15_000 });

#[derive(Debug, Clone, Serialize)]
pub struct SongRequest {
    pub id: u64,
    pub track_id: String,
    pub title: String,
    pub artist: Option<String>,
    /// The guest's name, if they gave one.
    pub from: Option<String>,
    pub note: Option<String>,
    /// A transition into it is proposed or armed.
    pub planned: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRequest {
    track_id: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Default)]
pub struct Requests {
    waiting: Vec<SongRequest>,
    station: radio::Board,
    last_id: u64,
    /// Newest request in the running turn's booth update, and in that of the last finished one.
    shown: u64,
    seen: u64,
    line: Option<(String, Instant)>,
}

impl Requests {
    /// Something the DJ hasn't considered yet.
    pub fn unseen(&self, planned: impl Fn(&str) -> bool) -> bool {
        self.waiting.iter().any(|r| r.id > self.seen && !planned(&r.track_id))
    }

    pub fn considered(&mut self) {
        self.seen = self.shown;
    }

    /// The song is on: whoever asked for it got it.
    pub fn fulfil(&mut self, track_id: &str) -> bool {
        let before = self.waiting.len();
        self.station.remove(track_id, "Played");
        self.waiting.retain(|r| r.track_id != track_id);
        self.waiting.len() != before
    }

    /// Forget a line that stopped reporting in.
    pub fn expire_line(&mut self) -> bool {
        self.line.take_if(|(_, at)| at.elapsed() > LINE_TIMEOUT).is_some()
    }

    pub fn call_url(&self) -> Option<String> {
        self.line.as_ref().map(|(url, _)| url.clone())
    }
}

/// Text a stranger dictated: one line, bounded, or nothing.
fn tidy(text: Option<String>, max: usize) -> Option<String> {
    let text = text?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| clip(&text, max))
}

impl Inner {
    pub(super) fn requests_view(&self) -> Vec<SongRequest> {
        let planned = |id: &str| self.queue.iter().any(|p| p.track_id == id);
        self.requests.waiting.iter().map(|r| SongRequest { planned: planned(&r.track_id), ..r.clone() }).collect()
    }

    /// For the booth update. Marks them as shown to the model.
    pub(super) fn show_requests(&mut self, app: &App) -> Value {
        let mut open = self.requests_view();
        // Planned ones are in the transitions already and mustn't crowd out the rest.
        if self.requests.station.groups.is_empty() { open.sort_by_key(|r| r.planned); }
        open.truncate(MAX_SHOWN);
        self.requests.shown = self.requests.last_id;
        open.iter()
            .filter_map(|r| {
                let song = songs::json(&app.library.get(&r.track_id)?, self.played.contains(&r.track_id));
                Some(json!({ "song": song, "from": r.from, "note": r.note, "planned": r.planned }))
            })
            .collect()
    }
}

impl Agent {
    pub fn request(&self, app: &App, new: NewRequest) -> Result<SongRequest, String> {
        let track = app.library.get(&new.track_id).ok_or("That song isn't in the library.")?;
        if !songs::playable(&track) {
            return Err("That song can't be mixed yet.".into());
        }
        let playing = {
            let state = app.engine.lock().peek();
            state.decks.iter().any(|d| d.playing && d.track.as_ref().is_some_and(|t| t.id == track.id))
        };
        if playing {
            return Err("That song is playing right now.".into());
        }
        let mut i = self.inner.lock();
        if i.requests.waiting.iter().any(|r| r.track_id == track.id) {
            return Err("Someone already asked for that song. It's on the list.".into());
        }
        if i.requests.waiting.len() >= MAX_WAITING {
            return Err("The request list is full right now.".into());
        }
        i.requests.last_id += 1;
        let request = SongRequest {
            id: i.requests.last_id,
            track_id: track.id,
            title: clip(&track.title, 100),
            artist: track.artist.as_deref().map(|a| clip(a, 100)),
            from: tidy(new.from, MAX_NAME_CHARS),
            note: tidy(new.note, MAX_NOTE_CHARS),
            planned: false,
        };
        i.requests.waiting.push(request.clone());
        i.reason = "A guest called in with a song request.".into();
        i.stalls = 0;
        // Wake up from a sleep, but never cut an error backoff short.
        if i.failures == 0 {
            i.not_before = Instant::now();
        }
        self.publish(&mut i);
        Ok(request)
    }

    pub fn dismiss_request(&self, id: u64) -> AgentState {
        let mut i = self.inner.lock();
        if let Some(track) = i.requests.waiting.iter().find(|r| r.id == id).map(|r| r.track_id.clone()) {
            i.requests.station.remove(&track, "Passed over");
        }
        i.requests.waiting.retain(|r| r.id != id);
        self.publish(&mut i);
        self.view(&i)
    }

    /// The phone line reports where guests can reach it.
    pub fn line_open(&self, url: &str) -> Result<(), String> {
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > MAX_URL_CHARS {
            return Err("expected an http(s) URL".into());
        }
        let mut i = self.inner.lock();
        let changed = i.requests.call_url().as_deref() != Some(url);
        i.requests.line = Some((url.into(), Instant::now()));
        if changed {
            self.publish(&mut i);
        }
        Ok(())
    }
}
