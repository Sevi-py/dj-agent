import { ChevronsLeft, ChevronsRight, Square } from 'lucide-react'
import { ParamFader } from '@/components/controls/param-fader'
import { ParamKnob } from '@/components/controls/param-knob'
import { Button } from '@/components/ui/button'
import { LevelMeter } from '@/components/ui/level-meter'
import { Tooltip } from '@/components/ui/tooltip'
import { sendCommand } from '@/lib/commands'
import { findRamp } from '@/lib/params'
import type { DeckId } from '@/lib/protocol'
import { engineStore, getDeck, useEngine } from '@/lib/store'
import { cn } from '@/lib/utils'
import { ChannelKnobs, EchoControl } from './channel-strip'

const FADER_TICKS = [0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1]

function readDeckLevel(deck: DeckId) {
  return () => getDeck(engineStore.getState().state, deck)?.level ?? null
}
const readMaster = () => engineStore.getState().state?.master_level ?? null

export function MixerPanel({ className }: { className?: string }) {
  return (
    <section className={cn('panel flex flex-col gap-2 p-2.5', className)}>
      <div className="flex h-3 items-center justify-between">
        <span className="label">Mixer</span>
        <AutoStatus />
      </div>
      <div className="grid min-h-0 flex-1 grid-cols-[44px_1fr_44px_1fr_44px] gap-1.5">
        <ChannelKnobs deck="a" />
        <ChannelFader deck="a" />
        <div className="flex flex-col items-center gap-2">
          <ParamKnob
            param={{ kind: 'master_volume' }}
            label="Master"
            size={40}
            color="#e2e8f0"
            format={(v) => (v <= 0.0001 ? '-∞ dB' : `${(20 * Math.log10(v)).toFixed(1)} dB`)}
          />
          <LevelMeter read={readMaster} className="w-5 flex-1" gap={2} />
        </div>
        <ChannelFader deck="b" />
        <ChannelKnobs deck="b" />
      </div>
      <Crossfader />
    </section>
  )
}

function ChannelFader({ deck }: { deck: DeckId }) {
  return (
    <div data-deck={deck} className="flex min-h-0 flex-col items-center gap-2 rounded-lg border border-line bg-black/25 py-2">
      <EchoControl deck={deck} />
      <div className={cn('flex min-h-0 flex-1 items-stretch gap-1', deck === 'b' && 'flex-row-reverse')}>
        <LevelMeter read={readDeckLevel(deck)} className="w-3" gap={1} />
        <ParamFader
          param={{ kind: 'volume', deck }}
          ticks={FADER_TICKS}
          format={(v) => `${Math.round(v * 100)}%`}
          label={`Channel ${deck.toUpperCase()} fader`}
        />
      </div>
      <span className="flex size-4 items-center justify-center rounded-[3px] bg-deck text-[9px] font-black text-black">
        {deck.toUpperCase()}
      </span>
    </div>
  )
}

/** Progress of a running crossfader ramp ("auto transition"). */
function AutoStatus() {
  const progress = useEngine((s) => findRamp(s.state, { kind: 'crossfader' })?.progress ?? null)
  const to = useEngine((s) => findRamp(s.state, { kind: 'crossfader' })?.to ?? null)
  if (progress === null || to === null) return <span className="text-[9px] font-semibold tracking-widest text-faint">2-CH</span>
  return (
    <div className="flex items-center gap-1.5 text-[9px] font-semibold text-master">
      <span>AUTO {to < 0 ? '→ A' : to > 0 ? '→ B' : '→ CENTER'}</span>
      <div className="h-1 w-20 overflow-hidden rounded-full bg-master/15">
        <div className="h-full bg-master" style={{ width: `${progress * 100}%` }} />
      </div>
      <span className="w-7 text-right font-mono tabular">{Math.round(progress * 100)}%</span>
    </div>
  )
}

function Crossfader() {
  const rampProgress = useEngine((s) => findRamp(s.state, { kind: 'crossfader' })?.progress ?? null)
  const rampTo = useEngine((s) => findRamp(s.state, { kind: 'crossfader' })?.to ?? null)
  const transition = (to: number, beats: number) =>
    void sendCommand({
      type: 'ramp',
      param: { kind: 'crossfader' },
      to,
      duration: { unit: 'beats', value: beats },
      curve: 'smooth',
    })
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-1.5">
        <span className="font-mono text-[10px] font-black text-deck-a">A</span>
        <ParamFader
          param={{ kind: 'crossfader' }}
          orientation="horizontal"
          center={0}
          showFill={false}
          ticks={[0, 0.25, 0.5, 0.75, 1]}
          className="flex-1"
          color="#e2e8f0"
          format={(v) => (Math.abs(v) < 0.005 ? 'CENTER' : v < 0 ? `A ${Math.round(-v * 100)}%` : `B ${Math.round(v * 100)}%`)}
          label="Crossfader"
        />
        <span className="font-mono text-[10px] font-black text-deck-b">B</span>
      </div>
      <div className="grid grid-cols-[1fr_1fr_auto_1fr_1fr] gap-1">
        {[32, 16].map((beats) => (
          <Tooltip key={`a${beats}`} content={`Smooth crossfade to A over ${beats} beats`}>
            <Button
              size="xs"
              variant="outline"
              className={cn('gap-0.5 px-1 font-mono', rampProgress !== null && rampTo === -1 && 'border-deck-a/60 text-deck-a')}
              onClick={() => transition(-1, beats)}
            >
              <ChevronsLeft className="size-3" />
              {beats}
            </Button>
          </Tooltip>
        ))}
        <Tooltip content="Cancel crossfader ramp">
          <Button
            size="xs"
            variant="ghost"
            className="px-1.5"
            disabled={rampProgress === null}
            onClick={() => void sendCommand({ type: 'cancel_ramps', param: { kind: 'crossfader' } })}
          >
            <Square className="size-2.5 fill-current" />
          </Button>
        </Tooltip>
        {[16, 32].map((beats) => (
          <Tooltip key={`b${beats}`} content={`Smooth crossfade to B over ${beats} beats`}>
            <Button
              size="xs"
              variant="outline"
              className={cn('gap-0.5 px-1 font-mono', rampProgress !== null && rampTo === 1 && 'border-deck-b/60 text-deck-b')}
              onClick={() => transition(1, beats)}
            >
              {beats}
              <ChevronsRight className="size-3" />
            </Button>
          </Tooltip>
        ))}
      </div>
    </div>
  )
}
