//! Bounded song selection from library metadata.

use std::collections::VecDeque;

use dj_core::library::{StemStatus, Track};
use dj_core::performance::{match_tempo, MATCH_LIMIT};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::clip;

pub const SHORTLIST: usize = 6;
pub const MAX_LIMIT: usize = 10;
const DEFAULT_LIMIT: usize = 6;
const MAX_TAG_CHARS: usize = 100;
/// The provider won't send longer recordings to the child.
const MAX_SECONDS: f64 = 600.0;

/// All fields are optional. Results are sorted by how well they follow the last planned song.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Search {
    /// Words that must all appear in the title, artist, genre or file name.
    pub query: Option<String>,
    pub genre: Option<String>,
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    /// Only songs the engine can beatmatch to this effective BPM, including half/double time.
    pub match_bpm: Option<f64>,
    /// True for songs with separate vocal, drum and instrumental controls.
    pub stems: Option<bool>,
    /// Camelot key such as "8A". Matches harmonically compatible keys too.
    pub camelot: Option<String>,
    /// 0..1
    pub energy_min: Option<f32>,
    /// 0..1
    pub energy_max: Option<f32>,
    /// Skip this many results to see more.
    pub offset: usize,
    /// 1..10, default 6.
    pub limit: Option<usize>,
}

pub fn json(t: &Track, recently_played: bool) -> Value {
    json!({
        "track_id": t.id,
        "title": clip(&t.title, MAX_TAG_CHARS),
        "artist": t.artist.as_deref().map(|s| clip(s, MAX_TAG_CHARS)),
        "genre": t.genre.as_deref().map(|s| clip(s, MAX_TAG_CHARS)),
        "bpm": (t.bpm * 100.0).round() / 100.0,
        "key": t.key,
        "camelot": t.camelot,
        "energy": (t.energy * 100.0).round() / 100.0,
        "duration_seconds": t.duration.round(),
        "first_downbeat_seconds": t.beat_offset,
        "stems": t.stems == StemStatus::Ready,
        "recently_played": recently_played,
    })
}

/// Whether a transition into this song can be planned at all.
pub fn playable(t: &Track) -> bool {
    t.analyzed && t.bpm > 0.0 && t.duration > 0.0 && t.duration <= MAX_SECONDS
}

fn harmonic(a: &str, b: &str) -> bool {
    let parse = |s: &str| {
        let s = s.trim().to_ascii_uppercase();
        let mode = s.chars().last().filter(|c| matches!(c, 'A' | 'B'))?;
        Some((s[..s.len() - 1].parse::<i32>().ok()?, mode))
    };
    match (parse(a), parse(b)) {
        (Some((x, m)), Some((y, n))) => x == y || m == n && matches!((x - y).abs(), 1 | 11),
        _ => false,
    }
}

/// Tempo change in percent needed to match, counting half and double time as equal.
fn tempo_gap(a: f64, b: f64) -> f64 {
    let octaves = (b / a).log2();
    ((octaves - octaves.round()).exp2() - 1.0).abs() * 100.0
}

/// Lower is better.
fn distance(from: Option<&Track>, t: &Track, played: &VecDeque<String>) -> f64 {
    // The longer ago a song played, the smaller its penalty.
    let repeat = played.iter().rposition(|id| *id == t.id).map_or(0.0, |i| 100.0 + i as f64);
    let Some(f) = from else { return repeat };
    let key = match (&f.camelot, &t.camelot) {
        (Some(a), Some(b)) if harmonic(a, b) => 0.0,
        _ => 5.0,
    };
    let genre = if f.genre.is_some() && f.genre == t.genre { 0.0 } else { 2.0 };
    repeat + tempo_gap(f.bpm, t.bpm).min(30.0) + key + genre + (f.energy - t.energy).abs() as f64 * 10.0
}

