import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { useRawPointerMove } from '@/hooks/use-raw-pointer-move'
import { makeScale } from '@/lib/scale'
import { clamp, cn } from '@/lib/utils'

export interface FaderProps {
  value: number
  min: number
  max: number
  defaultValue: number
  onChange: (v: number) => void
  onChangeEnd?: () => void
  orientation?: 'vertical' | 'horizontal'
  /** Vertical: max at the bottom instead of the top (CDJ pitch fader). */
  inverted?: boolean
  /** Value at the middle of travel (bipolar fill + centre detent). */
  center?: number
  format?: (v: number) => string
  /** Tick positions as normalised 0..1. */
  ticks?: number[]
  color?: string
  rampProgress?: number | null
  className?: string
  thumbClassName?: string
  label?: string
  disabled?: boolean
  showFill?: boolean
  /** Exact value change per wheel notch / arrow key (Shift: a fifth of it). */
  step?: number
  /** Width of the centre snap in normalised travel. Shift bypasses it. */
  detent?: number
}

/** Shift-drag moves the thumb at a tenth of the pointer speed. */
const FINE = 0.1

const THUMB_LONG = 30
const THUMB_SHORT = 16

export function Fader({
  value,
  min,
  max,
  defaultValue,
  onChange,
  onChangeEnd,
  orientation = 'vertical',
  inverted = false,
  center,
  format = (v) => v.toFixed(2),
  ticks,
  color = 'var(--deck, var(--color-fg))',
  rampProgress,
  className,
  thumbClassName,
  label,
  disabled,
  showFill = true,
  step,
  detent = 0.012,
}: FaderProps) {
  const vertical = orientation === 'vertical'
  const scale = makeScale(min, max, center)
  const norm = scale.toNorm(value)
  const trackRef = useRef<HTMLDivElement>(null)
  // `pos` is the unclamped travel, so the thumb stays under the pointer past the ends.
  const drag = useRef<{ pos: number; at: number } | null>(null)
  const [dragging, setDragging] = useState(false)
  const [hover, setHover] = useState(false)
  const latest = useRef({ norm, scale, onChange, onChangeEnd, disabled })
  useEffect(() => {
    latest.current = { norm, scale, onChange, onChangeEnd, disabled }
  })

  // Position along the travel (0 = start edge in screen space).
  const screenPos = vertical ? (inverted ? norm : 1 - norm) : norm

  const posFromEvent = (clientX: number, clientY: number): number => {
    const el = trackRef.current
    if (!el) return screenPos
    const r = el.getBoundingClientRect()
    const thumb = vertical ? THUMB_SHORT : THUMB_SHORT
    const len = (vertical ? r.height : r.width) - thumb
    const p = vertical ? clientY - r.top - thumb / 2 : clientX - r.left - thumb / 2
    return clamp(p / Math.max(1, len), 0, 1)
  }

  const toNorm = (sp: number): number => (vertical ? (inverted ? sp : 1 - sp) : sp)

  const emit = (sp: number, fine = false) => {
    let n = toNorm(clamp(sp, 0, 1))
    if (!fine && center !== undefined && Math.abs(n - 0.5) < detent) n = 0.5
    onChange(scale.fromNorm(n))
  }

  /** Nudge by wheel/keys: exact value steps when `step` is given, else a share of the travel. */
  const nudge = (dir: number, fine: boolean, travel: number) => {
    const l = latest.current
    const next = step
      ? clamp(l.scale.fromNorm(l.norm) + dir * step * (fine ? 0.2 : 1), min, max)
      : l.scale.fromNorm(clamp(l.norm + dir * travel * (fine ? 0.2 : 1), 0, 1))
    // Keep several notches within one frame from overwriting each other.
    l.norm = l.scale.toNorm(next)
    l.onChange(next)
  }
  const nudgeRef = useRef(nudge)
  useEffect(() => {
    nudgeRef.current = nudge
  })

  useEffect(() => {
    const el = trackRef.current
    if (!el) return
    let endTimer: number | null = null
    const onWheel = (e: WheelEvent) => {
      const l = latest.current
      if (l.disabled) return
      e.preventDefault()
      nudgeRef.current(-Math.sign(e.deltaY || e.deltaX), e.shiftKey, 0.02)
      if (endTimer !== null) window.clearTimeout(endTimer)
      endTimer = window.setTimeout(() => latest.current.onChangeEnd?.(), 120)
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => {
      el.removeEventListener('wheel', onWheel)
      if (endTimer !== null) window.clearTimeout(endTimer)
    }
  }, [])

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (disabled || e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    const p = posFromEvent(e.clientX, e.clientY)
    const el = trackRef.current
    const len = el ? (vertical ? el.clientHeight : el.clientWidth) - THUMB_SHORT : 100
    // Grabbing the thumb drags relatively; clicking the track jumps there.
    const onThumb = Math.abs(p - screenPos) * len < THUMB_SHORT
    drag.current = { pos: onThumb ? screenPos : p, at: vertical ? e.clientY : e.clientX }
    setDragging(true)
    if (!onThumb) emit(p)
  }
  const onPointerMove = (e: PointerEvent) => {
    const d = drag.current
    const el = trackRef.current
    if (!d || !el) return
    const at = vertical ? e.clientY : e.clientX
    if (at === d.at) return
    const len = Math.max(1, (vertical ? el.clientHeight : el.clientWidth) - THUMB_SHORT)
    d.pos += ((at - d.at) / len) * (e.shiftKey ? FINE : 1)
    d.at = at
    emit(d.pos, e.shiftKey)
  }
  const moveRef = useRef(onPointerMove)
  useEffect(() => {
    moveRef.current = onPointerMove
  })
  useRawPointerMove(trackRef, moveRef)
  const onPointerUp = () => {
    if (!drag.current) return
    drag.current = null
    setDragging(false)
    onChangeEnd?.()
  }

  // Fill: from the bottom/start, or from the centre for bipolar faders.
  const fillFrom = center !== undefined ? 0.5 : vertical ? (inverted ? 0 : 1) : 0
  const fillA = Math.min(fillFrom, screenPos)
  const fillB = Math.max(fillFrom, screenPos)
  const thumbOffset = `calc(${screenPos} * (100% - ${THUMB_SHORT}px))`
  const fillStyle = vertical
    ? { top: `calc(${fillA} * (100% - ${THUMB_SHORT}px) + ${THUMB_SHORT / 2}px)`, height: `calc(${fillB - fillA} * (100% - ${THUMB_SHORT}px))` }
    : { left: `calc(${fillA} * (100% - ${THUMB_SHORT}px) + ${THUMB_SHORT / 2}px)`, width: `calc(${fillB - fillA} * (100% - ${THUMB_SHORT}px))` }

  return (
    <div
      ref={trackRef}
      role="slider"
      aria-label={label}
      aria-orientation={orientation}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      aria-valuetext={format(value)}
      tabIndex={disabled ? -1 : 0}
      className={cn(
        'no-select group relative touch-none outline-none',
        vertical ? 'w-9 cursor-ns-resize' : 'h-9 cursor-ew-resize',
        disabled && 'pointer-events-none opacity-40',
        className,
      )}
      onPointerDown={onPointerDown}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onPointerEnter={() => setHover(true)}
      onPointerLeave={() => setHover(false)}
      onDoubleClick={() => {
        onChange(defaultValue)
        onChangeEnd?.()
      }}
      onKeyDown={(e) => {
        const up = e.key === 'ArrowUp' || e.key === 'ArrowRight'
        const down = e.key === 'ArrowDown' || e.key === 'ArrowLeft'
        if (!up && !down) return
        e.preventDefault()
        e.stopPropagation()
        nudge(up ? 1 : -1, e.shiftKey, 0.03)
      }}
    >
      {/* ticks */}
      {ticks?.map((t) => {
        const sp = vertical ? (inverted ? t : 1 - t) : t
        const pos = `calc(${sp} * (100% - ${THUMB_SHORT}px) + ${THUMB_SHORT / 2}px)`
        const major = t === 0 || t === 0.5 || t === 1
        return (
          <div
            key={t}
            className={cn('absolute bg-line-2', major && 'bg-[#465065]')}
            style={
              vertical
                ? { top: pos, left: 2, right: 2, height: 1 }
                : { left: pos, top: 2, bottom: 2, width: 1 }
            }
          />
        )
      })}
      {/* groove */}
      <div
        className={cn(
          'absolute rounded-full bg-black shadow-[inset_0_1px_2px_rgb(0_0_0/0.9),0_0_0_1px_#232833]',
          vertical ? 'top-2 bottom-2 left-1/2 w-1 -translate-x-1/2' : 'top-1/2 right-2 left-2 h-1 -translate-y-1/2',
        )}
      />
      {/* fill */}
      {showFill && (
        <div
          className={cn('absolute rounded-full opacity-80', vertical ? 'left-1/2 w-1 -translate-x-1/2' : 'top-1/2 h-1 -translate-y-1/2')}
          style={{ ...fillStyle, background: color, boxShadow: `0 0 8px ${color}` }}
        />
      )}
      {/* ramp progress */}
      {rampProgress !== null && rampProgress !== undefined && (
        <div
          className={cn('absolute overflow-hidden rounded-full bg-master/20', vertical ? 'top-2 bottom-2 right-0 w-[3px]' : 'right-2 bottom-0 left-2 h-[3px]')}
        >
          <div
            className="absolute bg-master shadow-[0_0_6px_var(--color-master)]"
            style={vertical ? { bottom: 0, left: 0, right: 0, height: `${rampProgress * 100}%` } : { top: 0, bottom: 0, left: 0, width: `${rampProgress * 100}%` }}
          />
        </div>
      )}
      {/* thumb */}
      <div
        className={cn(
          'absolute rounded-[3px] border border-[#4a5263] bg-gradient-to-b from-[#3d4453] via-[#262b35] to-[#1a1e26] shadow-[0_4px_10px_rgb(0_0_0/0.7),inset_0_1px_0_rgb(255_255_255/0.12)]',
          vertical ? 'left-1/2 -translate-x-1/2' : 'top-1/2 -translate-y-1/2',
          thumbClassName,
        )}
        style={
          vertical
            ? { top: thumbOffset, width: THUMB_LONG, height: THUMB_SHORT }
            : { left: thumbOffset, width: THUMB_SHORT, height: THUMB_LONG }
        }
      >
        <div
          className={cn('absolute bg-white/90', vertical ? 'top-1/2 right-1 left-1 h-px -translate-y-1/2' : 'top-1 bottom-1 left-1/2 w-px -translate-x-1/2')}
          style={{ boxShadow: `0 0 4px ${color}` }}
        />
      </div>
      {(dragging || hover) && (
        <div
          className={cn(
            'pointer-events-none absolute z-30 rounded border border-line-2 bg-black/90 px-1.5 py-px font-mono text-[10px] whitespace-nowrap text-fg tabular shadow-lg',
            vertical ? 'left-full ml-1' : 'bottom-full mb-1 -translate-x-1/2',
          )}
          style={vertical ? { top: `calc(${thumbOffset} - 1px)` } : { left: `calc(${thumbOffset} + ${THUMB_SHORT / 2}px)` }}
        >
          {format(value)}
        </div>
      )}
    </div>
  )
}
