import { Download, Eject } from 'lucide-react'
import { useState, type DragEvent } from 'react'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { OverviewWaveform } from '@/components/waveform/overview-waveform'
import { useElementSize } from '@/hooks/use-element-size'
import { sendCommand } from '@/lib/commands'
import { hasTrack, TRACK_MIME } from '@/lib/dnd'
import type { DeckId } from '@/lib/protocol'
import { useDeck } from '@/lib/store'
import { cn } from '@/lib/utils'
import { BeatPhase } from './beat-phase'
import { DeckHeader } from './deck-header'
import { HotCues } from './hot-cues'
import { JogWheel } from './jog-wheel'
import { LoopControls } from './loop-controls'
import { StemFaders, StemsSection } from './stems'
import { TempoSlider } from './tempo-slider'
import { SyncControls, TransportButtons } from './transport'

/** Content width from which the stem faders fit beside the transport; narrower decks get the stem row with knobs. */
const STEM_FADERS_FROM = 416

export function DeckPanel({ deck }: { deck: DeckId }) {
  const [dragOver, setDragOver] = useState(false)
  const loaded = useDeck(deck, (d) => !!d.track, false)
  const playing = useDeck(deck, (d) => d.playing, false)
  const mirrored = deck === 'b'
  const [rowRef, { width }] = useElementSize<HTMLDivElement>()
  const stemFaders = width >= STEM_FADERS_FROM

  const onDragOver = (e: DragEvent) => {
    if (!hasTrack(e.dataTransfer)) return
    e.preventDefault()
    e.dataTransfer.dropEffect = 'copy'
    setDragOver(true)
  }
  const onDrop = (e: DragEvent) => {
    setDragOver(false)
    const id = e.dataTransfer.getData(TRACK_MIME)
    if (!id) return
    e.preventDefault()
    void sendCommand({ type: 'load', deck, track_id: id })
  }

  return (
    <section
      data-deck={deck}
      onDragOver={onDragOver}
      onDragLeave={() => setDragOver(false)}
      onDrop={onDrop}
      className={cn(
        'panel relative flex min-w-0 flex-col gap-2 p-2.5 transition-shadow',
        'before:pointer-events-none before:absolute before:inset-x-6 before:top-0 before:h-px before:bg-gradient-to-r before:from-transparent before:via-deck/70 before:to-transparent',
        dragOver && 'glow',
      )}
    >
      <DeckHeader deck={deck} />
      <div className="flex items-center gap-1.5">
        <OverviewWaveform deck={deck} className="h-10 flex-1" />
        {loaded && (
          <Tooltip content={playing ? 'Pause the song to remove it' : 'Remove the song from this deck'}>
            <Button
              variant="outline"
              size="xs"
              // Stays hoverable while playing, so the tooltip can say why.
              aria-disabled={playing}
              className="aria-disabled:cursor-not-allowed aria-disabled:opacity-40"
              onClick={() => {
                if (!playing) void sendCommand({ type: 'eject', deck })
              }}
            >
              <Eject className="size-3.5" /> Eject
            </Button>
          </Tooltip>
        )}
      </div>

      <div ref={rowRef} className={cn('flex min-h-0 flex-wrap items-stretch gap-x-3 gap-y-2', mirrored && 'flex-row-reverse')}>
        <TempoSlider deck={deck} className="w-10 shrink-0" />
        <div className="flex shrink-0 flex-col items-center gap-2">
          <JogWheel deck={deck} size={150} />
          <BeatPhase deck={deck} className="w-[120px]" />
        </div>
        <div className="flex shrink-0 flex-col items-center justify-between gap-2">
          <TransportButtons deck={deck} />
          <SyncControls deck={deck} className="w-[92px]" />
        </div>
        {stemFaders && <StemFaders deck={deck} className="min-w-0 flex-[1_1_98px]" />}
        <LoopControls deck={deck} className="min-w-0 flex-[1_1_190px]" />
      </div>

      <HotCues deck={deck} />
      {!stemFaders && <StemsSection deck={deck} />}

      {dragOver && (
        <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center rounded-[10px] bg-deck/10 backdrop-blur-[1px]">
          <div className="flex items-center gap-2 rounded-lg border border-deck bg-panel/90 px-3 py-2 text-sm font-semibold text-deck shadow-xl">
            <Download className="size-4" /> Load on deck {deck.toUpperCase()}
          </div>
        </div>
      )}
    </section>
  )
}