/// Every match, best first, and the requested page of it.
pub fn search(
    tracks: Vec<Track>,
    from: Option<&Track>,
    exclude: &[String],
    played: &VecDeque<String>,
    s: &Search,
) -> (usize, Vec<Value>) {
    let words: Vec<String> =
        s.query.iter().flat_map(|q| q.split_whitespace()).map(str::to_lowercase).collect();
    let genre = s.genre.as_ref().map(|g| g.trim().to_lowercase());
    let mut found: Vec<(f64, Track)> = tracks
        .into_iter()
        .filter(|t| playable(t) && !exclude.contains(&t.id))
        .filter(|t| {
            let text = format!(
                "{} {} {} {}",
                t.title,
                t.artist.as_deref().unwrap_or(""),
                t.genre.as_deref().unwrap_or(""),
                t.file_name
            )
            .to_lowercase();
            words.iter().all(|w| text.contains(w))
                && genre.as_ref().is_none_or(|g| t.genre.as_ref().is_some_and(|x| x.to_lowercase().contains(g)))
                && s.bpm_min.is_none_or(|v| t.bpm >= v)
                && s.bpm_max.is_none_or(|v| t.bpm <= v)
                && s.match_bpm.is_none_or(|v| v > 0.0 && match_tempo(t.bpm, v).abs() <= MATCH_LIMIT)
                && s.stems.is_none_or(|want| (t.stems == StemStatus::Ready) == want)
                && s.energy_min.is_none_or(|v| t.energy >= v)
                && s.energy_max.is_none_or(|v| t.energy <= v)
                && s.camelot.as_ref().is_none_or(|c| t.camelot.as_ref().is_some_and(|x| harmonic(c, x)))
        })
        .map(|t| (distance(from, &t, played), t))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let limit = s.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let page = found.iter().skip(s.offset).take(limit).map(|(_, t)| json(t, played.contains(&t.id))).collect();
    (found.len(), page)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, bpm: f64, camelot: &str, genre: &str) -> Track {
        serde_json::from_value(json!({
            "id": id, "title": format!("Song {id}"), "artist": "Someone", "genre": genre, "file_name": "x.wav",
            "duration": 200.0, "bpm": bpm, "beat_offset": 0.0, "key": null, "camelot": camelot, "energy": 0.5,
            "analyzed": true, "analysis_error": null, "stems": "none",
        }))
        .unwrap()
    }

    fn ids(found: &[Value]) -> Vec<&str> {
        found.iter().map(|v| v["track_id"].as_str().unwrap()).collect()
    }

    #[test]
    fn ranks_filters_and_pages() {
        let lib = || {
            vec![
                track("far", 90.0, "2B", "Rock"),
                track("near", 125.0, "8A", "House"),
                track("half", 62.0, "8A", "House"),
                track("played", 124.0, "8A", "House"),
                track("now", 124.0, "8A", "House"),
            ]
        };
        let (from, played) = (track("now", 124.0, "8A", "House"), VecDeque::from(["played".to_string()]));
        let exclude = ["now".to_string()];
        let run = |s: Search| search(lib(), Some(&from), &exclude, &played, &s);

        let (total, all) = run(Search::default());
        assert_eq!((total, ids(&all)), (4, vec!["half", "near", "far", "played"]));
        assert_eq!(all[3]["recently_played"], true);

        let (total, page) = run(Search { offset: 1, limit: Some(1), ..Default::default() });
        assert_eq!((total, ids(&page)), (4, vec!["near"]));
        assert_eq!(ids(&run(Search { genre: Some("rock".into()), ..Default::default() }).1), ["far"]);
        assert_eq!(ids(&run(Search { query: Some("HOUSE near".into()), ..Default::default() }).1), ["near"]);
        assert_eq!(ids(&run(Search { camelot: Some("1b".into()), ..Default::default() }).1), ["far"]);
        assert_eq!(ids(&run(Search { bpm_min: Some(124.5), ..Default::default() }).1), ["near"]);
    }

    #[test]
    fn mashup_search_uses_the_engine_tempo_and_stem_readiness() {
        let tracks = || {
            let mut half = track("half", 62.0, "8A", "House");
            let mut far = track("far", 88.0, "8A", "House");
            half.stems = StemStatus::Ready;
            far.stems = StemStatus::Ready;
            vec![half, far, track("no-stems", 124.0, "8A", "House")]
        };
        let run = |s: Search| search(tracks(), None, &[], &VecDeque::new(), &s).1;
        let filter = Search { match_bpm: Some(124.0), stems: Some(true), ..Default::default() };
        assert_eq!(ids(&run(filter)), ["half"]);
        assert_eq!(ids(&run(Search { match_bpm: Some(124.0), ..Default::default() })), ["half", "no-stems"]);
    }

    #[test]
    fn pages_stay_bounded_and_odd_keys_are_safe() {
        let many = (0..200).map(|n| track(&format!("t{n:03}"), 120.0, "8A", "")).collect();
        let s = Search { limit: Some(5000), ..Default::default() };
        let (total, page) = search(many, None, &[], &VecDeque::new(), &s);
        assert_eq!((total, page.len()), (200, MAX_LIMIT));
        assert!(harmonic("12A", "1A") && harmonic("8A", "8B") && !harmonic("8A", "9B"));
        assert!(!harmonic("", "8A") && !harmonic("é", "8A") && !harmonic("A", "A"));
    }
}
