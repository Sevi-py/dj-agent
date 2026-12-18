import { type ClassValue, clsx } from 'clsx'
import { twMerge } from 'tailwind-merge'

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs))
}

export function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v
}

export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t
}

/** `m:ss` or `m:ss.t` */
export function formatTime(seconds: number, tenths = false): string {
  if (!Number.isFinite(seconds)) return '--:--'
  const neg = seconds < 0
  const s = Math.abs(seconds)
  const m = Math.floor(s / 60)
  const sec = Math.floor(s % 60)
  let out = `${neg ? '-' : ''}${m}:${sec.toString().padStart(2, '0')}`
  if (tenths) out += `.${Math.floor((s * 10) % 10)}`
  return out
}

export function formatDb(v: number): string {
  if (v <= -39.5) return '-∞ dB'
  return `${v > 0 ? '+' : ''}${v.toFixed(1)} dB`
}

export function formatPercent(v: number, digits = 1): string {
  return `${v > 0 ? '+' : ''}${v.toFixed(digits)}%`
}

export function uid(): string {
  return Math.random().toString(36).slice(2, 10)
}

/** Normalise a server timestamp (seconds or milliseconds since epoch) to ms. */
export function toMillis(ts: number): number {
  return ts < 1e12 ? ts * 1000 : ts
}
