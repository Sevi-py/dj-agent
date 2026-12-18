// Smooth playheads: the engine reports positions ~30×/s; we extrapolate with `rate`
// between frames and gently steer toward the server's prediction to avoid jitter.

import { MOCK_MODE } from './config'
import { effectiveRate } from './music'
import type { DeckId } from './protocol'
import { engineStore } from './store'

interface LivePos {
  pos: number
  t: number
  trackId: string | null
  playing: boolean
}

const live: Record<DeckId, LivePos> = {
  a: { pos: 0, t: 0, trackId: null, playing: false },
  b: { pos: 0, t: 0, trackId: null, playing: false },
}

/** Stop extrapolating if no frame arrived for this long (engine stalled / disconnected). */
const MAX_EXTRAPOLATE_S = 0.75

export function updateLive(now: number): void {
  const { state, receivedAt, connection } = engineStore.getState()
  if (!state) return
  const age = Math.max(0, (now - receivedAt) / 1000)
  const stale = age > MAX_EXTRAPOLATE_S || (connection !== 'open' && !MOCK_MODE && connection !== 'mock')
  for (const d of state.decks) {
    const L = live[d.id]
    const trackId = d.track?.id ?? null
    const rate = effectiveRate(d)
    let predicted = d.position + (d.playing && !stale ? rate * age : 0)
    const loop = d.loop_state
    if (d.playing && loop?.active && predicted >= loop.end && loop.end > loop.start) {
      predicted = loop.start + ((predicted - loop.start) % (loop.end - loop.start))
    }
    if (d.duration > 0) predicted = Math.min(predicted, d.duration)
    if (!d.playing || stale || trackId !== L.trackId || !L.playing) {
      L.pos = predicted
    } else {
      const dt = Math.max(0, (now - L.t) / 1000)
      let adv = L.pos + rate * dt
      if (loop?.active && adv >= loop.end && loop.end > loop.start) {
        adv = loop.start + ((adv - loop.start) % (loop.end - loop.start))
      }
      const err = predicted - adv
      L.pos = Math.abs(err) > 0.08 ? predicted : adv + err * 0.12
    }
    L.t = now
    L.trackId = trackId
    L.playing = d.playing && !stale
  }
}

export function livePosition(deck: DeckId): number {
  return live[deck].pos
}
