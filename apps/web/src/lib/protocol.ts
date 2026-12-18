// Mirror of crates/dj-core/src/{protocol,library}.rs. Keep in sync.
// Every UI action is a `Command`; the AI agent sends the very same commands.

export type DeckId = 'a' | 'b'
export type Stem = 'vocals' | 'drums' | 'inst'

export type Param =
  | { kind: 'volume'; deck: DeckId } // 0..1
  | { kind: 'trim'; deck: DeckId } // dB -24..12
  | { kind: 'eq_low'; deck: DeckId } // dB -40..6
  | { kind: 'eq_mid'; deck: DeckId }
  | { kind: 'eq_high'; deck: DeckId }
  | { kind: 'filter'; deck: DeckId } // -1 LP .. 0 .. +1 HP
  | { kind: 'stem_vocals'; deck: DeckId } // 0..1
  | { kind: 'stem_drums'; deck: DeckId }
  | { kind: 'stem_inst'; deck: DeckId }
  | { kind: 'echo_wet'; deck: DeckId } // 0..1
  | { kind: 'echo_feedback'; deck: DeckId } // 0..0.95
  | { kind: 'tempo'; deck: DeckId } // percent -50..50
  | { kind: 'crossfader' } // -1 A .. +1 B
  | { kind: 'master_volume' } // 0..1.5

export type Duration =
  | { unit: 'beats'; value: number; deck?: DeckId }
  | { unit: 'seconds'; value: number }

export type Curve = 'linear' | 'smooth' | 'ease_in' | 'ease_out'

export type Trigger =
  | { at: 'deck_beat'; deck: DeckId; beat: number }
  | { at: 'next_beat_multiple'; deck: DeckId; every: number }
  | { at: 'after'; delay: Duration }

export type Command =
  | { type: 'auto_mix'; outro: boolean }
  | { type: 'cancel_mix' }
  | { type: 'load'; deck: DeckId; track_id: string }
  | { type: 'eject'; deck: DeckId }
  | { type: 'play'; deck: DeckId }
  | { type: 'pause'; deck: DeckId }
  | { type: 'toggle_play'; deck: DeckId }
  | { type: 'cue'; deck: DeckId }
  | { type: 'set_cue'; deck: DeckId; position?: number }
  | { type: 'seek'; deck: DeckId; position: number }
  | { type: 'seek_beat'; deck: DeckId; beat: number }
  | { type: 'beat_jump'; deck: DeckId; beats: number }
  | { type: 'jog'; deck: DeckId; seconds: number }
  | { type: 'set_keylock'; deck: DeckId; enabled: boolean }
  | { type: 'sync'; deck: DeckId }
  | { type: 'set_sync_lock'; deck: DeckId; enabled: boolean }
  | { type: 'set_master'; deck: DeckId }
  | { type: 'set_loop'; deck: DeckId; beats: number }
  | { type: 'loop_in'; deck: DeckId }
  | { type: 'loop_out'; deck: DeckId }
  | { type: 'exit_loop'; deck: DeckId }
  | { type: 'reloop'; deck: DeckId }
  | { type: 'resize_loop'; deck: DeckId; factor: number }
  | { type: 'set_hot_cue'; deck: DeckId; slot: number; position?: number }
  | { type: 'trigger_hot_cue'; deck: DeckId; slot: number }
  | { type: 'clear_hot_cue'; deck: DeckId; slot: number }
  | { type: 'set_echo'; deck: DeckId; beats: number }
  | { type: 'set_param'; param: Param; value: number }
  | { type: 'ramp'; param: Param; to: number; duration: Duration; curve?: Curve }
  | { type: 'cancel_ramps'; param?: Param }
  | { type: 'toggle_stem'; deck: DeckId; stem: Stem }
  | { type: 'reset_channel'; deck: DeckId }
  | { type: 'set_quantize'; enabled: boolean }
  | { type: 'schedule'; trigger: Trigger; command: Command; label?: string }
  | { type: 'unschedule'; id?: number }

export interface DeckTrack {
  id: string
  title: string
  artist: string | null
  duration: number
  bpm: number
  beat_offset: number
  key: string | null
  camelot: string | null
}

export interface LoopState {
  start: number
  end: number
  beats: number | null
  active: boolean
}

export interface DeckState {
  id: DeckId
  track: DeckTrack | null
  loading: boolean
  playing: boolean
  position: number // seconds
  duration: number
  tempo: number // percent
  rate: number // effective playback rate
  bpm: number // effective bpm
  beat_phase: number // 0..1
  beat: number // absolute fractional beat
  keylock: boolean
  sync_lock: boolean
  cue_point: number
  hot_cues: (number | null)[] // 8 slots
  loop_state: LoopState | null
  volume: number
  trim: number
  eq: { low: number; mid: number; high: number }
  filter: number
  stems_loaded: boolean
  stems: { vocals: number; drums: number; inst: number }
  echo: { wet: number; feedback: number; beats: number }
  level: [number, number]
}

