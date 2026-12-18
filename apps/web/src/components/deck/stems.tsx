import { AlertTriangle, AudioLines, Drum, Loader2, Mic2, Piano, RotateCw } from 'lucide-react'
import type { ComponentType } from 'react'
import { ParamKnob } from '@/components/controls/param-knob'
import { Button } from '@/components/ui/button'
import { useDeckTrack } from '@/hooks/use-deck-track'
import { sendCommand } from '@/lib/commands'
import type { DeckId, Job, Stem, StemStatus } from '@/lib/protocol'
import { useSeparateStems, useTrack, useTrackJob } from '@/lib/queries'
import { useDeck } from '@/lib/store'
import { cn } from '@/lib/utils'

const STEMS: { stem: Stem; label: string; icon: ComponentType<{ className?: string }> }[] = [
  { stem: 'vocals', label: 'Vocals', icon: Mic2 },
  { stem: 'drums', label: 'Drums', icon: Drum },
  { stem: 'inst', label: 'Inst', icon: Piano },
]

export function StemsSection({ deck, className }: { deck: DeckId; className?: string }) {
  const track = useDeckTrack(deck)
  const stemsLoaded = useDeck(deck, (d) => d.stems_loaded, false)
  const libTrack = useTrack(track?.id)
  const job = useTrackJob(track?.id)
  return (
    <div className={cn('relative', className)}>
      <div className="mb-1 flex items-center justify-between">
        <span className="label flex items-center gap-1">
          <AudioLines className="size-3" /> Stems
        </span>
        {stemsLoaded && <span className="text-[9px] font-semibold text-ok">READY</span>}
      </div>
      <div className={cn('grid grid-cols-3 gap-1.5', !stemsLoaded && 'pointer-events-none opacity-25 blur-[0.5px]')}>
        {STEMS.map((s) => (
          <StemPad key={s.stem} deck={deck} {...s} disabled={!stemsLoaded} />
        ))}
      </div>
      {!stemsLoaded && track && (
        <StemsOverlay deck={deck} trackId={track.id} status={libTrack?.stems ?? 'none'} job={job} />
      )}
      {!track && (
        <div className="absolute inset-x-0 top-5 bottom-0 flex items-center justify-center text-[10px] text-faint">
          Load a track to use stems
        </div>
      )}
    </div>
  )
}

function StemPad({
  deck,
  stem,
  label,
  icon: Icon,
  disabled,
}: {
  deck: DeckId
  stem: Stem
  label: string
  icon: ComponentType<{ className?: string }>
  disabled: boolean
}) {
  const level = useDeck(deck, (d) => d.stems[stem], 1)
  const on = level > 0.01
  const kind = stem === 'vocals' ? 'stem_vocals' : stem === 'drums' ? 'stem_drums' : 'stem_inst'
  return (
    <div
      className={cn(
        'flex items-center gap-1.5 rounded-md border p-1 pr-1.5 transition-colors',
        on ? 'border-deck/40 bg-deck-dim' : 'border-line-2 bg-raised',
      )}
    >
      <button
        type="button"
        disabled={disabled}
        onClick={() => void sendCommand({ type: 'toggle_stem', deck, stem })}
        className={cn(
          'no-select flex h-8 flex-1 items-center justify-center gap-1.5 rounded text-[11px] font-bold tracking-wide transition-all active:scale-95',
          on ? 'text-deck' : 'text-faint line-through decoration-2',
        )}
      >
        <Icon className="size-3.5" />
        {label}
      </button>
      <ParamKnob param={{ kind, deck }} size={26} disabled={disabled} format={(v) => `${Math.round(v * 100)}%`} />
    </div>
  )
}

function StemsOverlay({ deck, trackId, status, job }: { deck: DeckId; trackId: string; status: StemStatus; job: Job | undefined }) {
  const separate = useSeparateStems()
  const loading = useDeck(deck, (d) => d.loading, false)
  const running = status === 'queued' || status === 'running' || job?.status === 'queued' || job?.status === 'running'
  return (
    <div className="absolute inset-x-0 top-5 bottom-0 flex items-center justify-center rounded-md">
      {running ? (
        <div className="w-[85%] rounded-md border border-line-2 bg-panel/95 px-2.5 py-1.5 shadow-lg">
          <div className="mb-1 flex items-center justify-between text-[10px]">
            <span className="flex items-center gap-1.5 font-semibold text-fg">
              <Loader2 className="size-3 animate-spin text-deck" />
              {job?.stage || 'Queued'}
            </span>
            <span className="font-mono text-muted tabular">{Math.round((job?.progress ?? 0) * 100)}%</span>
          </div>
          <div className="h-1.5 overflow-hidden rounded-full bg-black">
            <div className="progress-stripes h-full rounded-full bg-deck transition-[width] duration-300" style={{ width: `${Math.max(3, (job?.progress ?? 0) * 100)}%` }} />
          </div>
        </div>
      ) : status === 'ready' ? (
        <Button size="sm" variant="default" disabled={loading} onClick={() => void sendCommand({ type: 'load', deck, track_id: trackId })}>
          {loading ? <Loader2 className="size-3.5 animate-spin" /> : <RotateCw className="size-3.5" />}
          {loading ? 'Loading stems…' : 'Stems ready — reload deck'}
        </Button>
      ) : (
        <div className="flex flex-col items-center gap-1">
          <Button size="sm" variant="default" className="border-deck/50 text-deck" disabled={separate.isPending} onClick={() => separate.mutate(trackId)}>
            {separate.isPending ? <Loader2 className="size-3.5 animate-spin" /> : <AudioLines className="size-3.5" />}
            {status === 'failed' ? 'Retry stem separation' : 'Separate stems'}
          </Button>
          {(status === 'failed' || separate.isError) && (
            <span className="flex max-w-[90%] items-center gap-1 truncate text-[9px] text-danger">
              <AlertTriangle className="size-3 shrink-0" />
              {job?.error ?? (separate.error instanceof Error ? separate.error.message : 'Separation failed')}
            </span>
          )}
        </div>
      )}
    </div>
  )
}
