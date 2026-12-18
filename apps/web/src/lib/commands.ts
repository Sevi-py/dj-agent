// The single entry point for controlling the engine. Every UI control, keyboard shortcut
// and (later) the AI agent goes through `sendCommand`, so the activity log shows exactly
// what the engine was asked to do.

import { api } from './api'
import { connection } from './connection'
import type { Command, CommandResult, DeckId, Duration, Param, Track } from './protocol'
import { queryClient, queryKeys } from './query'
import { type ActivitySource, pushActivity, resolveActivity } from './store'
import { uid } from './utils'

export interface SendOptions {
  source?: ActivitySource
  /** Merge consecutive commands with the same key into one activity entry. */
  coalesceKey?: string
  /** Don't record in the activity log. */
  silent?: boolean
}

export function sendCommand(command: Command, opts: SendOptions = {}): Promise<CommandResult> {
  const id = uid()
  if (!opts.silent) {
    pushActivity({
      id,
      ts: Date.now(),
      source: opts.source ?? 'ui',
      kind: 'command',
      level: 'info',
      text: describeCommand(command),
      command,
      commandId: id,
      coalesceKey: opts.coalesceKey ?? coalesceKeyFor(command),
      status: 'pending',
    })
  }
  const viaSocket = connection.sendViaSocket(id, command)
  const result: Promise<CommandResult> =
    viaSocket ??
    api.command(command).catch((e: unknown) => ({
      ok: false,
      error: e instanceof Error ? e.message : String(e),
    }))
  return result.then((r) => {
    if (!opts.silent) resolveActivity(id, r)
    return r
  })
}

// ---------------------------------------------------------------------------
// Throttled continuous controls (knobs, faders, jog): at most one command per key
// every `interval` ms, always delivering the trailing value.

interface Slot {
  last: number
  timer: number | null
  pending: Command | null
}

const slots = new Map<string, Slot>()

export function sendThrottled(key: string, command: Command, interval = 16, opts: SendOptions = {}): void {
  let slot = slots.get(key)
  if (!slot) {
    slot = { last: 0, timer: null, pending: null }
    slots.set(key, slot)
  }
  const now = performance.now()
  const s = slot
  if (now - s.last >= interval && s.timer === null) {
    s.last = now
    void sendCommand(command, { coalesceKey: key, ...opts })
    return
  }
  s.pending = command
  if (s.timer === null) {
    s.timer = window.setTimeout(() => {
      s.timer = null
      if (s.pending) {
        s.last = performance.now()
        const c = s.pending
        s.pending = null
        void sendCommand(c, { coalesceKey: key, ...opts })
      }
    }, Math.max(0, interval - (now - s.last)))
  }
}

/** Accumulating jog: sums deltas between sends so no movement is lost to throttling. */
const jogAccum: Record<DeckId, number> = { a: 0, b: 0 }
const jogTimer: Record<DeckId, number | null> = { a: null, b: null }

export function sendJog(deck: DeckId, seconds: number): void {
  jogAccum[deck] += seconds
  if (jogTimer[deck] !== null) return
  jogTimer[deck] = window.setTimeout(() => {
    jogTimer[deck] = null
    const s = jogAccum[deck]
    jogAccum[deck] = 0
    if (Math.abs(s) > 1e-5) void sendCommand({ type: 'jog', deck, seconds: s }, { coalesceKey: `jog:${deck}` })
  }, 16)
}

// ---------------------------------------------------------------------------
// Human-readable descriptions (activity log, agent panel).

export function paramKey(p: Param): string {
  return 'deck' in p ? `${p.kind}:${p.deck}` : p.kind
}

export function describeParam(p: Param): string {
  const names: Record<Param['kind'], string> = {
    volume: 'Volume',
    trim: 'Trim',
    eq_low: 'EQ Low',
    eq_mid: 'EQ Mid',
    eq_high: 'EQ High',
    filter: 'Filter',
    stem_vocals: 'Vocals',
    stem_drums: 'Drums',
    stem_inst: 'Instrumental',
    echo_wet: 'Echo',
    echo_feedback: 'Echo feedback',
    tempo: 'Tempo',
    crossfader: 'Crossfader',
    master_volume: 'Master volume',
  }
  return 'deck' in p ? `${p.deck.toUpperCase()} ${names[p.kind]}` : names[p.kind]
}

