import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from 'react'
import { useDeckTrack } from '@/hooks/use-deck-track'
import { useDpr, useElementSize } from '@/hooks/use-element-size'
import { sendJog } from '@/lib/commands'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { effectiveRate, HOT_CUE_COLORS } from '@/lib/music'
import type { DeckId, Waveform } from '@/lib/protocol'
import { useWaveform } from '@/lib/queries'
import { engineStore, getDeck, useDeck } from '@/lib/store'
import { CUE_COLOR, DECK_COLORS, LOOP_COLOR } from '@/lib/theme'
import { useUi, ZOOM_LEVELS } from '@/lib/ui-store'
import { fitCanvas, getTile, TILE_CSS_W } from '@/lib/waveform'
import { cn, formatTime } from '@/lib/utils'

function hexA(hex: string, a: number): string {
  const n = parseInt(hex.slice(1), 16)
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`
}

/**
 * Scrolling, zoomed 3-band waveform with the playhead fixed in the centre. The horizontal
 * scale is in *real* time (track seconds ÷ playback rate) so two beat-matched decks show
 * identical beat spacing and aligned grids.
 */
export function ZoomedWaveform({ deck, className }: { deck: DeckId; className?: string }) {
  const track = useDeckTrack(deck)
  const loading = useDeck(deck, (d) => d.loading, false)
  const { data: wf } = useWaveform(track)
  const [boxRef, size] = useElementSize<HTMLDivElement>()
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const dpr = useDpr()
  const zoomIndex = useUi((s) => s.zoomIndex)
  const zoomBy = useUi((s) => s.zoomBy)
  const pxPerSec = ZOOM_LEVELS[zoomIndex]
  const frameNo = useRef(0)
  const wfRef = useRef<Waveform | undefined>(wf)
  const scaleRef = useRef(pxPerSec)
  useEffect(() => {
    wfRef.current = wf
    scaleRef.current = pxPerSec
  })

  useFrame(() => {
    const canvas = canvasRef.current
    if (!canvas || size.width === 0) return
    frameNo.current++
    fitCanvas(canvas, size.width, size.height, dpr)
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    const W = size.width
    const H = size.height
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
    ctx.clearRect(0, 0, W, H)
    const d = getDeck(engineStore.getState().state, deck)
    const color = DECK_COLORS[deck]
    const center = Math.round(W / 2)
    // centre baseline
    ctx.fillStyle = 'rgba(255,255,255,0.05)'
    ctx.fillRect(0, Math.floor(H / 2), W, 1)
    if (!d?.track) {
      drawPlayhead(ctx, center, H, color)
      return
    }
    const t = d.track
    const pos = livePosition(deck)
    const rate = effectiveRate(d)
    const base = scaleRef.current
    const k = base / rate // css px per track second
    const x = (time: number) => center + (time - pos) * k
    const tMin = pos - center / k
    const tMax = pos + (W - center) / k

    // Loop region
    const loop = d.loop_state
    if (loop && loop.end > loop.start) {
      const x0 = x(loop.start)
      const x1 = x(loop.end)
      if (x1 > 0 && x0 < W) {
        ctx.fillStyle = hexA(LOOP_COLOR, loop.active ? 0.16 : 0.07)
        ctx.fillRect(x0, 0, x1 - x0, H)
        ctx.fillStyle = hexA(LOOP_COLOR, loop.active ? 0.9 : 0.4)
        ctx.fillRect(x0, 0, 1.5, H)
        ctx.fillRect(x1 - 1.5, 0, 1.5, H)
      }
    }

    // Bar / phrase lines behind the waveform
    const beatLen = t.bpm > 0 ? 60 / t.bpm : 0
    if (beatLen > 0) {
      const k0 = Math.ceil((tMin - t.beat_offset) / beatLen)
      const k1 = Math.floor((tMax - t.beat_offset) / beatLen)
      for (let b = k0; b <= k1; b++) {
        if (b % 4 !== 0) continue
        const bx = Math.round(x(t.beat_offset + b * beatLen)) + 0.5
        const phrase = b % 64 === 0
        ctx.fillStyle = phrase ? 'rgba(255,255,255,0.16)' : 'rgba(255,255,255,0.06)'
        ctx.fillRect(bx, 0, 1, H)
      }
    }

    // Waveform tiles, stretched by 1/rate
    const w = wfRef.current
    if (w) {
      const i0 = Math.floor((tMin * base) / TILE_CSS_W)
      const i1 = Math.floor((tMax * base) / TILE_CSS_W)
      const tileW = TILE_CSS_W / rate
      ctx.imageSmoothingEnabled = true
      for (let i = Math.max(0, i0); i <= i1; i++) {
        const tile = getTile(w, base, H, dpr, i, frameNo.current)
        if (!tile) continue
        const tx = x((i * TILE_CSS_W) / base)
        ctx.drawImage(tile, tx, 0, tileW + 0.6, H)
      }
    }

    // Dim what has already played
    const grad = ctx.createLinearGradient(0, 0, center, 0)
    grad.addColorStop(0, 'rgba(6,7,10,0.62)')
    grad.addColorStop(1, 'rgba(6,7,10,0.28)')
    ctx.fillStyle = grad
    ctx.fillRect(0, 0, center, H)

    // Beat ticks on top
    if (beatLen > 0) {
      const k0 = Math.ceil((tMin - t.beat_offset) / beatLen)
      const k1 = Math.floor((tMax - t.beat_offset) / beatLen)
      ctx.font = '600 9px ui-monospace, monospace'
      ctx.textBaseline = 'top'
      for (let b = k0; b <= k1; b++) {
        const bx = Math.round(x(t.beat_offset + b * beatLen)) + 0.5
        const bar = b % 4 === 0
        const phrase = b % 16 === 0
        const tick = phrase ? 10 : bar ? 7 : 4
        ctx.fillStyle = phrase ? hexA(color, 0.95) : bar ? 'rgba(255,255,255,0.75)' : 'rgba(255,255,255,0.38)'
        ctx.fillRect(bx - (phrase ? 0.5 : 0), 0, phrase ? 2 : 1, tick)
        ctx.fillRect(bx - (phrase ? 0.5 : 0), H - tick, phrase ? 2 : 1, tick)
        if (phrase && b >= 0) {
          ctx.fillStyle = hexA(color, 0.85)
          ctx.fillText(String(b / 4 + 1), bx + 4, 2)
        }
      }
    }

    // Cue point
    const cx = x(d.cue_point)
    if (cx > -10 && cx < W + 10) {
      ctx.fillStyle = CUE_COLOR
      ctx.fillRect(Math.round(cx), 0, 1.5, H)
      ctx.beginPath()
      ctx.moveTo(cx - 5, H)
      ctx.lineTo(cx + 5, H)
      ctx.lineTo(cx, H - 6)
      ctx.closePath()
      ctx.fill()
    }

    // Hot cues
    ctx.font = '700 9px ui-sans-serif, system-ui'
    ctx.textBaseline = 'middle'
    d.hot_cues.forEach((hc, i) => {
      if (hc === null) return
      const hx = x(hc)
      if (hx < -20 || hx > W + 4) return
      const c = HOT_CUE_COLORS[i % HOT_CUE_COLORS.length]
      ctx.fillStyle = c
      ctx.fillRect(Math.round(hx), 0, 1.5, H)
      ctx.beginPath()
      ctx.roundRect(hx, 0, 13, 12, [0, 3, 3, 0])
      ctx.fill()
      ctx.fillStyle = '#05070a'
      ctx.fillText(String(i + 1), hx + 3.5, 6.5)
    })

    // End of track
    const ex = x(d.duration)
    if (ex < W) {
      ctx.fillStyle = 'rgba(244,63,94,0.12)'
      ctx.fillRect(ex, 0, W - ex, H)
    }

    drawPlayhead(ctx, center, H, color)
  })

  // Scrub / jog by dragging; wheel jogs, ctrl/cmd+wheel zooms.
  const drag = useRef<{ x: number } | null>(null)
  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!track || e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { x: e.clientX }
  }
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const dr = drag.current
    if (!dr) return
    const dx = e.clientX - dr.x
    dr.x = e.clientX
    const d = getDeck(engineStore.getState().state, deck)
    const rate = d ? effectiveRate(d) : 1
    if (dx !== 0) sendJog(deck, (-dx / pxPerSec) * rate)
  }
  const onPointerUp = () => {
    drag.current = null
  }

  useEffect(() => {
    const el = boxRef.current
    if (!el) return
    let acc = 0
    const onWheel = (e: WheelEvent) => {
      e.preventDefault()
      if (e.ctrlKey || e.metaKey) {
        acc += e.deltaY
        if (Math.abs(acc) > 40) {
          zoomBy(acc > 0 ? -1 : 1)
          acc = 0
        }
        return
      }
      const d = getDeck(engineStore.getState().state, deck)
      if (!d?.track) return
      const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY
      sendJog(deck, (delta / scaleRef.current) * effectiveRate(d) * 0.5)
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => el.removeEventListener('wheel', onWheel)
  }, [boxRef, deck, zoomBy])

  return (
    <div
      ref={boxRef}
      data-deck={deck}
      className={cn('relative touch-none overflow-hidden bg-[#05060a]', track ? 'cursor-grab active:cursor-grabbing' : '', className)}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
    >
      <canvas ref={canvasRef} className="absolute inset-0 h-full w-full" />
      <WaveformLabel deck={deck} />
      {(!track || loading) && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-[11px] font-medium tracking-wide text-faint">
          {loading ? 'Loading…' : `Deck ${deck.toUpperCase()} — drop a track from the library`}
        </div>
      )}
    </div>
  )
}

function drawPlayhead(ctx: CanvasRenderingContext2D, cx: number, H: number, color: string) {
  ctx.save()
  ctx.shadowColor = color
  ctx.shadowBlur = 8
  ctx.fillStyle = '#ffffff'
  ctx.fillRect(cx - 1, 0, 2, H)
  ctx.restore()
  ctx.fillStyle = color
  ctx.beginPath()
  ctx.moveTo(cx - 6, 0)
  ctx.lineTo(cx + 6, 0)
  ctx.lineTo(cx, 6)
  ctx.closePath()
  ctx.fill()
  ctx.beginPath()
  ctx.moveTo(cx - 6, H)
  ctx.lineTo(cx + 6, H)
  ctx.lineTo(cx, H - 6)
  ctx.closePath()
  ctx.fill()
}

function WaveformLabel({ deck }: { deck: DeckId }) {
  const track = useDeckTrack(deck)
  const remainRef = useRef<HTMLSpanElement>(null)
  useFrame(() => {
    const el = remainRef.current
    const d = getDeck(engineStore.getState().state, deck)
    if (!el || !d?.track) return
    const txt = `-${formatTime(Math.max(0, d.duration - livePosition(deck)))}`
    if (el.textContent !== txt) el.textContent = txt
  })
  if (!track) return null
  return (
    <div className="pointer-events-none absolute bottom-1 left-2 flex rounded bg-black/55 pr-1.5 items-center gap-2 text-[10px] font-semibold">
      <span className="flex size-4 items-center justify-center rounded-[3px] bg-deck text-[10px] font-black text-black">
        {deck.toUpperCase()}
      </span>
      <span className="max-w-[40ch] truncate text-fg/80 drop-shadow-[0_1px_2px_black]">{track.title}</span>
      <span ref={remainRef} className="font-mono text-muted tabular drop-shadow-[0_1px_2px_black]" />
    </div>
  )
}
