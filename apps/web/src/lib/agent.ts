// Chat with the AI DJ. The engine owns the conversation: every WebSocket frame is a full
// snapshot and replaces ours. Only drafts and messages still on their way out live here.

import { create } from 'zustand'
import { api } from './api'
import type { AgentRequest, AgentState } from './protocol'
import { uid } from './utils'

export interface OutgoingMessage {
  key: string
  text: string
  /** Highest message id when the request left; null while queued behind another message. */
  after: number | null
  /** Why it didn't go through, or null while sending. */
  error: string | null
}

interface AgentStore {
  agent: AgentState | null
  /** A snapshot arrived on the current connection; otherwise `agent` is a leftover. */
  live: boolean
  /** Grows with every applied snapshot, so late HTTP replies can be recognised. */
  revision: number
  /** Grows whenever the connection opens or closes. */
  link: number
  outbox: OutgoingMessage[]
  draft: string
  /** Requested continuous mode while the request is running. */
  enabling: boolean | null
  toggleError: string | null
}

export const agentStore = create<AgentStore>(() => ({
  agent: null,
  live: false,
  revision: 0,
  link: 0,
  outbox: [],
  draft: '',
  enabling: null,
  toggleError: null,
}))

export const useAgent = agentStore

const lastId = (agent: AgentState | null) => agent?.messages.reduce((max, m) => Math.max(max, m.id), 0) ?? 0

export function receiveAgent(agent: AgentState): void {
  agentStore.setState((s) => ({ agent, live: true, revision: s.revision + 1 }))
}

/** Message ids and snapshots don't carry over to another connection. */
export function resetAgentLink(): void {
  agentStore.setState((s) => ({ live: false, link: s.link + 1 }))
}

/** True once the engine's snapshot contains this message, so the local copy can go. */
export function isDelivered(m: OutgoingMessage, agent: AgentState | null): boolean {
  const { after } = m
  return after !== null && !!agent?.messages.some((x) => x.role === 'user' && x.id > after && x.text.trim() === m.text)
}

/**
 * HTTP replies race the WebSocket. Apply one only if nothing arrived since the request left,
 * or if it holds a message we haven't seen. Otherwise the socket already has newer state.
 */
async function post(body: AgentRequest): Promise<void> {
  const { link, revision } = agentStore.getState()
  const reply = await api.agent(body)
  const now = agentStore.getState()
  if (now.link !== link) return
  if (now.revision === revision || lastId(reply) > lastId(now.agent)) receiveAgent(reply)
}

export function describeError(e: unknown): string {
  if (e instanceof DOMException && e.name === 'TimeoutError') return 'The AI DJ didn’t answer in time.'
  if (e instanceof TypeError) return 'Couldn’t reach the AI DJ.'
  return e instanceof Error && e.message ? e.message : 'Something went wrong.'
}

// One at a time, so quick follow-ups arrive in the order they were written.
let sending: Promise<void> = Promise.resolve()

function deliver(key: string): Promise<void> {
  const patch = (p: Partial<OutgoingMessage>) =>
    agentStore.setState((s) => ({ outbox: s.outbox.map((m) => (m.key === key ? { ...m, ...p } : m)) }))
  const run = async () => {
    const message = agentStore.getState().outbox.find((m) => m.key === key)
    if (!message) return
    patch({ after: lastId(agentStore.getState().agent) })
    const { link } = agentStore.getState()
    try {
      await post({ message: message.text })
      dismissMessage(key)
    } catch (e) {
      const s = agentStore.getState()
      const sent = s.outbox.find((m) => m.key === key)
      // The reply got lost but the message did arrive: don't offer to send it twice.
      if (sent && s.link === link && isDelivered(sent, s.agent)) dismissMessage(key)
      else patch({ after: null, error: describeError(e) })
    }
  }
  sending = sending.then(run)
  return sending
}

/** Works in any agent state: a message sent while it thinks or sleeps steers it. */
export function sendMessage(input: string): Promise<void> {
  const text = input.trim()
  if (!text) return Promise.resolve()
  const key = uid()
  agentStore.setState((s) => ({ outbox: [...s.outbox, { key, text, after: null, error: null }] }))
  return deliver(key)
}

export function retryMessage(key: string): Promise<void> {
  agentStore.setState((s) => ({ outbox: s.outbox.map((m) => (m.key === key ? { ...m, error: null } : m)) }))
  return deliver(key)
}

export function dismissMessage(key: string): void {
  agentStore.setState((s) => ({ outbox: s.outbox.filter((m) => m.key !== key) }))
}

export function setDraft(draft: string): void {
  agentStore.setState({ draft })
}

export async function setContinuous(enabled: boolean): Promise<void> {
  if (agentStore.getState().enabling !== null) return
  agentStore.setState({ enabling: enabled, toggleError: null })
  try {
    await post({ enabled })
  } catch (e) {
    agentStore.setState({ toggleError: describeError(e) })
  } finally {
    agentStore.setState({ enabling: null })
  }
}

export async function dismissRequest(id: number): Promise<void> {
  // The engine pushes the new list. On failure the request simply stays visible.
  await api.dismissRequest(id).catch(() => {})
}

export type AgentActivity = 'idle' | 'thinking' | 'preparing' | 'mixing' | 'sleeping'

/**
 * The engine's status is a sentence; this only picks the colour and animation.
 * Song titles follow the verb ("Planning the mix into Sleepwalk"), so look at the start only.
 */
export function agentActivity(status: string): AgentActivity {
  if (/^think/i.test(status)) return 'thinking'
  if (/^(plan|load)/i.test(status)) return 'preparing'
  if (/^mix/i.test(status)) return 'mixing'
  if (/^(sleep|wait)/i.test(status)) return 'sleeping'
  return 'idle'
}
