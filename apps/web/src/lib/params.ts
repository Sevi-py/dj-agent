import type { DeckId, EngineState, Param, RampInfo } from './protocol'

export interface ParamSpec {
  min: number
  max: number
  default: number
}

export const PARAM_SPECS: Record<Param['kind'], ParamSpec> = {
  volume: { min: 0, max: 1, default: 1 },
  trim: { min: -24, max: 12, default: 0 },
  eq_low: { min: -40, max: 6, default: 0 },
  eq_mid: { min: -40, max: 6, default: 0 },
  eq_high: { min: -40, max: 6, default: 0 },
  filter: { min: -1, max: 1, default: 0 },
  stem_vocals: { min: 0, max: 1, default: 1 },
  stem_drums: { min: 0, max: 1, default: 1 },
  stem_inst: { min: 0, max: 1, default: 1 },
  echo_wet: { min: 0, max: 1, default: 0 },
  echo_feedback: { min: 0, max: 0.95, default: 0.45 },
  tempo: { min: -50, max: 50, default: 0 },
  crossfader: { min: -1, max: 1, default: 0 },
  master_volume: { min: 0, max: 1.5, default: 1 },
}

export function getParamValue(s: EngineState, p: Param): number {
  if (p.kind === 'crossfader') return s.crossfader
  if (p.kind === 'master_volume') return s.master_volume
  const d = s.decks[p.deck === 'a' ? 0 : 1]
  if (!d) return PARAM_SPECS[p.kind].default
  switch (p.kind) {
    case 'volume': return d.volume
    case 'trim': return d.trim
    case 'eq_low': return d.eq.low
    case 'eq_mid': return d.eq.mid
    case 'eq_high': return d.eq.high
    case 'filter': return d.filter
    case 'stem_vocals': return d.stems.vocals
    case 'stem_drums': return d.stems.drums
    case 'stem_inst': return d.stems.inst
    case 'echo_wet': return d.echo.wet
    case 'echo_feedback': return d.echo.feedback
    case 'tempo': return d.tempo
  }
}

export function paramEquals(a: Param, b: Param): boolean {
  if (a.kind !== b.kind) return false
  const da: DeckId | null = 'deck' in a ? a.deck : null
  const db: DeckId | null = 'deck' in b ? b.deck : null
  return da === db
}

export function findRamp(s: EngineState | null, p: Param): RampInfo | undefined {
  return s?.ramps.find((r) => paramEquals(r.param, p))
}
