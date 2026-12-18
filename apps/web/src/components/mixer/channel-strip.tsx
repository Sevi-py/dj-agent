import { ParamKnob } from '@/components/controls/param-knob'
import { sendCommand } from '@/lib/commands'
import type { DeckId } from '@/lib/protocol'
import { useDeck } from '@/lib/store'
import { cn, formatDb } from '@/lib/utils'

const ECHO_BEATS: { v: number; label: string }[] = [
  { v: 0.25, label: '¼' },
  { v: 0.5, label: '½' },
  { v: 0.75, label: '¾' },
  { v: 1, label: '1' },
  { v: 2, label: '2' },
]

const fmtFilter = (v: number) => (Math.abs(v) < 0.005 ? 'OFF' : v < 0 ? `LPF ${Math.round(-v * 100)}%` : `HPF ${Math.round(v * 100)}%`)

/** Trim, 3-band EQ, filter and echo for one channel, stacked vertically. */
export function ChannelKnobs({ deck }: { deck: DeckId }) {
  return (
    <div data-deck={deck} className="flex flex-col items-center justify-between gap-1.5">
      <ParamKnob param={{ kind: 'trim', deck }} label="Trim" center={0} size={34} format={formatDb} color="#cbd5e1" />
      <ParamKnob param={{ kind: 'eq_high', deck }} label="Hi" center={0} killAt={-39.5} size={38} format={formatDb} />
      <ParamKnob param={{ kind: 'eq_mid', deck }} label="Mid" center={0} killAt={-39.5} size={38} format={formatDb} />
      <ParamKnob param={{ kind: 'eq_low', deck }} label="Low" center={0} killAt={-39.5} size={38} format={formatDb} />
      <ParamKnob param={{ kind: 'filter', deck }} label="Filter" center={0} size={38} format={fmtFilter} color="#a78bfa" />
    </div>
  )
}

export function EchoControl({ deck }: { deck: DeckId }) {
  const beats = useDeck(deck, (d) => d.echo.beats, 0.75)
  return (
    <div data-deck={deck} className="flex flex-col items-center gap-1">
      <ParamKnob param={{ kind: 'echo_wet', deck }} label="Echo" size={32} format={(v) => `${Math.round(v * 100)}%`} color="#fbbf24" />
      <div className="flex overflow-hidden rounded border border-line-2">
        {ECHO_BEATS.map((b) => (
          <button
            key={b.v}
            type="button"
            title={`Echo ${b.label} beat`}
            onClick={() => void sendCommand({ type: 'set_echo', deck, beats: b.v })}
            className={cn(
              'h-4 w-[13px] font-mono text-[9px] leading-none font-bold transition-colors',
              Math.abs(beats - b.v) < 1e-3 ? 'bg-[#fbbf24]/20 text-[#fbbf24]' : 'bg-raised text-faint hover:text-fg',
            )}
          >
            {b.label}
          </button>
        ))}
      </div>
    </div>
  )
}
