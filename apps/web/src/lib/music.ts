import type { DeckState, DeckTrack, Track } from './protocol'

export const HOT_CUE_COLORS = [
  '#22c55e', // green
  '#f43f5e', // rose
  '#f59e0b', // amber
  '#3b82f6', // blue
  '#a855f7', // purple
  '#14b8a6', // teal
  '#f97316', // orange
  '#eab308', // yellow
] as const

export function beatLength(bpm: number): number {
  return bpm > 0 ? 60 / bpm : 0
}

/** Absolute (fractional) beat number of a position on the track's own grid. */
export function beatAt(track: Pick<DeckTrack, 'bpm' | 'beat_offset'>, position: number): number {
  if (track.bpm <= 0) return 0
  return ((position - track.beat_offset) * track.bpm) / 60
}

export function effectiveRate(deck: Pick<DeckState, 'rate' | 'tempo'>): number {
  if (deck.rate > 0.01) return deck.rate
  return 1 + deck.tempo / 100
}

export interface Camelot {
  num: number
  letter: 'A' | 'B'
}

export function parseCamelot(s: string | null | undefined): Camelot | null {
  if (!s) return null
  const m = /^(\d{1,2})([AB])$/i.exec(s.trim())
  if (!m) return null
  const num = Number(m[1])
  if (num < 1 || num > 12) return null
  return { num, letter: m[2].toUpperCase() as 'A' | 'B' }
}

/** Same key, ±1 on the wheel, or relative major/minor. */
export function camelotCompatible(a: string | null | undefined, b: string | null | undefined): boolean {
  const x = parseCamelot(a)
  const y = parseCamelot(b)
  if (!x || !y) return false
  if (x.num === y.num) return true
  if (x.letter !== y.letter) return false
  const d = Math.abs(x.num - y.num)
  return d === 1 || d === 11
}

export function bpmCompatible(trackBpm: number, targetBpm: number, tolerance = 0.06): boolean {
  if (trackBpm <= 0 || targetBpm <= 0) return false
  return Math.abs(trackBpm / targetBpm - 1) <= tolerance
}

/** Camelot key → hue for badges (12 positions around the wheel). */
export function camelotHue(s: string | null | undefined): number | null {
  const c = parseCamelot(s)
  if (!c) return null
  return ((c.num - 1) * 30 + 150) % 360
}

export type TrackLike = Pick<Track, 'bpm' | 'camelot'>
