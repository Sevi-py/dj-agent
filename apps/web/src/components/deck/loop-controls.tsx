import { ChevronLeft, ChevronRight } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { sendCommand } from '@/lib/commands'
import type { DeckId, LoopState } from '@/lib/protocol'
import { useDeckShallow } from '@/lib/store'
import { cn } from '@/lib/utils'

const LOOP_SIZES = [1, 2, 4, 8, 16, 32]
const JUMPS = [32, 16, 4, 1]

interface LoopView {
  loaded: boolean
  active: boolean
  beats: number | null
  hasLoop: boolean
}

function view(loaded: boolean, l: LoopState | null): LoopView {
  return { loaded, active: !!l?.active, beats: l?.beats ?? null, hasLoop: !!l }
}

export function LoopControls({ deck, className }: { deck: DeckId; className?: string }) {
  const v = useDeckShallow(deck, (d) => view(!!d.track, d.loop_state), view(false, null))
  const dis = !v.loaded
  return (
    <div className={cn('@container', className)}>
    <div className="grid h-full content-between gap-x-4 gap-y-2 @[340px]:grid-cols-2">
      <div className="flex flex-col gap-1.5">
      <div className="flex h-3 items-center justify-between">
        <span className="label">Loop</span>
        {v.active && (
          <span className="rounded bg-[#34d399]/15 px-1 font-mono text-[9px] font-bold text-[#34d399]">
            {v.beats !== null ? `${v.beats < 1 ? `1/${Math.round(1 / v.beats)}` : v.beats} BEATS` : 'MANUAL'}
          </span>
        )}
      </div>
      <div className="grid grid-cols-6 gap-1">
        {LOOP_SIZES.map((n) => {
          const on = v.active && v.beats !== null && Math.abs(v.beats - n) < 1e-3
          return (
            <Button
              key={n}
              size="xs"
              variant="deck"
              disabled={dis}
              className={cn('px-0 font-mono', on && 'border-[#34d399]! bg-[#34d399]/15! text-[#34d399]! shadow-[0_0_12px_-3px_#34d399]!')}
              onClick={() => void sendCommand(on ? { type: 'exit_loop', deck } : { type: 'set_loop', deck, beats: n })}
            >
              {n}
            </Button>
          )
        })}
      </div>
      <div className="grid grid-cols-[1fr_1fr_1.7fr_1fr_1fr] gap-1">
        <Button size="xs" variant="deck" className="px-0" disabled={dis} onClick={() => void sendCommand({ type: 'loop_in', deck })}>
          IN
        </Button>
        <Button size="xs" variant="deck" className="px-0" disabled={dis} onClick={() => void sendCommand({ type: 'loop_out', deck })}>
          OUT
        </Button>
        <Button
          size="xs"
          variant="deck"
          className={cn('px-0', v.active && 'border-[#34d399]/60! text-[#34d399]!')}
          disabled={dis || !v.hasLoop}
          onClick={() => void sendCommand(v.active ? { type: 'exit_loop', deck } : { type: 'reloop', deck })}
        >
          {v.active ? 'EXIT' : 'RELOOP'}
        </Button>
        <Button size="xs" variant="deck" className="px-0 font-mono" disabled={dis || !v.hasLoop} onClick={() => void sendCommand({ type: 'resize_loop', deck, factor: 0.5 })}>
          ½×
        </Button>
        <Button size="xs" variant="deck" className="px-0 font-mono" disabled={dis || !v.hasLoop} onClick={() => void sendCommand({ type: 'resize_loop', deck, factor: 2 })}>
          2×
        </Button>
      </div>
      </div>
      <div className="flex flex-col gap-1.5">
      <span className="label">Beat jump</span>
      <div className="grid grid-cols-4 gap-1">
        {JUMPS.map((n) => (
          <Button key={`-${n}`} size="xs" variant="deck" className="gap-0 px-0 font-mono" disabled={dis} onClick={() => void sendCommand({ type: 'beat_jump', deck, beats: -n })}>
            <ChevronLeft className="-mr-0.5 size-2.5" />
            {n}
          </Button>
        ))}
        {[...JUMPS].reverse().map((n) => (
          <Button key={`+${n}`} size="xs" variant="deck" className="gap-0 px-0 font-mono" disabled={dis} onClick={() => void sendCommand({ type: 'beat_jump', deck, beats: n })}>
            {n}
            <ChevronRight className="-ml-0.5 size-2.5" />
          </Button>
        ))}
      </div>
      </div>
    </div>
    </div>
  )
}
