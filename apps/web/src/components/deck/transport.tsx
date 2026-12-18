import { Lock, Pause, Play } from 'lucide-react'
import { useRef } from 'react'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { sendCommand } from '@/lib/commands'
import type { DeckId } from '@/lib/protocol'
import { useDeck, useEngine } from '@/lib/store'
import { cn } from '@/lib/utils'

export function TransportButtons({ deck }: { deck: DeckId }) {
  const playing = useDeck(deck, (d) => d.playing, false)
  const loaded = useDeck(deck, (d) => !!d.track, false)
  const atCue = useDeck(deck, (d) => !d.playing && Math.abs(d.position - d.cue_point) < 0.02, false)
  return (
    <div className="flex flex-col items-center gap-2.5">
      <Tooltip content={<span>Cue — CDJ style. Playing: return to cue & stop. Paused: set cue here.</span>} side="right">
        <button
          type="button"
          disabled={!loaded}
          onPointerDown={(e) => {
            if (e.button !== 0) return
            void sendCommand({ type: 'cue', deck })
          }}
          onClick={(e) => {
            if (e.detail === 0) void sendCommand({ type: 'cue', deck })
          }}
          className={cn(
            'no-select flex size-[52px] items-center justify-center rounded-full border-2 text-[11px] font-black tracking-wider transition-all active:scale-95 disabled:opacity-40',
            atCue && loaded
              ? 'border-[#ff8a1f] bg-[#ff8a1f]/15 text-[#ffb067] shadow-[0_0_18px_-2px_#ff8a1f]'
              : 'border-[#ff8a1f]/50 bg-raised text-[#ff8a1f]/90 hover:border-[#ff8a1f]',
          )}
        >
          CUE
        </button>
      </Tooltip>
      <button
        type="button"
        disabled={!loaded}
        aria-label={playing ? 'Pause' : 'Play'}
        onPointerDown={(e) => {
          if (e.button !== 0) return
          void sendCommand({ type: 'toggle_play', deck })
        }}
        onClick={(e) => {
          if (e.detail === 0) void sendCommand({ type: 'toggle_play', deck })
        }}
        className={cn(
          'no-select flex size-[52px] items-center justify-center rounded-full border-2 transition-all active:scale-95 disabled:opacity-40',
          playing
            ? 'border-[#34d399] bg-[#34d399]/15 text-[#6ee7b7] shadow-[0_0_18px_-2px_#34d399]'
            : 'border-[#34d399]/50 bg-raised text-[#34d399] hover:border-[#34d399]',
          !playing && loaded && 'animate-blink-soft',
        )}
      >
        {playing ? <Pause className="size-5 fill-current" /> : <Play className="ml-0.5 size-5 fill-current" />}
      </button>
    </div>
  )
}

const LONG_PRESS_MS = 450

export function SyncControls({ deck, className }: { deck: DeckId; className?: string }) {
  const syncLock = useDeck(deck, (d) => d.sync_lock, false)
  const keylock = useDeck(deck, (d) => d.keylock, false)
  const loaded = useDeck(deck, (d) => !!d.track, false)
  const isMaster = useEngine((s) => s.state?.master_deck === deck)
  const timer = useRef<number | null>(null)
  const longFired = useRef(false)

  return (
    <div className={cn('grid grid-cols-[1fr_38px] gap-1', className)}>
      <Tooltip content="Click: beat-sync to master. Hold: toggle sync lock.">
        <Button
          variant="deck"
          size="xs"
          active={syncLock}
          disabled={!loaded}
          className="px-0"
          onPointerDown={(e) => {
            if (e.button !== 0) return
            longFired.current = false
            timer.current = window.setTimeout(() => {
              longFired.current = true
              void sendCommand({ type: 'set_sync_lock', deck, enabled: !syncLock })
            }, LONG_PRESS_MS)
          }}
          onPointerUp={() => {
            if (timer.current !== null) window.clearTimeout(timer.current)
            timer.current = null
          }}
          onClick={() => {
            if (!longFired.current) void sendCommand({ type: 'sync', deck })
            longFired.current = false
          }}
          onPointerLeave={() => {
            if (timer.current !== null) window.clearTimeout(timer.current)
            timer.current = null
          }}
        >
          SYNC
        </Button>
      </Tooltip>
      <Tooltip content="Sync lock: keep following the master tempo">
        <Button
          variant="deck"
          size="xs"
          active={syncLock}
          disabled={!loaded}
          aria-label="Sync lock"
          onClick={() => void sendCommand({ type: 'set_sync_lock', deck, enabled: !syncLock })}
        >
          <Lock className="size-3" />
        </Button>
      </Tooltip>
      <Button
        variant="deck"
        size="xs"
        active={isMaster}
        className={cn('px-0', isMaster && 'border-master! bg-master/15! text-master! shadow-[0_0_14px_-3px_var(--color-master)]!')}
        onClick={() => void sendCommand({ type: 'set_master', deck })}
      >
        MASTER
      </Button>
      <Button
        variant="deck"
        size="xs"
        active={keylock}
        className="px-0"
        onClick={() => void sendCommand({ type: 'set_keylock', deck, enabled: !keylock })}
        title="Keylock (master tempo)"
      >
        KEY
      </Button>
    </div>
  )
}
