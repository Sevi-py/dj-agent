// Fake library + procedurally generated 3-band waveforms for mock mode.

import type { Job, StemBackendInfo, Track, Waveform } from '../protocol'

const SEED_TRACKS: Array<Omit<Track, 'file_name' | 'analyzed' | 'analysis_error'>> = [
  { id: 'mock-01', title: 'Neon Harbor', artist: 'Kaito Vale', duration: 312, bpm: 124, beat_offset: 0.21, key: 'A minor', camelot: '8A', energy: 0.72, stems: 'ready' },
  { id: 'mock-02', title: 'Glass Cathedral', artist: 'Mira Okon', duration: 284, bpm: 126, beat_offset: 0.08, key: 'E minor', camelot: '9A', energy: 0.81, stems: 'ready' },
  { id: 'mock-03', title: 'Low Orbit', artist: 'Delta Spline', duration: 356, bpm: 122, beat_offset: 0.34, key: 'C major', camelot: '8B', energy: 0.58, stems: 'none' },
  { id: 'mock-04', title: 'Saltwater Static', artist: 'Juno Reyes-Park', duration: 248, bpm: 128, beat_offset: 0.12, key: 'D minor', camelot: '7A', energy: 0.88, stems: 'none' },
  { id: 'mock-05', title: 'Paper Satellites', artist: 'The Quiet Engines', duration: 401, bpm: 118, beat_offset: 0.45, key: 'F# minor', camelot: '11A', energy: 0.46, stems: 'failed' },
  { id: 'mock-06', title: 'Afterglow Protocol', artist: 'Sena Ward', duration: 296, bpm: 125, beat_offset: 0.03, key: 'G major', camelot: '9B', energy: 0.77, stems: 'none' },
  { id: 'mock-07', title: 'Concrete Bloom', artist: 'Halvard', duration: 337, bpm: 132, beat_offset: 0.27, key: 'B minor', camelot: '10A', energy: 0.93, stems: 'none' },
  { id: 'mock-08', title: 'Velvet Interlude', artist: null, duration: 205, bpm: 98, beat_offset: 0.6, key: 'Bb major', camelot: '6B', energy: 0.31, stems: 'none' },
  { id: 'mock-09', title: 'Tidal Lock', artist: 'Ostra & Fen', duration: 318, bpm: 123.5, beat_offset: 0.15, key: 'A minor', camelot: '8A', energy: 0.69, stems: 'ready' },
  { id: 'mock-10', title: 'Northern Wires', artist: 'Kaito Vale', duration: 274, bpm: 127, beat_offset: 0.09, key: 'C minor', camelot: '5A', energy: 0.84, stems: 'none' },
]

export function mockTracks(): Track[] {
  return SEED_TRACKS.map((t) => ({
    ...t,
    file_name: `${t.artist ? `${t.artist} - ` : ''}${t.title}.mp3`,
    analyzed: true,
    analysis_error: null,
  }))
}

export function mockTrackFromFile(name: string, index: number): Track {
  const base = name.replace(/\.[a-z0-9]+$/i, '')
  const [artist, title] = base.includes(' - ') ? base.split(' - ', 2) : [null, base]
  return {
    id: `upload-${Date.now().toString(36)}-${index}`,
    title: title ?? base,
    artist,
    file_name: name,
    duration: 200 + ((index * 37) % 160),
    bpm: 120 + ((index * 3) % 10),
    beat_offset: 0.1,
    key: 'A minor',
    camelot: '8A',
    energy: 0.6,
    analyzed: true,
    analysis_error: null,
    stems: 'none',
  }
}

function hash(s: string): number {
  let h = 2166136261
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i)
    h = Math.imul(h, 16777619)
  }
  return h >>> 0
}

function rng(seed: number): () => number {
  let a = seed || 1
  return () => {
    a = (a + 0x6d2b79f5) | 0
    let t = Math.imul(a ^ (a >>> 15), 1 | a)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const waveCache = new Map<string, Waveform>()

/** Song-like structure: intro / build / drop / break / drop / outro with kicks on the grid. */
export function mockWaveform(track: Pick<Track, 'id' | 'duration' | 'bpm' | 'beat_offset'>): Waveform {
  const cached = waveCache.get(track.id)
  if (cached) return cached
  const pps = 100
  const n = Math.ceil(track.duration * pps)
  const rand = rng(hash(track.id))
  const beat = 60 / track.bpm
  const bar = beat * 4
  const phrase = bar * 16
  const low = new Array<number>(n)
  const mid = new Array<number>(n)
  const high = new Array<number>(n)
  const peak = new Array<number>(n)
  // Section energy per 16-bar phrase.
  const phrases = Math.ceil(track.duration / phrase) + 1
  const sections: number[] = []
  for (let p = 0; p < phrases; p++) {
    const r = rand()
    if (p === 0) sections.push(0.45)
    else if (p === phrases - 2) sections.push(0.5)
    else if (p % 4 === 3) sections.push(0.3 + r * 0.15) // breakdown
    else sections.push(0.75 + r * 0.25)
  }
  let noise = 0
  for (let i = 0; i < n; i++) {
    const t = i / pps
    const rel = t - track.beat_offset
    const ph = Math.max(0, Math.floor(rel / phrase))
    const energy = sections[Math.min(ph, sections.length - 1)]
    const breakdown = energy < 0.5
    const inBeat = ((rel % beat) + beat) % beat
    const kick = breakdown ? 0 : Math.exp(-inBeat * 18)
    const offbeat = ((rel + beat / 2) % beat + beat) % beat
    const hat = Math.exp(-offbeat * 40)
    noise = noise * 0.85 + (rand() - 0.5) * 0.3
    const fadeIn = Math.min(1, t / 2)
    const fadeOut = Math.min(1, (track.duration - t) / 3)
    const env = fadeIn * fadeOut
    const pad = 0.35 + 0.15 * Math.sin(t * 0.7) + noise * 0.2
    const lowV = env * (0.18 + kick * 0.82 * energy + (breakdown ? 0.15 : 0))
    const midV = env * (pad * (breakdown ? 0.85 : energy) * 0.8 + kick * 0.15)
    const highV = env * (hat * 0.6 * energy + 0.12 + Math.abs(noise) * 0.4) * (breakdown ? 0.5 : 1)
    low[i] = Math.round(Math.min(1, lowV) * 255)
    mid[i] = Math.round(Math.min(1, Math.max(0, midV)) * 220)
    high[i] = Math.round(Math.min(1, Math.max(0, highV)) * 180)
    peak[i] = Math.max(low[i], mid[i], high[i])
  }
  const wf: Waveform = { points_per_second: pps, peak, low, mid, high }
  waveCache.set(track.id, wf)
  return wf
}

export const mockStemBackend: StemBackendInfo = {
  colab_installed: true,
  colab_version: 'mock',
  session: null,
  gpu: 'T4 (mock)',
  vocal_model: 'mock-vocals',
  drum_model: 'mock-drums',
}

export function mockJob(id: number, trackId: string): Job {
  const now = Date.now()
  return {
    id,
    track_id: trackId,
    kind: 'stems',
    status: 'queued',
    stage: 'Queued',
    progress: 0,
    error: null,
    created_at: now,
    updated_at: now,
  }
}
