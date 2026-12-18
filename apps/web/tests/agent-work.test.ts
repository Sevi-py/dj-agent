import { afterEach, beforeEach, expect, mock, test } from 'bun:test'
import { agentStore, receiveAgent, resetAgentLink } from '../src/lib/agent'
import { formatDuration, mainTurns, previewOf, printValue, proposalOf, refreshWork, stepsOf, watchWork, workStore } from '../src/lib/agent-work'
import type { AgentActivityEntry, AgentState } from '../src/lib/protocol'

const initialAgent = agentStore.getState()
const initialWork = workStore.getState()
const realFetch = globalThis.fetch

const snap = (version?: number, patch: Partial<AgentState> = {}): AgentState => ({
  enabled: false, configured: true, status: 'idle', messages: [], queue: [], error: null, activity_version: version, ...patch,
})
const step = (id: number, patch: Partial<AgentActivityEntry> = {}): AgentActivityEntry => ({
  id, parent_id: null, message_id: null, kind: 'tool', name: 'search_library', status: 'done',
  at_ms: 1_000 + id, duration_ms: 5, summary: null, input: null, output: null, brief: null, ...patch,
})

/** Hold each request until the test answers it. */
function server() {
  const calls: { url: string; signal: AbortSignal; reply: (body: unknown, status?: number) => void }[] = []
  globalThis.fetch = mock((url: unknown, init?: RequestInit) => new Promise<Response>((resolve) => {
    calls.push({
      url: String(url),
      signal: init!.signal!,
      reply: (body, status = 200) => resolve(new Response(JSON.stringify(body), { status })),
    })
  })) as unknown as typeof fetch
  return calls
}
/** Long enough for a held response to be read and applied. */
const tick = async () => {
  for (let i = 0; i < 3; i++) await new Promise((r) => setTimeout(r, 0))
}
const work = () => workStore.getState()

let stop: (() => void) | null = null
const watch = () => {
  stop = watchWork()
}

beforeEach(() => {
  agentStore.setState(initialAgent, true)
  workStore.setState(initialWork, true)
  resetAgentLink()
})
afterEach(() => {
  stop?.()
  stop = null
  globalThis.fetch = realFetch
})

test('nothing is fetched until the log is opened, or after it is closed', async () => {
  const calls = server()
  receiveAgent(snap(1))
  receiveAgent(snap(2))
  await tick()
  expect(calls).toHaveLength(0)

  watch()
  expect(calls).toHaveLength(1)
  expect(calls[0].url).toEndWith('/api/agent/activity')
  calls[0].reply([step(1)])
  await tick()
  expect(work().entries).toEqual([step(1)])

  stop?.()
  receiveAgent(snap(3))
  await tick()
  expect(calls).toHaveLength(1)

  // Reopening shows the old steps at once and catches up.
  watch()
  expect(work().entries).toHaveLength(1)
  expect(calls).toHaveLength(2)
})

test('reopening an unchanged log does not ask again', async () => {
  const calls = server()
  receiveAgent(snap(4))
  watch()
  calls[0].reply([step(1)])
  await tick()
  stop?.()
  watch()
  expect(calls).toHaveLength(1)
})

test('changes during a request cause one more request, not one each', async () => {
  const calls = server()
  receiveAgent(snap(1))
  watch()
  receiveAgent(snap(2))
  receiveAgent(snap(3))
  receiveAgent(snap(4))
  expect(calls).toHaveLength(1)
  calls[0].reply([step(1, { status: 'running', duration_ms: null })])
  await tick()
  expect(work().entries?.[0].status).toBe('running')
  expect(calls).toHaveLength(2)
  calls[1].reply([step(1), step(2)])
  await tick()
  expect(work().entries).toEqual([step(1), step(2)])
  expect(work().loading).toBe(false)
  expect(calls).toHaveLength(2)
})

test('an answer from before a reconnect is dropped', async () => {
  const calls = server()
  receiveAgent(snap(7))
  watch()
  resetAgentLink()
  expect(calls[0].signal.aborted).toBe(true)
  expect(work().loading).toBe(false)
  receiveAgent(snap(1))
  expect(calls).toHaveLength(2)
  calls[0].reply([step(99)])
  await tick()
  expect(work().entries).toBeNull()
  calls[1].reply([step(1)])
  await tick()
  expect(work().entries).toEqual([step(1)])
})

