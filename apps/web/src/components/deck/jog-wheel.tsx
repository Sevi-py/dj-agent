import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from 'react'
import { sendJog } from '@/lib/commands'
import { useFrame } from '@/lib/frame'
import { livePosition } from '@/lib/live'
import { beatAt } from '@/lib/music'
import type { DeckId } from '@/lib/protocol'
import { engineStore, getDeck } from '@/lib/store'
import { cn } from '@/lib/utils'

/** 33⅓ rpm: one revolution = 1.8 s of audio. */
const SECONDS_PER_REV = 1.8

export function JogWheel({ deck, size = 148 }: { deck: DeckId; size?: number }) {
  const platterRef = useRef<HTMLDivElement>(null)
  const ringRef = useRef<SVGCircleElement>(null)
  const beatRef = useRef<HTMLDivElement>(null)
  const boxRef = useRef<HTMLDivElement>(null)
  const drag = useRef<{ angle: number } | null>(null)
  const touching = useRef(false)

  const r = size / 2 - 3
  const circ = 2 * Math.PI * r

  useFrame(() => {
    const d = getDeck(engineStore.getState().state, deck)
    const pos = d?.track ? livePosition(deck) : 0
    const deg = (pos / SECONDS_PER_REV) * 360
    const p = platterRef.current
    if (p) p.style.transform = `rotate(${deg % 360}deg)`
    const ring = ringRef.current
    if (ring) {
      const frac = d && d.duration > 0 ? Math.min(1, pos / d.duration) : 0
      ring.style.strokeDasharray = `${frac * circ} ${circ}`
    }
    const b = beatRef.current
    if (b) {
      if (d?.track && d.track.bpm > 0) {
        const beat = Math.floor(beatAt(d.track, pos))
        const bar = Math.floor(beat / 4) + 1
        const inBar = ((beat % 4) + 4) % 4 + 1
        const txt = `${bar}.${inBar}`
        if (b.textContent !== txt) b.textContent = txt
      } else if (b.textContent !== '—') b.textContent = '—'
    }
  })

  const angleOf = (clientX: number, clientY: number): number => {
    const el = boxRef.current
    if (!el) return 0
    const rect = el.getBoundingClientRect()
    return (Math.atan2(clientY - (rect.top + rect.height / 2), clientX - (rect.left + rect.width / 2)) * 180) / Math.PI
  }

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { angle: angleOf(e.clientX, e.clientY) }
    touching.current = true
    boxRef.current?.setAttribute('data-touch', 'true')
  }
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const dr = drag.current
    if (!dr) return
    const a = angleOf(e.clientX, e.clientY)
    let delta = a - dr.angle
    if (delta > 180) delta -= 360
    if (delta < -180) delta += 360
    dr.angle = a
    if (Math.abs(delta) > 0.01) sendJog(deck, (delta / 360) * SECONDS_PER_REV)
  }
  const onPointerUp = () => {
    drag.current = null
    touching.current = false
    boxRef.current?.removeAttribute('data-touch')
  }

  useEffect(() => {
    const el = boxRef.current
    if (!el) return
    const onWheel = (e: WheelEvent) => {
      e.preventDefault()
      sendJog(deck, (e.deltaY / 1200) * SECONDS_PER_REV * (e.shiftKey ? 0.2 : 1))
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => el.removeEventListener('wheel', onWheel)
  }, [deck])

  return (
    <div
      ref={boxRef}
      className={cn('group no-select relative shrink-0 touch-none cursor-grab rounded-full active:cursor-grabbing')}
      style={{ width: size, height: size }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      aria-label={`Jog wheel deck ${deck.toUpperCase()}`}
    >
      {/* outer progress ring */}
      <svg className="absolute inset-0 -rotate-90" width={size} height={size}>
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="#1a1e27" strokeWidth={3} />
        <circle
          ref={ringRef}
          cx={size / 2}
          cy={size / 2}
          r={r}
          fill="none"
          stroke="var(--deck)"
          strokeWidth={3}
          strokeLinecap="round"
          style={{ filter: 'drop-shadow(0 0 4px var(--deck))' }}
        />
      </svg>
      {/* platter */}
      <div
        className="absolute inset-[9px] rounded-full border border-[#2a303b] shadow-[0_10px_30px_-6px_rgb(0_0_0/0.9),inset_0_2px_0_rgb(255_255_255/0.05)] transition-shadow group-data-[touch=true]:shadow-[0_0_0_1px_var(--deck),0_0_24px_-4px_var(--deck)]"
        style={{
          background:
            'repeating-radial-gradient(circle at 50% 50%, #15181f 0 1.5px, #1b1f27 1.5px 3px), radial-gradient(circle at 50% 50%, #1c2029, #0c0e12)',
        }}
      >
        <div ref={platterRef} className="absolute inset-0 rounded-full will-change-transform">
          {/* marker */}
          <div className="absolute top-[3px] left-1/2 h-[22%] w-[3px] -translate-x-1/2 rounded-full bg-deck shadow-[0_0_8px_var(--deck)]" />
          <div className="absolute inset-0 rounded-full" style={{ background: 'conic-gradient(from 0deg, rgb(255 255 255 / 0.06), transparent 20%, transparent 50%, rgb(255 255 255 / 0.04) 70%, transparent 85%)' }} />
        </div>
        {/* centre cap */}
        <div className="absolute inset-[30%] flex flex-col items-center justify-center rounded-full border border-[#2f3542] bg-gradient-to-b from-[#232833] to-[#12151b] shadow-[inset_0_1px_0_rgb(255_255_255/0.08),0_4px_12px_rgb(0_0_0/0.6)]">
          <div ref={beatRef} className="font-mono text-[15px] leading-4 font-bold text-fg tabular">—</div>
          <div className="text-[8px] font-semibold tracking-[0.15em] text-faint">BAR.BEAT</div>
        </div>
      </div>
    </div>
  )
}
