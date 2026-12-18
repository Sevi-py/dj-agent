import { afterEach, beforeEach, expect, mock, test } from 'bun:test'
import { agentActivity, agentStore, isDelivered, receiveAgent, resetAgentLink, retryMessage, sendMessage, setContinuous } from '../src/lib/agent'
import type { AgentState } from '../src/lib/protocol'

const initial = agentStore.getState()
const realFetch = globalThis.fetch

const snap = (patch: Partial<AgentState> = {}): AgentState => ({
  enabled: false, configured: true, status: 'idle', messages: [], queue: [], error: null, ...patch,
})
const user = (id: number, text: string) => ({ id, role: 'user' as const, text })
const dj = (id: number, text: string) => ({ id, role: 'assistant' as const, text })

/** Hold each request until the test answers it. */
function server() {
  const calls: { body: unknown; reply: (state: unknown, status?: number) => void; fail: (e: Error) => void }[] = []
  globalThis.fetch = mock((_url: unknown, init: RequestInit) => new Promise<Response>((resolve, reject) => {
    calls.push({
      body: JSON.parse(String(init.body)),
      reply: (state, status = 200) => resolve(new Response(JSON.stringify(state), { status })),
      fail: reject,
    })
  })) as unknown as typeof fetch
  return calls
}
const tick = () => new Promise((r) => setTimeout(r, 0))
const state = () => agentStore.getState()

beforeEach(() => {
  agentStore.setState(initial, true)
  resetAgentLink()
  receiveAgent(snap())
})
afterEach(() => {
  globalThis.fetch = realFetch
})

test('a late reply does not roll back streamed text', async () => {
  const calls = server()
  const done = sendMessage('darker')
  await tick()
  receiveAgent(snap({ status: 'thinking', messages: [user(1, 'darker'), dj(2, 'Going deep')] }))
  expect(state().outbox.every((m) => isDelivered(m, state().agent))).toBe(true)
  calls[0].reply(snap({ messages: [user(1, 'darker')] }))
  await done
  expect(state().agent?.messages).toHaveLength(2)
  expect(state().outbox).toHaveLength(0)
})

test('a reply with a message newer than the last frame is applied', async () => {
  const calls = server()
  const done = sendMessage('darker')
  await tick()
  receiveAgent(snap({ messages: [dj(1, 'still writing the last answer')] }))
  calls[0].reply(snap({ messages: [dj(1, 'still writing the last answer'), user(2, 'darker')] }))
  await done
  expect(state().agent?.messages.at(-1)?.text).toBe('darker')
})

test('a reply from before a reconnect is ignored', async () => {
  const calls = server()
  const done = sendMessage('old')
  await tick()
  resetAgentLink()
  receiveAgent(snap({ messages: [user(1, 'new engine')] }))
  calls[0].reply(snap({ messages: [user(99, 'old')] }))
  await done
  expect(state().agent?.messages).toEqual([user(1, 'new engine')])
})

test('quick follow-ups are sent in order', async () => {
  const calls = server()
  const first = sendMessage('one')
  const second = sendMessage('one')
  await tick()
  expect(calls).toHaveLength(1)
  receiveAgent(snap({ messages: [user(1, 'one')] }))
  expect(state().outbox.filter((m) => !isDelivered(m, state().agent))).toHaveLength(1)
  calls[0].reply(snap({ messages: [user(1, 'one')] }))
  await first
  await tick()
  expect(calls).toHaveLength(2)
  calls[1].reply(snap({ messages: [user(1, 'one'), user(2, 'one')] }))
  await second
  expect(state().outbox).toHaveLength(0)
})

test('a rejected message keeps its text, shows the reason and can be retried', async () => {
  const calls = server()
  const done = sendMessage('  louder ')
  await tick()
  calls[0].reply({ error: 'The model is busy.' }, 503)
  await done
  expect(state().outbox).toMatchObject([{ text: 'louder', error: 'The model is busy.' }])
  const retried = retryMessage(state().outbox[0].key)
  await tick()
  calls[1].reply(snap({ messages: [user(1, 'louder')] }))
  await retried
  expect(state().outbox).toHaveLength(0)
})

test('a message that arrived despite a lost reply is not offered again', async () => {
  const calls = server()
  const done = sendMessage('louder')
  await tick()
  receiveAgent(snap({ messages: [user(1, 'louder')] }))
  calls[0].fail(new TypeError('Failed to fetch'))
  await done
  expect(state().outbox).toHaveLength(0)
})

test('continuous mode ignores double clicks and reports failures', async () => {
  const calls = server()
  const done = setContinuous(true)
  void setContinuous(false)
  expect(calls.map((c) => c.body)).toEqual([{ enabled: true }])
  expect(state().enabling).toBe(true)
  calls[0].fail(new TypeError('Failed to fetch'))
  await done
  expect(state()).toMatchObject({ enabling: null, toggleError: 'Couldn’t reach the AI DJ.', agent: { enabled: false } })
})

test('song titles in the status do not change what it means', () => {
  expect(agentActivity('Planning the mix into Sleepwalk')).toBe('preparing')
  expect(agentActivity('Waiting to mix into Think Twice')).toBe('sleeping')
  expect(agentActivity('Mixing into Wait for Me')).toBe('mixing')
  expect(agentActivity('Off')).toBe('idle')
})

test('the demo engine resets a channel without touching tempo or playback', async () => {
  const { MockEngine } = await import('../src/lib/mock/engine')
  const engine = new MockEngine()
  const deck = () => (engine as unknown as { state: { decks: { [k: string]: unknown }[] } }).state.decks[0]
  engine.apply({ type: 'set_param', param: { kind: 'volume', deck: 'a' }, value: 0.2 })
  engine.apply({ type: 'set_param', param: { kind: 'tempo', deck: 'a' }, value: 3 })
  engine.apply({ type: 'reset_channel', deck: 'a' })
  expect(deck()).toMatchObject({ volume: 1, tempo: 3, playing: true, eq: { low: 0, mid: 0, high: 0 }, echo: { wet: 0, feedback: 0.55, beats: 0.75 } })
})
