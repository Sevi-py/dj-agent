// Scripted stand-in for the AI DJ: streams canned replies through the same snapshots.

import type { AgentRequest, AgentState } from '../protocol'

const IDEAS = [
  { title: 'Drum tease into the drop', idea: 'Loop the last four beats, bring in only the new drums, then swap both basslines on the one.' },
  { title: 'Vocal over a half-time break', idea: 'Strip the old track down to its vocal, let it ring in echo and slam the new groove underneath.' },
]

export class MockAgent {
  private state: AgentState = { enabled: true, configured: true, status: 'idle', messages: [], queue: [], error: null }
  private nextId = 1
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
  }

  private reply(text: string, plan: boolean): void {
    this.stop()
    this.update({ status: 'thinking' })
    const words = text.split(/(?<= )/)
    let id: number | null = null
    const step = () => {
      const word = words.shift()
      if (word === undefined) {
        this.timer = null
        const start = Math.ceil(this.beat() / 32) * 32 + 32
        this.update({
          status: this.state.enabled ? 'sleeping' : 'idle',
          queue: plan ? IDEAS.map((t, i) => ({ ...t, start_beat: start + i * 128 })) : this.state.queue,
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