test('closing mid-request discards the answer', async () => {
  const calls = server()
  receiveAgent(snap(1))
  watch()
  stop?.()
  calls[0].reply([step(1)])
  await tick()
  expect(work()).toMatchObject({ entries: null, loading: false })
})

test('unchanged steps keep their identity across refreshes', async () => {
  const calls = server()
  receiveAgent(snap(1))
  watch()
  calls[0].reply([step(1, { input: { deck: 'a' } }), step(2, { status: 'running' })])
  await tick()
  const [first, second] = work().entries!
  receiveAgent(snap(2))
  calls[1].reply([step(1, { input: { deck: 'a' } }), step(2), step(3)])
  await tick()
  expect(work().entries![0]).toBe(first)
  expect(work().entries![1]).not.toBe(second)
  expect(work().entries).toHaveLength(3)
})

test('an engine without a work log is reported once, and a failure can be retried', async () => {
  const calls = server()
  receiveAgent(snap(1))
  watch()
  calls[0].reply('Not Found', 404)
  await tick()
  expect(work()).toMatchObject({ entries: null, unsupported: true, loading: false })
  expect(calls).toHaveLength(1)

  receiveAgent(snap(2))
  calls[1].reply({ error: 'The log is busy.' }, 503)
  await tick()
  expect(work()).toMatchObject({ unsupported: false, error: 'The log is busy.' })
  refreshWork()
  expect(calls).toHaveLength(3)
  calls[2].reply([])
  await tick()
  expect(work()).toMatchObject({ entries: [], error: null })
})

test('the main log is split by request and hides specialist steps', () => {
  const entries = [
    step(1, { message_id: 3, kind: 'summary', name: 'reasoning', summary: 'Stay in key.' }),
    step(2, { message_id: 3, kind: 'specialist', name: 'plan_transition' }),
    step(3, { message_id: 3, parent_id: 2 }),
    step(4, { message_id: 3, parent_id: 2, kind: 'summary' }),
    step(5),
    step(6, { message_id: 3 }),
    // Its specialist has already dropped out of the history.
    step(7, { message_id: 3, parent_id: 900 }),
  ]
  const turns = mainTurns(entries)
  expect(turns.map((t) => [t.messageId, t.entries.map((e) => e.id)])).toEqual([[3, [1, 2]], [null, [5]], [3, [6, 7]]])
  expect(new Set(turns.map((t) => t.key)).size).toBe(3)
  expect(stepsOf(entries, 2).map((e) => e.id)).toEqual([3, 4])
})

test('a row says what the step was about', () => {
  expect(previewOf(step(1, { summary: ' Looking for\n a vocal. ', input: { query: 'x' } }))).toBe('Looking for a vocal.')
  expect(previewOf(step(1, { input: { query: 'vocal house', limit: 5, filters: { key: '8A' }, exact: false, more: 1 } }))).toBe('query vocal house · limit 5 · exact false')
  expect(previewOf(step(1, { input: null }))).toBe('')
  expect(previewOf(step(1, { summary: 'x'.repeat(500) }))).toHaveLength(160)

  const specialist = step(2, { kind: 'specialist', name: 'plan_transition', input: { track_id: 't1', request: 'Keep the vocal' } })
  expect(previewOf(specialist)).toBe('Keep the vocal')
  const planned = { ...specialist, output: { proposal: { title: 'Vocal relay', idea: 'Hand off the lead.' } } }
  expect(proposalOf(step(4, { output: { to: 'Neon', idea: 'Bass trade' } }))).toEqual({ title: 'Neon', idea: 'Bass trade' })
  expect(previewOf(planned)).toBe('Vocal relay')
  expect(proposalOf(planned)).toEqual({ title: 'Vocal relay', idea: 'Hand off the lead.' })
  expect(proposalOf(step(3, { output: 'boom' }))).toEqual({ title: null, idea: null })
})

test('durations and payloads are readable', () => {
  expect(formatDuration(42)).toBe('42 ms')
  expect(formatDuration(12_340)).toBe('12.3 s')
  expect(formatDuration(65_000)).toBe('1m 05s')
  expect(printValue('plain\ntext')).toBe('plain\ntext')
  expect(printValue({ a: [1] })).toBe('{\n  "a": [\n    1\n  ]\n}')
  expect(printValue(undefined)).toBe('undefined')
  const loop: Record<string, unknown> = {}
  loop.self = loop
  expect(typeof printValue(loop)).toBe('string')
})
