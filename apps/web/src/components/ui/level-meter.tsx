import { useRef } from 'react'
import { useFrame } from '@/lib/frame'
import { clamp, cn } from '@/lib/utils'

/** Amplitude (1.0 = 0 dBFS) → 0..1 on a -48..+3 dB scale. */
export function levelToNorm(l: number): number {
  if (l <= 0.00001) return 0
  const db = 20 * Math.log10(l)
  return clamp((db + 48) / 51, 0, 1)
}

interface ChannelState {
  v: number
  peak: number
  peakT: number
}

export interface LevelMeterProps {
  /** Called every animation frame. */
  read: () => readonly [number, number] | null
  orientation?: 'vertical' | 'horizontal'
  className?: string
  /** Gap between the L/R bars in px. */
  gap?: number
}

const GRADIENT_V =
  'linear-gradient(to top, #10b981 0%, #34d399 55%, #a3e635 72%, #facc15 84%, #fb923c 92%, #f43f5e 100%)'
const GRADIENT_H =
  'linear-gradient(to right, #10b981 0%, #34d399 55%, #a3e635 72%, #facc15 84%, #fb923c 92%, #f43f5e 100%)'

/** Stereo peak meter with smooth decay and 1.2 s peak hold, animated outside React. */
export function LevelMeter({ read, orientation = 'vertical', className, gap = 2 }: LevelMeterProps) {
  const vertical = orientation === 'vertical'
  const masks = [useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null)]
  const peaks = [useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null)]
  const st = useRef<[ChannelState, ChannelState]>([
    { v: 0, peak: 0, peakT: 0 },
    { v: 0, peak: 0, peakT: 0 },
  ])
  const lastT = useRef(0)

  useFrame((now) => {
    const lv = read()
    const dt = lastT.current ? Math.min(0.1, (now - lastT.current) / 1000) : 0.016
    lastT.current = now
    for (let i = 0; i < 2; i++) {
      const s = st.current[i]
      const target = levelToNorm(lv ? lv[i] : 0)
      // Fast attack, ~20 dB/s-ish release.
      s.v = target > s.v ? target : Math.max(target, s.v - dt * 0.55)
      if (s.v >= s.peak || now - s.peakT > 1200) {
        if (s.v >= s.peak) {
          s.peak = s.v
          s.peakT = now
        } else s.peak = Math.max(s.v, s.peak - dt * 0.35)
      }
      const m = masks[i].current
      const p = peaks[i].current
      if (m) {
        if (vertical) m.style.height = `${(1 - s.v) * 100}%`
        else m.style.width = `${(1 - s.v) * 100}%`
      }
      if (p) {
        if (vertical) p.style.bottom = `calc(${s.peak * 100}% - 1px)`
        else p.style.left = `calc(${s.peak * 100}% - 1px)`
        p.style.opacity = s.peak > 0.02 ? '1' : '0'
        p.style.background = s.peak > 0.94 ? '#f43f5e' : s.peak > 0.82 ? '#facc15' : '#e2e8f0'
      }
    }
  })

  return (
    <div className={cn('flex', vertical ? 'flex-row' : 'flex-col', className)} style={{ gap }}>
      {[0, 1].map((i) => (
        <div
          key={i}
          className="relative flex-1 overflow-hidden rounded-[2px] bg-[#0a0c10] shadow-[inset_0_0_0_1px_#1b2029]"
        >
          <div className="absolute inset-0 opacity-95" style={{ background: vertical ? GRADIENT_V : GRADIENT_H }} />
          {/* segment gaps */}
          <div
            className="absolute inset-0"
            style={{
              background: vertical
                ? 'repeating-linear-gradient(to top, transparent 0 3px, #0a0c10 3px 4px)'
                : 'repeating-linear-gradient(to right, transparent 0 3px, #0a0c10 3px 4px)',
            }}
          />
          <div
            ref={masks[i]}
            className={cn('absolute bg-[#0a0c10]/[0.93]', vertical ? 'inset-x-0 top-0 h-full' : 'inset-y-0 right-0 w-full')}
          />
          <div
            ref={peaks[i]}
            className={cn('absolute opacity-0', vertical ? 'inset-x-0 h-[2px]' : 'inset-y-0 w-[2px]')}
          />
        </div>
      ))}
    </div>
  )
}
