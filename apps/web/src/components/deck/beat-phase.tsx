import { useRef } from 'react'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { beatAt } from '@/lib/music'
import type { DeckId } from '@/lib/protocol'
import { engineStore, getDeck } from '@/lib/store'
import { cn } from '@/lib/utils'

/** Four blocks showing the beat within the bar (lit block follows the playhead). */
export function BeatPhase({ deck, className }: { deck: DeckId; className?: string }) {
  const refs = [useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null)]
  useFrame(() => {
    const d = getDeck(engineStore.getState().state, deck)
    let active = -1
    let frac = 0
    if (d?.track && d.track.bpm > 0) {
      const b = beatAt(d.track, livePosition(deck))
      if (b >= 0) {
        active = Math.floor(b) % 4
        frac = b - Math.floor(b)
      }
    }
    refs.forEach((r, i) => {
      const el = r.current
      if (!el) return
      const on = i === active
      el.style.opacity = on ? String(1 - frac * 0.55) : '1'
      el.dataset.on = on ? 'true' : 'false'
    })
  })
  return (
    <div className={cn('flex gap-1', className)}>
      {refs.map((r, i) => (
        <div
          key={i}
          ref={r}
          data-on="false"
          className={cn(
            'h-1.5 flex-1 rounded-[2px] bg-raised-2 data-[on=true]:bg-deck data-[on=true]:shadow-[0_0_8px_var(--deck)]',
            i === 0 && 'data-[on=true]:bg-white data-[on=true]:shadow-[0_0_8px_white]',
          )}
        />
      ))}
    </div>
  )
}
