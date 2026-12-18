import { Fader } from '@/components/ui/fader'
import { useParamControl } from '@/hooks/use-param-control'
import type { DeckId } from '@/lib/protocol'
import { TEMPO_RANGES, useUi } from '@/lib/ui-store'
import { cn } from '@/lib/utils'

const TICKS = [0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1]

/** CDJ-style pitch fader: + is at the bottom. Double-click resets to 0.
 *  Wheel/arrows step 0.05 % (Shift 0.01 %), Shift-drag moves at a tenth of the speed. */
export function TempoSlider({ deck, className }: { deck: DeckId; className?: string }) {
  const range = useUi((s) => s.tempoRange[deck])
  const setRange = useUi((s) => s.setTempoRange)
  const ctl = useParamControl({ kind: 'tempo', deck })
  const out = Math.abs(ctl.value) > range + 0.001
  const next = TEMPO_RANGES[(TEMPO_RANGES.indexOf(range) + 1) % TEMPO_RANGES.length]
  return (
    <div className={cn('flex flex-col items-center gap-1', className)}>
      <button
        type="button"
        onClick={() => setRange(deck, next)}
        title="Tempo range"
        className="rounded border border-line-2 bg-raised px-1 font-mono text-[9px] font-bold text-muted hover:text-fg"
      >
        ±{range}
      </button>
      <span className="text-[9px] font-bold text-faint">−</span>
      <Fader
        value={Math.max(-range, Math.min(range, ctl.value))}
        onChange={ctl.set}
        onChangeEnd={ctl.end}
        rampProgress={ctl.rampProgress}
        min={-range}
        max={range}
        defaultValue={0}
        center={0}
        step={0.05}
        detent={0.004}
        inverted
        ticks={TICKS}
        showFill
        className="min-h-24 flex-1"
        format={(v) => `${v >= 0 ? '+' : ''}${v.toFixed(2)}%`}
        label={`Tempo deck ${deck.toUpperCase()}`}
      />
      <span className="text-[9px] font-bold text-faint">+</span>
      <span className={cn('font-mono text-[10px] font-semibold tabular', out ? 'text-warn' : 'text-muted', Math.abs(ctl.value) < 0.005 && 'text-ok')}>
        {ctl.value >= 0 ? '+' : ''}
        {ctl.value.toFixed(2)}
      </span>
    </div>
  )
}
