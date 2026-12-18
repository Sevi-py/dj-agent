// A tiny in-browser stand-in for the Rust engine. It speaks the exact same protocol
// (ServerMessage out, Command in) so the UI can be developed without the backend.

import { clamp } from '../utils'
import type {
  Command,
  CommandResult,
  DeckId,
  DeckState,
  Duration,
  EngineState,
  Job,
  Param,
  ServerMessage,
  Track,
} from '../protocol'
import { MockAgent } from './agent'
import { mockJob, mockTrackFromFile, mockTracks, mockWaveform } from './data'

interface Ramp {
  param: Param
  from: number
  to: number
  start: number
  duration: number
  curve: string
}

function emptyDeck(id: DeckId): DeckState {
  return {
    id,
    track: null,
    loading: false,
    playing: false,
    position: 0,
    duration: 0,
    tempo: 0,
    rate: 1,
    bpm: 0,
    beat_phase: 0,
    beat: 0,
    keylock: true,
    sync_lock: false,
    cue_point: 0,
    hot_cues: Array.from({ length: 8 }, () => null),
    loop_state: null,
    volume: 1,
    trim: 0,
    eq: { low: 0, mid: 0, high: 0 },
    filter: 0,
    stems_loaded: false,
    stems: { vocals: 1, drums: 1, inst: 1 },
    echo: { wet: 0, feedback: 0.45, beats: 0.75 },
    level: [0, 0],
  }
}

const sameParam = (a: Param, b: Param): boolean =>
  a.kind === b.kind && ('deck' in a ? a.deck : null) === ('deck' in b ? b.deck : null)

function shape(curve: string, t: number): number {
  switch (curve) {
    case 'smooth':
      return t * t * (3 - 2 * t)
    case 'ease_in':
      return t * t
    case 'ease_out':
      return 1 - (1 - t) * (1 - t)
    default:
      return t
  }
}

export class MockEngine {
  readonly agent = new MockAgent(
    (agent) => this.emit({ type: 'agent', agent }),
    () => this.state.decks.find((d) => d.playing)?.beat ?? 0,
  )
  private listeners = new Set<(msg: ServerMessage) => void>()
  private tracks: Track[] = mockTracks()
  private jobs: Job[] = []
  private ramps: Ramp[] = []
  private nextJob = 1
  private timer: number | null = null
  private last = performance.now()
  private state: EngineState = {
    clock: 0,
    sample_rate: 48000,
    decks: [emptyDeck('a'), emptyDeck('b')],
    crossfader: 0,
    master_volume: 1,
    master_level: [0, 0],
    master_deck: 'a',
    quantize: true,
    ramps: [],
    mix: null,
    scheduled: [],
    audio_ok: true,
    audio_device: 'Mock Output (48 kHz)',
  }

  constructor() {
    this.loadNow('a', 'mock-01')
    this.loadNow('b', 'mock-02')
    const [a, b] = this.state.decks
    a.position = 64.2
    a.playing = true
    a.hot_cues = [16.3, 47.2, null, 93.6, null, null, 140.1, null]
    a.cue_point = 16.3
    a.eq.low = -6
    b.position = 30.5
    b.playing = true
    b.cue_point = 0.08
    b.hot_cues = [0.08, null, 61.0, null, null, 122.0, null, null]
    this.sync('b')
    this.state.crossfader = -0.35
    b.loop_state = { start: 30.5 - 0.2, end: 30.3 + (60 / 126) * 8, beats: 8, active: false }
  }

  subscribe(fn: (msg: ServerMessage) => void): () => void {
    this.listeners.add(fn)
    fn({ type: 'library', tracks: this.tracks })
    fn({ type: 'jobs', jobs: this.jobs })
    fn({ type: 'state', state: this.snapshot() })
    fn({ type: 'agent', agent: this.agent.snapshot() })
    fn({ type: 'log', level: 'info', message: 'Mock engine started', ts: Date.now() })
    if (this.timer === null) {
      this.last = performance.now()
      this.timer = window.setInterval(() => this.tick(), 33)
    }
    return () => {
      this.listeners.delete(fn)
      if (this.listeners.size === 0 && this.timer !== null) {
        window.clearInterval(this.timer)
        this.timer = null
      }
    }
  }

  getTracks(): Track[] {
    return this.tracks
  }

  getJobs(): Job[] {
    return this.jobs
  }

  upload(names: string[]): Track[] {
    const added = names.map((n, i) => mockTrackFromFile(n, this.tracks.length + i))
    this.tracks = [...this.tracks, ...added]
    this.emit({ type: 'library', tracks: this.tracks })
    this.log('info', `Imported ${added.length} track(s)`)
    return added
  }

  separate(trackId: string): Job {
    const job = mockJob(this.nextJob++, trackId)
    this.jobs = [...this.jobs, job]
    this.setTrackStems(trackId, 'queued')
    this.emit({ type: 'jobs', jobs: this.jobs })
    return job
  }

