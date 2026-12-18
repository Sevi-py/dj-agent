import { useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { useDeckTrack } from '@/hooks/use-deck-track'
import { useDpr, useElementSize } from '@/hooks/use-element-size'
import { sendCommand } from '@/lib/commands'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { HOT_CUE_COLORS } from '@/lib/music'
import type { DeckId } from '@/lib/protocol'
import { useWaveform } from '@/lib/queries'
import { engineStore, getDeck } from '@/lib/store'
import { CUE_COLOR, DECK_COLORS, LOOP_COLOR } from '@/lib/theme'
import { cn, formatTime } from '@/lib/utils'
import { fitCanvas, getOverview } from '@/lib/waveform'

/** Full-track overview: click / drag to seek. */
export function OverviewWaveform({ deck, className }: { deck: DeckId; className?: string }) {
  const track = useDeckTrack(deck)
  const { data: wf } = useWaveform(track)
  const [boxRef, size] = useElementSize<HTMLDivElement>()
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const dpr = useDpr()
  const [hoverX, setHoverX] = useState<number | null>(null)
  const seeking = useRef(false)

  useFrame(() => {
    const canvas = canvasRef.current
    if (!canvas || size.width === 0) return
    fitCanvas(canvas, size.width, size.height, dpr)
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const W = size.width
    const H = size.height
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
    ctx.clearRect(0, 0, W, H)
    const d = getDeck(engineStore.getState().state, deck)
    if (!d?.track || d.duration <= 0) return
    const x = (t: number) => (t / d.duration) * W
    // phrase markers (every 16 bars)
    if (d.track.bpm > 0) {
      const phrase = (60 / d.track.bpm) * 64
      ctx.fillStyle = 'rgba(255,255,255,0.07)'
      for (let t = d.track.beat_offset; t < d.duration; t += phrase) ctx.fillRect(Math.round(x(t)), 0, 1, H)
    }
    if (wf) ctx.drawImage(getOverview(wf, W, H, dpr), 0, 0, W, H)
    const pos = livePosition(deck)
    const px = x(pos)
    ctx.fillStyle = 'rgba(6,7,10,0.6)'
    ctx.fillRect(0, 0, px, H)
    const loop = d.loop_state
    if (loop && loop.end > loop.start) {
      ctx.fillStyle = loop.active ? 'rgba(52,211,153,0.28)' : 'rgba(52,211,153,0.12)'
      ctx.fillRect(x(loop.start), 0, Math.max(2, x(loop.end) - x(loop.start)), H)
      ctx.fillStyle = LOOP_COLOR
      ctx.fillRect(x(loop.start), H - 2, Math.max(2, x(loop.end) - x(loop.start)), 2)
    }
    ctx.fillStyle = CUE_COLOR
    ctx.beginPath()
    const cx = x(d.cue_point)
    ctx.moveTo(cx - 4, H)
    ctx.lineTo(cx + 4, H)
    ctx.lineTo(cx, H - 5)
    ctx.fill()
    d.hot_cues.forEach((hc, i) => {
      if (hc === null) return
      ctx.fillStyle = HOT_CUE_COLORS[i % HOT_CUE_COLORS.length]
      const hx = x(hc)
      ctx.fillRect(hx - 0.5, 0, 1, H)
      ctx.fillRect(hx - 0.5, 0, 5, 4)
    })
    // remaining-time warning: last 30 s pulse
    const remain = d.duration - pos
    const color = remain < 30 && d.playing && Math.floor(performance.now() / 400) % 2 === 0 ? '#f43f5e' : DECK_COLORS[deck]
    ctx.save()
    ctx.shadowColor = color
    ctx.shadowBlur = 6
    ctx.fillStyle = '#fff'
    ctx.fillRect(px - 1, 0, 2, H)
    ctx.restore()
  })

  const seekAt = (clientX: number) => {
    const el = boxRef.current
    const d = getDeck(engineStore.getState().state, deck)
    if (!el || !d?.track) return
    const r = el.getBoundingClientRect()
    const position = Math.max(0, Math.min(1, (clientX - r.left) / r.width)) * d.duration
    void sendCommand({ type: 'seek', deck, position }, { coalesceKey: `seek:${deck}` })
  }

  const hoverTime = hoverX !== null && track ? (hoverX / Math.max(1, size.width)) * track.duration : null

  return (
    <div
      ref={boxRef}
      className={cn('relative overflow-hidden rounded-md bg-black/60 shadow-[inset_0_0_0_1px_#1b2029]', track && 'cursor-pointer', className)}
      onPointerDown={(e: ReactPointerEvent<HTMLDivElement>) => {
        if (!track || e.button !== 0) return
        e.currentTarget.setPointerCapture(e.pointerId)
        seeking.current = true
        seekAt(e.clientX)
      }}
      onPointerMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect()
        setHoverX(e.clientX - r.left)
        if (seeking.current) seekAt(e.clientX)
      }}
      onPointerUp={() => {
        seeking.current = false
      }}
      onPointerLeave={() => setHoverX(null)}
    >
      <canvas ref={canvasRef} className="absolute inset-0 h-full w-full" />
      {hoverX !== null && hoverTime !== null && (
        <>
          <div className="pointer-events-none absolute top-0 bottom-0 w-px bg-white/50" style={{ left: hoverX }} />
          <div
            className="pointer-events-none absolute top-0.5 rounded bg-black/85 px-1 font-mono text-[9px] text-fg tabular"
            style={{ left: Math.min(Math.max(2, hoverX + 4), size.width - 40) }}
          >
            {formatTime(hoverTime)}
          </div>
        </>
      )}
      {!track && (
        <div className="absolute inset-0 flex items-center justify-center text-[10px] text-faint">No track loaded</div>
      )}
    </div>
  )
}
