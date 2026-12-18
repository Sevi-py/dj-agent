import { Minus, Plus } from 'lucide-react'
import { useRef } from 'react'
import { Button } from '@/components/ui/button'
import { Tooltip } from '@/components/ui/tooltip'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { beatAt } from '@/lib/music'
import { engineStore } from '@/lib/store'
import { useUi, ZOOM_LEVELS } from '@/lib/ui-store'
import { ZoomedWaveform } from './zoomed-waveform'

export function WaveformStack() {
  return (
    <section className="panel relative overflow-hidden p-0">
      <ZoomedWaveform deck="a" className="h-[clamp(64px,10.5vh,150px)]" />
      <div className="flex h-6 items-center gap-3 border-y border-line bg-panel px-2">
        <ZoomControl />
        <div className="h-3 w-px bg-line-2" />
        <PhaseMeter />
        <div className="ml-auto hidden items-center gap-3 text-[10px] text-faint md:flex">
          <span>Drag / scroll to jog</span>
          <span>Ctrl + scroll to zoom</span>
        </div>
      </div>
      <ZoomedWaveform deck="b" className="h-[clamp(64px,10.5vh,150px)]" />
    </section>
  )
}

function ZoomControl() {
  const zoomIndex = useUi((s) => s.zoomIndex)
  const zoomBy = useUi((s) => s.zoomBy)
  const setZoom = useUi((s) => s.setZoomIndex)
  return (
    <div className="flex items-center gap-1">
      <span className="label mr-1">Zoom</span>
      <Button variant="ghost" size="icon-xs" className="size-5" onClick={() => zoomBy(-1)} disabled={zoomIndex === 0} aria-label="Zoom out">
        <Minus className="size-3" />
      </Button>
      <div className="flex items-center gap-[3px]">
        {ZOOM_LEVELS.map((_, i) => (
          <button
            key={i}
            aria-label={`Zoom level ${i + 1}`}
            onClick={() => setZoom(i)}
            className={`h-2.5 w-1.5 rounded-[1px] transition-colors ${i <= zoomIndex ? 'bg-fg/70' : 'bg-line-2 hover:bg-faint'}`}
          />
        ))}
      </div>
      <Button
        variant="ghost"
        size="icon-xs"
        className="size-5"
        onClick={() => zoomBy(1)}
        disabled={zoomIndex === ZOOM_LEVELS.length - 1}
        aria-label="Zoom in"
      >
        <Plus className="size-3" />
      </Button>
    </div>
  )
}

/** Beat phase offset between decks: centred & green when the grids line up. */
function PhaseMeter() {
  const dotRef = useRef<HTMLDivElement>(null)
  const textRef = useRef<HTMLSpanElement>(null)
  const wrapRef = useRef<HTMLDivElement>(null)
  useFrame(() => {
    const s = engineStore.getState().state
    const dot = dotRef.current
    const txt = textRef.current
    const wrap = wrapRef.current
    if (!dot || !txt || !wrap) return
    const a = s?.decks[0]
    const b = s?.decks[1]
    if (!a?.track || !b?.track || a.track.bpm <= 0 || b.track.bpm <= 0) {
      wrap.style.opacity = '0.35'
      dot.style.left = '50%'
      txt.textContent = '—'
      return
    }
    wrap.style.opacity = '1'
    let diff = beatAt(a.track, livePosition('a')) - beatAt(b.track, livePosition('b'))
    diff = diff - Math.round(diff) // -0.5..0.5 beats
    const aligned = Math.abs(diff) < 0.025
    const bpmMatched = Math.abs(a.bpm - b.bpm) < 0.05
    dot.style.left = `${50 + diff * 100}%`
    dot.style.background = aligned && bpmMatched ? '#34d399' : Math.abs(diff) < 0.08 ? '#facc15' : '#f43f5e'
    dot.style.boxShadow = `0 0 8px ${dot.style.background}`
    const pct = Math.round(diff * 100)
    const label = pct === 0 ? '0%' : `${pct > 0 ? '+' : ''}${pct}%`
    if (txt.textContent !== label) txt.textContent = label
  })
  return (
    <Tooltip content="Beat phase of deck A relative to deck B. Centred and green = beatgrids aligned.">
      <div ref={wrapRef} className="flex items-center gap-2">
        <span className="label">Phase</span>
        <div className="relative h-2 w-40 rounded-full bg-black shadow-[inset_0_0_0_1px_#232833]">
          <div className="absolute top-0 bottom-0 left-1/2 w-px bg-fg/40" />
          <div className="absolute top-0 bottom-0 left-1/4 w-px bg-line-2" />
          <div className="absolute top-0 bottom-0 left-3/4 w-px bg-line-2" />
          <div ref={dotRef} className="absolute top-1/2 size-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full" />
        </div>
        <span ref={textRef} className="w-9 font-mono text-[10px] text-muted tabular" />
      </div>
    </Tooltip>
  )
}
