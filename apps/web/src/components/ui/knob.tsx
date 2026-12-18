import { useEffect, useId, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { useRawPointerMove } from '@/hooks/use-raw-pointer-move'
import { makeScale } from '@/lib/scale'
import { clamp, cn } from '@/lib/utils'

const START = -135
const END = 135

function polar(cx: number, cy: number, r: number, deg: number): [number, number] {
  const a = ((deg - 90) * Math.PI) / 180
  return [cx + r * Math.cos(a), cy + r * Math.sin(a)]
}

function arc(cx: number, cy: number, r: number, from: number, to: number): string {
  if (Math.abs(to - from) < 0.01) return ''
  const a = Math.min(from, to)
  const b = Math.max(from, to)
  const [x1, y1] = polar(cx, cy, r, a)
  const [x2, y2] = polar(cx, cy, r, b)
  const large = b - a > 180 ? 1 : 0
  return `M ${x1} ${y1} A ${r} ${r} 0 ${large} 1 ${x2} ${y2}`
}

export interface KnobProps {
  value: number
  min: number
  max: number
  defaultValue: number
  onChange: (v: number) => void
  onChangeEnd?: () => void
  /** Value mapped to 12 o'clock (piecewise scale). Enables a bipolar arc. */
  center?: number
  label?: string
  format?: (v: number) => string
  size?: number
  color?: string
  /** 0..1 progress of an active engine ramp on this control. */
  rampProgress?: number | null
  /** Show a kill indicator when value <= killAt. */
  killAt?: number
  disabled?: boolean
  className?: string
  title?: string
}

export function Knob({
  value,
  min,
  max,
  defaultValue,
  onChange,
  onChangeEnd,
  center,
  label,
  format = (v) => v.toFixed(2),
  size = 38,
  color = 'var(--deck, var(--color-fg))',
  rampProgress,
  killAt,
  disabled,
  className,
  title,
}: KnobProps) {
  const scale = makeScale(min, max, center)
  const norm = scale.toNorm(value)
  const [dragging, setDragging] = useState(false)
  const [hover, setHover] = useState(false)
  const drag = useRef<{ y: number; n: number } | null>(null)
  const ref = useRef<HTMLDivElement>(null)
  const gradId = useId()
  const latest = useRef({ norm, scale, onChange, onChangeEnd, disabled })
  useEffect(() => {
    latest.current = { norm, scale, onChange, onChangeEnd, disabled }
  })

  // Wheel needs a non-passive listener to stop the page from scrolling.
  useEffect(() => {
    const el = ref.current
    if (!el) return
    let endTimer: number | null = null
    const onWheel = (e: WheelEvent) => {
      const l = latest.current
      if (l.disabled) return
      e.preventDefault()
      const step = (e.shiftKey ? 0.005 : 0.025) * Math.sign(e.deltaY || e.deltaX)
      let n = clamp(l.norm - step, 0, 1)
      if (center !== undefined && Math.abs(n - 0.5) < 0.012) n = 0.5
      l.norm = n
      l.onChange(l.scale.fromNorm(n))
      if (endTimer !== null) window.clearTimeout(endTimer)
      endTimer = window.setTimeout(() => latest.current.onChangeEnd?.(), 120)
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => {
      el.removeEventListener('wheel', onWheel)
      if (endTimer !== null) window.clearTimeout(endTimer)
    }
  }, [center])

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (disabled || e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { y: e.clientY, n: norm }
    setDragging(true)
  }
  const onPointerMove = (e: PointerEvent) => {
    const d = drag.current
    if (!d || e.clientY === d.y) return
    // Incremental, so pressing Shift mid-drag switches to fine control without a jump.
    d.n += (d.y - e.clientY) / (e.shiftKey ? 1800 : 180)
    d.y = e.clientY
    let n = clamp(d.n, 0, 1)
    if (!e.shiftKey && center !== undefined && Math.abs(n - 0.5) < 0.015) n = 0.5
    onChange(scale.fromNorm(n))
  }
  const moveRef = useRef(onPointerMove)
  useEffect(() => {
    moveRef.current = onPointerMove
  })
  useRawPointerMove(ref, moveRef)
  const onPointerUp = () => {
    if (!drag.current) return
    drag.current = null
    setDragging(false)
    onChangeEnd?.()
  }

  const s = size
  const c = s / 2
  const rArc = s / 2 - 3
  const rBody = s / 2 - 7
  const angle = START + norm * (END - START)
  const baseAngle = center !== undefined ? 0 : START
  const killed = killAt !== undefined && value <= killAt
  const arcColor = killed ? 'var(--color-danger)' : color
  const [px, py] = polar(c, c, rBody - 1.5, angle)
  const [qx, qy] = polar(c, c, rBody * 0.35, angle)
  const atDefault = Math.abs(value - defaultValue) < (max - min) * 0.002

  return (
    <div className={cn('no-select relative flex flex-col items-center gap-0.5', disabled && 'opacity-40', className)}>
      <div
        ref={ref}
        role="slider"
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        aria-valuetext={format(value)}
        tabIndex={disabled ? -1 : 0}
        title={title}
        className={cn('relative touch-none outline-none', disabled ? 'cursor-not-allowed' : 'cursor-ns-resize')}
        style={{ width: s, height: s }}
        onPointerDown={onPointerDown}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
        onPointerEnter={() => setHover(true)}
        onPointerLeave={() => setHover(false)}
        onDoubleClick={() => {
          if (disabled) return
          onChange(defaultValue)
          onChangeEnd?.()
        }}
        onKeyDown={(e) => {
          if (disabled) return
          const step = e.shiftKey ? 0.005 : 0.03
          if (e.key === 'ArrowUp' || e.key === 'ArrowRight') onChange(scale.fromNorm(clamp(norm + step, 0, 1)))
          else if (e.key === 'ArrowDown' || e.key === 'ArrowLeft') onChange(scale.fromNorm(clamp(norm - step, 0, 1)))
          else return
          e.preventDefault()
          e.stopPropagation()
        }}
      >
        <svg width={s} height={s} viewBox={`0 0 ${s} ${s}`} className="overflow-visible">
          <defs>
            <radialGradient id={gradId} cx="35%" cy="30%" r="80%">
              <stop offset="0%" stopColor="#3a4150" />
              <stop offset="55%" stopColor="#1c2029" />
              <stop offset="100%" stopColor="#111419" />
            </radialGradient>
          </defs>
          <path d={arc(c, c, rArc, START, END)} stroke="#262c37" strokeWidth={2.5} fill="none" strokeLinecap="round" />
          {center !== undefined && (
            <line x1={c} y1={0.5} x2={c} y2={3} stroke="#4b5363" strokeWidth={1.2} strokeLinecap="round" />
          )}
          {!atDefault && (
            <path
              d={arc(c, c, rArc, baseAngle, angle)}
              stroke={arcColor}
              strokeWidth={2.5}
              fill="none"
              strokeLinecap="round"
              style={{ filter: `drop-shadow(0 0 3px ${arcColor})` }}
            />
          )}
          {rampProgress !== null && rampProgress !== undefined && (
            <circle
              cx={c}
              cy={c}
              r={rArc + 3.2}
              fill="none"
              stroke="var(--color-master)"
              strokeWidth={1.5}
              strokeDasharray={`${rampProgress * 2 * Math.PI * (rArc + 3.2)} 1000`}
              transform={`rotate(-90 ${c} ${c})`}
              strokeLinecap="round"
            />
          )}
          <circle cx={c} cy={c} r={rBody} fill={`url(#${gradId})`} stroke="#2e3440" strokeWidth={1} />
          <circle cx={c} cy={c} r={rBody - 2.5} fill="none" stroke="rgb(255 255 255 / 0.04)" strokeWidth={1} />
          <line x1={qx} y1={qy} x2={px} y2={py} stroke={killed ? 'var(--color-danger)' : '#f4f6fb'} strokeWidth={2} strokeLinecap="round" />
        </svg>
        {(dragging || hover) && (
          <div className="pointer-events-none absolute -top-6 left-1/2 z-30 -translate-x-1/2 rounded border border-line-2 bg-black/90 px-1.5 py-px font-mono text-[10px] whitespace-nowrap text-fg tabular shadow-lg">
            {format(value)}
          </div>
        )}
      </div>
      {label && (
        <span className={cn('label leading-none', killed && 'text-danger')}>{killed ? 'KILL' : label}</span>
      )}
    </div>
  )
}
