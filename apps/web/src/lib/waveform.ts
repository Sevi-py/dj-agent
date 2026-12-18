// Waveform rendering. The zoomed view is drawn from pre-rendered offscreen tiles (one set
// per waveform × zoom × height × dpr) so each animation frame is just a few drawImage calls.

import type { Waveform } from './protocol'

export const TILE_CSS_W = 512

export const BAND_COLORS = {
  low: '#1d6bff',
  mid: '#ffa31a',
  high: '#f4f7ff',
} as const

type TileMap = Map<number, HTMLCanvasElement>
const tileCache = new WeakMap<Waveform, Map<string, TileMap>>()
const overviewCache = new WeakMap<Waveform, Map<string, HTMLCanvasElement>>()

let budgetFrame = -1
let budget = 0
/** Max tiles rendered per animation frame, so zoom changes never stall the UI. */
const TILES_PER_FRAME = 6

function sampleBand(arr: number[], t0: number, t1: number, pps: number): number {
  const f0 = t0 * pps
  const f1 = t1 * pps
  const i0 = Math.floor(f0)
  const i1 = Math.ceil(f1)
  if (i1 - i0 <= 1) {
    // Zoomed in further than the data: interpolate.
    const a = arr[i0] ?? 0
    const b = arr[i0 + 1] ?? a
    const frac = f0 - i0
    return a + (b - a) * frac
  }
  let m = 0
  const end = Math.min(arr.length, i1)
  for (let i = Math.max(0, i0); i < end; i++) if (arr[i] > m) m = arr[i]
  return m
}

/** Draw a mirrored 3-band waveform for time [t0, t0 + cols/colsPerSec) into ctx. */
function drawBands(
  ctx: CanvasRenderingContext2D,
  wf: Waveform,
  t0: number,
  cols: number,
  colsPerSec: number,
  height: number,
): void {
  const pps = wf.points_per_second
  const mid = height / 2
  const scale = (height / 2 / 255) * 0.96
  const dur = wf.low.length / pps
  const lows = new Float32Array(cols)
  const mids = new Float32Array(cols)
  const highs = new Float32Array(cols)
  for (let x = 0; x < cols; x++) {
    const a = t0 + x / colsPerSec
    if (a < 0 || a >= dur) continue
    const b = a + 1 / colsPerSec
    lows[x] = sampleBand(wf.low, a, b, pps)
    mids[x] = sampleBand(wf.mid, a, b, pps)
    highs[x] = sampleBand(wf.high, a, b, pps)
  }
  const pass = (vals: Float32Array, color: string, gain: number) => {
    ctx.fillStyle = color
    ctx.beginPath()
    for (let x = 0; x < cols; x++) {
      const h = vals[x] * scale * gain
      if (h < 0.5) continue
      ctx.rect(x, mid - h, 1, h * 2)
    }
    ctx.fill()
  }
  pass(lows, BAND_COLORS.low, 1)
  ctx.globalAlpha = 0.92
  pass(mids, BAND_COLORS.mid, 0.82)
  ctx.globalAlpha = 0.9
  pass(highs, BAND_COLORS.high, 0.62)
  ctx.globalAlpha = 1
}

export function getTile(
  wf: Waveform,
  pxPerSec: number,
  cssHeight: number,
  dpr: number,
  index: number,
  frame: number,
): HTMLCanvasElement | null {
  let byKey = tileCache.get(wf)
  if (!byKey) {
    byKey = new Map()
    tileCache.set(wf, byKey)
  }
  const key = `${pxPerSec}|${cssHeight}|${dpr}`
  let tiles = byKey.get(key)
  if (!tiles) {
    tiles = new Map()
    byKey.set(key, tiles)
    // Keep at most a few zoom levels per waveform.
    if (byKey.size > 4) {
      const first = byKey.keys().next().value
      if (first !== undefined && first !== key) byKey.delete(first)
    }
  }
  const hit = tiles.get(index)
  if (hit) return hit
  if (frame !== budgetFrame) {
    budgetFrame = frame
    budget = TILES_PER_FRAME
  }
  if (budget <= 0) return null
  budget--
  const canvas = document.createElement('canvas')
  canvas.width = Math.round(TILE_CSS_W * dpr)
  canvas.height = Math.round(cssHeight * dpr)
  const ctx = canvas.getContext('2d')
  if (!ctx) return null
  const colsPerSec = pxPerSec * dpr
  drawBands(ctx, wf, (index * TILE_CSS_W) / pxPerSec, canvas.width, colsPerSec, canvas.height)
  tiles.set(index, canvas)
  return canvas
}

export function getOverview(wf: Waveform, cssWidth: number, cssHeight: number, dpr: number): HTMLCanvasElement {
  let byKey = overviewCache.get(wf)
  if (!byKey) {
    byKey = new Map()
    overviewCache.set(wf, byKey)
  }
  const key = `${Math.round(cssWidth)}|${Math.round(cssHeight)}|${dpr}`
  const hit = byKey.get(key)
  if (hit) return hit
  byKey.clear()
  const canvas = document.createElement('canvas')
  canvas.width = Math.max(1, Math.round(cssWidth * dpr))
  canvas.height = Math.max(1, Math.round(cssHeight * dpr))
  const ctx = canvas.getContext('2d')
  if (ctx) {
    const dur = wf.low.length / wf.points_per_second
    drawBands(ctx, wf, 0, canvas.width, canvas.width / Math.max(dur, 0.001), canvas.height)
  }
  byKey.set(key, canvas)
  return canvas
}

/** Resize a canvas backing store to its CSS box × devicePixelRatio. Returns true if changed. */
export function fitCanvas(canvas: HTMLCanvasElement, cssW: number, cssH: number, dpr: number): boolean {
  const w = Math.max(1, Math.round(cssW * dpr))
  const h = Math.max(1, Math.round(cssH * dpr))
  if (canvas.width === w && canvas.height === h) return false
  canvas.width = w
  canvas.height = h
  return true
}
