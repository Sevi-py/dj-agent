import { AlertTriangle, AudioLines, Drum, Loader2, Mic2, Piano, RotateCw } from 'lucide-react'
import type { ComponentType } from 'react'
import { ParamFader } from '@/components/controls/param-fader'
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

/** Full-width row of stem pads with level knobs, for decks too narrow for StemFaders. */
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
              {job?.status === 'queued' ? 'Queued' : 'Separating stems…'}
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
            {status === 'failed' || separate.isError ? 'Retry stem separation' : 'Separate stems'}
          </Button>
          {(status === 'failed' || separate.isError) && (
            <span className="flex items-center gap-1 text-[10px] text-danger">
              <AlertTriangle className="size-3 shrink-0" />
              Couldn’t separate this song.
            </span>
          )}
        </div>
      )}
    </div>
  )
}

const TICKS = [0, 0.25, 0.5, 0.75, 1]

/** Vertical stem level faders with a mute toggle under each; sits beside the transport buttons. */
export function StemFaders({ deck, className }: { deck: DeckId; className?: string }) {
  const track = useDeckTrack(deck)
  const stemsLoaded = useDeck(deck, (d) => d.stems_loaded, false)
  const libTrack = useTrack(track?.id)
  const job = useTrackJob(track?.id)
  return (
    <div className={cn('relative flex flex-col gap-1', className)} role="group" aria-label={`Stems deck ${deck.toUpperCase()}`}>
      <span className="label flex items-center justify-center gap-1">
        <AudioLines className="size-3" /> Stems
      </span>
      <div className={cn('grid min-h-0 flex-1 grid-cols-3 gap-1', !stemsLoaded && 'pointer-events-none opacity-20')}>
        {STEMS.map((s) => (
          <StemFader key={s.stem} deck={deck} {...s} disabled={!stemsLoaded} />
        ))}
      </div>
      {!stemsLoaded && (
        <div className="absolute inset-x-0 top-4 bottom-0 flex items-center justify-center">
          {track ? (
            <StemFadersOverlay deck={deck} trackId={track.id} status={libTrack?.stems ?? 'none'} job={job} />
          ) : (
            <span className="text-center text-[10px] text-faint">Load a track to use stems</span>
          )}
        </div>
      )}
    </div>
  )
}

function StemFader({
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
  const on = useDeck(deck, (d) => d.stems[stem] > 0.01, true)
  const kind = stem === 'vocals' ? 'stem_vocals' : stem === 'drums' ? 'stem_drums' : 'stem_inst'
  return (
    <div className="flex min-w-0 flex-col items-center gap-1">
      <ParamFader
        param={{ kind, deck }}
        disabled={disabled}
        ticks={TICKS}
        className="min-h-0 flex-1"
        format={(v) => `${Math.round(v * 100)}%`}
        label={`${label} level deck ${deck.toUpperCase()}`}
      />
      <button
        type="button"
        disabled={disabled}
        aria-label={`${label} deck ${deck.toUpperCase()}`}
        aria-pressed={on}
        title={`${on ? 'Mute' : 'Unmute'} ${label.toLowerCase()}`}
        onClick={() => void sendCommand({ type: 'toggle_stem', deck, stem })}
        className={cn(
          'no-select flex h-9 w-full shrink-0 flex-col items-center justify-center gap-0.5 rounded border text-[9px] font-bold transition-all active:scale-95',
          on ? 'border-deck/40 bg-deck-dim text-deck' : 'border-line-2 bg-raised text-faint line-through decoration-2',
        )}
      >
        <Icon className="size-3.5" />
        {label}
      </button>
    </div>
  )
}

const OVERLAY_BUTTON =
  'flex w-full max-w-28 flex-col items-center gap-1 rounded-md border bg-panel/95 px-1 py-2 text-center text-[10px] leading-3 font-semibold shadow-lg transition-colors hover:bg-raised disabled:opacity-60'

/** Shown over the faders while the deck has no stems. Stacked so it fits the narrow column. */
function StemFadersOverlay({ deck, trackId, status, job }: { deck: DeckId; trackId: string; status: StemStatus; job: Job | undefined }) {
  const separate = useSeparateStems()
  const loading = useDeck(deck, (d) => d.loading, false)
  const running = status === 'queued' || status === 'running' || job?.status === 'queued' || job?.status === 'running'
  if (running) {
    const progress = (job?.progress ?? 0) * 100
    return (
      <div className="flex w-full max-w-28 flex-col items-center gap-1 rounded-md border border-line-2 bg-panel/95 px-1.5 py-2 text-[10px] leading-3 shadow-lg">
        <Loader2 className="size-3.5 animate-spin text-deck" />
        <span className="font-semibold text-fg">{job?.status === 'queued' ? 'Queued' : 'Separating'}</span>
        <span className="font-mono text-muted tabular">{Math.round(progress)}%</span>
        <div className="h-1.5 w-full overflow-hidden rounded-full bg-black">
          <div className="progress-stripes h-full rounded-full bg-deck transition-[width] duration-300" style={{ width: `${Math.max(3, progress)}%` }} />
        </div>
      </div>
    )
  }
  if (status === 'ready') {
    return (
      <button
        type="button"
        disabled={loading}
        title="Stems are ready. Reload the deck to use them."
        onClick={() => void sendCommand({ type: 'load', deck, track_id: trackId })}
        className={cn(OVERLAY_BUTTON, 'border-line-2 text-fg')}
      >
        {loading ? <Loader2 className="size-3.5 animate-spin" /> : <RotateCw className="size-3.5" />}
        {loading ? 'Loading stems…' : 'Stems ready: reload deck'}
      </button>
    )
  }
  const failed = status === 'failed' || separate.isError
  return (
    <button
      type="button"
      disabled={separate.isPending}
      title={failed ? 'Couldn’t separate this song. Click to retry.' : undefined}
      onClick={() => separate.mutate(trackId)}
      className={cn(OVERLAY_BUTTON, failed ? 'border-danger/50 text-danger' : 'border-deck/50 text-deck')}
    >
      {separate.isPending ? <Loader2 className="size-3.5 animate-spin" /> : failed ? <AlertTriangle className="size-3.5" /> : <AudioLines className="size-3.5" />}
      {failed ? 'Failed. Retry stems' : 'Separate stems'}
    </button>
  )
}
