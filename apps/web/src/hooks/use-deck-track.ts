import type { DeckId, DeckTrack } from '@/lib/protocol'
import { getDeck, useEngineShallow } from '@/lib/store'

const EMPTY = { track: null as DeckTrack | null }

/** The deck's loaded track, stable across state frames unless a field changes. */
export function useDeckTrack(deck: DeckId): DeckTrack | null {
  const track = useEngineShallow((s) => {
    const t = getDeck(s.state, deck)?.track
    return t ?? EMPTY.track
  })
  return track
}