  private setTrackStems(trackId: string, stems: Track['stems']): void {
    this.tracks = this.tracks.map((t) => (t.id === trackId ? { ...t, stems } : t))
    this.emit({ type: 'library', tracks: this.tracks })
  }

  private emit(msg: ServerMessage): void {
    for (const l of this.listeners) l(msg)
  }

  private log(level: 'info' | 'warn' | 'error', message: string): void {
    this.emit({ type: 'log', level, message, ts: Date.now() })
  }

  private snapshot(): EngineState {
    return structuredClone(this.state)
  }

  private deck(id: DeckId): DeckState {
    return this.state.decks[id === 'a' ? 0 : 1]
  }

  private other(id: DeckId): DeckState {
    return this.state.decks[id === 'a' ? 1 : 0]
  }

  private loadNow(deckId: DeckId, trackId: string): boolean {
    const t = this.tracks.find((x) => x.id === trackId)
    if (!t) return false
    const d = this.deck(deckId)
    const fresh = emptyDeck(deckId)
    Object.assign(d, {
      ...fresh,
      volume: d.volume,
      trim: d.trim,
      eq: d.eq,
      filter: d.filter,
      echo: d.echo,
      keylock: d.keylock,
      track: {
        id: t.id,
        title: t.title,
        artist: t.artist,
        duration: t.duration,
        bpm: t.bpm,
        beat_offset: t.beat_offset,
        key: t.key,
        camelot: t.camelot,
      },
      duration: t.duration,
      position: t.beat_offset,
      cue_point: t.beat_offset,
      bpm: t.bpm,
      stems_loaded: t.stems === 'ready',
    })
    return true
  }

  private beatLen(d: DeckState): number {
    return d.track && d.track.bpm > 0 ? 60 / d.track.bpm : 0.5
  }

  private quantize(d: DeckState, pos: number): number {
    if (!this.state.quantize || !d.track) return pos
    const bl = this.beatLen(d)
    return d.track.beat_offset + Math.round((pos - d.track.beat_offset) / bl) * bl
  }

  private sync(id: DeckId): void {
    const d = this.deck(id)
    const o = this.other(id)
    if (!d.track || !o.track) return
    const targetBpm = o.track.bpm * (1 + o.tempo / 100)
    d.tempo = clamp((targetBpm / d.track.bpm - 1) * 100, -50, 50)
    // Align phase.
    const ob = (o.position - o.track.beat_offset) / (60 / o.track.bpm)
    const db = (d.position - d.track.beat_offset) / (60 / d.track.bpm)
    let diff = (ob % 1) - (db % 1)
    if (diff > 0.5) diff -= 1
    if (diff < -0.5) diff += 1
    d.position += diff * (60 / d.track.bpm)
  }

  private durationSeconds(dur: Duration): number {
    if (dur.unit === 'seconds') return dur.value
    const ref = dur.deck ? this.deck(dur.deck) : this.deck(this.state.master_deck ?? 'a')
    const bpm = ref.track ? ref.track.bpm * (1 + ref.tempo / 100) : 120
    return (dur.value * 60) / bpm
  }

