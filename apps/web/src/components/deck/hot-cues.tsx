import { Plus } from 'lucide-react'
import { sendCommand } from '@/lib/commands'
import { HOT_CUE_COLORS } from '@/lib/music'
import type { DeckId } from '@/lib/protocol'
import { useDeck, useDeckShallow } from '@/lib/store'
import { cn, formatTime } from '@/lib/utils'

const EMPTY: (number | null)[] = Array.from({ length: 8 }, () => null)

/** 8 hot cue pads. Empty: set. Set: jump. Shift-click / right-click: clear. */
export function HotCues({ deck, className }: { deck: DeckId; className?: string }) {
  const cues = useDeckShallow(deck, (d) => d.hot_cues, EMPTY)
  const loaded = useDeck(deck, (d) => !!d.track, false)
  return (
    <div className={cn('grid grid-cols-8 gap-1', className)}>
      {Array.from({ length: 8 }, (_, slot) => {
        const pos = cues[slot] ?? null
        const color = HOT_CUE_COLORS[slot]
        const set = pos !== null
        return (
          <button
            key={slot}
            type="button"
            disabled={!loaded}
            title={set ? `Hot cue ${slot + 1} @ ${formatTime(pos)} — shift/right-click to clear` : `Set hot cue ${slot + 1}`}
            onContextMenu={(e) => {
              e.preventDefault()
              if (set) void sendCommand({ type: 'clear_hot_cue', deck, slot })
            }}
            onPointerDown={(e) => {
              if (e.button !== 0) return
              if (e.shiftKey) {
                if (set) void sendCommand({ type: 'clear_hot_cue', deck, slot })
                return
              }
              void sendCommand(set ? { type: 'trigger_hot_cue', deck, slot } : { type: 'set_hot_cue', deck, slot })
            }}
            onClick={(e) => {
              // Keyboard activation; pointers already acted on pointerdown.
              if (e.detail === 0) void sendCommand(set ? { type: 'trigger_hot_cue', deck, slot } : { type: 'set_hot_cue', deck, slot })
            }}
            className={cn(
              'no-select group relative flex h-9 flex-col items-start justify-between overflow-hidden rounded-md border px-1.5 py-1 text-left transition-all active:scale-[0.97] disabled:opacity-40',
              set ? 'border-transparent' : 'border-line-2 bg-raised hover:border-[#3a4150]',
            )}
            style={
              set
                ? {
                    background: `linear-gradient(180deg, ${color}40, ${color}22)`,
                    boxShadow: `inset 0 0 0 1px ${color}aa, 0 0 14px -6px ${color}`,
                  }
                : undefined
            }
          >
            <span className="flex w-full items-center justify-between">
              <span className="text-[10px] leading-none font-black" style={{ color: set ? color : 'var(--color-faint)' }}>
                {slot + 1}
              </span>
              {!set && <Plus className="size-2.5 text-faint opacity-0 transition-opacity group-hover:opacity-100" />}
            </span>
            <span className={cn('font-mono text-[9px] leading-none tabular', set ? 'text-fg/85' : 'text-transparent')}>
              {set ? formatTime(pos) : '—'}
            </span>
          </button>
        )
      })}
    </div>
  )
}
