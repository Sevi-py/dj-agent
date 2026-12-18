// Live engine state lives outside React in a zustand store. Components subscribe with
// narrow selectors (primitives, or `useShallow` objects) so 30 Hz frames only re-render
// what actually changed. Per-frame visuals (meters, playheads) read `getState()` in rAF.

import { create } from 'zustand'
import { useShallow } from 'zustand/react/shallow'
import type { Command, CommandResult, DeckId, DeckState, EngineState, LogLevel } from './protocol'

export type ConnectionStatus = 'connecting' | 'open' | 'closed' | 'mock'

export type ActivitySource = 'ui' | 'keyboard' | 'agent' | 'engine'

export interface ActivityEntry {
  id: string
  ts: number // epoch ms
  source: ActivitySource
  kind: 'command' | 'log'
  level: LogLevel
  text: string
  command?: Command
  /** Number of merged repeats (continuous controls coalesce into one entry). */
  count: number
  coalesceKey?: string
  /** Id of the latest command merged into this entry (used to match its result). */
  commandId?: string
  status?: 'pending' | 'ok' | 'error'
  error?: string
}

interface EngineStore {
  state: EngineState | null
  /** performance.now() when `state` arrived. */
  receivedAt: number
  connection: ConnectionStatus
  /** Epoch ms of the next reconnect attempt while closed. */
  reconnectAt: number | null
  activity: ActivityEntry[]
}

const MAX_ACTIVITY = 300

export const engineStore = create<EngineStore>(() => ({
  state: null,
  receivedAt: 0,
  connection: 'connecting',
  reconnectAt: null,
  activity: [],
}))

export function useEngine<T>(selector: (s: EngineStore) => T): T {
  return engineStore(selector)
}

export function useEngineShallow<T>(selector: (s: EngineStore) => T): T {
  return engineStore(useShallow(selector))
}

export const deckIndex = (deck: DeckId): 0 | 1 => (deck === 'a' ? 0 : 1)

export function getDeck(state: EngineState | null, deck: DeckId): DeckState | null {
  return state?.decks[deckIndex(deck)] ?? null
}

/** Select a value from one deck; returns `fallback` while no state has arrived. */
export function useDeck<T>(deck: DeckId, selector: (d: DeckState) => T, fallback: T): T {
  return engineStore((s) => {
    const d = getDeck(s.state, deck)
    return d ? selector(d) : fallback
  })
}

export function useDeckShallow<T>(deck: DeckId, selector: (d: DeckState) => T, fallback: T): T {
  return engineStore(
    useShallow((s: EngineStore) => {
      const d = getDeck(s.state, deck)
      return d ? selector(d) : fallback
    }),
  )
}

export function setEngineState(state: EngineState): void {
  engineStore.setState({ state, receivedAt: performance.now() })
}

export function setConnection(connection: ConnectionStatus, reconnectAt: number | null = null): void {
  engineStore.setState({ connection, reconnectAt })
}

export function pushActivity(entry: Omit<ActivityEntry, 'count'>): void {
  engineStore.setState((s) => {
    const list = s.activity
    const last = list[list.length - 1]
    // Coalesce rapid repeats of the same continuous control into one entry.
    if (
      entry.coalesceKey &&
      last &&
      last.coalesceKey === entry.coalesceKey &&
      entry.ts - last.ts < 1500
    ) {
      const merged: ActivityEntry = { ...last, ...entry, id: last.id, count: last.count + 1 }
      return { activity: [...list.slice(0, -1), merged] }
    }
    const next = [...list, { ...entry, count: 1 }]
    if (next.length > MAX_ACTIVITY) next.splice(0, next.length - MAX_ACTIVITY)
    return { activity: next }
  })
}

export function resolveActivity(id: string, result: CommandResult): void {
  engineStore.setState((s) => ({
    activity: s.activity.map((e) =>
      e.commandId === id
        ? { ...e, status: result.ok ? 'ok' : 'error', error: result.error, level: result.ok ? e.level : 'error' }
        : e,
    ),
  }))
}

export function clearActivity(): void {
  engineStore.setState({ activity: [] })
}
