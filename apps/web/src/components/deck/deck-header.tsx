import { Loader2 } from 'lucide-react'
import { useRef } from 'react'
import { useDeckTrack } from '@/hooks/use-deck-track'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { camelotHue } from '@/lib/music'
import type { DeckId } from '@/lib/protocol'
import { engineStore, getDeck, useDeck } from '@/lib/store'
import { cn, formatTime } from '@/lib/utils'

export function KeyBadge({ camelot, keyName, className }: { camelot: string | null; keyName?: string | null; className?: string }) {
  const hue = camelotHue(camelot)
  if (!camelot && !keyName) return <span className={cn('text-[10px] text-faint', className)}>—</span>
  return (
    <span
      title={keyName ?? undefined}
      className={cn('inline-flex h-5 items-center rounded-[5px] px-1.5 font-mono text-[10px] font-bold tabular', className)}
      style={
        hue !== null
          ? { background: `hsl(${hue} 70% 50% / 0.16)`, color: `hsl(${hue} 85% 68%)`, boxShadow: `inset 0 0 0 1px hsl(${hue} 70% 55% / 0.35)` }
          : undefined
      }
    >
      {camelot ?? keyName}
    </span>
  )
}

export function DeckHeader({ deck }: { deck: DeckId }) {
  const track = useDeckTrack(deck)
  const loading = useDeck(deck, (d) => d.loading, false)
  const bpm = useDeck(deck, (d) => d.bpm, 0)
  const tempo = useDeck(deck, (d) => d.tempo, 0)
  const elapsedRef = useRef<HTMLSpanElement>(null)
  const remainRef = useRef<HTMLSpanElement>(null)

  useFrame(() => {
    const d = getDeck(engineStore.getState().state, deck)
    const e = elapsedRef.current
    const r = remainRef.current
    if (!e || !r) return
    if (!d?.track) {
      e.textContent = '0:00.0'
      r.textContent = '-0:00.0'
      return
    }
    const p = livePosition(deck)
    const et = formatTime(p, true)
    const rt = `-${formatTime(Math.max(0, d.duration - p), true)}`
    if (e.textContent !== et) e.textContent = et
    if (r.textContent !== rt) r.textContent = rt
    r.style.color = d.duration - p < 30 && d.playing ? 'var(--color-danger)' : ''
  })

  return (
    <div className="flex items-start gap-2.5">
      <div className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-deck text-lg font-black text-black shadow-[0_0_20px_-4px_var(--deck)]">
        {deck.toUpperCase()}
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <h2 className="truncate text-[15px] leading-5 font-semibold text-fg">
            {track ? track.title : <span className="text-faint">Empty deck</span>}
          </h2>
          {loading && <Loader2 className="size-3.5 shrink-0 animate-spin text-deck" />}
        </div>
        <div className="flex items-center gap-2 text-xs text-muted">
          <span className="truncate">{track ? (track.artist ?? 'Unknown artist') : 'Drag a track here or use Load in the library'}</span>
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {track && <KeyBadge camelot={track.camelot} keyName={track.key} />}
        <div className="text-right">
          <div className="font-mono text-[19px] leading-5 font-bold text-fg tabular">{track ? bpm.toFixed(2) : '—.—'}</div>
          <div className="font-mono text-[10px] leading-3 text-faint tabular">
            {track ? `${track.bpm.toFixed(1)} · ${tempo >= 0 ? '+' : ''}${tempo.toFixed(2)}%` : 'BPM'}
          </div>
        </div>
        <div className="w-[74px] text-right">
          <div className="font-mono text-[13px] leading-5 font-semibold text-fg tabular">
            <span ref={elapsedRef}>0:00.0</span>
          </div>
          <div className="font-mono text-[11px] leading-3 text-muted tabular">
            <span ref={remainRef}>-0:00.0</span>
          </div>
        </div>
      </div>
    </div>
  )
}