function trackTitle(id: string): string {
  return queryClient.getQueryData<Track[]>(queryKeys.tracks)?.find((t) => t.id === id)?.title ?? id
}

function fmt(n: number): string {
  return Number.isInteger(n) ? String(n) : n.toFixed(2)
}

function describeDuration(d: Duration): string {
  return d.unit === 'beats' ? `${fmt(d.value)} beats` : `${fmt(d.value)}s`
}

function coalesceKeyFor(c: Command): string | undefined {
  if (c.type === 'set_param') return `set:${paramKey(c.param)}`
  if (c.type === 'jog') return `jog:${c.deck}`
  return undefined
}

export function describeCommand(c: Command): string {
  const D = 'deck' in c ? c.deck.toUpperCase() : ''
  switch (c.type) {
    case 'auto_mix': return c.outro ? 'Mix at outro' : 'Mix on the next bar'
    case 'cancel_mix': return 'Cancel mix'
    case 'load': return `Load “${trackTitle(c.track_id)}” → ${D}`
    case 'eject': return `Eject ${D}`
    case 'play': return `Play ${D}`
    case 'pause': return `Pause ${D}`
    case 'toggle_play': return `Play/Pause ${D}`
    case 'cue': return `Cue ${D}`
    case 'set_cue': return `Set cue ${D}${c.position !== undefined ? ` @ ${fmt(c.position)}s` : ''}`
    case 'seek': return `Seek ${D} → ${fmt(c.position)}s`
    case 'seek_beat': return `Seek ${D} → beat ${fmt(c.beat)}`
    case 'beat_jump': return `Beat jump ${D} ${c.beats > 0 ? '+' : ''}${fmt(c.beats)}`
    case 'jog': return `Jog ${D} ${c.seconds > 0 ? '+' : ''}${c.seconds.toFixed(3)}s`
    case 'set_keylock': return `Keylock ${D} ${c.enabled ? 'on' : 'off'}`
    case 'sync': return `Sync ${D}`
    case 'set_sync_lock': return `Sync lock ${D} ${c.enabled ? 'on' : 'off'}`
    case 'set_master': return `Master → ${D}`
    case 'set_loop': return `Loop ${D} ${fmt(c.beats)} beats`
    case 'loop_in': return `Loop in ${D}`
    case 'loop_out': return `Loop out ${D}`
    case 'exit_loop': return `Exit loop ${D}`
    case 'reloop': return `Reloop ${D}`
    case 'resize_loop': return `Loop ${D} ×${fmt(c.factor)}`
    case 'set_hot_cue': return `Set hot cue ${D}${c.slot + 1}`
    case 'trigger_hot_cue': return `Hot cue ${D}${c.slot + 1}`
    case 'clear_hot_cue': return `Clear hot cue ${D}${c.slot + 1}`
    case 'set_echo': return `Echo ${D} ${fmt(c.beats)} beats`
    case 'set_param': return `${describeParam(c.param)} = ${fmt(c.value)}`
    case 'ramp': return `Ramp ${describeParam(c.param)} → ${fmt(c.to)} over ${describeDuration(c.duration)}${c.curve ? ` (${c.curve})` : ''}`
    case 'cancel_ramps': return c.param ? `Cancel ramp ${describeParam(c.param)}` : 'Cancel all ramps'
    case 'toggle_stem': return `Toggle ${c.stem} ${D}`
    case 'reset_channel': return `Reset channel ${D}`
    case 'set_quantize': return `Quantize ${c.enabled ? 'on' : 'off'}`
    case 'schedule': return `Schedule “${c.label ?? describeCommand(c.command)}”`
    case 'unschedule': return c.id !== undefined ? `Unschedule #${c.id}` : 'Unschedule all'
  }
}
