//! Music library: scans a folder, analyses tracks in the background and caches
//! results (`<data>/analysis/<id>.json`, `<data>/waveforms/<id>.json`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use dj_core::library::{StemStatus, Track};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aif", "aiff", "opus", "mp4"];

/// Bump when the analysis algorithm changes so cached results are recomputed.
const ANALYSIS_VERSION: u32 = 5;

#[derive(Serialize, Deserialize)]
struct CachedAnalysis {
    version: u32,
    file_size: u64,
    /// The title comes from a tag, not from the file name. Missing in older caches.
    #[serde(default)]
    tagged: Option<bool>,
    track: Track,
}

pub struct Library {
    pub dir: PathBuf,
    pub data_dir: PathBuf,
    tracks: RwLock<HashMap<String, Track>>,
    paths: RwLock<HashMap<String, PathBuf>>,
}

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    out.chars().take(48).collect()
}

/// Stable id from file name + size.
pub fn track_id(path: &Path, size: u64) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut key = name.into_bytes();
    key.extend_from_slice(&size.to_le_bytes());
    format!("{}-{:08x}", slugify(&stem), fnv1a(&key) as u32)
}

/// Artist and title from a file name when tags are missing: "Artist - Title", or the other way round.
fn split_name(stem: &str, title_first: bool) -> (Option<String>, String) {
    match stem.split_once(" - ") {
        Some((a, b)) => {
            let (artist, title) = if title_first { (b, a) } else { (a, b) };
            (Some(artist.trim().to_string()), title.trim().to_string())
        }
        None => (None, stem.trim().to_string()),
    }
}

fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// Whether the tagged songs (file stem, title) show that this library names files "Title - Artist".
fn names_title_first<'a>(tagged: impl Iterator<Item = (String, &'a str)>) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let votes: i32 = tagged
        .filter_map(|(stem, title)| {
            let (first, second) = stem.split_once(" - ")?;
            let title = plain(title);
            Some((plain(first) == title) as i32 - (plain(second) == title) as i32)
        })
        .sum();
    votes > 0
}

