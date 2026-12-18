// Scripted stand-in for the AI DJ: streams canned replies through the same snapshots.

import type { AgentActivityEntry, AgentRequest, AgentState } from '../protocol'

const IDEAS = [
  { title: 'Drum tease into the drop', idea: 'Loop the last four beats, bring in only the new drums, then swap both basslines on the one.' },
  { title: 'Vocal over a half-time break', idea: 'Strip the old track down to its vocal, let it ring in echo and slam the new groove underneath.' },
]

export class MockAgent {
  private state: AgentState = {
    enabled: true, configured: true, status: 'idle', messages: [], queue: [], error: null,
    call_url: 'https://example.com/call-the-dj',
    requests: [
      { id: 1, track_id: 'mock-1', title: 'Glass Cathedral', artist: 'Nova Hart', from: 'Lena', note: 'For Tom’s birthday', planned: true },
      { id: 2, track_id: 'mock-2', title: 'Midnight Circuit', artist: null, from: null, note: null, planned: false },
    ],
  }
  private nextId = 1
  private work: AgentActivityEntry[] = []
  private nextWork = 1
  private timer: number | null = null
  private readonly emit: (agent: AgentState) => void
  private readonly beat: () => number

  constructor(emit: (agent: AgentState) => void, beat: () => number) {
    this.emit = emit
    this.beat = beat
  }

  snapshot(): AgentState {
    return structuredClone(this.state)
  }

  dismiss(id: number): AgentState {
    this.update({ requests: this.state.requests?.filter((r) => r.id !== id) })
    return this.snapshot()
  }

  request(body: AgentRequest): AgentState {
    if ('enabled' in body) {
      this.update({ enabled: body.enabled })
      if (body.enabled) this.reply('I’ll keep the set going. Two ideas are lined up.', true)
      else {
        this.stop()
        this.update({ status: 'idle', queue: [] })
      }
    } else {
      this.say('user', body.message)
      this.reply(`Got it: *${body.message}*\n\nFor the next mix I’m thinking of\n\n1. **Glass Cathedral**, stripped down to its vocal\n2. a \`4 beat\` loop on the old drums\n3. both basslines swapped on the one\n\nEnergy stays where it is until then.`, true)
    }
    return this.snapshot()
  }

  activity(): AgentActivityEntry[] {
    return structuredClone(this.work)
  }

  private record(entry: Pick<AgentActivityEntry, 'kind' | 'name'> & Partial<AgentActivityEntry>): number {
    const id = this.nextWork++
    const message_id = this.state.messages.findLast((m) => m.role === 'user')?.id ?? null
    const step: AgentActivityEntry = { id, parent_id: null, message_id, status: 'done', at_ms: Date.now(), duration_ms: null, summary: null, input: null, output: null, brief: null, ...entry }
    this.work = [...this.work, step].slice(-200)
    this.published()
    return id
  }

  private finish(id: number, patch: Partial<AgentActivityEntry>): void {
    this.work = this.work.map((e) => (e.id === id && e.status === 'running' ? { ...e, status: 'done' as const, duration_ms: Date.now() - e.at_ms, ...patch } : e))
    this.published()
  }

  private published(): void {
    this.update({ activity_version: (this.state.activity_version ?? 0) + 1, activity_count: this.work.length })
  }

  private update(patch: Partial<AgentState>): void {
    this.state = { ...this.state, ...patch }
    this.emit(this.snapshot())
  }

  private say(role: 'user' | 'assistant', text: string): number {
    const id = this.nextId++
    this.update({ messages: [...this.state.messages, { id, role, text }].slice(-40) })
    return id
  }

  private stop(): void {
    if (this.timer !== null) window.clearTimeout(this.timer)
    this.timer = null
    for (const e of this.work) if (e.status === 'running') this.finish(e.id, { status: 'interrupted' })
  }

  private reply(text: string, plan: boolean): void {
    this.stop()
    this.update({ status: 'thinking' })
    this.record({ kind: 'summary', name: 'reasoning', summary: 'The floor is warm and steady. Stay in key, keep the vocal as the hook and save the bass for the swap.' })
    this.record({
      kind: 'tool', name: 'search_library', duration_ms: 42, summary: 'Looking for something in key with a clean vocal.',
      input: { query: 'vocal house', camelot: '8A', limit: 5 },
      output: { tracks: [{ id: 'mock-03', title: 'Glass Cathedral', bpm: 124, camelot: '8A' }, { id: 'mock-07', title: 'Low Orbit', bpm: 126, camelot: '9A' }] },
    })
    let specialist: number | null = null
    if (plan) {
      specialist = this.record({
        kind: 'specialist', name: 'plan_transition', status: 'running',
        input: { track_id: 'mock-03', mode: 'transition', request: 'Keep the vocal, swap the bass on the one.' },
        brief: 'Plan the mix into Glass Cathedral (mock-03).\n\nThe outgoing song is in its last chorus. Keep its vocal over the new drums, then swap both basslines on the one. Sixteen beats at most.',
      })
      this.record({ parent_id: specialist, kind: 'summary', name: 'reasoning', summary: 'The outgoing chorus ends on a bar line, so the swap can land on the next downbeat.' })
      this.record({
        parent_id: specialist, kind: 'tool', name: 'inspect_audio', duration_ms: 310,
        input: { track_id: 'mock-03', from_beat: 0, beats: 64 },
        output: { sections: [{ beat: 0, kind: 'intro', energy: 0.31 }, { beat: 32, kind: 'drop', energy: 0.84 }], vocals_from_beat: 16 },
      })
    }
    const words = text.split(/(?<= )/)
    let id: number | null = null
    const step = () => {
      const word = words.shift()
      if (word === undefined) {
        this.timer = null
        const start = Math.ceil(this.beat() / 32) * 32 + 32
        if (specialist !== null) this.finish(specialist, { output: { proposal: { ...IDEAS[0], mode: 'transition', length_beats: 16, start_beat: start } } })
        this.update({
          status: this.state.enabled ? 'sleeping' : 'idle',
          queue: plan ? IDEAS.map((t, i) => ({ ...t, mode: 'transition' as const, source_title: 'Demo', armed: i === 0, length_beats: 16, start_beat: start + i * 128 })) : this.state.queue,
        })
        return
      }
      if (id === null) id = this.say('assistant', word)
      else this.update({ messages: this.state.messages.map((m) => (m.id === id ? { ...m, text: m.text + word } : m)) })
      this.timer = window.setTimeout(step, 60)
    }
    this.timer = window.setTimeout(step, 900)
  }
}
