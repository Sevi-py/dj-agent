// The live link to the engine: a WebSocket to /api/ws with automatic reconnect + backoff,
// or the in-browser mock engine. Incoming messages fan out to the zustand store (state,
// activity log) and the TanStack Query cache (library, jobs).

import { api } from './api'
import { receiveAgent, resetAgentLink } from './agent'
import { MOCK_MODE, wsUrl } from './config'
import { mockEngine } from './mock/engine'
import type { ClientMessage, Command, CommandResult, ServerMessage } from './protocol'
import { queryClient, queryKeys } from './query'
import { engineStore, pushActivity, setConnection, setEngineState } from './store'
import { toMillis, uid } from './utils'

const ACK_TIMEOUT_MS = 4000

interface Pending {
  resolve: (r: CommandResult) => void
  timer: number
}

class EngineConnection {
  private ws: WebSocket | null = null
  private attempt = 0
  private retryTimer: number | null = null
  private pending = new Map<string, Pending>()
  private started = false
  private stopMock: (() => void) | null = null

  start(): void {
    if (this.started) return
    this.started = true
    if (MOCK_MODE) {
      setConnection('mock')
      this.stopMock = mockEngine().subscribe((m) => this.handle(m))
      return
    }
    this.connect()
  }

  stop(): void {
    this.started = false
    this.stopMock?.()
    this.stopMock = null
    if (this.retryTimer !== null) window.clearTimeout(this.retryTimer)
    this.ws?.close()
    this.ws = null
  }

  get isOpen(): boolean {
    return MOCK_MODE || this.ws?.readyState === WebSocket.OPEN
  }

  /** Reconnect immediately (e.g. user clicked "retry"). */
  retryNow(): void {
    if (MOCK_MODE || this.ws) return
    if (this.retryTimer !== null) window.clearTimeout(this.retryTimer)
    this.retryTimer = null
    this.attempt = 0
    this.connect()
  }

  private connect(): void {
    setConnection('connecting')
    let ws: WebSocket
    try {
      ws = new WebSocket(wsUrl())
    } catch {
      this.scheduleReconnect()
      return
    }
    this.ws = ws
    ws.onopen = () => {
      this.attempt = 0
      resetAgentLink()
      setConnection('open')
      void queryClient.invalidateQueries({ queryKey: queryKeys.tracks })
      void queryClient.invalidateQueries({ queryKey: queryKeys.jobs })
    }
    ws.onmessage = (ev: MessageEvent<string>) => {
      let msg: ServerMessage
      try {
        msg = JSON.parse(ev.data) as ServerMessage
      } catch {
        return
      }
      this.handle(msg)
    }
    ws.onclose = () => {
      if (this.ws === ws) this.ws = null
      // Browsers hide why a socket failed. An expired login shows up here and leads to the login page.
      if (this.attempt > 0) api.jobs().catch(() => {})
      resetAgentLink()
      for (const [id, p] of this.pending) {
        window.clearTimeout(p.timer)
        p.resolve({ ok: false, error: 'connection lost' })
        this.pending.delete(id)
      }
      if (this.started) this.scheduleReconnect()
    }
    ws.onerror = () => {
      ws.close()
    }
  }

  private scheduleReconnect(): void {
    const base = Math.min(8000, 400 * 2 ** this.attempt)
    const wait = base * (0.75 + Math.random() * 0.5)
    this.attempt++
    setConnection('closed', Date.now() + wait)
    this.retryTimer = window.setTimeout(() => {
      this.retryTimer = null
      this.connect()
    }, wait)
  }

  private handle(msg: ServerMessage): void {
    switch (msg.type) {
      case 'state':
        setEngineState(msg.state)
        break
      case 'library':
        queryClient.setQueryData(queryKeys.tracks, msg.tracks)
        break
      case 'jobs':
        queryClient.setQueryData(queryKeys.jobs, msg.jobs)
        break
      case 'log':
        pushActivity({
          id: uid(),
          ts: toMillis(msg.ts),
          source: 'engine',
          kind: 'log',
          level: msg.level,
          text: msg.message,
        })
        break
      case 'agent':
        receiveAgent(msg.agent)
        break
      case 'ack': {
        const p = this.pending.get(msg.id)
        if (p) {
          window.clearTimeout(p.timer)
          this.pending.delete(msg.id)
          p.resolve(msg.result)
        }
        break
      }
    }
  }

  /** Send over the socket and wait for the ack. Returns null if the socket is not open. */
  sendViaSocket(id: string, command: Command): Promise<CommandResult> | null {
    if (MOCK_MODE) return Promise.resolve(mockEngine().apply(command))
    const ws = this.ws
    if (!ws || ws.readyState !== WebSocket.OPEN) return null
    const msg: ClientMessage = { type: 'command', id, command }
    return new Promise<CommandResult>((resolve) => {
      const timer = window.setTimeout(() => {
        this.pending.delete(id)
        resolve({ ok: false, error: 'no acknowledgement from the engine' })
      }, ACK_TIMEOUT_MS)
      this.pending.set(id, { resolve, timer })
      ws.send(JSON.stringify(msg))
    })
  }
}

export const connection = new EngineConnection()

/** Seconds since the last state frame (Infinity when none). */
export function stateAge(now = performance.now()): number {
  const { state, receivedAt } = engineStore.getState()
  return state ? (now - receivedAt) / 1000 : Infinity
}