impl Library {
    pub fn new(dir: PathBuf, data_dir: PathBuf) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        for sub in ["analysis", "waveforms", "stems"] {
            std::fs::create_dir_all(data_dir.join(sub))?;
        }
        Ok(Arc::new(Self { dir, data_dir, tracks: RwLock::new(HashMap::new()), paths: RwLock::new(HashMap::new()) }))
    }

    fn analysis_path(&self, id: &str) -> PathBuf {
        self.data_dir.join("analysis").join(format!("{id}.json"))
    }

    fn waveform_path(&self, id: &str) -> PathBuf {
        self.data_dir.join("waveforms").join(format!("{id}.json"))
    }

    pub fn stems_dir(&self) -> PathBuf {
        self.data_dir.join("stems")
    }

    /// Scan the library folder. Returns ids that still need analysis.
    pub fn scan(&self) -> Result<Vec<String>> {
        let mut found = HashMap::new();
        let mut paths = HashMap::new();
        let mut pending = Vec::new();
        let mut untagged = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir(&self.dir)?.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if !path.is_file() || !is_audio(&path) {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            let id = track_id(&path, size);
            let cached = std::fs::read(self.analysis_path(&id))
                .ok()
                .and_then(|b| serde_json::from_slice::<CachedAnalysis>(&b).ok())
                .filter(|c| matches!(c.version, 4 | ANALYSIS_VERSION) && c.file_size == size && self.waveform_path(&id).exists());
            let has_title = || dj_core::decode::has_title(&path).unwrap_or(false);
            let mut track = match cached {
                Some(mut c) => {
                    let outdated = c.version == 4 || c.tagged.is_none();
                    if c.version == 4 {
                        c.track.genre = dj_core::decode::genre(&path).ok().flatten();
                        c.version = ANALYSIS_VERSION;
                    }
                    if !*c.tagged.get_or_insert_with(has_title) {
                        untagged.push(id.clone());
                    }
                    if outdated {
                        let _ = write_json(&self.analysis_path(&id), &c);
                    }
                    c.track
                }
                None => {
                    pending.push(id.clone());
                    if !has_title() {
                        untagged.push(id.clone());
                    }
                    let (artist, title) = split_name(&stem(&path), false);
                    Track {
                        id: id.clone(),
                        title,
                        artist,
                        genre: None,
                        file_name: path.file_name().unwrap().to_string_lossy().to_string(),
                        duration: 0.0,
                        bpm: 0.0,
                        beat_offset: 0.0,
                        key: None,
                        camelot: None,
                        energy: 0.0,
                        analyzed: false,
                        analysis_error: None,
                        stems: StemStatus::None,
                    }
                }
            };
            // Keep live job status if we already know the track.
            let previous = self.tracks.read().get(&id).map(|t| t.stems);
            track.stems = match previous {
                Some(s @ (StemStatus::Queued | StemStatus::Running | StemStatus::Failed)) => s,
                _ => {
                    if crate::stems::existing_stems(&self.stems_dir(), &id).is_some() {
                        StemStatus::Ready
                    } else {
                        StemStatus::None
                    }
                }
            };
            paths.insert(id.clone(), path);
            found.insert(id, track);
        }
        // Files without tags are most likely named like the rest of the library.
        let tagged = found.values().filter(|t| t.analyzed && !untagged.contains(&t.id));
        if names_title_first(tagged.map(|t| (stem(Path::new(&t.file_name)), t.title.as_str()))) {
            for t in found.values_mut().filter(|t| untagged.contains(&t.id)) {
                (t.artist, t.title) = split_name(&stem(Path::new(&t.file_name)), true);
            }
        }
        *self.tracks.write() = found;
        *self.paths.write() = paths;
        Ok(pending)
    }

    pub fn tracks(&self) -> Vec<Track> {
        let mut v: Vec<Track> = self.tracks.read().values().cloned().collect();
        v.sort_by(|a, b| {
            let ka = (a.artist.clone().unwrap_or_default().to_lowercase(), a.title.to_lowercase());
            let kb = (b.artist.clone().unwrap_or_default().to_lowercase(), b.title.to_lowercase());
            ka.cmp(&kb)
        });
        v
    }

    pub fn get(&self, id: &str) -> Option<Track> {
        self.tracks.read().get(id).cloned()
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.paths.read().get(id).cloned()
    }

    pub fn set_stem_status(&self, id: &str, status: StemStatus) {
        if let Some(t) = self.tracks.write().get_mut(id) {
            t.stems = status;
        }
    }

    pub fn waveform(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.waveform_path(id)).ok()
    }

    /// Decode + analyse one track and persist the result (blocking; run off the async runtime).
    pub fn analyze_blocking(&self, id: &str) -> Result<Track> {
        let path = self.path(id).context("unknown track")?;
        let size = std::fs::metadata(&path)?.len();
        let audio = dj_core::decode::decode_file(&path)?;
        let analysis = dj_core::analysis::analyze(&audio.mono(), audio.sample_rate);

        let mut track = self.get(id).context("unknown track")?;
        let tagged = audio.title.as_ref().filter(|t| !t.trim().is_empty());
        if let Some(t) = tagged {
            track.title = t.trim().to_string();
        }
        if let Some(a) = audio.artist.as_ref().filter(|a| !a.trim().is_empty()) {
            // ID3v2.3 separates multiple artists with slashes.
            track.artist = Some(a.split('/').map(str::trim).collect::<Vec<_>>().join(", "));
        }
        track.genre = dj_core::decode::genre(&path).ok().flatten();
        track.duration = audio.duration();
        track.bpm = analysis.bpm;
        track.beat_offset = analysis.beat_offset;
        track.key = analysis.key;
        track.camelot = analysis.camelot;
        track.energy = analysis.energy;
        track.analyzed = true;
        track.analysis_error = None;

        write_json(&self.waveform_path(id), &analysis.waveform)?;
        let mut stored = track.clone();
        stored.stems = StemStatus::None;
        write_json(
            &self.analysis_path(id),
            &CachedAnalysis { version: ANALYSIS_VERSION, file_size: size, tagged: Some(tagged.is_some()), track: stored },
        )?;
        let status = self.get(id).map(|t| t.stems).unwrap_or_default();
        track.stems = status;
        self.tracks.write().insert(id.to_string(), track.clone());
        Ok(track)
    }

    pub fn mark_failed(&self, id: &str, err: &str) {
        if let Some(t) = self.tracks.write().get_mut(id) {
            t.analysis_error = Some(err.to_string());
        }
    }

    /// Save an uploaded file into the library folder, avoiding overwrites.
    pub fn save_upload(&self, file_name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let clean: String = Path::new(file_name)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "upload.mp3".into())
            .chars()
            .filter(|c| !matches!(c, '/' | '\\' | '\0'))
            .collect();
        let candidate = self.dir.join(&clean);
        if !is_audio(&candidate) {
            anyhow::bail!("{clean}: unsupported file type");
        }
        let mut path = candidate.clone();
        let mut n = 1;
        while path.exists() {
            let stem = candidate.file_stem().unwrap().to_string_lossy();
            let ext = candidate.extension().unwrap().to_string_lossy();
            path = self.dir.join(format!("{stem} ({n}).{ext}"));
            n += 1;
        }
        std::fs::write(&path, bytes)?;
        Ok(path)
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_the_naming_order_from_tagged_songs() {
        let first = |songs: &[(&str, &str)]| names_title_first(songs.iter().map(|(s, t)| (s.to_string(), *t)));
        assert!(first(&[
            ("Levels - Avicii", "Levels"),
            ("Yeah! - USHER", "Yeah!"),
            ("Clean Bandit - Rather Be", "Rather Be"),
            ("No separator", "No separator"),
        ]));
        assert!(!first(&[("Avicii - Levels", "Levels")]));
        assert!(!first(&[]), "\"Artist - Title\" unless there is evidence");
        assert_eq!(split_name("Traum - CRO", true), (Some("CRO".into()), "Traum".into()));
        assert_eq!(split_name("CRO - Traum", false), (Some("CRO".into()), "Traum".into()));
        assert_eq!(split_name("Traum", true), (None, "Traum".into()));
    }
}
