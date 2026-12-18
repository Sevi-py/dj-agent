// The AI DJ's work log: tool calls, thinking notes and specialists. Snapshots only carry a
// version number; the steps are fetched while someone is looking, and never otherwise.

import { replaceEqualDeep } from '@tanstack/react-query'
import { create } from 'zustand'
import { agentStore, describeError } from './agent'
import { api, ApiError } from './api'
import type { AgentActivityEntry } from './protocol'

interface WorkStore {
  /** Null until the first load. Kept after closing, so reopening shows it at once. */
  entries: AgentActivityEntry[] | null
  loading: boolean
  error: string | null
  /** The engine has no work log (older build). */
  unsupported: boolean
  /** Which connection and version `entries` was requested for. */
  loaded: string | null
}

export const workStore = create<WorkStore>(() => ({
  entries: null,
  loading: false,
  error: null,
  unsupported: false,
  loaded: null,
}))

export const useWork = workStore

let watchers = 0
let unsubscribe: (() => void) | null = null
let inflight: AbortController | null = null

/** What the log should reflect right now, or null while there is no live engine to ask. */
function wanted(): string | null {
  const { agent, live, link } = agentStore.getState()
  if (!live || !agent) return null
  // Engines without a version still get a refresh whenever a turn moves on.
  return `${link}:${agent.activity_version ?? `${agent.status}/${agent.messages.length}`}`
}

function cancel(): void {
  inflight?.abort()
  inflight = null
  if (workStore.getState().loading) workStore.setState({ loading: false })
}

/** One request at a time. A version that arrives meanwhile is fetched right after. */
function sync(): void {
  if (watchers === 0 || inflight) return
  const want = wanted()
  if (want === null || want === workStore.getState().loaded) return
  void load(want)
}

async function load(want: string): Promise<void> {
  const ctrl = new AbortController()
  inflight = ctrl
  workStore.setState({ loading: true })
  try {
    const reply = await api.agentActivity(ctrl.signal)
    // Closed, or the engine reconnected: this answer describes something else.
    if (ctrl.signal.aborted) return
    const next = Array.isArray(reply) ? reply : []
    workStore.setState((s) => ({
      // Unchanged steps keep their identity, so their rows don't render again.
      entries: replaceEqualDeep(s.entries ?? [], next),
      loaded: want,
      error: null,
      unsupported: false,
    }))
  } catch (e) {
    if (ctrl.signal.aborted) return
    // Remember the attempt: retry on the next change or on request, not in a loop.
    workStore.setState({ loaded: want, error: describeError(e), unsupported: e instanceof ApiError && e.status === 404 })
  } finally {
    if (inflight === ctrl) {
      inflight = null
      workStore.setState({ loading: false })
      sync()
    }
  }
}

/** Keeps the log current until the returned function is called. */
export function watchWork(): () => void {
  if (watchers++ === 0) {
    unsubscribe = agentStore.subscribe((s, prev) => {
      if (s.link !== prev.link) cancel()
      sync()
    })
  }
  sync()
  let done = false
  return () => {
    if (done) return
    done = true
    if (--watchers > 0) return
    unsubscribe?.()
    unsubscribe = null
    cancel()
  }
}

export function refreshWork(): void {
  workStore.setState({ loaded: null, error: null })
  sync()
}

export interface WorkTurn {
  key: string
  /** The user message this work answers; null when the DJ acted by itself. */
  messageId: number | null
  entries: AgentActivityEntry[]
}

/** The main agent's steps, split wherever it moved on to another request. */
export function mainTurns(entries: readonly AgentActivityEntry[]): WorkTurn[] {
  const specialists = new Set(entries.filter((e) => e.kind === 'specialist').map((e) => e.id))
  const turns: WorkTurn[] = []
  for (const e of entries) {
    // A step whose specialist has dropped out of the history is still worth showing.
    if (e.parent_id !== null && specialists.has(e.parent_id)) continue
    const last = turns.at(-1)
    if (last && last.messageId === e.message_id) last.entries.push(e)
    else turns.push({ key: `${e.message_id ?? 'auto'}:${e.id}`, messageId: e.message_id, entries: [e] })
  }
  return turns
}

export function stepsOf(entries: readonly AgentActivityEntry[], specialist: number): AgentActivityEntry[] {
  return entries.filter((e) => e.parent_id === specialist)
}

const record = (v: unknown): Record<string, unknown> | null =>
  typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : null

const text = (v: unknown): string | null => (typeof v === 'string' && v.trim() ? v.trim() : null)

/** The plan a specialist came back with, if it has one yet. */
export function proposalOf(entry: AgentActivityEntry): { title: string | null; idea: string | null } {
  const output = record(entry.output)
  const proposal = record(output?.proposal) ?? output
  return { title: text(proposal?.title) ?? text(proposal?.to), idea: text(proposal?.idea) }
}

function argsLine(input: unknown): string {
  const args = record(input)
  if (!args) return text(input) ?? ''
  return Object.entries(args)
    .filter(([, v]) => ['string', 'number', 'boolean'].includes(typeof v))
    .slice(0, 3)
    .map(([k, v]) => `${k} ${String(v)}`)
    .join(' · ')
}

/** One line that says what a step was about without opening it. */
export function previewOf(entry: AgentActivityEntry): string {
  const line =
    entry.kind === 'specialist'
      ? (proposalOf(entry).title ?? text(record(entry.input)?.request) ?? argsLine(entry.input))
      : (text(entry.summary) ?? argsLine(entry.input))
  const flat = line.replace(/\s+/g, ' ')
  return flat.length > 160 ? `${flat.slice(0, 159)}…` : flat
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`
  const s = Math.round(ms / 1000)
  return `${Math.floor(s / 60)}m ${(s % 60).toString().padStart(2, '0')}s`
}

/** Text as it is, everything else as indented JSON. */
export function printValue(value: unknown): string {
  if (typeof value === 'string') return value
  try {
    return JSON.stringify(value, null, 2) ?? String(value)
  } catch {
    return String(value)
  }
}
