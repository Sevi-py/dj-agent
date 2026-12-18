// HTTP client for the engine. In mock mode every call is served by the in-browser mock engine.

import { apiUrl, MOCK_MODE } from './config'
import { mockStemBackend, mockWaveform } from './mock/data'
import { mockEngine } from './mock/engine'
import type { AgentActivityEntry, AgentRequest, AgentState, Command, CommandResult, Job, StemBackendInfo, Track, Waveform } from './protocol'

export class ApiError extends Error {
  readonly status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

/** Engine errors are plain text or `{ "error": "..." }`. */
function errorText(body: string): string {
  try {
    const error = (JSON.parse(body) as { error?: unknown } | null)?.error
    return typeof error === 'string' && error ? error : body
  } catch {
    return body
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(apiUrl(path), init)
  if (!res.ok) {
    if (res.status === 401) window.location.assign('/login')
    let msg = `${res.status} ${res.statusText}`
    try {
      const text = await res.text()
      if (text) msg = errorText(text)
    } catch {
      /* ignore */
    }
    throw new ApiError(res.status, msg)
  }
  return (await res.json()) as T
}

const json = (body: unknown): RequestInit => ({
  method: 'POST',
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify(body),
})

const delay = <T>(v: T, ms = 120): Promise<T> => new Promise((r) => setTimeout(() => r(v), ms))

export const api = {
  tracks(): Promise<Track[]> {
    if (MOCK_MODE) return delay(mockEngine().getTracks())
    return request('/api/tracks')
  },
  waveform(track: Pick<Track, 'id' | 'duration' | 'bpm' | 'beat_offset'>): Promise<Waveform> {
    if (MOCK_MODE) return delay(mockWaveform(track), 60)
    return request(`/api/tracks/${encodeURIComponent(track.id)}/waveform`)
  },
  jobs(): Promise<Job[]> {
    if (MOCK_MODE) return delay(mockEngine().getJobs())
    return request('/api/jobs')
  },
  stemBackend(): Promise<StemBackendInfo> {
    if (MOCK_MODE) return delay(mockStemBackend)
    return request('/api/stems/backend')
  },
  separateStems(trackId: string): Promise<Job> {
    if (MOCK_MODE) return delay(mockEngine().separate(trackId))
    return request(`/api/tracks/${encodeURIComponent(trackId)}/stems`, { method: 'POST' })
  },
  async upload(files: File[]): Promise<Track[]> {
    if (MOCK_MODE) return delay(mockEngine().upload(files.map((f) => f.name)), 600)
    let tracks: Track[] = []
    // One request per song: proxies such as Cloudflare limit the size of a request.
    for (const f of files) {
      const form = new FormData()
      form.append('file', f, f.name)
      tracks = await request('/api/tracks/upload', { method: 'POST', body: form })
    }
    return tracks
  },
  rescan(): Promise<Track[]> {
    if (MOCK_MODE) return delay(mockEngine().getTracks(), 400)
    return request('/api/library/rescan', { method: 'POST' })
  },
  command(cmd: Command): Promise<CommandResult> {
    if (MOCK_MODE) return Promise.resolve(mockEngine().apply(cmd))
    return request('/api/command', json(cmd))
  },
  dismissRequest(id: number): Promise<AgentState> {
    if (MOCK_MODE) return delay(id).then((n) => mockEngine().agent.dismiss(n))
    return request(`/api/requests/${id}`, { method: 'DELETE' })
  },
  agent(body: AgentRequest): Promise<AgentState> {
    if (MOCK_MODE) return delay(body).then((b) => mockEngine().agent.request(b))
    return request('/api/agent', { ...json(body), signal: AbortSignal.timeout(15_000) })
  },
  agentActivity(signal?: AbortSignal): Promise<AgentActivityEntry[]> {
    if (MOCK_MODE) return delay(null).then(() => mockEngine().agent.activity())
    const timeout = AbortSignal.timeout(15_000)
    return request('/api/agent/activity', { signal: signal ? AbortSignal.any([signal, timeout]) : timeout })
  },
}
