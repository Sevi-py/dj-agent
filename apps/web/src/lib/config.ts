// Runtime configuration: where the engine lives and whether we run against the mock engine.

const DEFAULT_ENGINE = 'http://127.0.0.1:7878'

function resolveApiBase(): string {
  const fromEnv = import.meta.env.VITE_API_URL?.trim()
  if (fromEnv) return fromEnv.replace(/\/+$/, '')
  // Served over http(s) (Vite dev server / static host with a reverse proxy): same origin.
  if (typeof window !== 'undefined' && /^https?:$/.test(window.location.protocol)) return ''
  // file:// or tauri:// — talk to the local engine directly.
  return DEFAULT_ENGINE
}

function resolveMock(): boolean {
  if (import.meta.env.VITE_MOCK === '1' || import.meta.env.VITE_MOCK === 'true') return true
  if (typeof window === 'undefined') return false
  const search = new URLSearchParams(window.location.search)
  const hashQuery = window.location.hash.split('?')[1] ?? ''
  const hash = new URLSearchParams(hashQuery)
  const flag = search.get('mock') ?? hash.get('mock')
  return flag !== null && flag !== '0' && flag !== 'false'
}

export const API_BASE = resolveApiBase()
export const MOCK_MODE = resolveMock()

export function apiUrl(path: string): string {
  return `${API_BASE}${path}`
}

export function wsUrl(): string {
  if (API_BASE) return `${API_BASE.replace(/^http/, 'ws')}/api/ws`
  const proto = window.location.protocol === 'https:' ? 'wss' : 'ws'
  return `${proto}://${window.location.host}/api/ws`
}