  private getParam(p: Param): number {
    if (p.kind === 'crossfader') return this.state.crossfader
    if (p.kind === 'master_volume') return this.state.master_volume
    const d = this.deck(p.deck)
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

  private setParam(p: Param, v: number): void {
    if (p.kind === 'crossfader') { this.state.crossfader = clamp(v, -1, 1); return }
    if (p.kind === 'master_volume') { this.state.master_volume = clamp(v, 0, 1.5); return }
    const d = this.deck(p.deck)
    switch (p.kind) {
      case 'volume': d.volume = clamp(v, 0, 1); break
      case 'trim': d.trim = clamp(v, -24, 12); break
      case 'eq_low': d.eq.low = clamp(v, -40, 6); break
      case 'eq_mid': d.eq.mid = clamp(v, -40, 6); break
      case 'eq_high': d.eq.high = clamp(v, -40, 6); break
      case 'filter': d.filter = clamp(v, -1, 1); break
      case 'stem_vocals': d.stems.vocals = clamp(v, 0, 1); break
      case 'stem_drums': d.stems.drums = clamp(v, 0, 1); break
      case 'stem_inst': d.stems.inst = clamp(v, 0, 1); break
      case 'echo_wet': d.echo.wet = clamp(v, 0, 1); break
      case 'echo_feedback': d.echo.feedback = clamp(v, 0, 0.95); break
      case 'tempo': d.tempo = clamp(v, -50, 50); break
    }
  }

  apply(cmd: Command): CommandResult {
    const s = this.state
    switch (cmd.type) {
      case 'auto_mix':
      case 'cancel_mix': return { ok: false, error: 'Mixing needs live playback.' }
      case 'load': {
        if (!this.loadNow(cmd.deck, cmd.track_id)) return { ok: false, error: 'unknown track' }
        this.log('info', `Loaded "${this.deck(cmd.deck).track?.title}" on deck ${cmd.deck.toUpperCase()}`)
        break
      }
      case 'eject': Object.assign(this.deck(cmd.deck), emptyDeck(cmd.deck)); break
      case 'play': this.deck(cmd.deck).playing = !!this.deck(cmd.deck).track; break
      case 'pause': this.deck(cmd.deck).playing = false; break
      case 'toggle_play': { const d = this.deck(cmd.deck); d.playing = !d.playing && !!d.track; break }
      case 'cue': {
        const d = this.deck(cmd.deck)
        if (d.playing) { d.playing = false; d.position = d.cue_point }
        else if (Math.abs(d.position - d.cue_point) > 0.01) d.cue_point = this.quantize(d, d.position)
        break
      }
      case 'set_cue': { const d = this.deck(cmd.deck); d.cue_point = cmd.position ?? this.quantize(d, d.position); break }
      case 'seek': { const d = this.deck(cmd.deck); d.position = clamp(cmd.position, 0, d.duration); break }
      case 'seek_beat': { const d = this.deck(cmd.deck); if (d.track) d.position = d.track.beat_offset + cmd.beat * this.beatLen(d); break }
      case 'beat_jump': { const d = this.deck(cmd.deck); d.position = clamp(d.position + cmd.beats * this.beatLen(d), 0, d.duration); break }
      case 'jog': { const d = this.deck(cmd.deck); d.position = clamp(d.position + cmd.seconds, 0, d.duration); break }
      case 'set_keylock': this.deck(cmd.deck).keylock = cmd.enabled; break
      case 'sync': this.sync(cmd.deck); break
      case 'set_sync_lock': { this.deck(cmd.deck).sync_lock = cmd.enabled; if (cmd.enabled) this.sync(cmd.deck); break }
      case 'set_master': s.master_deck = cmd.deck; break
      case 'set_loop': {
        const d = this.deck(cmd.deck)
        const start = this.quantize(d, d.position)
        d.loop_state = { start, end: start + cmd.beats * this.beatLen(d), beats: cmd.beats, active: true }
        break
      }
      case 'loop_in': { const d = this.deck(cmd.deck); const p = this.quantize(d, d.position); d.loop_state = { start: p, end: p + 4 * this.beatLen(d), beats: null, active: false }; break }
      case 'loop_out': {
        const d = this.deck(cmd.deck)
        if (d.loop_state) { d.loop_state.end = Math.max(d.loop_state.start + 0.05, this.quantize(d, d.position)); d.loop_state.active = true; d.loop_state.beats = Math.round((d.loop_state.end - d.loop_state.start) / this.beatLen(d)) }
        break
      }
      case 'exit_loop': { const d = this.deck(cmd.deck); if (d.loop_state) d.loop_state.active = false; break }
      case 'reloop': { const d = this.deck(cmd.deck); if (d.loop_state) { d.loop_state.active = true; d.position = d.loop_state.start } break }
      case 'resize_loop': {
        const l = this.deck(cmd.deck).loop_state
        if (l) { l.end = l.start + (l.end - l.start) * cmd.factor; if (l.beats) l.beats *= cmd.factor }
        break
      }
      case 'set_hot_cue': { const d = this.deck(cmd.deck); d.hot_cues[cmd.slot] = cmd.position ?? this.quantize(d, d.position); break }
      case 'trigger_hot_cue': { const d = this.deck(cmd.deck); const p = d.hot_cues[cmd.slot]; if (p !== null && p !== undefined) { d.position = p; d.playing = true } break }
      case 'clear_hot_cue': this.deck(cmd.deck).hot_cues[cmd.slot] = null; break
      case 'set_echo': this.deck(cmd.deck).echo.beats = cmd.beats; break
      case 'set_param':
        this.ramps = this.ramps.filter((r) => !sameParam(r.param, cmd.param))
        this.setParam(cmd.param, cmd.value)
        break
      case 'ramp':
        this.ramps = this.ramps.filter((r) => !sameParam(r.param, cmd.param))
        this.ramps.push({ param: cmd.param, from: this.getParam(cmd.param), to: cmd.to, start: s.clock, duration: Math.max(0.01, this.durationSeconds(cmd.duration)), curve: cmd.curve ?? 'linear' })
        break
      case 'cancel_ramps': this.ramps = cmd.param ? this.ramps.filter((r) => !sameParam(r.param, cmd.param as Param)) : []; break
      case 'toggle_stem': { const d = this.deck(cmd.deck); d.stems[cmd.stem] = d.stems[cmd.stem] > 0.01 ? 0 : 1; break }
      case 'reset_channel': {
        const d = this.deck(cmd.deck)
        const { volume, trim, eq, filter, stems, echo } = emptyDeck(cmd.deck)
        this.ramps = this.ramps.filter(({ param: p }) => !('deck' in p) || p.deck !== cmd.deck || p.kind === 'tempo')
        Object.assign(d, { volume, trim, eq, filter, stems, echo: { ...echo, feedback: 0.55 } })
        break
      }
      case 'set_quantize': s.quantize = cmd.enabled; break
      case 'schedule': this.log('info', `Scheduled: ${cmd.label ?? cmd.command.type}`); return { ok: true, scheduled_id: 1 }
      case 'unschedule': break
    }
    return { ok: true }
  }

  private tick(): void {
    const now = performance.now()
    const dt = Math.min(0.1, (now - this.last) / 1000)
    this.last = now
    const s = this.state
    s.clock += dt
    // Ramps.
    this.ramps = this.ramps.filter((r) => {
      const t = clamp((s.clock - r.start) / r.duration, 0, 1)
      this.setParam(r.param, r.from + (r.to - r.from) * shape(r.curve, t))
      return t < 1
    })
    s.ramps = this.ramps.map((r) => ({ param: r.param, from: r.from, to: r.to, progress: clamp((s.clock - r.start) / r.duration, 0, 1) }))
    const master = s.master_deck ? this.deck(s.master_deck) : null
    let ml = 0
    let mr = 0
    for (const d of s.decks) {
      if (d.sync_lock && master && master !== d && master.track && d.track) {
        d.tempo = clamp(((master.track.bpm * (1 + master.tempo / 100)) / d.track.bpm - 1) * 100, -50, 50)
      }
      d.rate = 1 + d.tempo / 100
      if (!d.track) { d.level = [0, 0]; continue }
      d.bpm = d.track.bpm * d.rate
      if (d.playing) {
        d.position += dt * d.rate
        const l = d.loop_state
        if (l?.active && d.position >= l.end) d.position = l.start + ((d.position - l.start) % Math.max(0.01, l.end - l.start))
        if (d.position >= d.duration) { d.position = d.duration; d.playing = false }
      }
      d.beat = (d.position - d.track.beat_offset) / this.beatLen(d)
      d.beat_phase = ((d.beat % 1) + 1) % 1
      // Level from the fake waveform.
      let lvl = 0
      if (d.playing) {
        const wf = mockWaveform(d.track)
        const i = Math.floor(d.position * wf.points_per_second)
        const eqGain = (db: number) => Math.pow(10, db / 20)
        const raw = ((wf.low[i] ?? 0) * eqGain(d.eq.low) * (0.3 + 0.7 * d.stems.drums) + (wf.mid[i] ?? 0) * eqGain(d.eq.mid) * (0.3 + 0.35 * (d.stems.vocals + d.stems.inst)) + (wf.high[i] ?? 0) * eqGain(d.eq.high)) / (255 * 1.6)
        lvl = raw * d.volume * eqGain(d.trim) * (0.9 + Math.random() * 0.1)
      }
      const xf = s.crossfader
      const xg = d.id === 'a' ? Math.min(1, 1 - xf) : Math.min(1, 1 + xf)
      d.level = [clamp(lvl, 0, 1.2), clamp(lvl * (0.94 + Math.random() * 0.06), 0, 1.2)]
      ml += d.level[0] * xg
      mr += d.level[1] * xg
    }
    s.master_level = [clamp(ml * s.master_volume, 0, 1.3), clamp(mr * s.master_volume, 0, 1.3)]
    // Jobs.
    let jobsChanged = false
    this.jobs = this.jobs.map((j) => {
      if (j.status === 'done' || j.status === 'failed') return j
      jobsChanged = true
      const progress = Math.min(1, j.progress + dt / 9)
      const stage = progress < 0.15 ? 'Uploading to Colab' : progress < 0.8 ? 'Separating stems' : progress < 1 ? 'Downloading stems' : 'Done'
      const status = progress >= 1 ? 'done' : 'running'
      if (status === 'done') {
        this.setTrackStems(j.track_id, 'ready')
        for (const d of s.decks) if (d.track?.id === j.track_id) d.stems_loaded = true
        this.log('info', `Stems ready for ${this.tracks.find((t) => t.id === j.track_id)?.title ?? j.track_id}`)
      } else if (j.status === 'queued') {
        this.setTrackStems(j.track_id, 'running')
      }
      return { ...j, progress, stage, status, updated_at: Date.now() }
    })
    if (jobsChanged) this.emit({ type: 'jobs', jobs: this.jobs })
    this.emit({ type: 'state', state: this.snapshot() })
  }
}

let instance: MockEngine | null = null
export function mockEngine(): MockEngine {
  instance ??= new MockEngine()
  return instance
}