export interface RampInfo {
  param: Param
  from: number
  to: number
  progress: number
}

export interface ScheduledInfo {
  id: number
  label: string | null
  trigger: Trigger
  command: Command
}

export interface EngineState {
  mix: {
    from: DeckId
    style: 'beat_trade' | 'bass_swap' | 'vocal_relay' | 'echo_drop' | 'tempo_blend' | 'tempo_bridge' | 'filter_sweep'
    beats: number
    cue_seconds: number
    starts_in: number
    progress: number
  } | null
  clock: number
  sample_rate: number
  decks: DeckState[] // [a, b]
  crossfader: number
  master_volume: number
  master_level: [number, number]
  master_deck: DeckId | null
  quantize: boolean
  ramps: RampInfo[]
  scheduled: ScheduledInfo[]
  audio_ok: boolean
  audio_device: string | null
}

export interface CommandResult {
  ok: boolean
  error?: string
  scheduled_id?: number
}

export type StemStatus = 'none' | 'queued' | 'running' | 'ready' | 'failed'

export interface Track {
  id: string
  title: string
  artist: string | null
  genre?: string | null
  file_name: string
  duration: number
  bpm: number
  beat_offset: number
  key: string | null
  camelot: string | null
  energy: number
  analyzed: boolean
  analysis_error: string | null
  stems: StemStatus
}

export interface Waveform {
  points_per_second: number
  peak: number[] // 0..255
  low: number[]
  mid: number[]
  high: number[]
}

export type JobStatus = 'queued' | 'running' | 'done' | 'failed'

export interface Job {
  id: number
  track_id: string
  kind: string
  status: JobStatus
  stage: string
  progress: number
  error: string | null
  created_at: number
  updated_at: number
}

export interface StemBackendInfo {
  colab_installed: boolean
  colab_version: string | null
  session: string | null
  gpu: string
  vocal_model: string
  drum_model: string
}

export interface AgentMessage {
  id: number
  role: 'user' | 'assistant'
  text: string
}

export interface AgentTransition {
  mode: 'transition' | 'mashup' | 'performance'
  source_title: string
  length_beats: number
  armed: boolean
  title: string
  idea: string
  start_beat: number
}

/** A song a guest asked for on the phone line. */
export interface SongRequest {
  id: number
  track_id: string
  title: string
  artist: string | null
  from: string | null
  note: string | null
  /** A transition into it is proposed or armed. */
  planned: boolean
}

/** A full, bounded snapshot. Sent on connect and on every change, including partial replies. */
export interface AgentState {
  /** Continuous mode: the agent keeps mixing without being asked. */
  enabled: boolean
  configured: boolean
  status: string
  messages: AgentMessage[]
  queue: AgentTransition[]
  /** Guest requests that haven't played yet, oldest first. Missing on older engines. */
  requests?: SongRequest[]
  /** Where guests can call in, while the phone line is up. */
  call_url?: string | null
  error: string | null
  /** Grows whenever the work log changes. Absent on engines that don't keep one. */
  activity_version?: number
  /** Steps in the work log right now. */
  activity_count?: number
}

export type AgentActivityKind = 'tool' | 'summary' | 'specialist'
export type AgentActivityStatus = 'running' | 'done' | 'error' | 'interrupted'

/**
 * One step of the AI DJ's work, from `GET /api/agent/activity` (oldest first, recent history only).
 * A `specialist` is the main `plan_transition` or `plan_sequence` call; its own steps point at it with `parent_id`.
 */
export interface AgentActivityEntry {
  id: number
  parent_id: number | null
  /** The user message being answered, or null for work it started by itself. */
  message_id: number | null
  kind: AgentActivityKind
  name: string
  status: AgentActivityStatus
  /** Unix milliseconds. */
  at_ms: number
  duration_ms: number | null
  /** Public reasoning summary, or a tool call's stated reason. */
  summary: string | null
  input: unknown
  output: unknown
  /** Specialists only: the exact prompt the main agent wrote. */
  brief: string | null
}

export type AgentRequest = { message: string } | { enabled: boolean }

export type LogLevel = 'info' | 'warn' | 'error'

export type ServerMessage =
  | { type: 'state'; state: EngineState }
  | { type: 'library'; tracks: Track[] }
  | { type: 'jobs'; jobs: Job[] }
  | { type: 'log'; level: LogLevel; message: string; ts: number }
  | { type: 'ack'; id: string; result: CommandResult }
  | { type: 'agent'; agent: AgentState }

export type ClientMessage = { type: 'command'; id?: string; command: Command }
